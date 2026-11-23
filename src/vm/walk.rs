//! Structural walks that may meet a written member: equality, order and
//! display of a value by its tag, and the default of a type. Each walks
//! with an explicit work stack and, at a record whose meaning has a
//! written row for the member, calls it and continues with its answer.
use super::{
    natives::{Ctx, Step},
    pending::{member_call, written_presence as written_row},
};
use crate::{
    ir,
    value::resource::Forest,
    value::{structural, Reason, Value},
};
use alloc::{string::String, vec::Vec};
use core::cmp::Ordering;

#[derive(Debug)]
pub(super) enum Walk {
    Eq {
        work: Vec<(Value, Value, Option<Forest>)>,
    },
    Cmp {
        work: Vec<Order>,
    },
    Show {
        work: Vec<Piece>,
        out: String,
        /// Whether the text a written `show` returns is an argument.
        argument: bool,
    },
    Default {
        work: Vec<Build>,
    },
}

#[derive(Debug)]
pub(super) enum Order {
    Pair(Value, Value, Option<Forest>),
    Decided(Ordering),
}

#[derive(Debug)]
pub(super) enum Piece {
    Value(Value, bool, Option<Forest>),
    Text(String),
}

/// A value under construction from its parts' defaults.
#[derive(Debug)]
pub(super) struct Build {
    pub(super) shape: Shape,
    pub(super) parts: Vec<ir::Type>,
    pub(super) built: Vec<Value>,
}

impl Drop for Build {
    fn drop(&mut self) {
        drop(crate::value::resource::Forest(core::mem::take(
            &mut self.parts,
        )));
        drop(crate::value::resource::Values(core::mem::take(
            &mut self.built,
        )));
    }
}

#[derive(Debug)]
pub(super) enum Shape {
    Tuple,
    Array(usize),
    Record {
        meaning: usize,
        constructor: usize,
    },
    /// The one type a default is asked of.
    Top,
}

impl Drop for Walk {
    fn drop(&mut self) {
        match self {
            Self::Eq { work } => {
                for (a, b, ty) in work.drain(..) {
                    drop(crate::value::resource::Values(alloc::vec![b, a]));
                    drop(ty);
                }
            }
            Self::Cmp { work } => {
                for item in work.drain(..) {
                    if let Order::Pair(a, b, ty) = item {
                        drop(crate::value::resource::Values(alloc::vec![b, a]));
                        drop(ty);
                    }
                }
            }
            Self::Show { work, .. } => {
                for piece in work.drain(..) {
                    if let Piece::Value(value, _, ty) = piece {
                        crate::value::resource::Values::drain(value);
                        drop(ty);
                    }
                }
            }
            Self::Default { .. } => (),
        }
    }
}

impl Walk {
    pub(super) fn eq(a: Value, b: Value) -> Self {
        Self::Eq {
            work: alloc::vec![(a, b, None)],
        }
    }

    pub(super) fn cmp(a: Value, b: Value) -> Self {
        Self::Cmp {
            work: alloc::vec![Order::Pair(a, b, None)],
        }
    }

    pub(super) fn show(value: Value) -> Self {
        Self::Show {
            work: alloc::vec![Piece::Value(value, false, None)],
            out: String::new(),
            argument: false,
        }
    }

    pub(super) fn with_type(mut self, ty: Option<Forest>) -> Self {
        match &mut self {
            Self::Eq { work } => work.last_mut().expect("root").2 = ty,
            Self::Cmp { work } => {
                if let Some(Order::Pair(_, _, root)) = work.last_mut() {
                    *root = ty;
                }
            }
            Self::Show { work, .. } => {
                if let Some(Piece::Value(_, _, root)) = work.last_mut() {
                    *root = ty;
                }
            }
            Self::Default { .. } => {}
        }
        self
    }

    pub(super) fn default(ty: ir::Type) -> Self {
        Self::Default {
            work: alloc::vec![Build {
                shape: Shape::Top,
                parts: alloc::vec![ty],
                built: Vec::new(),
            }],
        }
    }

    /// A derived member with the call's arguments: `other` then `self`
    /// for `eq` and `cmp`, `self` for `show`, none for `default`.
    pub(super) fn derived(
        kind: ir::Derived,
        mut args: Vec<Value>,
        ty: ir::Type,
    ) -> Self {
        let mut arg =
            |index: usize| core::mem::replace(&mut args[index], Value::Unit);
        match kind {
            ir::Derived::Eq => {
                let (other, this) = (arg(0), arg(1));
                Self::eq(this, other)
            }
            ir::Derived::Cmp => {
                let (other, this) = (arg(0), arg(1));
                Self::cmp(this, other)
            }
            ir::Derived::Show => Self::show(arg(0)),
            ir::Derived::Default => Self::default(ty),
        }
    }

    pub(super) fn step(
        &mut self,
        ctx: &Ctx<'_>,
        returned: Option<Value>,
    ) -> Step {
        match self {
            Self::Eq { work } => eq_step(work, ctx, returned),
            Self::Cmp { work } => cmp_step(work, ctx, returned),
            Self::Show {
                work,
                out,
                argument,
            } => show_step(work, out, argument, ctx, returned),
            Self::Default { work } => {
                super::defaults::default_step(work, ctx, returned)
            }
        }
    }
}

/// The paired children of two values of one shape.
type Children<'a> = (&'a [Value], &'a [Value]);

/// The children of two values of one shape, `None` when they differ
/// here, `Some(empty)` for equal leaves.
fn children<'a>(
    a: &'a Value,
    b: &'a Value,
    ctx: &Ctx<'_>,
) -> Result<Option<Children<'a>>, Reason> {
    let zip =
        |a: &'a [Value], b: &'a [Value]| (a.len() == b.len()).then_some((a, b));
    Ok(match (a, b) {
        (Value::Seq(a), Value::Seq(b)) | (Value::Tuple(a), Value::Tuple(b)) => {
            zip(a, b)
        }
        (Value::Record(a), Value::Record(b))
            if a.meaning == b.meaning && a.constructor == b.constructor =>
        {
            zip(&a.fields, &b.fields)
        }
        (Value::Record(_), Value::Record(_)) => None,
        (Value::Packed(a), Value::Packed(b)) => {
            let equal = if ctx.work.is_bounded() {
                let work = ctx.work.independent();
                let a =
                    super::resource::packed_type(a, false, ctx.tables, &work)?;
                let b =
                    super::resource::packed_type(b, false, ctx.tables, &work)?;
                super::resource::equal_current(&a.0[0], &b.0[0], &work)?
            } else {
                crate::value::resource::type_equal(
                    a.source_type(),
                    b.source_type(),
                )
            };
            equal.then_some((
                core::slice::from_ref(a.value()),
                core::slice::from_ref(b.value()),
            ))
        }
        _ if super::step::leaf(a) && super::step::leaf(b) => {
            super::immediate::equal_leaf(a, b, ctx)?.then_some((&[], &[]))
        }
        _ => structural::eq(a, b).then_some((&[], &[])),
    })
}

fn eq_step(
    work: &mut Vec<(Value, Value, Option<Forest>)>,
    ctx: &Ctx<'_>,
    returned: Option<Value>,
) -> Step {
    if let Some(answer) = returned {
        if !ctx.prelude.is_true(&answer) {
            return Step::Done(ctx.prelude.bool(false));
        }
    }
    while !work.is_empty() {
        if let Err(reason) = ctx.work.allocation(1, 2, 2) {
            return Step::Fault(reason);
        }
        let (a, b, ty) = work.pop().expect("queued equality pair");
        let mut pair = crate::value::resource::Values(alloc::vec![a, b]);
        let (a, b) = (&pair.0[0], &pair.0[1]);
        let ty = ty.as_ref().map(|owned| &owned.0[0]);
        if let Err(reason) = ctx.work.independent().proof(1) {
            return Step::Fault(reason);
        }
        if matches!(
            (a, b),
            (Value::Record(_), Value::Record(_))
                | (Value::Resource(_), Value::Resource(_))
                | (Value::Packed(_), _)
        ) && match written_row(ctx, ctx.natives.members.eq, a, ty) {
            Ok(row) => row.is_some(),
            Err(reason) => return Step::Fault(reason),
        } {
            if let Err(reason) = ctx.work.allocation(1, 1, 1) {
                return Step::Fault(reason);
            }
            let other = pair.take(1);
            return member_call(
                ctx,
                ctx.natives.members.eq,
                &pair.0[0],
                alloc::vec![other],
                ty,
            );
        }
        match super::dispatch::resource_pair(a, b, ctx.tables, ctx.work) {
            Ok(Some(false)) => return Step::Done(ctx.prelude.bool(false)),
            Err(reason) => return Step::Fault(reason),
            _ => {}
        }

        if matches!(a, Value::Resource(_)) || matches!(b, Value::Resource(_)) {
            return Step::Fault(Reason::Message(
                "resource has no intrinsic equality".into(),
            ));
        }
        match children(a, b, ctx) {
            Err(reason) => return Step::Fault(reason),
            Ok(None) => return Step::Done(ctx.prelude.bool(false)),
            Ok(Some((left, right))) => {
                if let Err(reason) = reserve(ctx, left.len()) {
                    return Step::Fault(reason);
                }
                for (index, (x, y)) in left.iter().zip(right).enumerate().rev()
                {
                    let projected = match child(ctx, ty, a, index) {
                        Ok(ty) => ty,
                        Err(reason) => return Step::Fault(reason),
                    };
                    work.push((x.clone(), y.clone(), projected));
                }
            }
        }
    }
    Step::Done(ctx.prelude.bool(true))
}

/// An `Ordering` value's order.
fn ordering_of(value: &Value) -> Ordering {
    match value {
        Value::Record(record) => match record.constructor {
            0 => Ordering::Less,
            1 => Ordering::Equal,
            _ => Ordering::Greater,
        },
        other => unreachable!("an Ordering, not {other:?}"),
    }
}

fn ordered_children(
    a: &[Value],
    b: &[Value],
    after: Ordering,
    parent: &Value,
    ty: Option<&ir::Type>,
    work: &mut Vec<Order>,
    ctx: &Ctx<'_>,
) -> Result<(), Reason> {
    reserve(
        ctx,
        a.len().min(b.len()).checked_add(1).ok_or(Reason::Budget)?,
    )?;
    work.push(Order::Decided(after));
    for (index, (a, b)) in a.iter().zip(b).enumerate().rev() {
        let projected = child(ctx, ty, parent, index)?;
        work.push(Order::Pair(a.clone(), b.clone(), projected));
    }
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "one comparison step with an arm per value pair"
)]
fn cmp_step(
    work: &mut Vec<Order>,
    ctx: &Ctx<'_>,
    returned: Option<Value>,
) -> Step {
    if let Some(answer) = returned {
        let ordering = ordering_of(&answer);
        if ordering != Ordering::Equal {
            return Step::Done(ctx.prelude.ordering(ordering));
        }
    }
    while !work.is_empty() {
        if let Err(reason) = ctx.work.allocation(1, 2, 2) {
            return Step::Fault(reason);
        }
        let item = work.pop().expect("queued ordering item");
        let (a, b, ty) = match item {
            Order::Decided(ordering) => {
                if ordering != Ordering::Equal {
                    return Step::Done(ctx.prelude.ordering(ordering));
                }
                continue;
            }
            Order::Pair(a, b, ty) => (a, b, ty),
        };
        let mut pair = crate::value::resource::Values(alloc::vec![a, b]);
        let (a, b) = (&pair.0[0], &pair.0[1]);
        let ty = ty.as_ref().map(|owned| &owned.0[0]);
        if let Err(reason) = ctx.work.independent().proof(1) {
            return Step::Fault(reason);
        }
        if matches!(a, Value::Packed(_)) {
            match written_row(ctx, ctx.natives.members.cmp, a, ty) {
                Ok(Some(())) => {
                    return {
                        if let Err(reason) = ctx.work.allocation(1, 1, 1) {
                            return Step::Fault(reason);
                        }
                        let other = pair.take(1);
                        member_call(
                            ctx,
                            ctx.natives.members.cmp,
                            &pair.0[0],
                            alloc::vec![other],
                            ty,
                        )
                    }
                }
                Err(reason) => return Step::Fault(reason),
                Ok(None) => {}
            }
        }
        match super::dispatch::resource_pair(a, b, ctx.tables, ctx.work) {
            Ok(Some(false)) => {
                return Step::Fault(Reason::Message(
                    "different resource types have no intrinsic ordering"
                        .into(),
                ))
            }
            Err(reason) => return Step::Fault(reason),
            _ => {}
        }
        if matches!((a, b), (Value::Resource(_), Value::Resource(_))) {
            return match written_row(ctx, ctx.natives.members.cmp, a, ty) {
                Ok(Some(())) => {
                    if let Err(reason) = ctx.work.allocation(1, 1, 1) {
                        return Step::Fault(reason);
                    }
                    let other = pair.take(1);
                    member_call(
                        ctx,
                        ctx.natives.members.cmp,
                        &pair.0[0],
                        alloc::vec![other],
                        ty,
                    )
                }
                Ok(None) => Step::Fault(Reason::Message(
                    "resource has no intrinsic ordering".into(),
                )),
                Err(reason) => Step::Fault(reason),
            };
        }
        match (a, b) {
            (Value::Record(x), Value::Record(y)) => {
                if match written_row(ctx, ctx.natives.members.cmp, a, ty) {
                    Ok(row) => row.is_some(),
                    Err(reason) => return Step::Fault(reason),
                } {
                    return {
                        if let Err(reason) = ctx.work.allocation(1, 1, 1) {
                            return Step::Fault(reason);
                        }
                        let other = pair.take(1);
                        member_call(
                            ctx,
                            ctx.natives.members.cmp,
                            &pair.0[0],
                            alloc::vec![other],
                            ty,
                        )
                    };
                }
                match x.constructor.cmp(&y.constructor) {
                    Ordering::Equal => {
                        if let Err(reason) = ordered_children(
                            &x.fields,
                            &y.fields,
                            Ordering::Equal,
                            a,
                            ty,
                            work,
                            ctx,
                        ) {
                            return Step::Fault(reason);
                        }
                    }
                    decided => {
                        return Step::Done(ctx.prelude.ordering(decided))
                    }
                }
            }
            (Value::Seq(x), Value::Seq(y))
            | (Value::Tuple(x), Value::Tuple(y)) => {
                if let Err(reason) = ordered_children(
                    x,
                    y,
                    x.len().cmp(&y.len()),
                    a,
                    ty,
                    work,
                    ctx,
                ) {
                    return Step::Fault(reason);
                }
            }
            (Value::Packed(x), Value::Packed(y)) => {
                let ordered = if ctx.work.is_bounded() {
                    match (x.source_type(), y.source_type()) {
                        (
                            ir::Type::Meaning { index: a, .. },
                            ir::Type::Meaning { index: b, .. },
                        ) => Some(a.cmp(b)),
                        (a, b) => match super::resource::equal_current(
                            a,
                            b,
                            &ctx.work.independent(),
                        ) {
                            Ok(true) => Some(Ordering::Equal),
                            Ok(false) => None,
                            Err(reason) => return Step::Fault(reason),
                        },
                    }
                } else {
                    structural::packed_order(x, y)
                };
                match ordered {
                Some(Ordering::Equal) => {
                    let projected = match child(ctx, ty, a, 0) { Ok(ty) => ty, Err(reason) => return Step::Fault(reason) };
                    if let Err(reason) = reserve(ctx, 1) { return Step::Fault(reason); }
                    work.push(Order::Pair(x.value().clone(), y.value().clone(), projected));
                },
                Some(decided) => return Step::Done(ctx.prelude.ordering(decided)),
                None => return Step::Fault(Reason::Message("different structural sources have no intrinsic ordering".into())),
                }
            }
            _ => {
                let decided = if super::step::leaf(a) && super::step::leaf(b) {
                    match super::immediate::order_leaf(a, b, ctx) {
                        Ok(ordering) => ordering,
                        Err(reason) => return Step::Fault(reason),
                    }
                } else {
                    structural::cmp(a, b)
                };
                if decided != Ordering::Equal {
                    return Step::Done(ctx.prelude.ordering(decided));
                }
            }
        }
    }
    Step::Done(ctx.prelude.ordering(Ordering::Equal))
}

fn append_shown_return(
    out: &mut String,
    argument: bool,
    returned: Option<Value>,
    ctx: &Ctx<'_>,
) -> Result<(), Reason> {
    if let Some(answer) = returned {
        let Value::Text(shown) = answer else {
            unreachable!("show gives text")
        };
        ctx.work.independent().proof(
            u64::try_from(shown.len())
                .unwrap_or(u64::MAX)
                .checked_mul(2)
                .and_then(|n| n.checked_add(2))
                .ok_or(Reason::Budget)?,
        )?;
        if argument && shown.contains(' ') {
            out.push('(');
            out.push_str(&shown);
            out.push(')');
        } else {
            out.push_str(&shown);
        }
    }
    Ok(())
}
fn record_pieces(
    work: &mut Vec<Piece>,
    record: &crate::value::Record,
    is_argument: bool,
    ty: Option<&ir::Type>,
    ctx: &Ctx<'_>,
) -> Result<(), Reason> {
    reserve(
        ctx,
        record
            .fields
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_add(3))
            .ok_or(Reason::Budget)?,
    )?;
    let parenthesize = is_argument && !record.fields.is_empty();
    if parenthesize {
        work.push(Piece::Text(String::from(")")));
    }
    for (index, field) in record.fields.iter().enumerate().rev() {
        let projected = record_field(ctx, ty, record, index)?;
        work.push(Piece::Value(field.clone(), true, projected));
        work.push(Piece::Text(String::from(" ")));
    }
    let meaning = &ctx.tables.meanings[record.meaning];
    let label = meaning
        .constructors
        .get(record.constructor)
        .map_or(&meaning.label, |constructor| &constructor.label);
    ctx.work
        .independent()
        .proof(u64::try_from(label.len()).unwrap_or(u64::MAX))?;
    work.push(Piece::Text(label.clone()));
    if parenthesize {
        work.push(Piece::Text(String::from("(")));
    }
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "one display step with an arm per value variant"
)]
fn show_step(
    work: &mut Vec<Piece>,
    out: &mut String,
    argument: &mut bool,
    ctx: &Ctx<'_>,
    returned: Option<Value>,
) -> Step {
    if let Err(reason) = append_shown_return(out, *argument, returned, ctx) {
        return Step::Fault(reason);
    }
    while !work.is_empty() {
        if let Err(reason) = ctx.work.allocation(1, 1, 1) {
            return Step::Fault(reason);
        }
        let piece = work.pop().expect("queued show piece");
        let (value, is_argument, ty) = match piece {
            Piece::Text(text) => {
                if let Err(reason) = ctx
                    .work
                    .independent()
                    .proof(u64::try_from(text.len()).unwrap_or(u64::MAX))
                {
                    return Step::Fault(reason);
                }
                if let Err(reason) =
                    ctx.work.allocation(0, text.len(), text.len())
                {
                    return Step::Fault(reason);
                }
                out.push_str(&text);
                continue;
            }
            Piece::Value(value, is_argument, ty) => (value, is_argument, ty),
        };
        let value = crate::value::resource::Values(alloc::vec![value]);
        let value = &value.0[0];
        let ty = ty.as_ref().map(|owned| &owned.0[0]);
        if let Err(reason) = ctx.work.independent().proof(1) {
            return Step::Fault(reason);
        }
        if matches!(value, Value::Resource(_)) {
            match written_row(ctx, ctx.natives.members.show, value, ty) {
                Ok(Some(())) => {
                    *argument = is_argument;
                    return member_call(
                        ctx,
                        ctx.natives.members.show,
                        value,
                        Vec::new(),
                        ty,
                    );
                }
                Err(reason) => return Step::Fault(reason),
                Ok(None) => {
                    if let Err(reason) = ctx.work.independent().proof(10) {
                        return Step::Fault(reason);
                    }
                    if let Err(reason) = ctx.work.allocation(0, 10, 10) {
                        return Step::Fault(reason);
                    }
                    out.push_str("<resource>");
                    continue;
                }
            }
        }
        match value {
            Value::Record(record) => {
                if match written_row(ctx, ctx.natives.members.show, value, ty) {
                    Ok(row) => row.is_some(),
                    Err(reason) => return Step::Fault(reason),
                } {
                    *argument = is_argument;
                    return member_call(
                        ctx,
                        ctx.natives.members.show,
                        value,
                        Vec::new(),
                        ty,
                    );
                }
                if let Err(reason) =
                    record_pieces(work, record, is_argument, ty, ctx)
                {
                    return Step::Fault(reason);
                }
            }
            Value::Seq(parts) | Value::Tuple(parts) => {
                let (open, close) = if matches!(value, Value::Seq(_)) {
                    ("[", "]")
                } else {
                    ("(", ")")
                };
                if let Err(reason) = reserve(
                    ctx,
                    parts
                        .len()
                        .checked_mul(2)
                        .and_then(|n| n.checked_add(2))
                        .unwrap_or(usize::MAX),
                ) {
                    return Step::Fault(reason);
                }
                work.push(Piece::Text(String::from(close)));
                for (index, part) in parts.iter().enumerate().rev() {
                    let projected = match child(ctx, ty, value, index) {
                        Ok(ty) => ty,
                        Err(reason) => return Step::Fault(reason),
                    };
                    work.push(Piece::Value(part.clone(), false, projected));
                    if index > 0 {
                        work.push(Piece::Text(String::from(", ")));
                    }
                }
                work.push(Piece::Text(String::from(open)));
            }
            Value::Packed(packed) => {
                match written_row(ctx, ctx.natives.members.show, value, ty) {
                    Ok(Some(())) => {
                        *argument = is_argument;
                        return member_call(
                            ctx,
                            ctx.natives.members.show,
                            value,
                            Vec::new(),
                            ty,
                        );
                    }
                    Err(reason) => return Step::Fault(reason),
                    Ok(None) => {}
                }
                let projected = match child(ctx, ty, value, 0) {
                    Ok(ty) => ty,
                    Err(reason) => return Step::Fault(reason),
                };
                if let Err(reason) = reserve(ctx, 1) {
                    return Step::Fault(reason);
                }
                work.push(Piece::Value(
                    packed.value().clone(),
                    is_argument,
                    projected,
                ));
            }
            Value::Int(_)
            | Value::Big(_)
            | Value::F32(_)
            | Value::F64(_)
            | Value::Text(_)
            | Value::Resource(_)
            | Value::Unit
            | Value::Function(_)
            | Value::Meaning(_) => {
                let shown = match ctx.work.render(value, ctx.tables) {
                    Ok(shown) => shown,
                    Err(reason) => return Step::Fault(reason),
                };
                if let Err(reason) = ctx
                    .work
                    .independent()
                    .proof(u64::try_from(shown.len()).unwrap_or(u64::MAX))
                {
                    return Step::Fault(reason);
                }
                if let Err(reason) =
                    ctx.work.allocation(0, shown.len(), shown.len())
                {
                    return Step::Fault(reason);
                }
                out.push_str(&shown);
            }
        }
    }
    if let Err(reason) = ctx
        .work
        .independent()
        .proof(u64::try_from(out.len()).unwrap_or(u64::MAX))
    {
        return Step::Fault(reason);
    }
    if let Err(reason) = ctx.work.allocation(1, 0, 0) {
        return Step::Fault(reason);
    }
    Step::Done(Value::Text(alloc::rc::Rc::new(core::mem::take(out))))
}

fn reserve(ctx: &Ctx<'_>, count: usize) -> Result<(), Reason> {
    let work = ctx.work.independent();
    work.edges(count)?;
    work.proof(u64::try_from(count).unwrap_or(u64::MAX))
}
fn missing() -> Reason {
    Reason::Host("invalid structural projection".into())
}
fn record_field(
    ctx: &Ctx<'_>,
    ty: Option<&ir::Type>,
    record: &crate::value::Record,
    field: usize,
) -> Result<Option<Forest>, Reason> {
    if !ctx.has_checked_context() {
        return Ok(None);
    }
    let Some(ir::Type::Meaning { index, arguments }) = ty else {
        return Err(missing());
    };
    if *index != record.meaning {
        return Err(missing());
    }
    let meaning = ctx.tables.meanings.get(*index).ok_or_else(missing)?;
    let original = &meaning
        .constructors
        .get(record.constructor)
        .and_then(|ctor| ctor.fields.get(field))
        .ok_or_else(missing)?
        .ty;
    super::resource::materialize(
        original,
        &meaning.parameters,
        arguments,
        ctx.tables,
        &ctx.work.independent(),
        &mut Ok,
    )
    .map(Some)
}
fn child(
    ctx: &Ctx<'_>,
    ty: Option<&ir::Type>,
    value: &Value,
    index: usize,
) -> Result<Option<Forest>, Reason> {
    if !ctx.has_checked_context() {
        return Ok(None);
    }
    if let Value::Record(record) = value {
        return record_field(ctx, ty, record, index);
    }
    if let Value::Packed(packed) = value {
        return super::resource::packed_type(
            packed,
            false,
            ctx.tables,
            &ctx.work.independent(),
        )
        .map(Some);
    }
    let original = match ty {
        Some(ir::Type::Tuple(parts)) => parts.get(index),
        Some(ir::Type::Array { element, .. }) => Some(element.as_ref()),
        Some(ir::Type::Meaning { index, arguments })
            if Some(*index) == ctx.prelude.vec
                || Some(*index) == ctx.prelude.deque =>
        {
            arguments.first()
        }
        _ => None,
    }
    .ok_or_else(missing)?;
    super::resource::materialize(
        original,
        &[],
        &[],
        ctx.tables,
        &ctx.work.independent(),
        &mut Ok,
    )
    .map(Some)
}

#[cfg(test)]
mod walk_owner_tests {
    extern crate std;
    use super::*;
    use alloc::rc::Rc;

    #[test]
    fn popped_values_stay_owned_through_checked_projection_refusal() {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                for kind in 0..3 {
                    let leaf = Rc::new(alloc::vec![Value::Int(7)]);
                    let weak = Rc::downgrade(&leaf);
                    let mut value = Value::Seq(leaf);
                    for _ in 0..20_000 {
                        value = Value::Tuple(Rc::new(alloc::vec![value]));
                    }
                    let tables = ir::Tables::default();
                    let program = crate::mir::Program {
                        host_contracts: None,
                        tables: Rc::new(core::cell::RefCell::new(
                            ir::Tables::default(),
                        )),
                        bodies: Vec::new(),
                        receiver_adapters: Vec::new(),
                        receiver_contexts: Vec::new(),
                        constants: Vec::new(),
                        definitions: Vec::new(),
                        tests: Vec::new(),
                        inits: Vec::new(),
                        globals: Vec::new(),
                        main: 0,
                        input: None,
                    };
                    let meter = Rc::new(crate::admission::RunMeter::new(
                        crate::admission::RunLimits {
                            nodes: 128,
                            edges: 128,
                            work: 128,
                            ..crate::admission::RunLimits::default()
                        },
                    ));
                    let work = super::super::resource::Work::bounded(meter);
                    let prelude = crate::value::Prelude::new(&tables);
                    let natives = super::super::natives::Natives::default();
                    let ctx = Ctx {
                        program: &program,
                        tables: &tables,
                        prelude: &prelude,
                        natives: &natives,
                        globals: &[],
                        result: None,
                        shape: None,
                        checked: false,
                        work: &work,
                    };
                    // Mechanical refusal cleanup only: these lack creator type metadata
                    // and are never admitted or passed to the execution machine.
                    let mut walk = match kind {
                        0 => Walk::eq(value.clone(), value),
                        1 => Walk::cmp(value.clone(), value),
                        _ => Walk::show(value),
                    };
                    assert!(matches!(walk.step(&ctx, None), Step::Fault(_)));
                    drop(walk);
                    assert!(weak.upgrade().is_none());
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
