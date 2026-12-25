//! Whether a host's reply has the shape of the type its call declared:
//! the value's tag, a tuple's or array's length, a record's meaning and
//! constructor and its field count, a primitive's kind, through every
//! part. Limits are the host's; a parameter or a function type admits
//! any value of its kind, an opaque type any data the Host could build.
//! What a parameter or an opaque type holds is compared in turn when it comes
//! from outside and no function holds it: a packed value's content with the
//! type it states, a record's fields with the declared ones.
use super::immediate::finite;
use super::resource::{concrete, instance};
use crate::value::typework::{self, materialize};
use crate::{
    hir,
    value::{current, Prelude, Value},
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    vec,
    vec::Vec,
};
use core::fmt::Write as _;

/// Whether `value` has the shape of `ty`; one value at a time from a
/// work list, so a deep value grows the list, not the Rust stack.
pub fn fits(
    value: &Value,
    ty: &hir::Type,
    tables: &hir::Tables,
    prelude: &Prelude,
    meter: &typework::Work,
) -> Result<bool, crate::value::Reason> {
    fit(value, ty, tables, prelude, meter, Mode::Ordinary)
}
#[derive(Clone, Copy)]
pub(super) enum Mode {
    /// A value from outside, at the ordinary price.
    Ordinary,
    /// A value from outside, at the price of a proof or of resources.
    Entering,
    /// A value of the run itself, whose parts were compared when they came in.
    Inside,
}
/// What opaque types and type parameters already settled for the values below
/// them, so that a deep value is not scanned again at each layer.
#[derive(Default)]
struct Settled {
    /// The length of the work list below each such value, and whether that
    /// value is data only. A value that is not had its references checked.
    regions: Vec<(usize, bool)>,
    /// The allocations `host_built` found right, by the home it asked for.
    hosted: Hosted,
    /// Which parts hold no resource, below a value that holds one.
    parts: current::DataParts,
}
pub(super) type Hosted = BTreeSet<(usize, (u8, usize))>;
pub fn source_receiver(
    value: &Value,
    ty: &hir::Type,
    tables: &hir::Tables,
    prelude: &Prelude,
    meter: &typework::Work,
) -> Result<bool, crate::value::Reason> {
    fit(value, ty, tables, prelude, meter, Mode::Inside)
}
pub fn retained_receiver(
    value: &Value,
    ty: &hir::Type,
    field: bool,
    tables: &hir::Tables,
    prelude: &Prelude,
    meter: &typework::Work,
) -> Result<bool, crate::value::Reason> {
    if field && !matches!(value, Value::Record(_)) {
        return Ok(false);
    }
    fit(value, ty, tables, prelude, meter, Mode::Inside)
}
fn fit(
    value: &Value,
    ty: &hir::Type,
    tables: &hir::Tables,
    prelude: &Prelude,
    meter: &typework::Work,
    mode: Mode,
) -> Result<bool, crate::value::Reason> {
    visit(
        value,
        ty,
        (tables, prelude, meter),
        (mode, Settled::default()),
        |_, _| Ok(()),
        |_, _, _| Ok(None),
    )
    .map(|(valid, _)| valid)
}
/// Whether the parts of `value` have the types they state, below a type `ty`
/// that does not tell them and already accepted `value` with `hosted`.
pub(super) fn parts_fit(
    value: &Value,
    ty: &hir::Type,
    (data, hosted): (bool, Hosted),
    tables: &hir::Tables,
    prelude: &Prelude,
    meter: &typework::Work,
) -> Result<bool, crate::value::Reason> {
    let settled = Settled {
        regions: vec![(0, data)],
        hosted,
        ..Settled::default()
    };
    visit(
        value,
        ty,
        (tables, prelude, meter),
        (Mode::Entering, settled),
        |_, _| Ok(()),
        |_, _, _| Ok(None),
    )
    .map(|(valid, _)| valid)
}

/// A proof-owned source projection; deferred membership still needs a certificate.
pub struct PackedExpectation {
    pub source: crate::hir::owned::Forest,
    pub defer: bool,
}
/// Inspect domains with scoped Packed evidence. The second result flags an
/// unresolved membership obligation, never successful admission.
///
/// The content of opaque types is compared for a value from `outside` only,
/// not for one that a function holds.
pub fn inspect<'a>(
    value: &'a Value,
    (ty, outside): (&hir::Type, bool),
    tables: &hir::Tables,
    prelude: &Prelude,
    meter: &typework::Work,
    visit: impl FnMut(
        &'a Value,
        crate::hir::owned::Forest,
    ) -> Result<(), crate::value::Reason>,
    packed: impl FnMut(
        &'a Value,
        &[hir::Type],
        &crate::value::Packed,
    )
        -> Result<Option<PackedExpectation>, crate::value::Reason>,
) -> Result<(bool, bool), crate::value::Reason> {
    let mode = if outside {
        Mode::Entering
    } else {
        Mode::Inside
    };
    self::visit(
        value,
        ty,
        (tables, prelude, meter),
        (mode, Settled::default()),
        visit,
        packed,
    )
}

fn visit<'a>(
    value: &'a Value,
    ty: &hir::Type,
    context: (&hir::Tables, &Prelude, &typework::Work),
    (mode, mut settled): (Mode, Settled),
    mut visit: impl FnMut(
        &'a Value,
        crate::hir::owned::Forest,
    ) -> Result<(), crate::value::Reason>,
    mut packed: impl FnMut(
        &'a Value,
        &[hir::Type],
        &crate::value::Packed,
    ) -> Result<
        Option<PackedExpectation>,
        crate::value::Reason,
    >,
) -> Result<(bool, bool), crate::value::Reason> {
    use crate::hir::owned::Forest;
    let (tables, prelude, meter) = context;
    let ordinary = meter.independent();
    let paid =
        if meter.charges_resources(tables) && !matches!(mode, Mode::Ordinary) {
            meter
        } else {
            &ordinary
        };
    let captured = hir::Tables::default();
    // A type that a value of the run states is read as it was stored; for one
    // from outside, what later lines fixed is filled in on both sides.
    let syntax = if matches!(mode, Mode::Inside) {
        &captured
    } else {
        tables
    };
    let scan = if matches!(mode, Mode::Ordinary) {
        meter
    } else {
        paid
    };
    let context = Fit {
        tables,
        prelude,
        paid,
        scan,
        syntax,
        mode,
    };
    let mut pending = Vec::new();
    if let Some((_, data)) = settled.regions.last().copied() {
        if !context.stated(value, ty, data, (&mut pending, &mut settled))? {
            return Ok((false, false));
        }
    } else {
        paid.layout_edges(1)?;
        paid.transfer_alloc::<(&Value, Forest)>(1)?;
        pending
            .push((value, materialize(ty, &[], &[], syntax, paid, &mut Ok)?));
    }
    // Each allocation's types fitted so far, by its identity: one lookup
    // per allocation and one comparison per type it already met, so the
    // fit is linear in the value and pays that work where it pays its
    // data walk. A part of a union has a milder rule below an opaque type
    // than at its own type, so the types met there are kept apart.
    let mut seen: BTreeMap<((u8, usize), bool), Vec<Forest>> = BTreeMap::new();
    let mut deferred = false;
    while let Some((value, owned)) = pending.pop() {
        settled.leave(pending.len());
        paid.layout_nodes(1)?;
        paid.layout_pay(1)?;
        let ty = &owned.0[0];
        let below = !settled.regions.is_empty();
        if let Some(identity) = current::allocation(value) {
            context.charge(1)?;
            let met = seen.entry((identity, below)).or_default();
            let mut known = false;
            for expected in met.iter() {
                context.charge(1)?;
                if typework::equal_current(ty, &expected.0[0], paid)? {
                    known = true;
                    break;
                }
            }
            if known {
                continue;
            }
            paid.layout_nodes(1)?;
            paid.layout_edges(1)?;
            paid.transfer_vec::<((u8, usize), Forest)>(1)?;
            met.push(materialize(ty, &[], &[], syntax, paid, &mut Ok)?);
        }
        let valid = context.part(
            value,
            ty,
            (&mut pending, &mut settled),
            &mut packed,
            &mut deferred,
        )?;
        if !valid {
            return Ok((false, deferred));
        }
        visit(value, owned)?;
    }
    Ok((true, deferred))
}

#[derive(Clone, Copy)]
struct Fit<'a> {
    tables: &'a hir::Tables,
    prelude: &'a Prelude,
    paid: &'a typework::Work,
    scan: &'a typework::Work,
    syntax: &'a hir::Tables,
    mode: Mode,
}
/// The values still to fit, and what is settled for them.
type Queue<'q, 'a> = (
    &'q mut Vec<(&'a Value, crate::hir::owned::Forest)>,
    &'q mut Settled,
);
impl Settled {
    /// Forget the opaque values whose parts are all done; `left` values
    /// wait below the one that is next.
    fn leave(&mut self, left: usize) {
        while self.regions.last().is_some_and(|(start, _)| left < *start) {
            self.regions.pop();
        }
        if self.regions.is_empty() {
            self.hosted.clear();
        }
    }
}
impl Fit<'_> {
    /// The fit's own bookkeeping, on the meter its data walk pays.
    fn charge(&self, units: u64) -> Result<(), crate::value::Reason> {
        if matches!(self.mode, Mode::Ordinary) {
            self.scan.pay(units)
        } else {
            self.paid.layout_pay(units)
        }
    }

    fn data_only(&self, value: &Value) -> Result<bool, crate::value::Reason> {
        if matches!(self.mode, Mode::Ordinary) {
            current::logical_data_only(value, self.scan)
        } else {
            current::data_only(value, self.scan)
        }
    }

    fn part<'a>(
        &self,
        value: &'a Value,
        ty: &hir::Type,
        (pending, settled): Queue<'_, 'a>,
        packed_policy: &mut impl FnMut(
            &'a Value,
            &[hir::Type],
            &crate::value::Packed,
        ) -> Result<
            Option<PackedExpectation>,
            crate::value::Reason,
        >,
        deferred: &mut bool,
    ) -> Result<bool, crate::value::Reason> {
        let Self { paid, syntax, .. } = *self;
        let mut queue =
            |value, part: &hir::Type| -> Result<(), crate::value::Reason> {
                paid.layout_edges(1)?;
                paid.transfer_vec::<(&Value, crate::hir::owned::Forest)>(1)?;
                pending.push((
                    value,
                    materialize(part, &[], &[], syntax, paid, &mut Ok)?,
                ));
                Ok(())
            };
        Ok(match (ty, value) {
            (hir::Type::Unit, Value::Unit)
            | (hir::Type::Function { .. }, Value::Function(_)) => true,
            (
                hir::Type::Parameter(_)
                | hir::Type::Session(_)
                | hir::Type::Number(_)
                | hir::Type::All(_)
                | hir::Type::Not(_)
                | hir::Type::Sum(_),
                _,
            ) => return self.wildcard(value, ty, (pending, settled)),
            (hir::Type::Tuple(parts), Value::Tuple(values)) => {
                if parts.len() == values.len() {
                    for (part, value) in parts.iter().zip(values.iter()) {
                        queue(value, part)?;
                    }
                    true
                } else {
                    false
                }
            }
            (hir::Type::Array { element, length }, Value::Seq(values)) => {
                if matches!(length.as_ref(),hir::Type::Number(n) if n.to_u64()!=u64::try_from(values.len()).ok())
                {
                    false
                } else {
                    for value in values.iter() {
                        queue(value, element)?;
                    }
                    true
                }
            }
            (hir::Type::Packed(parts), Value::Packed(packed)) => {
                let below = !settled.regions.is_empty();
                let projected = packed_policy(value, parts, packed)?;
                let raw = if let Some(projected) = &projected {
                    if projected.source.0.len() != 1 {
                        return Err(crate::value::Reason::Defect(
                            "invalid packed proof source".into(),
                        ));
                    }
                    &projected.source.0[0]
                } else {
                    packed.source_type()
                };
                // Inside a run no type is filled in, so none is copied for a
                // value that does not fit.
                let copy = || materialize(raw, &[], &[], syntax, paid, &mut Ok);
                let filled = if matches!(self.mode, Mode::Inside) {
                    None
                } else {
                    Some(copy()?)
                };
                let part = filled.as_ref().map_or(raw, |ty| &ty.0[0]);
                let named = if below {
                    self.open_part(ty, parts, part)?
                } else {
                    self.part_of(parts, part)?
                };
                if !named {
                    if !projected.as_ref().is_some_and(|found| found.defer) {
                        return Ok(false);
                    }
                    *deferred = true;
                }
                paid.layout_edges(1)?;
                paid.transfer_vec::<(&Value, crate::hir::owned::Forest)>(1)?;
                let source = filled.map_or_else(copy, Ok)?;
                pending.push((packed.value(), source));
                true
            }
            (hir::Type::Meaning { index, arguments }, value) => {
                return self.nominal(
                    value,
                    ty,
                    (*index, arguments),
                    (pending, settled),
                );
            }
            _ => false,
        })
    }
    fn part_of(
        &self,
        parts: &[hir::Type],
        source: &hir::Type,
    ) -> Result<bool, crate::value::Reason> {
        for part in parts {
            if typework::equal_current(part, source, self.paid)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Whether `source` is one of the `parts` of `union`, below a type that
    /// does not tell them. A bare record does not tell its type parameters
    /// either, and generic code may pack a value of the union once more.
    fn open_part(
        &self,
        union: &hir::Type,
        parts: &[hir::Type],
        source: &hir::Type,
    ) -> Result<bool, crate::value::Reason> {
        for part in parts.iter().chain([union]) {
            if instance(part, source, self.paid)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn nominal<'a>(
        &self,
        value: &'a Value,
        ty: &hir::Type,
        nominal: (usize, &[hir::Type]),
        (pending, settled): Queue<'_, 'a>,
    ) -> Result<bool, crate::value::Reason> {
        let Self {
            tables,
            prelude,
            paid,
            scan: _,
            syntax,
            mode,
        } = *self;
        let (index, arguments) = nominal;
        let index = &index;
        let mut queue =
            |value, part: &hir::Type| -> Result<(), crate::value::Reason> {
                paid.layout_edges(1)?;
                paid.transfer_vec::<(&Value, crate::hir::owned::Forest)>(1)?;
                pending.push((
                    value,
                    materialize(part, &[], &[], syntax, paid, &mut Ok)?,
                ));
                Ok(())
            };
        let Some(meaning) = tables.meanings.get(*index) else {
            return Ok(false);
        };
        Ok(if meaning.resource && !matches!(mode, Mode::Ordinary) {
            if let Value::Resource(reference) = value {
                let current =
                    current::current(reference.resource_type(), tables, paid)?;
                typework::equal_current(ty, &current.0[0], paid)?
            } else {
                false
            }
        } else if Some(*index) == prelude.integer {
            matches!(value, Value::Int(_) | Value::Big(_))
        } else if Some(*index) == prelude.f32 {
            matches!(value, Value::F32(n) if n.is_finite())
        } else if Some(*index) == prelude.f64 {
            matches!(value, Value::F64(n) if n.is_finite())
        } else if Some(*index) == prelude.string {
            matches!(value, Value::Text(_))
        } else if Some(*index) == prelude.vec || Some(*index) == prelude.deque {
            if let Value::Seq(values) = value {
                if let Some(element) = arguments.first() {
                    for value in values.iter() {
                        queue(value, element)?;
                    }
                }
                true
            } else {
                false
            }
        } else if meaning.constructors.is_empty() {
            self.opaque(value, ty, (pending, settled))?
        } else if let Value::Record(record) = value {
            record.meaning == *index
                && self.fields(record, arguments, pending)?
        } else {
            false
        })
    }
    /// Queue a record's fields at their declared types; false when it has
    /// no such constructor or another number of fields.
    fn fields<'a>(
        &self,
        record: &'a crate::value::Record,
        arguments: &[hir::Type],
        pending: &mut Vec<(&'a Value, crate::hir::owned::Forest)>,
    ) -> Result<bool, crate::value::Reason> {
        let Self { paid, syntax, .. } = *self;
        let Some(meaning) = self.tables.meanings.get(record.meaning) else {
            return Ok(false);
        };
        let Some(constructor) = meaning
            .constructors
            .get(record.constructor)
            .filter(|found| found.fields.len() == record.fields.len())
        else {
            return Ok(false);
        };
        for (field, value) in constructor.fields.iter().zip(&record.fields) {
            paid.layout_edges(1)?;
            paid.transfer_vec::<(&Value, crate::hir::owned::Forest)>(1)?;
            pending.push((
                value,
                materialize(
                    &field.ty,
                    &meaning.parameters,
                    arguments,
                    syntax,
                    paid,
                    &mut Ok,
                )?,
            ));
        }
        Ok(true)
    }
    fn opaque<'a>(
        &self,
        value: &'a Value,
        ty: &hir::Type,
        (pending, settled): Queue<'_, 'a>,
    ) -> Result<bool, crate::value::Reason> {
        let Self {
            tables, paid, mode, ..
        } = *self;
        let above = settled.regions.last().map(|(_, data)| *data);
        let data = self.data_part(value, settled)?;
        if data {
            let hosted = &mut settled.hosted;
            if !host_built(value, ty, (tables, mode), self.scan, hosted)? {
                return Ok(false);
            }
        } else if matches!(mode, Mode::Ordinary) {
            return Ok(false);
        } else {
            let Value::Packed(packed) = value else {
                return Ok(false);
            };
            if packed.association().is_none() {
                return Ok(false);
            }
            if matches!(mode, Mode::Inside) {
                let target = current::packed_type(packed, true, tables, paid)?;
                if !typework::equal_current(ty, &target.0[0], paid)? {
                    return Ok(false);
                }
                current::validate_current(value, tables, paid)?;
                return Ok(true);
            }
            let target = self.packed_type(packed, true, settled)?;
            if !instance(ty, &target.0[0], paid)? {
                return Ok(false);
            }
            if above.is_none() {
                let mut data =
                    |part: &Value| settled.parts.data_only(part, paid);
                current::validate_by(value, tables, paid, &mut data)?;
            }
        }
        self.enter(value, ty, data, (pending, settled))
    }
    /// Whether `value` is data only. Below a value from outside that holds a
    /// resource each part is looked at once for all that ask.
    fn data_part(
        &self,
        value: &Value,
        settled: &mut Settled,
    ) -> Result<bool, crate::value::Reason> {
        match settled.regions.last() {
            Some((_, true)) => Ok(true),
            Some((_, false)) => settled.parts.data_only(value, self.paid),
            None => self.data_only(value),
        }
    }
    /// A type that a pack with a resource from outside states, over the
    /// current meanings.
    fn packed_type(
        &self,
        packed: &crate::value::Packed,
        target: bool,
        settled: &mut Settled,
    ) -> Result<crate::hir::owned::Forest, crate::value::Reason> {
        let mut data = |part: &Value| settled.parts.data_only(part, self.paid);
        let (tables, paid) = (self.tables, self.paid);
        let ty =
            current::packed_type_by(packed, target, tables, paid, &mut data)?;
        // The copy above paid for a look at each part.
        if concrete(&ty.0[0], &typework::Work::new(None))? {
            return Ok(ty);
        }
        materialize(&ty.0[0], &[], &[], self.syntax, paid, &mut Ok)
    }
    /// Whether `value` is data, all that a type parameter asks for.
    fn wildcard<'a>(
        &self,
        value: &'a Value,
        ty: &hir::Type,
        (pending, settled): Queue<'_, 'a>,
    ) -> Result<bool, crate::value::Reason> {
        let data = self.data_part(value, settled)?;
        Ok(data && self.enter(value, ty, data, (pending, settled))?)
    }
    /// Go on to the parts of a value whose type does not tell them.
    fn enter<'a>(
        &self,
        value: &'a Value,
        ty: &hir::Type,
        data: bool,
        (pending, settled): Queue<'_, 'a>,
    ) -> Result<bool, crate::value::Reason> {
        if matches!(self.mode, Mode::Inside) {
            return Ok(true);
        }
        if settled.regions.last().map(|(_, data)| *data) != Some(data) {
            settled.regions.push((pending.len(), data));
        }
        self.stated(value, ty, data, (pending, settled))
    }
    /// Queue the parts of a value at the types they state: a pack's content at
    /// its source type, a record's fields at the declared ones, whose type
    /// parameters stay open. Any finite scalar fits `ty`.
    fn stated<'a>(
        &self,
        value: &'a Value,
        ty: &hir::Type,
        data: bool,
        (pending, settled): Queue<'_, 'a>,
    ) -> Result<bool, crate::value::Reason> {
        let Self {
            tables,
            paid,
            syntax,
            ..
        } = *self;
        let copy = |ty| materialize(ty, &[], &[], syntax, paid, &mut Ok);
        let mut queue = |value, ty| -> Result<(), crate::value::Reason> {
            paid.layout_edges(1)?;
            paid.transfer_vec::<(&Value, crate::hir::owned::Forest)>(1)?;
            pending.push((value, ty));
            Ok(())
        };
        match value {
            Value::Packed(packed) => {
                let source = if data {
                    copy(packed.source_type())?
                } else {
                    self.packed_type(packed, false, settled)?
                };
                queue(packed.value(), source)?;
            }
            Value::Seq(parts) | Value::Tuple(parts) => {
                for part in parts.iter() {
                    if current::allocation(part).is_some() || !finite(part) {
                        queue(part, copy(ty)?)?;
                    }
                }
            }
            Value::Record(record) => {
                let known = tables.meanings.get(record.meaning);
                // A program lists no constructor of a type it only passes on.
                if known.is_some_and(|found| !found.constructors.is_empty()) {
                    return self.fields(record, &[], pending);
                }
            }
            _ => return Ok(finite(value)),
        }
        Ok(true)
    }
}

/// Whether `value` is what the Host that declared the opaque type `ty`
/// could build: a pack whose claim is `ty` itself, or data whose every
/// record, every pack's target type and every pack's payload name a
/// meaning of the Prelude or of that Host's module. A script's record
/// handed back at `ty`, bare or packed to another claim, would select
/// its own rows by tag where the static type names none. Each allocation
/// visited costs one unit on `work`, the meter of the data walk before;
/// one in `seen` was found right for the same home and is not visited again.
// ponytail: a record of another Host module is refused too; widen to
// every Host namespace when one needs it.
pub(super) fn host_built(
    value: &Value,
    ty: &hir::Type,
    (tables, mode): (&hir::Tables, Mode),
    work: &typework::Work,
    seen: &mut Hosted,
) -> Result<bool, crate::value::Reason> {
    let hir::Type::Meaning { index, .. } = ty else {
        return Ok(false);
    };
    let Some(home) = tables.meanings.get(*index).map(|m| m.namespace) else {
        return Ok(false);
    };
    if let Value::Packed(packed) = value {
        let target = packed.target_type();
        let named = if matches!(mode, Mode::Inside) {
            crate::hir::owned::type_equal(target, ty)
        } else {
            let free = typework::Work::new(None);
            let copy = materialize(target, &[], &[], tables, &free, &mut Ok)?;
            instance(ty, &copy.0[0], &free)?
        };
        if named {
            work.pay(1)?;
            return Ok(true);
        }
    }
    let host = |index: usize| {
        tables.meanings.get(index).is_some_and(|meaning| {
            meaning.namespace == home
                || Some(meaning.namespace) == tables.prelude_namespace
        })
    };
    let mut values = vec![value];
    let mut types = Vec::new();
    while let Some(value) = values.pop() {
        if let Some(identity) = current::allocation(value) {
            if !seen.insert((home, identity)) {
                continue;
            }
            work.pay(1)?;
        }
        match value {
            Value::Seq(parts) | Value::Tuple(parts) => {
                values.extend(parts.iter());
            }
            Value::Record(record) => {
                if !host(record.meaning) {
                    return Ok(false);
                }
                values.extend(&record.fields);
            }
            Value::Packed(packed) => {
                types.push(packed.target_type());
                values.push(packed.value());
            }
            _ => {}
        }
    }
    while let Some(ty) = types.pop() {
        match ty {
            hir::Type::Meaning { index, arguments } => {
                if !host(*index) {
                    return Ok(false);
                }
                types.extend(arguments);
            }
            hir::Type::Tuple(parts)
            | hir::Type::Packed(parts)
            | hir::Type::All(parts)
            | hir::Type::Sum(parts) => types.extend(parts),
            hir::Type::Array { element, length } => {
                types.extend([&**element, &**length]);
            }
            hir::Type::Function { parameter, result } => {
                types.extend([&**parameter, &**result]);
            }
            hir::Type::Not(inner) => types.push(inner),
            hir::Type::Unit
            | hir::Type::Parameter(_)
            | hir::Type::Session(_)
            | hir::Type::Number(_) => {}
        }
    }
    Ok(true)
}

/// A type in the language's spelling, with an article: `an Integer`,
/// `a Vec<String>`, `a ()`.
#[cfg(test)]
pub fn named(ty: &hir::Type, tables: &hir::Tables) -> String {
    named_with(ty, tables, &typework::Work::new(None))
        .expect("ordinary type spelling")
}

pub(super) fn named_with(
    ty: &hir::Type,
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<String, crate::value::Reason> {
    let spelled = spell_with(ty, tables, work)?;
    let vowel = spelled
        .chars()
        .next()
        .is_some_and(|first| "AEIOUaeiou".contains(first));
    let bytes = spelled
        .len()
        .checked_add(3)
        .ok_or(crate::value::Reason::Budget)?;
    work.edges(bytes)?;
    work.proof(u64::try_from(bytes).unwrap_or(u64::MAX))?;
    Ok(format!("{} {spelled}", if vowel { "an" } else { "a" }))
}

#[cfg(test)]
pub fn spell(ty: &hir::Type, tables: &hir::Tables) -> String {
    spell_with(ty, tables, &typework::Work::new(None))
        .expect("ordinary type spelling")
}

enum Job<'a> {
    Read(&'a hir::Type, bool),
    Text(&'a str),
}

fn spell_with(
    ty: &hir::Type,
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<String, crate::value::Reason> {
    use crate::value::Reason;
    let mut out = String::new();
    work.edges(1)?;
    let mut jobs = vec![Job::Read(ty, false)];
    while let Some(job) = jobs.pop() {
        work.proof(1)?;
        let Job::Read(ty, grouped) = job else {
            if let Job::Text(text) = job {
                out.push_str(text);
            }
            continue;
        };
        work.nodes(1)?;
        // Static punctuation fits within sixteen bytes per type node.
        work.edges(16)?;
        work.proof(16)?;
        let pending = match ty {
            hir::Type::Meaning { arguments, .. }
            | hir::Type::Tuple(arguments)
            | hir::Type::Packed(arguments)
            | hir::Type::All(arguments)
            | hir::Type::Sum(arguments) => arguments
                .len()
                .checked_mul(2)
                .and_then(|n| n.checked_add(3))
                .ok_or(Reason::Budget)?,
            hir::Type::Function { .. } | hir::Type::Array { .. } => 5,
            hir::Type::Not(_) | hir::Type::Session(_) => 2,
            hir::Type::Unit
            | hir::Type::Number(_)
            | hir::Type::Parameter(_) => 1,
        };
        work.edges(pending)?;
        work.proof(u64::try_from(pending).unwrap_or(u64::MAX))?;
        let wrap = grouped
            && matches!(
                ty,
                hir::Type::Tuple(_)
                    | hir::Type::Function { .. }
                    | hir::Type::Packed(_)
                    | hir::Type::All(_)
                    | hir::Type::Sum(_)
            );
        if wrap {
            out.push('(');
            jobs.push(Job::Text(")"));
        }
        spell_type(ty, tables, &mut jobs, &mut out, work)?;
    }
    Ok(out)
}

fn spell_type<'a>(
    ty: &'a hir::Type,
    tables: &'a hir::Tables,
    jobs: &mut Vec<Job<'a>>,
    out: &mut String,
    work: &typework::Work,
) -> Result<(), crate::value::Reason> {
    use crate::value::Reason;
    match ty {
        hir::Type::Unit => out.push_str("()"),
        hir::Type::Parameter(_) => out.push('_'),
        hir::Type::Session(slot) => match tables.session_meanings.get(*slot) {
            Some(Some(fixed)) => jobs.push(Job::Read(fixed, false)),
            _ => out.push('_'),
        },
        hir::Type::Number(n) => {
            let bits = n.bit_length().checked_add(1).ok_or(Reason::Budget)?;
            let bytes = bits.checked_mul(3).ok_or(Reason::Budget)?;
            work.edges(bytes)?;
            let steps = bits
                .checked_mul(bits.div_ceil(64))
                .and_then(|n| n.checked_add(bytes))
                .ok_or(Reason::Budget)?;
            work.proof(u64::try_from(steps).unwrap_or(u64::MAX))?;
            let _ = write!(out, "{n}");
        }
        hir::Type::Meaning { index, arguments } => {
            spell_meaning(*index, arguments, tables, jobs, out, work)?;
        }
        hir::Type::Tuple(parts)
        | hir::Type::Packed(parts)
        | hir::Type::All(parts)
        | hir::Type::Sum(parts) => {
            let between = match ty {
                hir::Type::Tuple(_) => " * ",
                hir::Type::Packed(_) => " | ",
                hir::Type::All(_) => " & ",
                _ => " + ",
            };
            spell_list(jobs, parts, true, between);
        }
        hir::Type::Array { element, length } => {
            out.push('[');
            jobs.push(Job::Text("]"));
            jobs.push(Job::Read(length, false));
            jobs.push(Job::Text("; "));
            jobs.push(Job::Read(element, false));
        }
        hir::Type::Function { parameter, result } => {
            jobs.push(Job::Read(result, false));
            jobs.push(Job::Text(" -> "));
            jobs.push(Job::Read(parameter, true));
        }
        hir::Type::Not(inner) => {
            out.push('!');
            jobs.push(Job::Read(inner, true));
        }
    }
    Ok(())
}

fn spell_meaning<'a>(
    index: usize,
    arguments: &'a [hir::Type],
    tables: &'a hir::Tables,
    jobs: &mut Vec<Job<'a>>,
    out: &mut String,
    work: &typework::Work,
) -> Result<(), crate::value::Reason> {
    use crate::value::Reason;
    let meaning = tables.meanings.get(index);
    if meaning.is_none() && work.is_bounded() {
        return Err(Reason::Host("invalid type spelling meaning".into()));
    }
    let label =
        meaning.map_or("checked value", |meaning| meaning.label.as_str());
    work.edges(label.len())?;
    work.proof(u64::try_from(label.len()).unwrap_or(u64::MAX))?;
    out.push_str(label);
    if !arguments.is_empty() {
        out.push('<');
        jobs.push(Job::Text(">"));
        spell_list(jobs, arguments, false, ", ");
    }
    Ok(())
}

fn spell_list<'a>(
    jobs: &mut Vec<Job<'a>>,
    parts: &'a [hir::Type],
    grouped: bool,
    between: &'a str,
) {
    for (index, part) in parts.iter().enumerate().rev() {
        jobs.push(Job::Read(part, grouped));
        if index > 0 {
            jobs.push(Job::Text(between));
        }
    }
}
