//! Whether a host's reply has the shape of the type its call declared:
//! the value's tag, a tuple's or array's length, a record's meaning and
//! constructor and its field count, a primitive's kind, through every
//! part. Limits are the host's; a parameter or a function type admits
//! any value of its kind, an opaque type any data the Host could build.
use super::resource::materialize;
use crate::{
    ir,
    value::{Prelude, Value},
};
use alloc::{collections::BTreeMap, format, string::String, vec, vec::Vec};
use core::fmt::Write as _;

/// Whether `value` has the shape of `ty`; one value at a time from a
/// work list, so a deep value grows the list, not the Rust stack.
pub(super) fn fits(
    value: &Value,
    ty: &ir::Type,
    tables: &ir::Tables,
    prelude: &Prelude,
    meter: &super::resource::Work,
) -> Result<bool, crate::value::Reason> {
    fit(value, ty, tables, prelude, meter, Mode::Ordinary)
}
#[derive(Clone, Copy)]
enum Mode {
    Ordinary,
    Source,
    Retained,
}
pub(super) fn source_receiver(
    value: &Value,
    ty: &ir::Type,
    tables: &ir::Tables,
    prelude: &Prelude,
    meter: &super::resource::Work,
) -> Result<bool, crate::value::Reason> {
    fit(value, ty, tables, prelude, meter, Mode::Source)
}
pub(super) fn retained_receiver(
    value: &Value,
    ty: &ir::Type,
    field: bool,
    tables: &ir::Tables,
    prelude: &Prelude,
    meter: &super::resource::Work,
) -> Result<bool, crate::value::Reason> {
    if field && !matches!(value, Value::Record(_)) {
        return Ok(false);
    }
    fit(value, ty, tables, prelude, meter, Mode::Retained)
}
fn fit(
    value: &Value,
    ty: &ir::Type,
    tables: &ir::Tables,
    prelude: &Prelude,
    meter: &super::resource::Work,
    mode: Mode,
) -> Result<bool, crate::value::Reason> {
    visit(
        value,
        ty,
        (tables, prelude, meter),
        mode,
        |_, _| Ok(()),
        |_, _, _| Ok(None),
    )
    .map(|(valid, _)| valid)
}

/// A proof-owned source projection; deferred membership still needs a certificate.
pub(super) struct PackedExpectation {
    pub(super) source: crate::value::resource::Forest,
    pub(super) defer: bool,
}
/// Inspect domains with scoped Packed evidence. The second result flags an
/// unresolved membership obligation, never successful admission.
pub(super) fn inspect<'a>(
    value: &'a Value,
    ty: &ir::Type,
    tables: &ir::Tables,
    prelude: &Prelude,
    meter: &super::resource::Work,
    visit: impl FnMut(
        &'a Value,
        crate::value::resource::Forest,
    ) -> Result<(), crate::value::Reason>,
    packed: impl FnMut(
        &'a Value,
        &[ir::Type],
        &crate::value::Packed,
    )
        -> Result<Option<PackedExpectation>, crate::value::Reason>,
) -> Result<(bool, bool), crate::value::Reason> {
    self::visit(
        value,
        ty,
        (tables, prelude, meter),
        Mode::Source,
        visit,
        packed,
    )
}

fn visit<'a>(
    value: &'a Value,
    ty: &ir::Type,
    context: (&ir::Tables, &Prelude, &super::resource::Work),
    mode: Mode,
    mut visit: impl FnMut(
        &'a Value,
        crate::value::resource::Forest,
    ) -> Result<(), crate::value::Reason>,
    mut packed: impl FnMut(
        &'a Value,
        &[ir::Type],
        &crate::value::Packed,
    ) -> Result<
        Option<PackedExpectation>,
        crate::value::Reason,
    >,
) -> Result<(bool, bool), crate::value::Reason> {
    use crate::value::resource::Forest;
    let (tables, prelude, meter) = context;
    let ordinary = meter.independent();
    let paid =
        if meter.charges_resources(tables) && !matches!(mode, Mode::Ordinary) {
            meter
        } else {
            &ordinary
        };
    let captured = ir::Tables::default();
    let syntax = if matches!(mode, Mode::Ordinary) {
        tables
    } else {
        &captured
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
    paid.layout_edges(1)?;
    paid.transfer_alloc::<(&Value, Forest)>(1)?;
    let mut pending =
        vec![(value, materialize(ty, &[], &[], syntax, paid, &mut Ok)?)];
    // Each allocation's types fitted so far, by its identity: one lookup
    // per allocation and one comparison per type it already met, so the
    // fit is linear in the value and pays that work where it pays its
    // data walk.
    let mut seen: BTreeMap<(u8, usize), Vec<Forest>> = BTreeMap::new();
    let mut deferred = false;
    while let Some((value, owned)) = pending.pop() {
        paid.layout_nodes(1)?;
        paid.layout_pay(1)?;
        let ty = &owned.0[0];
        if let Some(identity) = super::resource::allocation(value) {
            context.charge(1)?;
            let met = seen.entry(identity).or_default();
            let mut known = false;
            for expected in met.iter() {
                context.charge(1)?;
                if super::resource::equal_current(ty, &expected.0[0], paid)? {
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
            &mut pending,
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
    tables: &'a ir::Tables,
    prelude: &'a Prelude,
    paid: &'a super::resource::Work,
    scan: &'a super::resource::Work,
    syntax: &'a ir::Tables,
    mode: Mode,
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
            super::resource::logical_data_only(value, self.scan)
        } else {
            super::resource::data_only(value, self.scan)
        }
    }

    fn part<'a>(
        &self,
        value: &'a Value,
        ty: &ir::Type,
        pending: &mut Vec<(&'a Value, crate::value::resource::Forest)>,
        packed_policy: &mut impl FnMut(
            &'a Value,
            &[ir::Type],
            &crate::value::Packed,
        ) -> Result<
            Option<PackedExpectation>,
            crate::value::Reason,
        >,
        deferred: &mut bool,
    ) -> Result<bool, crate::value::Reason> {
        let Self { paid, syntax, .. } = *self;
        let mut queue = |value,
                         part: &ir::Type|
         -> Result<(), crate::value::Reason> {
            paid.layout_edges(1)?;
            paid.transfer_vec::<(&Value, crate::value::resource::Forest)>(1)?;
            pending.push((
                value,
                materialize(part, &[], &[], syntax, paid, &mut Ok)?,
            ));
            Ok(())
        };
        Ok(match (ty, value) {
            (ir::Type::Unit, Value::Unit)
            | (ir::Type::Function { .. }, Value::Function(_)) => true,
            (
                ir::Type::Parameter(_)
                | ir::Type::Session(_)
                | ir::Type::Number(_)
                | ir::Type::All(_)
                | ir::Type::Not(_)
                | ir::Type::Sum(_),
                _,
            ) => self.data_only(value)?,
            (ir::Type::Tuple(parts), Value::Tuple(values)) => {
                if parts.len() == values.len() {
                    for (part, value) in parts.iter().zip(values.iter()) {
                        queue(value, part)?;
                    }
                    true
                } else {
                    false
                }
            }
            (ir::Type::Array { element, length }, Value::Seq(values)) => {
                if matches!(length.as_ref(),ir::Type::Number(n) if n.to_u64()!=u64::try_from(values.len()).ok())
                {
                    false
                } else {
                    for value in values.iter() {
                        queue(value, element)?;
                    }
                    true
                }
            }
            (ir::Type::Packed(parts), Value::Packed(packed)) => {
                let projected = packed_policy(value, parts, packed)?;
                let source = if let Some(projected) = &projected {
                    if projected.source.0.len() != 1 {
                        return Err(crate::value::Reason::Host(
                            "invalid packed proof source".into(),
                        ));
                    }
                    &projected.source.0[0]
                } else {
                    packed.source_type()
                };
                let mut part = None;
                for candidate in parts {
                    if super::resource::equal_current(candidate, source, paid)?
                    {
                        part = Some(candidate);
                        break;
                    }
                }
                if let Some(part) = part {
                    queue(packed.value(), part)?;
                    true
                } else if projected
                    .as_ref()
                    .is_some_and(|projection| projection.defer)
                {
                    queue(packed.value(), source)?;
                    *deferred = true;
                    true
                } else {
                    false
                }
            }
            (ir::Type::Meaning { index, arguments }, value) => {
                return self.nominal(value, ty, (*index, arguments), pending);
            }
            _ => false,
        })
    }
    fn nominal<'a>(
        &self,
        value: &'a Value,
        ty: &ir::Type,
        nominal: (usize, &[ir::Type]),
        pending: &mut Vec<(&'a Value, crate::value::resource::Forest)>,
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
        let mut queue = |value,
                         part: &ir::Type|
         -> Result<(), crate::value::Reason> {
            paid.layout_edges(1)?;
            paid.transfer_vec::<(&Value, crate::value::resource::Forest)>(1)?;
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
                let current = super::resource::current(
                    reference.resource_type(),
                    tables,
                    paid,
                )?;
                super::resource::equal_current(ty, &current.0[0], paid)?
            } else {
                false
            }
        } else if Some(*index) == prelude.integer {
            matches!(value, Value::Int(_) | Value::Big(_))
        } else if Some(*index) == prelude.f32 {
            matches!(value, Value::F32(_))
        } else if Some(*index) == prelude.f64 {
            matches!(value, Value::F64(_))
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
            self.opaque(value, ty)?
        } else if let Value::Record(record) = value {
            if record.meaning != *index {
                false
            } else if let Some(constructor) =
                meaning.constructors.get(record.constructor)
            {
                if constructor.fields.len() == record.fields.len() {
                    for (field, value) in
                        constructor.fields.iter().zip(&record.fields)
                    {
                        paid.layout_edges(1)?;
                        paid.transfer_vec::<(&Value, crate::value::resource::Forest)>(1)?;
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
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        })
    }
    fn opaque(
        &self,
        value: &Value,
        ty: &ir::Type,
    ) -> Result<bool, crate::value::Reason> {
        let Self {
            tables, paid, mode, ..
        } = *self;
        Ok(if self.data_only(value)? {
            host_built(value, ty, tables, self.scan)?
        } else if matches!(mode, Mode::Retained | Mode::Source) {
            if let Value::Packed(packed) = value {
                if packed.association().is_some() {
                    let target = super::resource::packed_type(
                        packed, true, tables, paid,
                    )?;
                    if super::resource::equal_current(ty, &target.0[0], paid)? {
                        super::resource::validate_current(value, tables, paid)?;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        })
    }
}

/// Whether `value` is what the Host that declared the opaque type `ty`
/// could build: a pack whose claim is `ty` itself, or data whose every
/// record, every pack's target type and every pack's payload name a
/// meaning of the Prelude or of that Host's module. A script's record
/// handed back at `ty`, bare or packed to another claim, would select
/// its own rows by tag where the static type names none. Each allocation
/// visited costs one unit on `work`, the meter of the data walk before.
// ponytail: a record of another Host module is refused too; widen to
// every Host namespace when one needs it.
pub(super) fn host_built(
    value: &Value,
    ty: &ir::Type,
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<bool, crate::value::Reason> {
    let ir::Type::Meaning { index, .. } = ty else {
        return Ok(false);
    };
    let Some(home) = tables.meanings.get(*index).map(|m| m.namespace) else {
        return Ok(false);
    };
    if let Value::Packed(packed) = value {
        if crate::value::resource::type_equal(packed.target_type(), ty) {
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
    let mut seen = alloc::collections::BTreeSet::new();
    let mut values = vec![value];
    let mut types = Vec::new();
    while let Some(value) = values.pop() {
        if let Some(identity) = super::resource::allocation(value) {
            if !seen.insert(identity) {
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
            ir::Type::Meaning { index, arguments } => {
                if !host(*index) {
                    return Ok(false);
                }
                types.extend(arguments);
            }
            ir::Type::Tuple(parts)
            | ir::Type::Packed(parts)
            | ir::Type::All(parts)
            | ir::Type::Sum(parts) => types.extend(parts),
            ir::Type::Array { element, length } => {
                types.extend([&**element, &**length]);
            }
            ir::Type::Function { parameter, result } => {
                types.extend([&**parameter, &**result]);
            }
            ir::Type::Not(inner) => types.push(inner),
            ir::Type::Unit
            | ir::Type::Parameter(_)
            | ir::Type::Session(_)
            | ir::Type::Number(_) => {}
        }
    }
    Ok(true)
}

/// A type in the language's spelling, with an article: `an Integer`,
/// `a Vec<String>`, `a ()`.
#[cfg(test)]
fn named(ty: &ir::Type, tables: &ir::Tables) -> String {
    named_with(ty, tables, &super::resource::Work::new(None))
        .expect("ordinary type spelling")
}

pub(super) fn named_with(
    ty: &ir::Type,
    tables: &ir::Tables,
    work: &super::resource::Work,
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
fn spell(ty: &ir::Type, tables: &ir::Tables) -> String {
    spell_with(ty, tables, &super::resource::Work::new(None))
        .expect("ordinary type spelling")
}
#[allow(
    clippy::too_many_lines,
    reason = "one worklist spelling with an arm per type variant"
)]
fn spell_with(
    ty: &ir::Type,
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<String, crate::value::Reason> {
    use crate::value::Reason;
    enum Job<'a> {
        Read(&'a ir::Type, bool),
        Text(&'a str),
    }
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
            ir::Type::Meaning { arguments, .. }
            | ir::Type::Tuple(arguments)
            | ir::Type::Packed(arguments)
            | ir::Type::All(arguments)
            | ir::Type::Sum(arguments) => arguments
                .len()
                .checked_mul(2)
                .and_then(|n| n.checked_add(3))
                .ok_or(Reason::Budget)?,
            ir::Type::Function { .. } | ir::Type::Array { .. } => 5,
            ir::Type::Not(_) | ir::Type::Session(_) => 2,
            ir::Type::Unit | ir::Type::Number(_) | ir::Type::Parameter(_) => 1,
        };
        work.edges(pending)?;
        work.proof(u64::try_from(pending).unwrap_or(u64::MAX))?;
        let wrap = grouped
            && matches!(
                ty,
                ir::Type::Tuple(_)
                    | ir::Type::Function { .. }
                    | ir::Type::Packed(_)
                    | ir::Type::All(_)
                    | ir::Type::Sum(_)
            );
        if wrap {
            out.push('(');
            jobs.push(Job::Text(")"));
        }
        match ty {
            ir::Type::Unit => out.push_str("()"),
            ir::Type::Parameter(_) => out.push('_'),
            ir::Type::Session(slot) => match tables.session_meanings.get(*slot)
            {
                Some(Some(fixed)) => jobs.push(Job::Read(fixed, false)),
                _ => out.push('_'),
            },
            ir::Type::Number(n) => {
                let bits =
                    n.bit_length().checked_add(1).ok_or(Reason::Budget)?;
                let bytes = bits.checked_mul(3).ok_or(Reason::Budget)?;
                work.edges(bytes)?;
                let steps = bits
                    .checked_mul(bits.div_ceil(64))
                    .and_then(|n| n.checked_add(bytes))
                    .ok_or(Reason::Budget)?;
                work.proof(u64::try_from(steps).unwrap_or(u64::MAX))?;
                let _ = write!(out, "{n}");
            }
            ir::Type::Meaning { index, arguments } => {
                let meaning = tables.meanings.get(*index);
                if meaning.is_none() && work.is_bounded() {
                    return Err(Reason::Host(
                        "invalid type spelling meaning".into(),
                    ));
                }
                let label = meaning
                    .map_or("checked value", |meaning| meaning.label.as_str());
                work.edges(label.len())?;
                work.proof(u64::try_from(label.len()).unwrap_or(u64::MAX))?;
                out.push_str(label);
                if !arguments.is_empty() {
                    out.push('<');
                    jobs.push(Job::Text(">"));
                    for (index, part) in arguments.iter().enumerate().rev() {
                        jobs.push(Job::Read(part, false));
                        if index > 0 {
                            jobs.push(Job::Text(", "));
                        }
                    }
                }
            }
            ir::Type::Tuple(parts)
            | ir::Type::Packed(parts)
            | ir::Type::All(parts)
            | ir::Type::Sum(parts) => {
                let between = match ty {
                    ir::Type::Tuple(_) => " * ",
                    ir::Type::Packed(_) => " | ",
                    ir::Type::All(_) => " & ",
                    _ => " + ",
                };
                for (index, part) in parts.iter().enumerate().rev() {
                    jobs.push(Job::Read(part, true));
                    if index > 0 {
                        jobs.push(Job::Text(between));
                    }
                }
            }
            ir::Type::Array { element, length } => {
                out.push('[');
                jobs.push(Job::Text("]"));
                jobs.push(Job::Read(length, false));
                jobs.push(Job::Text("; "));
                jobs.push(Job::Read(element, false));
            }
            ir::Type::Function { parameter, result } => {
                jobs.push(Job::Read(result, false));
                jobs.push(Job::Text(" -> "));
                jobs.push(Job::Read(parameter, true));
            }
            ir::Type::Not(inner) => {
                out.push('!');
                jobs.push(Job::Read(inner, true));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::boxed::Box;

    #[test]
    fn ordinary_fit_does_not_enter_transfer_prepayment() {
        let tables = ir::Tables::default();
        let prelude = Prelude::new(&tables);
        let meter = alloc::rc::Rc::new(crate::admission::RunMeter::new(
            crate::admission::RunLimits::default(),
        ));
        let work =
            super::super::resource::Work::bounded(alloc::rc::Rc::clone(&meter));
        let value =
            Value::Tuple(alloc::rc::Rc::new(vec![Value::Unit, Value::Unit]));
        let ty = ir::Type::Tuple(vec![ir::Type::Unit, ir::Type::Unit]);
        assert!(fits(&value, &ty, &tables, &prelude, &work).unwrap());
        assert_eq!(meter.transfer_layout_calls(), 0);
    }

    /// A script's record, bare, inside a tuple or packed to a claim other
    /// than the opaque type, or a pack to a script's type, does not fit a
    /// Host's opaque type; the Host's own records, the Prelude's, scalars,
    /// a pack of such data and a script's record packed to the opaque type
    /// itself do. The same holds on the ordinary and the resource reply
    /// fit and in both receiver modes, where a resource pack fits only at
    /// its own target.
    #[test]
    fn an_opaque_type_takes_only_what_its_host_can_build() {
        use alloc::rc::Rc;
        let module = crate::parse::parse(crate::lex::lex(
            "use plain\ntype K { n: Integer }\nf = _ => plain.get\n\
             g = _ => plain.h\nr = plain.R 1\nm = Just 1\ns: Show = 1\n1",
        ))
        .unwrap();
        for resource in [
            "pub h: Integer\n",
            "pub type resource Handle\npub h: Handle\n",
        ] {
            let mut declarations = crate::decl::Declarations::new();
            declarations
                .module(
                    "plain",
                    &alloc::format!(
                        "{resource}pub type Opaque\n\
                         pub type R {{ pub x: Integer }}\npub get: Opaque"
                    ),
                )
                .unwrap();
            let unit = crate::check::check(
                &module,
                &declarations,
                &[],
                crate::check::Options::default(),
            )
            .unwrap();
            let tables = unit.tables();
            let index = |label: &str| {
                tables
                    .meanings
                    .iter()
                    .position(|m| m.label == label)
                    .unwrap()
            };
            let record = |label: &str| {
                Value::Record(Rc::new(crate::value::Record {
                    meaning: index(label),
                    constructor: 0,
                    fields: vec![Value::Int(1)],
                }))
            };
            let prelude = Rc::new(Prelude::new(&tables));
            let named = |index| ir::Type::Meaning {
                index,
                arguments: vec![],
            };
            let opaque = named(index("Opaque"));
            let k = named(index("K"));
            let show = named(index("Show"));
            let integer = named(prelude.integer.unwrap());
            let work = super::super::resource::Work::new(None);
            let expected = super::super::resource::Frozen::capture(
                &opaque,
                &tables,
                Rc::clone(&prelude),
                &work,
            )
            .unwrap();
            let packed = |source, target, payload: Value| {
                Value::Packed(Rc::new(
                    crate::value::Packed::from_data(source, target, &payload)
                        .unwrap(),
                ))
            };
            let laundered = packed(k.clone(), show.clone(), record("K"));
            for (value, fits) in [
                (Value::Int(7), true),
                (record("R"), true),
                (prelude.just(record("R")), true),
                (packed(k.clone(), opaque.clone(), record("K")), true),
                (packed(integer, show.clone(), Value::Int(7)), true),
                (record("K"), false),
                (Value::Tuple(Rc::new(vec![Value::Unit, record("K")])), false),
                (prelude.just(Value::seq(vec![record("K")])), false),
                (packed(ir::Type::Unit, k.clone(), Value::Unit), false),
                (laundered.clone(), false),
                (prelude.just(laundered), false),
            ] {
                let all = [
                    expected.fits(&value, &tables, &work),
                    fits_ordinary(&value, &opaque, &tables, &prelude),
                    source_receiver(&value, &opaque, &tables, &prelude, &work),
                    retained_receiver(
                        &value, &opaque, false, &tables, &prelude, &work,
                    ),
                ];
                assert_eq!(
                    all.map(Result::unwrap),
                    [fits; 4],
                    "{resource:?} {value:?}"
                );
            }
            if resource.contains("resource") {
                resource_packs_fit_at_their_own_target(
                    &tables, &prelude, &opaque, &show,
                );
            }
        }
    }

    /// A receiver's resource pack fits the opaque type only when that
    /// type is its target.
    fn resource_packs_fit_at_their_own_target(
        tables: &ir::Tables,
        prelude: &Prelude,
        opaque: &ir::Type,
        show: &ir::Type,
    ) {
        use alloc::rc::Rc;
        let work = super::super::resource::Work::new(None);
        let handle = crate::value::resource::ResourceType::registered(
            tables, "plain", "Handle",
        )
        .unwrap();
        let issued = crate::value::resource::ResourceDomain::new()
            .issue(&handle, Rc::from(&b"h"[..]));
        let source = handle.current_type(tables, None).0.unwrap();
        for (target, fits) in [(opaque, true), (show, false)] {
            let (pack, _) = crate::value::Packed::pack_current(
                source.clone(),
                target.clone(),
                issued.clone(),
                tables,
                None,
            );
            let pack = Value::Packed(Rc::new(pack.unwrap()));
            assert_eq!(
                source_receiver(&pack, opaque, tables, prelude, &work),
                Ok(fits)
            );
            assert_eq!(
                retained_receiver(&pack, opaque, false, tables, prelude, &work),
                Ok(fits)
            );
        }
    }

    /// The ordinary reply fit, as `Frozen` runs it without resources.
    fn fits_ordinary(
        value: &Value,
        ty: &ir::Type,
        tables: &ir::Tables,
        prelude: &Prelude,
    ) -> Result<bool, crate::value::Reason> {
        fits(
            value,
            ty,
            tables,
            prelude,
            &super::super::resource::Work::new(None),
        )
    }

    /// The reply fit pays one unit per allocation it looks up and one per
    /// type that allocation already met, on the meter of its data walk:
    /// a reply of `n` distinct pairs costs the same each time `n` grows by
    /// one, and a shared pair is looked up again, not walked again.
    #[test]
    fn the_reply_fit_pays_linearly_for_its_allocations() {
        use alloc::rc::Rc;
        let tables = ir::Tables::default();
        let prelude = Prelude::new(&tables);
        let ty = ir::Type::Array {
            element: alloc::boxed::Box::new(ir::Type::Tuple(vec![
                ir::Type::Unit,
                ir::Type::Unit,
            ])),
            length: alloc::boxed::Box::new(ir::Type::Unit),
        };
        let pair = || Value::Tuple(Rc::new(vec![Value::Unit, Value::Unit]));
        let spent = |value: &Value| {
            let work = super::super::resource::Work::new(None);
            assert!(fits(value, &ty, &tables, &prelude, &work).unwrap());
            work.spent()
        };
        let costs: Vec<u64> = [0, 1, 2, 64, 4096]
            .into_iter()
            .map(|n| spent(&Value::seq((0..n).map(|_| pair()).collect())))
            .collect();
        // The vector: one lookup. Each new pair: one lookup.
        assert_eq!(costs, [1, 2, 3, 65, 4097]);
        // A pair shared n times: one lookup and one comparison each after
        // the first.
        let shared = pair();
        let costs: Vec<u64> = [1, 2, 64]
            .into_iter()
            .map(|n| spent(&Value::seq(vec![shared.clone(); n])))
            .collect();
        assert_eq!(costs, [2, 4, 128]);
    }

    #[test]
    fn spelling_preserves_grouping_and_argument_order() {
        let ty = ir::Type::Function {
            parameter: Box::new(ir::Type::Tuple(vec![
                ir::Type::Unit,
                ir::Type::Parameter(7),
            ])),
            result: Box::new(ir::Type::Array {
                element: Box::new(ir::Type::Not(Box::new(
                    ir::Type::Parameter(2),
                ))),
                length: Box::new(ir::Type::Unit),
            }),
        };
        assert_eq!(
            named(&ty, &ir::Tables::default()),
            "a (() * _) -> [!_; ()]"
        );
        let alternatives = ir::Type::Packed(vec![
            ir::Type::Unit,
            ir::Type::Sum(vec![ir::Type::Parameter(1), ir::Type::Unit]),
        ]);
        assert_eq!(
            spell(&alternatives, &ir::Tables::default()),
            "() | (_ + ())"
        );
        assert_eq!(
            spell(
                &ir::Type::Meaning {
                    index: usize::MAX,
                    arguments: vec![]
                },
                &ir::Tables::default()
            ),
            "checked value"
        );
    }

    #[test]
    fn spelling_deep_dynamic_witness_uses_iterative_traversal() {
        let mut ty = ir::Type::Parameter(0);
        for _ in 0..20_000 {
            ty = ir::Type::Not(Box::new(ty));
        }
        let guarded = crate::value::Meaning::new(ty);
        let label = named(guarded.as_type(), &ir::Tables::default());
        assert_eq!(label.len(), 20_003);
        assert!(label.starts_with("a !!!"));
        assert!(label.ends_with('_'));
    }
}
