//! Structural walks that may meet a written member: equality, order and
//! display of a value by its tag, and the default of a type. Each walks
//! with an explicit work stack and, at a record whose meaning has a
//! written row for the member, calls it and continues with its answer.
use super::{
    natives::{Ctx, Step},
    pending::{member_call, written_presence as written_row},
    resource::copy_type,
};
use crate::hir::Derived;
use crate::{
    hir,
    hir::owned::Forest,
    value::{current, structural, typework, Reason, Value},
};
use alloc::{string::String, vec::Vec};
use core::cmp::Ordering;

#[derive(Debug)]
pub enum Walk {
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
pub enum Order {
    Pair(Value, Value, Option<Forest>),
    Decided(Ordering),
}

#[derive(Debug)]
pub enum Piece {
    Value(Value, bool, Option<Forest>),
    Text(String),
}

/// A value under construction from its parts' defaults.
#[derive(Debug)]
pub struct Build {
    pub(super) shape: Shape,
    pub(super) parts: Vec<hir::Type>,
    pub(super) built: Vec<Value>,
}

impl Drop for Build {
    fn drop(&mut self) {
        drop(crate::hir::owned::Forest(core::mem::take(&mut self.parts)));
        drop(crate::value::resource::Values(core::mem::take(
            &mut self.built,
        )));
    }
}

#[derive(Clone, Debug)]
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

impl Clone for Build {
    fn clone(&self) -> Self {
        Self {
            shape: self.shape.clone(),
            parts: self.parts.iter().map(copy_type).collect(),
            built: self.built.clone(),
        }
    }
}

impl Clone for Walk {
    fn clone(&self) -> Self {
        let copied = |types: &Option<Forest>| {
            let types = types.as_ref()?;
            Some(Forest(types.0.iter().map(copy_type).collect()))
        };
        match self {
            Self::Eq { work } => Self::Eq {
                work: work
                    .iter()
                    .map(|(a, b, ty)| (a.clone(), b.clone(), copied(ty)))
                    .collect(),
            },
            Self::Cmp { work } => Self::Cmp {
                work: work
                    .iter()
                    .map(|item| match item {
                        Order::Pair(a, b, ty) => {
                            Order::Pair(a.clone(), b.clone(), copied(ty))
                        }
                        Order::Decided(order) => Order::Decided(*order),
                    })
                    .collect(),
            },
            Self::Show {
                work,
                out,
                argument,
            } => Self::Show {
                work: work
                    .iter()
                    .map(|piece| match piece {
                        Piece::Value(value, argument, ty) => {
                            Piece::Value(value.clone(), *argument, copied(ty))
                        }
                        Piece::Text(text) => Piece::Text(text.clone()),
                    })
                    .collect(),
                out: out.clone(),
                argument: *argument,
            },
            Self::Default { work } => Self::Default { work: work.clone() },
        }
    }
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

    #[must_use]
    pub fn default(ty: hir::Type) -> Self {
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
        kind: Derived,
        mut args: Vec<Value>,
        ty: hir::Type,
    ) -> Self {
        let mut arg =
            |index: usize| core::mem::replace(&mut args[index], Value::Unit);
        match kind {
            Derived::Eq => {
                let (other, this) = (arg(0), arg(1));
                Self::eq(this, other)
            }
            Derived::Cmp => {
                let (other, this) = (arg(0), arg(1));
                Self::cmp(this, other)
            }
            Derived::Show => Self::show(arg(0)),
            Derived::Default => Self::default(ty),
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
                let a = current::packed_type(a, false, ctx.tables, &work)?;
                let b = current::packed_type(b, false, ctx.tables, &work)?;
                typework::equal_current(&a.0[0], &b.0[0], &work)?
            } else {
                crate::hir::owned::type_equal(a.source_type(), b.source_type())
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
    ty: Option<&hir::Type>,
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
        match has_written_cmp(ctx, a, b, ty) {
            Ok(true) => {
                if let Err(reason) = ctx.work.allocation(1, 1, 1) {
                    return Step::Fault(reason);
                }
                let other = pair.take(1);
                return member_call(
                    ctx,
                    ctx.natives.members.cmp,
                    &pair.0[0],
                    alloc::vec![other],
                    ty,
                );
            }
            Err(reason) => return Step::Fault(reason),
            Ok(false) => {}
        }
        match intrinsic_cmp(work, ctx, a, b, ty) {
            Ok(Ordering::Equal) => {}
            Ok(decided) => return Step::Done(ctx.prelude.ordering(decided)),
            Err(reason) => return Step::Fault(reason),
        }
    }
    Step::Done(ctx.prelude.ordering(Ordering::Equal))
}

fn has_written_cmp(
    ctx: &Ctx<'_>,
    a: &Value,
    b: &Value,
    ty: Option<&hir::Type>,
) -> Result<bool, Reason> {
    let member = ctx.natives.members.cmp;
    if matches!(a, Value::Packed(_))
        && written_row(ctx, member, a, ty)?.is_some()
    {
        return Ok(true);
    }
    if super::dispatch::resource_pair(a, b, ctx.tables, ctx.work)?
        == Some(false)
    {
        return Err(Reason::Message(
            "different resource types have no intrinsic ordering".into(),
        ));
    }
    if matches!((a, b), (Value::Resource(_), Value::Resource(_))) {
        if written_row(ctx, member, a, ty)?.is_none() {
            return Err(Reason::Message(
                "resource has no intrinsic ordering".into(),
            ));
        }
        return Ok(true);
    }
    Ok(matches!((a, b), (Value::Record(_), Value::Record(_)))
        && written_row(ctx, member, a, ty)?.is_some())
}

fn intrinsic_cmp(
    work: &mut Vec<Order>,
    ctx: &Ctx<'_>,
    a: &Value,
    b: &Value,
    ty: Option<&hir::Type>,
) -> Result<Ordering, Reason> {
    match (a, b) {
        (Value::Record(x), Value::Record(y)) => {
            match x.constructor.cmp(&y.constructor) {
                Ordering::Equal => {
                    ordered_children(
                        &x.fields,
                        &y.fields,
                        Ordering::Equal,
                        a,
                        ty,
                        work,
                        ctx,
                    )?;
                }
                decided => return Ok(decided),
            }
        }
        (Value::Seq(x), Value::Seq(y)) | (Value::Tuple(x), Value::Tuple(y)) => {
            ordered_children(x, y, x.len().cmp(&y.len()), a, ty, work, ctx)?;
        }
        (Value::Packed(x), Value::Packed(y)) => {
            return packed_cmp(work, x, y, a, ty, ctx);
        }
        _ => {
            return if super::step::leaf(a) && super::step::leaf(b) {
                super::immediate::order_leaf(a, b, ctx)
            } else {
                Ok(structural::cmp(a, b))
            };
        }
    }
    Ok(Ordering::Equal)
}

fn packed_cmp(
    work: &mut Vec<Order>,
    x: &crate::value::Packed,
    y: &crate::value::Packed,
    parent: &Value,
    ty: Option<&hir::Type>,
    ctx: &Ctx<'_>,
) -> Result<Ordering, Reason> {
    let ordered = if ctx.work.is_bounded() {
        match (x.source_type(), y.source_type()) {
            (
                hir::Type::Meaning { index: a, .. },
                hir::Type::Meaning { index: b, .. },
            ) => Some(a.cmp(b)),
            (a, b) => typework::equal_current(a, b, &ctx.work.independent())?
                .then_some(Ordering::Equal),
        }
    } else {
        structural::packed_order(x, y)
    };
    match ordered {
        Some(Ordering::Equal) => {
            let projected = child(ctx, ty, parent, 0)?;
            reserve(ctx, 1)?;
            work.push(Order::Pair(
                x.value().clone(),
                y.value().clone(),
                projected,
            ));
            Ok(Ordering::Equal)
        }
        Some(decided) => Ok(decided),
        None => Err(Reason::Message(
            "different structural sources have no intrinsic ordering".into(),
        )),
    }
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
    ty: Option<&hir::Type>,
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
        if matches!(
            value,
            Value::Resource(_) | Value::Record(_) | Value::Packed(_)
        ) {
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
        }
        if let Err(reason) =
            show_intrinsic(work, out, ctx, value, is_argument, ty)
        {
            return Step::Fault(reason);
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

fn show_intrinsic(
    work: &mut Vec<Piece>,
    out: &mut String,
    ctx: &Ctx<'_>,
    value: &Value,
    is_argument: bool,
    ty: Option<&hir::Type>,
) -> Result<(), Reason> {
    match value {
        Value::Resource(_) => {
            ctx.work.independent().proof(10)?;
            ctx.work.allocation(0, 10, 10)?;
            out.push_str("<resource>");
        }
        Value::Record(record) => {
            record_pieces(work, record, is_argument, ty, ctx)?;
        }
        Value::Seq(parts) | Value::Tuple(parts) => {
            sequence_pieces(work, value, parts, ty, ctx)?;
        }
        Value::Packed(packed) => {
            let projected = child(ctx, ty, value, 0)?;
            reserve(ctx, 1)?;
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
        | Value::Unit
        | Value::Function(_)
        | Value::Meaning(_) => {
            let shown = ctx.work.render(value, ctx.tables)?;
            ctx.work
                .independent()
                .proof(u64::try_from(shown.len()).unwrap_or(u64::MAX))?;
            ctx.work.allocation(0, shown.len(), shown.len())?;
            out.push_str(&shown);
        }
    }
    Ok(())
}

fn sequence_pieces(
    work: &mut Vec<Piece>,
    value: &Value,
    parts: &[Value],
    ty: Option<&hir::Type>,
    ctx: &Ctx<'_>,
) -> Result<(), Reason> {
    let (open, close) = if matches!(value, Value::Seq(_)) {
        ("[", "]")
    } else {
        ("(", ")")
    };
    reserve(
        ctx,
        parts
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_add(2))
            .unwrap_or(usize::MAX),
    )?;
    work.push(Piece::Text(String::from(close)));
    for (index, part) in parts.iter().enumerate().rev() {
        let projected = child(ctx, ty, value, index)?;
        work.push(Piece::Value(part.clone(), false, projected));
        if index > 0 {
            work.push(Piece::Text(String::from(", ")));
        }
    }
    work.push(Piece::Text(String::from(open)));
    Ok(())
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
    ty: Option<&hir::Type>,
    record: &crate::value::Record,
    field: usize,
) -> Result<Option<Forest>, Reason> {
    if !ctx.has_checked_context() {
        return Ok(None);
    }
    let Some(hir::Type::Meaning { index, arguments }) = ty else {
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
    typework::materialize(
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
    ty: Option<&hir::Type>,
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
        return current::packed_type(
            packed,
            false,
            ctx.tables,
            &ctx.work.independent(),
        )
        .map(Some);
    }
    let original = match ty {
        Some(hir::Type::Tuple(parts)) => parts.get(index),
        Some(hir::Type::Array { element, .. }) => Some(element.as_ref()),
        Some(hir::Type::Meaning { index, arguments })
            if Some(*index) == ctx.prelude.vec
                || Some(*index) == ctx.prelude.deque =>
        {
            arguments.first()
        }
        _ => None,
    }
    .ok_or_else(missing)?;
    typework::materialize(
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
#[path = "walk_tests.rs"]
mod walk_owner_tests;
