//! Whether a host's reply has the shape of the type its call declared:
//! the value's tag, a tuple's or array's length, a record's meaning and
//! constructor and its field count, a primitive's kind, through every
//! part. Limits are the host's; a parameter or a function type admits
//! any value of its kind after rejecting genuine carriers, an opaque type
//! any such data the Host could build. What a parameter or an opaque type holds
//! is compared in turn when it comes from outside, as the VM does.
//! Ordinary shape checking is copied from `backend/vm/src/vm/fits.rs`; native
//! execution remains resource-free, including a function's captures and filled
//! spots.
use super::dispatch::{equal, filled, instance};
use super::immediate::finite;
use fipe_hir::hir;
use fipe_value::value::{Meaning, Prelude, Reason, Value};
use std::rc::Rc;

/// Borrowed traversal: shared immutable allocations are expanded once.
/// The private visit count makes the unique-edge work bound testable.
fn carrier_scan<'a>(
    roots: impl IntoIterator<Item = &'a Value>,
) -> (bool, usize) {
    scan_carriers(roots, &mut |_| Ok::<(), core::convert::Infallible>(()))
        .unwrap_or_else(|never| match never {})
}

fn scan_carriers<'a, E>(
    roots: impl IntoIterator<Item = &'a Value>,
    pay: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<(bool, usize), E> {
    let mut pending: Vec<_> = roots.into_iter().collect();
    let mut seen = std::collections::HashSet::new();
    let mut visited = 0;
    while let Some(value) = pending.pop() {
        pay(1)?;
        visited += 1;
        if matches!(value, Value::Resource(_)) {
            return Ok((true, visited));
        }
        let identity = match value {
            Value::Seq(parts) => {
                Some((0, Rc::as_ptr(parts).cast::<()>() as usize))
            }
            Value::Tuple(parts) => {
                Some((1, Rc::as_ptr(parts).cast::<()>() as usize))
            }
            Value::Record(record) => {
                Some((2, Rc::as_ptr(record).cast::<()>() as usize))
            }
            Value::Packed(packed) => {
                Some((3, Rc::as_ptr(packed).cast::<()>() as usize))
            }
            Value::Function(closure) => {
                Some((4, Rc::as_ptr(closure).cast::<()>() as usize))
            }
            _ => None,
        };
        if identity.is_some_and(|identity| !seen.insert(identity)) {
            continue;
        }
        match value {
            Value::Seq(parts) | Value::Tuple(parts) => {
                pay(u64::try_from(parts.len()).unwrap_or(u64::MAX))?;
                pending.extend(parts.iter());
            }
            Value::Record(record) => {
                pay(u64::try_from(record.fields.len()).unwrap_or(u64::MAX))?;
                pending.extend(&record.fields);
            }
            Value::Packed(packed) => pending.push(packed.value()),
            Value::Function(closure) => {
                pay(u64::try_from(
                    closure.captures.len() + closure.filled.len(),
                )
                .unwrap_or(u64::MAX))?;
                pending.extend(&closure.captures);
                pending.extend(&closure.filled);
            }
            _ => {}
        }
    }
    Ok((false, visited))
}

fn allocation(value: &Value) -> Option<(u8, usize)> {
    match value {
        Value::Seq(v) => Some((0, Rc::as_ptr(v).cast::<()>() as usize)),
        Value::Tuple(v) => Some((1, Rc::as_ptr(v).cast::<()>() as usize)),
        Value::Record(v) => Some((2, Rc::as_ptr(v).cast::<()>() as usize)),
        Value::Packed(v) => Some((3, Rc::as_ptr(v).cast::<()>() as usize)),
        Value::Function(v) => Some((4, Rc::as_ptr(v).cast::<()>() as usize)),
        _ => None,
    }
}

/// Whether `value` has the shape of `ty`; one value at a time from a
/// work list, so a deep value grows the list, not the Rust stack.
pub(super) fn fits(
    value: &Value,
    ty: &hir::Type,
    tables: &hir::Tables,
    prelude: &Prelude,
    pay: &mut impl FnMut(u64) -> Result<(), Reason>,
) -> Result<bool, Reason> {
    fit(value, ty, tables, prelude, true, pay)
}

pub(super) fn captured(
    value: &Value,
    ty: &hir::Type,
    tables: &hir::Tables,
    prelude: &Prelude,
) -> bool {
    fit(value, ty, tables, prelude, false, &mut |_| Ok(()))
        .expect("unmetered captured fitting cannot exhaust work")
}

fn fit(
    value: &Value,
    ty: &hir::Type,
    tables: &hir::Tables,
    prelude: &Prelude,
    outside: bool,
    pay: &mut impl FnMut(u64) -> Result<(), Reason>,
) -> Result<bool, Reason> {
    if carrier_scan(core::iter::once(value)).0 {
        return Ok(false);
    }
    // As the VM: a type is filled in for a value from outside only.
    let syntax = outside.then_some(tables);
    let filled = |ty: &_| Rc::new(Meaning::new(filled(ty, syntax)));
    let mut work = vec![(value, filled(ty))];
    let mut seen = Seen::new();
    let mut settled = Settled {
        outside,
        start: None,
        hosted: Hosted::new(),
    };
    while let Some((value, ty)) = work.pop() {
        settled.leave(work.len());
        let below = settled.start.is_some();
        if met(&mut seen, value, (&ty, below), pay)? {
            continue;
        }
        let fits = match (ty.as_type(), value) {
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
            ) => {
                settled.data(value, pay)?
                    && settled.enter(value, &ty, tables, &mut work)
            }
            (hir::Type::Tuple(parts), Value::Tuple(values)) => {
                let same = parts.len() == values.len();
                if same {
                    work.extend(
                        values
                            .iter()
                            .zip(parts)
                            .map(|(value, part)| (value, filled(part))),
                    );
                }
                same
            }
            (hir::Type::Array { element, length }, Value::Seq(values)) => {
                let same = match &**length {
                    hir::Type::Number(length) => {
                        length.to_u64() == u64::try_from(values.len()).ok()
                    }
                    _ => true,
                };
                let element = filled(element);
                work.extend(
                    values.iter().map(|value| (value, Rc::clone(&element))),
                );
                same
            }
            (hir::Type::Packed(parts), Value::Packed(packed)) => {
                let source = filled(packed.source_type());
                let named = if below {
                    open_part(ty.as_type(), parts, source.as_type())
                } else {
                    parts.iter().any(|part| equal(part, source.as_type()))
                };
                work.push((packed.value(), source));
                named
            }
            (hir::Type::Meaning { index, .. }, value)
                if opaque(tables, prelude, *index) =>
            {
                settled.data(value, pay)?
                    && {
                        let hosted = &mut settled.hosted;
                        host_built(
                            value,
                            ty.as_type(),
                            (tables, outside),
                            hosted,
                            pay,
                        )?
                    }
                    && settled.enter(value, &ty, tables, &mut work)
            }
            (hir::Type::Meaning { index, arguments }, value) => meaning(
                value,
                (*index, arguments),
                (tables, prelude),
                &mut work,
            ),
            _ => false,
        };
        if !fits {
            return Ok(false);
        }
    }
    Ok(true)
}

/// As the VM's `open_part`.
fn open_part(
    union: &hir::Type,
    parts: &[hir::Type],
    source: &hir::Type,
) -> bool {
    parts
        .iter()
        .chain([union])
        .any(|part| instance(part, source))
}

/// Each allocation's types fitted so far, by its identity and whether they
/// were met below a type that does not tell them.
type Seen = std::collections::HashMap<((u8, usize), bool), Vec<Rc<Meaning>>>;

/// Whether `value`'s allocation was already fitted at `ty` in such a place,
/// recorded if not. As the VM: one unit per allocation looked up and one per
/// type it already met there, linear in the reply.
fn met(
    seen: &mut Seen,
    value: &Value,
    (ty, below): (&Rc<Meaning>, bool),
    pay: &mut impl FnMut(u64) -> Result<(), Reason>,
) -> Result<bool, Reason> {
    let Some(identity) = allocation(value) else {
        return Ok(false);
    };
    pay(1)?;
    let met = seen.entry((identity, below)).or_default();
    for expected in met.iter() {
        pay(1)?;
        if equal(ty.as_type(), expected.as_type()) {
            return Ok(true);
        }
    }
    met.push(Rc::clone(ty));
    Ok(false)
}

/// As the VM's `Settled`. Every value here is data only.
struct Settled {
    outside: bool,
    /// Where the parts of a value from outside start in the work list, below
    /// a type that does not tell them.
    start: Option<usize>,
    hosted: Hosted,
}

impl Settled {
    /// Forget it when its parts are all done; `left` values wait below the
    /// one that is next.
    fn leave(&mut self, left: usize) {
        if self.start.is_none_or(|start| left < start) {
            self.start = None;
            self.hosted.clear();
        }
    }

    /// Whether `value` is data, scanned unless a value above it was.
    fn data(
        &self,
        value: &Value,
        pay: &mut impl FnMut(u64) -> Result<(), Reason>,
    ) -> Result<bool, Reason> {
        Ok(self.start.is_some()
            || !scan_carriers(core::iter::once(value), pay)?.0)
    }

    /// Go on to the parts of a value whose type does not tell them. Inside a
    /// run they were compared when the value came in.
    fn enter<'v>(
        &mut self,
        value: &'v Value,
        ty: &Rc<Meaning>,
        tables: &hir::Tables,
        work: &mut Vec<(&'v Value, Rc<Meaning>)>,
    ) -> bool {
        if !self.outside {
            return true;
        }
        self.start.get_or_insert(work.len());
        stated(value, ty, tables, work)
    }
}

/// Whether a meaning's values are the host's to choose, of what it can build.
fn opaque(tables: &hir::Tables, prelude: &Prelude, index: usize) -> bool {
    let primitive = [
        prelude.integer,
        prelude.f32,
        prelude.f64,
        prelude.string,
        prelude.vec,
        prelude.deque,
    ];
    !primitive.contains(&Some(index))
        && tables.meanings.get(index).is_some_and(|meaning| {
            !meaning.resource && meaning.constructors.is_empty()
        })
}

/// Queue the parts of a value at the types they state: a pack's content at
/// its source type, a record's fields at the declared ones, whose type
/// parameters stay open. Any finite scalar fits `ty`.
fn stated<'v>(
    value: &'v Value,
    ty: &Rc<Meaning>,
    tables: &hir::Tables,
    work: &mut Vec<(&'v Value, Rc<Meaning>)>,
) -> bool {
    match value {
        Value::Packed(packed) => {
            let source = filled(packed.source_type(), Some(tables));
            work.push((packed.value(), Rc::new(Meaning::new(source))));
        }
        Value::Seq(parts) | Value::Tuple(parts) => work.extend(
            parts
                .iter()
                .filter(|part| allocation(part).is_some() || !finite(part))
                .map(|part| (part, Rc::clone(ty))),
        ),
        Value::Record(record) => {
            let known = tables.meanings.get(record.meaning);
            // A program lists no constructor of a type it only passes on.
            if known.is_some_and(|found| !found.constructors.is_empty()) {
                return fields(record, &[], tables, work);
            }
        }
        _ => return finite(value),
    }
    true
}

/// Queue a record's fields at their declared types; false when it has no
/// such constructor or another number of fields.
fn fields<'v>(
    record: &'v fipe_value::value::Record,
    arguments: &[hir::Type],
    tables: &hir::Tables,
    work: &mut Vec<(&'v Value, Rc<Meaning>)>,
) -> bool {
    let Some(meaning) = tables.meanings.get(record.meaning) else {
        return false;
    };
    let Some(constructor) = meaning
        .constructors
        .get(record.constructor)
        .filter(|found| found.fields.len() == record.fields.len())
    else {
        return false;
    };
    work.extend(constructor.fields.iter().zip(&record.fields).map(
        |(field, value)| {
            let ty = super::dispatch::arguments(
                &field.ty,
                &meaning.parameters,
                arguments,
            );
            (value, Rc::new(Meaning::new(ty)))
        },
    ));
    true
}

/// Whether `value` is of meaning `index`, which is not opaque: a primitive
/// by its kind, a sequence with its elements queued, a record with its
/// fields queued.
fn meaning<'v>(
    value: &'v Value,
    (index, arguments): (usize, &[hir::Type]),
    (tables, prelude): (&hir::Tables, &Prelude),
    work: &mut Vec<(&'v Value, Rc<Meaning>)>,
) -> bool {
    let is = |meaning: Option<usize>| meaning == Some(index);
    if is(prelude.integer) {
        return matches!(value, Value::Int(_) | Value::Big(_));
    }
    if is(prelude.f32) {
        return matches!(value, Value::F32(n) if n.is_finite());
    }
    if is(prelude.f64) {
        return matches!(value, Value::F64(n) if n.is_finite());
    }
    if is(prelude.string) {
        return matches!(value, Value::Text(_));
    }
    if is(prelude.vec) || is(prelude.deque) {
        let Value::Seq(values) = value else {
            return false;
        };
        if let Some(element) = arguments.first() {
            let element = Rc::new(Meaning::new(super::dispatch::copy(element)));
            work.extend(
                values.iter().map(|value| (value, Rc::clone(&element))),
            );
        }
        return true;
    }
    if tables
        .meanings
        .get(index)
        .is_none_or(|found| found.resource)
    {
        return false;
    }
    matches!(value, Value::Record(record) if record.meaning == index
        && fields(record, arguments, tables, work))
}

/// The allocations `host_built` found right, by the home it asked for.
pub(super) type Hosted = std::collections::HashSet<(usize, (u8, usize))>;

/// Whether `value` is what the Host that declared the opaque type `ty`
/// could build: a pack whose claim is `ty` itself, or data whose every
/// record, every pack's target type and every pack's payload name a
/// meaning of the Prelude or of that Host's module. A script's record
/// handed back at `ty`, bare or packed to another claim, would select
/// its own rows by tag where the static type names none. Each allocation
/// visited costs one unit on `pay`, the meter of the carrier scan before;
/// one in `seen` was found right for the same home and is not visited again.
// ponytail: a record of another Host module is refused too; widen to
// every Host namespace when one needs it.
pub(super) fn host_built<E>(
    value: &Value,
    ty: &hir::Type,
    (tables, outside): (&hir::Tables, bool),
    seen: &mut Hosted,
    pay: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    let hir::Type::Meaning { index, .. } = ty else {
        return Ok(false);
    };
    let Some(home) = tables.meanings.get(*index).map(|m| m.namespace) else {
        return Ok(false);
    };
    if let Value::Packed(packed) = value {
        let target = packed.target_type();
        let named = if outside {
            let target = Meaning::new(filled(target, Some(tables)));
            instance(ty, target.as_type())
        } else {
            equal(ty, target)
        };
        if named {
            pay(1)?;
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
        if let Some(identity) = allocation(value) {
            if !seen.insert((home, identity)) {
                continue;
            }
            pay(1)?;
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
pub(super) fn named(ty: &hir::Type, tables: &hir::Tables) -> String {
    let spelled = spell(ty, tables);
    let vowel = spelled
        .chars()
        .next()
        .is_some_and(|first| "AEIOUaeiou".contains(first));
    format!("{} {spelled}", if vowel { "an" } else { "a" })
}

enum Piece<'a> {
    Type(&'a hir::Type, bool),
    Text(String),
}

fn spell(ty: &hir::Type, tables: &hir::Tables) -> String {
    let mut work = vec![Piece::Type(ty, false)];
    let mut out = String::new();
    while let Some(piece) = work.pop() {
        let Piece::Type(ty, group) = piece else {
            let Piece::Text(text) = piece else {
                unreachable!()
            };
            out.push_str(&text);
            continue;
        };
        let grouped = group
            && matches!(
                ty,
                hir::Type::Tuple(_)
                    | hir::Type::Function { .. }
                    | hir::Type::Packed(_)
                    | hir::Type::All(_)
                    | hir::Type::Sum(_)
            );
        if grouped {
            out.push('(');
            work.push(Piece::Text(")".into()));
        }
        spell_type(ty, tables, &mut work, &mut out);
    }
    out
}

fn spell_type<'a>(
    ty: &'a hir::Type,
    tables: &'a hir::Tables,
    work: &mut Vec<Piece<'a>>,
    out: &mut String,
) {
    match ty {
        hir::Type::Unit => out.push_str("()"),
        hir::Type::Parameter(_) => out.push('_'),
        hir::Type::Session(i) => match tables.session_meanings.get(*i) {
            Some(Some(fixed)) => work.push(Piece::Type(fixed, false)),
            _ => out.push('_'),
        },
        hir::Type::Number(n) => out.push_str(&n.to_string()),
        hir::Type::Meaning { index, arguments } => {
            spell_meaning(*index, arguments, tables, work, out);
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
            spell_list(work, parts, true, between);
        }
        hir::Type::Array { element, length } => {
            out.push('[');
            work.push(Piece::Text("]".into()));
            work.push(Piece::Type(length, false));
            work.push(Piece::Text("; ".into()));
            work.push(Piece::Type(element, false));
        }
        hir::Type::Function { parameter, result } => {
            work.push(Piece::Type(result, false));
            work.push(Piece::Text(" -> ".into()));
            work.push(Piece::Type(parameter, true));
        }
        hir::Type::Not(inner) => {
            out.push('!');
            work.push(Piece::Type(inner, true));
        }
    }
}

fn spell_meaning<'a>(
    index: usize,
    arguments: &'a [hir::Type],
    tables: &hir::Tables,
    work: &mut Vec<Piece<'a>>,
    out: &mut String,
) {
    out.push_str(tables.meanings.get(index).map_or("_", |m| m.label.as_str()));
    if !arguments.is_empty() {
        out.push('<');
        work.push(Piece::Text(">".into()));
        spell_list(work, arguments, false, ", ");
    }
}

fn spell_list<'a>(
    work: &mut Vec<Piece<'a>>,
    parts: &'a [hir::Type],
    grouped: bool,
    between: &str,
) {
    for (i, ty) in parts.iter().enumerate().rev() {
        work.push(Piece::Type(ty, grouped));
        if i > 0 {
            work.push(Piece::Text(between.into()));
        }
    }
}

#[cfg(test)]
#[path = "fits_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "fits_metered_data_tests.rs"]
mod metered_data_tests;
