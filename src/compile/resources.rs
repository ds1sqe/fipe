//! Standalone resource pricing uses checked source contracts. The header fact
//! still governs a session, whose saved values can come from earlier lines.
use crate::{
    admission::{RunBound, RunLimits, RunMeter, SourceContract},
    ir,
    resolve::Origin,
    token::Span,
    types::Type,
};
use alloc::{collections::BTreeMap, vec};

/// A closed transport can supply data at an opaque nominal position. An
/// arbitrary Value provider can also return a packed value there. Carried
/// marks a resource meaning at closed positions only; it is priced in full.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ingress {
    Ordinary,
    Data,
    Carried,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assessment {
    pub(crate) ingress: Ingress,
    pub(crate) namespace: usize,
    pub(crate) span: Span,
}

fn width(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

const fn owner_bytes(owner: &Origin) -> usize {
    match owner {
        Origin::Host(name) | Origin::File(name) => name.len(),
        _ => 0,
    }
}

fn primitive(name: &str) -> bool {
    matches!(name, "Integer" | "String" | "F32" | "F64")
}

/// Each visit checks a value position. Function arrows for the provider's
/// formal parameters are peeled by the caller, not accepted as value types.
fn layout(
    root: &ir::Type,
    tables: &ir::Tables,
    meter: &RunMeter,
) -> Result<Ingress, RunBound> {
    use ir::Type as T;
    let mut mode = Ingress::Ordinary;
    meter.edges(tables.meanings.len())?;
    let mut visited = vec![false; tables.meanings.len()];
    meter.edges(1)?;
    let mut pending = vec![(root, false)];
    while let Some((ty, field)) = pending.pop() {
        meter.work(1)?;
        match ty {
            T::Unit | T::Number(_) => {}
            // Constructor parameters range over arguments already checked at
            // the owning nominal. Free use-site parameters lack that evidence.
            T::Parameter(_) if field => {}
            T::Tuple(parts) => {
                meter.edges(parts.len())?;
                pending.extend(parts.iter().map(|part| (part, field)));
            }
            T::Array { element, length } => {
                meter.edges(2)?;
                pending.extend([
                    (element.as_ref(), field),
                    (length.as_ref(), field),
                ]);
            }
            T::Meaning { index, arguments } => {
                let Some(meaning) = tables.meanings.get(*index) else {
                    return Ok(Ingress::Unknown);
                };
                if arguments.len() != meaning.parameters.len() {
                    return Ok(Ingress::Unknown);
                }
                meter.edges(arguments.len())?;
                pending.extend(arguments.iter().map(|ty| (ty, field)));
                if meaning.resource {
                    mode = mode.max(Ingress::Carried);
                    continue;
                }
                if core::mem::replace(&mut visited[*index], true) {
                    continue;
                }
                let builtin =
                    Some(meaning.namespace) == tables.prelude_namespace;
                if builtin
                    && (primitive(&meaning.label)
                        || matches!(meaning.label.as_str(), "Vec" | "Deque"))
                {
                    continue;
                }
                if meaning.constructors.is_empty() {
                    if builtin {
                        return Ok(Ingress::Unknown);
                    }
                    mode = mode.max(Ingress::Data);
                }
                meter.work(width(meaning.constructors.len()))?;
                for constructor in &meaning.constructors {
                    meter.edges(constructor.fields.len())?;
                    pending.extend(
                        constructor
                            .fields
                            .iter()
                            .map(|field| (&field.ty, true)),
                    );
                }
            }
            _ => return Ok(Ingress::Unknown),
        }
    }
    Ok(mode)
}

/// An erased or instantiated variable result does not certify an arbitrary
/// provider. A type argument beneath a nominal is still checked in its actual
/// indexed layout (including phantom arguments).
fn open_source(root: &Type, meter: &RunMeter) -> Result<bool, RunBound> {
    meter.edges(1)?;
    let mut pending = vec![root];
    while let Some(ty) = pending.pop() {
        meter.work(1)?;
        match ty {
            Type::Unit | Type::Number(_) | Type::Named { .. } => {}
            Type::Limited { meaning, .. } => {
                meter.edges(1)?;
                pending.push(meaning);
            }
            Type::Tuple(parts) => {
                meter.edges(parts.len())?;
                pending.extend(parts);
            }
            Type::Array { element, .. } => {
                meter.edges(1)?;
                pending.push(element);
            }
            _ => return Ok(true),
        }
    }
    Ok(false)
}

fn contract(
    source: &SourceContract,
    mut actual: &ir::Type,
    tables: &ir::Tables,
    meter: &RunMeter,
) -> Result<Ingress, RunBound> {
    let mut original = &source.scheme.ty;
    let mut mode = Ingress::Ordinary;
    for _ in &source.places {
        meter.work(1)?;
        let (
            Type::Function { parameter, result },
            ir::Type::Function {
                parameter: spot,
                result: next,
            },
        ) = (original, actual)
        else {
            return Ok(Ingress::Unknown);
        };
        if open_source(parameter, meter)? {
            return Ok(Ingress::Unknown);
        }
        mode = mode.max(layout(spot, tables, meter)?);
        original = result;
        actual = next;
    }
    if open_source(original, meter)? {
        return Ok(Ingress::Unknown);
    }
    Ok(mode.max(layout(actual, tables, meter)?))
}

pub fn assess_unit(
    unit: &ir::Unit,
    meter: &RunMeter,
) -> Result<Assessment, RunBound> {
    let tables = unit.tables();
    let node = unit.main.last().and_then(|index| tables.nodes.get(*index));
    let (ty, location) = node.map_or_else(
        || (&ir::Type::Unit, (0, Span::default())),
        |node| (&node.ty, (node.namespace, node.span)),
    );
    let (mut result, carried) = assess(&tables, ty, location, meter)?;
    if result.ingress != Ingress::Unknown && !tables.declarations.is_empty() {
        for node in &tables.nodes {
            meter.work(1)?;
            if let ir::Kind::With { value, .. } = node.kind {
                let mode = layout(&tables.nodes[value].ty, &tables, meter)?;
                if mode > result.ingress {
                    result.ingress = mode;
                    if !carried {
                        result.namespace = node.namespace;
                        result.span = node.span;
                    }
                }
            }
        }
    }
    Ok(result)
}

/// The flag reports a resource meaning in the tables. Such a program keeps
/// its main location whatever raises its ingress, as before Carried existed.
fn assess(
    tables: &ir::Tables,
    main: &ir::Type,
    location: (usize, Span),
    meter: &RunMeter,
) -> Result<(Assessment, bool), RunBound> {
    let at = |ingress, (namespace, span)| Assessment {
        ingress,
        namespace,
        span,
    };
    let mut result = at(Ingress::Ordinary, location);
    if !tables.has_resources {
        return Ok((result, false));
    }
    meter.work(width(tables.meanings.len()))?;
    let carried = tables.meanings.iter().any(|meaning| meaning.resource);
    if carried && resource_rows(tables, meter)? {
        return Ok((at(Ingress::Unknown, location), true));
    }
    let base = if carried {
        Ingress::Carried
    } else {
        Ingress::Ordinary
    };
    result.ingress = match main {
        ir::Type::Function { parameter, .. } => {
            match layout(parameter, tables, meter)? {
                Ingress::Ordinary => Ingress::Ordinary,
                _ => Ingress::Unknown,
            }
        }
        ir::Type::Parameter(_) | ir::Type::Session(_) => Ingress::Unknown,
        _ => Ingress::Ordinary,
    }
    .max(base);
    if result.ingress == Ingress::Unknown {
        return Ok((result, carried));
    }
    // Multiple checked uses can instantiate one provider differently. Accumulate
    // the least permissive result for its original source identity.
    let uses = tables
        .host_uses
        .iter()
        .map(|u| (&u.usage, &u.callable))
        .chain(tables.host_rows.iter().map(|u| (&u.usage, &u.callable)));
    let mut evidence = BTreeMap::new();
    for (usage, callable) in uses {
        meter.work(1)?;
        let source = &usage.source;
        if !source.member.provider {
            continue;
        }
        let origin = &source.member.origin;
        index_work(evidence.len(), origin, meter)?;
        let mode = contract(source, callable, tables, meter)?;
        meter.nodes(1)?;
        let current = evidence
            .entry((origin, source.member.declaration))
            .or_insert(Ingress::Ordinary);
        *current = (*current).max(mode);
    }
    meter.edges(tables.declarations.len())?;
    let mut covered = vec![false; tables.declarations.len()];
    for target in &tables.host_targets {
        meter.work(1)?;
        let ir::Implementation::Declared(index) = target.target else {
            continue;
        };
        let Some(decl) = tables.declarations.get(index) else {
            return Ok((at(Ingress::Unknown, location), carried));
        };
        covered[index] = true;
        if Some(decl.namespace) == tables.prelude_namespace {
            continue;
        }
        index_work(evidence.len(), &target.origin, meter)?;
        let mode = evidence
            .get(&(&target.origin, target.site))
            .copied()
            .unwrap_or(Ingress::Unknown);
        if mode > result.ingress {
            let site = (decl.namespace, target.site);
            result = at(mode, if carried { location } else { site });
        }
    }
    meter.work(width(covered.len()))?;
    if tables
        .declarations
        .iter()
        .zip(covered)
        .any(|(d, seen)| !seen && Some(d.namespace) != tables.prelude_namespace)
    {
        return Ok((at(Ingress::Unknown, location), carried));
    }
    Ok((result, carried))
}

/// A resource with an impl row can stand behind a packed trait value, which
/// this classification does not follow, so it stays open.
fn resource_rows(
    tables: &ir::Tables,
    meter: &RunMeter,
) -> Result<bool, RunBound> {
    meter.work(width(tables.dispatch.len()))?;
    for dispatch in &tables.dispatch {
        meter.work(width(dispatch.rows.len()))?;
        if dispatch.rows.iter().any(|row| {
            matches!(&row.receiver, ir::Type::Meaning { index, .. }
                if tables.meanings.get(*index).is_some_and(|m| m.resource))
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn index_work(
    entries: usize,
    origin: &Origin,
    meter: &RunMeter,
) -> Result<(), RunBound> {
    let height = usize::BITS - entries.leading_zeros() + 1;
    // Each node in alloc's B-tree compares up to eleven keys.
    meter.work(
        width(owner_bytes(origin).saturating_add(1))
            .saturating_mul(11 * u64::from(height)),
    )
}

pub fn local_meter() -> RunMeter {
    RunMeter::new(RunLimits::default())
}

/// Whether every non-Prelude declaration of `tables` is one of `members`
/// (`namespace.label` keys), on a local work bound; false past it.
pub fn data_members(tables: &ir::Tables, members: &[&str]) -> bool {
    let meter = local_meter();
    tables.declarations.iter().all(|decl| {
        if meter.work(1).is_err() {
            return false;
        }
        if Some(decl.namespace) == tables.prelude_namespace {
            return true;
        }
        let namespace = tables.namespaces[decl.namespace].as_str();
        for key in members {
            if meter
                .work(
                    u64::try_from(key.len())
                        .unwrap_or(u64::MAX)
                        .saturating_add(1),
                )
                .is_err()
            {
                return false;
            }
            if key.rsplit_once('.') == Some((namespace, decl.label.as_str())) {
                return true;
            }
        }
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, decl::Declarations, lex::lex, parse::parse};

    fn classify(source: &str, extra: &str) -> Ingress {
        let mut declarations = Declarations::new();
        declarations.module("api", extra).unwrap();
        let checked = check::check(
            &parse(lex(source)).unwrap(),
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        checked.assessment.expect("resource header").ingress
    }

    #[test]
    fn value_ingress_needs_its_original_contract() {
        let header = "pub type resource Table\npub get: () -> Eq\npub number: () -> Integer\npub generic: () -> a\nimpl Table: Eq { eq: Self -> (self: Self) -> Bool }";
        for (source, mode) in [
            ("1 + 2", Ingress::Ordinary),
            ("use api\napi.number ()", Ingress::Ordinary),
            ("use api\nx = api.get ()\n7", Ingress::Unknown),
            ("f = x => x\nf", Ingress::Unknown),
            ("use api\nx: Integer = api.generic ()\nx", Ingress::Unknown),
            (
                "f: (Integer -> Integer) -> Integer = cb => cb 0\nf",
                Ingress::Unknown,
            ),
        ] {
            assert_eq!(classify(source, header), mode, "{source}");
        }
    }
    fn classify_time(source: &str, extra: &str) -> Ingress {
        let mut declarations = Declarations::new();
        for &(name, text) in crate::library::time::DECLARATIONS {
            declarations.module(name, text).unwrap();
        }
        declarations.module("api", extra).unwrap();
        let checked = check::check(
            &parse(lex(source)).unwrap(),
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        checked.assessment.expect("resource header").ingress
    }

    #[test]
    fn closed_resource_positions_are_carried_and_open_ones_stay_unknown() {
        let header = "use time_types.[Instant, Error]\npub type Box<T> { pub value: T }\npub boxed: () -> Box<Result<Instant, Error>>\npub later: () -> ((() -> Instant) * Integer)\npub generic: () -> a\npub callback: (Instant -> Integer) -> Integer\npub number: () -> Integer";
        for (source, mode) in [
            ("1 + 2", Ingress::Ordinary),
            ("use api\napi.number ()", Ingress::Ordinary),
            (
                "use time_effects\ntime_effects.monotonic_now ()",
                Ingress::Carried,
            ),
            (
                "f: time_types.Instant -> Integer = _ => 1\n1",
                Ingress::Carried,
            ),
            ("use api\napi.boxed ()", Ingress::Carried),
            ("f = x => x\nf", Ingress::Unknown),
            ("use api\napi.later ()", Ingress::Unknown),
            (
                "use api\nx: time_types.Instant = api.generic ()\n7",
                Ingress::Unknown,
            ),
            ("use api\napi.callback (_ => 1)", Ingress::Unknown),
        ] {
            assert_eq!(classify_time(source, header), mode, "{source}");
        }
        // A resource with an impl row can be packed (the P4 hole).
        let packed = "pub type resource Table\npub get: () -> Eq\nimpl Table: Eq { eq: Self -> (self: Self) -> Bool }";
        let source = "use api\nx = api.get ()\n7";
        assert_eq!(classify_time(source, packed), Ingress::Unknown);
    }

    #[test]
    fn owned_function_and_resource_results_need_full_pricing() {
        let header = "pub type resource Rd<T>\npub type Envelope<T> { value: T }\npub result: () -> ((() -> Integer) * ())\npub wrapped: Envelope<Rd<Integer>>\npub callback: (Integer -> Integer) -> Integer";
        // Carried is priced in full like Unknown.
        for (source, mode) in [
            ("use api\napi.result ()", Ingress::Unknown),
            ("use api\napi.wrapped", Ingress::Carried),
            ("use api\napi.callback (x => x + 1)", Ingress::Unknown),
        ] {
            assert_eq!(classify(source, header), mode, "{source}");
        }
    }
}
