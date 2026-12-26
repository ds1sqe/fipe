//! Whether a host's reply has the shape of the type its call declared:
//! the value's tag, a tuple's or array's length, a record's meaning and
//! constructor and its field count, a primitive's kind, through every
//! part. Limits are the host's; a parameter or a function type admits
//! any value of its kind, an opaque type any data the Host could build.
//! A NaN or an infinity fits none of them where the walk over the data
//! meets it, which does not open each packed value.
use crate::value::typework::{self, materialize};
use crate::{
    hir,
    value::{current, Prelude, Value},
};
use alloc::{collections::BTreeMap, format, string::String, vec, vec::Vec};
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
enum Mode {
    Ordinary,
    Source,
    Retained,
}
pub fn source_receiver(
    value: &Value,
    ty: &hir::Type,
    tables: &hir::Tables,
    prelude: &Prelude,
    meter: &typework::Work,
) -> Result<bool, crate::value::Reason> {
    fit(value, ty, tables, prelude, meter, Mode::Source)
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
    fit(value, ty, tables, prelude, meter, Mode::Retained)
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
        mode,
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
pub fn inspect<'a>(
    value: &'a Value,
    ty: &hir::Type,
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
    ty: &hir::Type,
    context: (&hir::Tables, &Prelude, &typework::Work),
    mode: Mode,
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
        if let Some(identity) = current::allocation(value) {
            context.charge(1)?;
            let met = seen.entry(identity).or_default();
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
    tables: &'a hir::Tables,
    prelude: &'a Prelude,
    paid: &'a typework::Work,
    scan: &'a typework::Work,
    syntax: &'a hir::Tables,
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

    /// Whether `value` holds no resource, and no NaN or infinity either.
    fn data_only(&self, value: &Value) -> Result<bool, crate::value::Reason> {
        let logical = matches!(self.mode, Mode::Ordinary);
        current::finite_data_only(value, self.scan, logical)
    }

    fn part<'a>(
        &self,
        value: &'a Value,
        ty: &hir::Type,
        pending: &mut Vec<(&'a Value, crate::hir::owned::Forest)>,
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
            ) => self.data_only(value)?,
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
                let projected = packed_policy(value, parts, packed)?;
                let source = if let Some(projected) = &projected {
                    if projected.source.0.len() != 1 {
                        return Err(crate::value::Reason::Defect(
                            "invalid packed proof source".into(),
                        ));
                    }
                    &projected.source.0[0]
                } else {
                    packed.source_type()
                };
                let mut part = None;
                for candidate in parts {
                    if typework::equal_current(candidate, source, paid)? {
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
            (hir::Type::Meaning { index, arguments }, value) => {
                return self.nominal(value, ty, (*index, arguments), pending);
            }
            _ => false,
        })
    }
    fn nominal<'a>(
        &self,
        value: &'a Value,
        ty: &hir::Type,
        nominal: (usize, &[hir::Type]),
        pending: &mut Vec<(&'a Value, crate::hir::owned::Forest)>,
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
        ty: &hir::Type,
    ) -> Result<bool, crate::value::Reason> {
        let Self {
            tables, paid, mode, ..
        } = *self;
        Ok(if self.data_only(value)? {
            host_built(value, ty, tables, self.scan)?
        } else if matches!(mode, Mode::Retained | Mode::Source) {
            if let Value::Packed(packed) = value {
                if packed.association().is_some() {
                    let target =
                        current::packed_type(packed, true, tables, paid)?;
                    if typework::equal_current(ty, &target.0[0], paid)? {
                        current::validate_current(value, tables, paid)?;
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
    ty: &hir::Type,
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<bool, crate::value::Reason> {
    let hir::Type::Meaning { index, .. } = ty else {
        return Ok(false);
    };
    let Some(home) = tables.meanings.get(*index).map(|m| m.namespace) else {
        return Ok(false);
    };
    if let Value::Packed(packed) = value {
        if crate::hir::owned::type_equal(packed.target_type(), ty) {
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
        if let Some(identity) = current::allocation(value) {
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
