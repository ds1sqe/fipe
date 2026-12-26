//! Match concrete types against dispatch rows and select an implementation.
use crate::{
    hir::{self, Type},
    mir::dispatch::Selected,
    value::{
        current,
        typework::{equal, materialize, Work},
        Reason,
    },
};
use alloc::{vec, vec::Vec};

pub fn concrete(ty: &Type, work: &Work) -> Result<bool, Reason> {
    let mut nodes = vec![ty];
    while let Some(node) = nodes.pop() {
        work.pay(1)?;
        if matches!(node, Type::Parameter(_) | Type::Session(_)) {
            return Ok(false);
        }
        current::children(node, &mut nodes, work)?;
    }
    Ok(true)
}

pub fn matches<'a>(
    pattern: &Type,
    actual: &'a Type,
    bindings: &mut Vec<(usize, &'a Type)>,
    work: &Work,
) -> Result<bool, Reason> {
    work.edges(1)?;
    let mut nodes = vec![(pattern, actual)];
    while let Some((pattern, actual)) = nodes.pop() {
        work.nodes(1)?;
        work.pay(1)?;
        match (pattern, actual) {
            (Type::Parameter(parameter), actual) => {
                let mut bound = None;
                for (known, value) in bindings.iter() {
                    work.pay(1)?;
                    if known == parameter {
                        bound = Some(*value);
                        break;
                    }
                }
                if let Some(bound) = bound {
                    if !equal(bound, actual, work, &mut |a, b| a == b)? {
                        return Ok(false);
                    }
                } else {
                    work.pay(1)?;
                    work.nodes(1)?;
                    work.edges(1)?;
                    bindings.push((*parameter, actual));
                }
            }
            (
                Type::Meaning {
                    index: a,
                    arguments: x,
                },
                Type::Meaning {
                    index: b,
                    arguments: y,
                },
            ) => {
                if a != b || x.len() != y.len() {
                    return Ok(false);
                }
                work.pay(u64::try_from(x.len()).unwrap_or(u64::MAX))?;
                work.edges(x.len())?;
                nodes.extend(x.iter().zip(y));
            }
            (Type::Tuple(x), Type::Tuple(y))
            | (Type::Packed(x), Type::Packed(y))
            | (Type::All(x), Type::All(y))
            | (Type::Sum(x), Type::Sum(y)) => {
                if x.len() != y.len() {
                    return Ok(false);
                }
                work.pay(u64::try_from(x.len()).unwrap_or(u64::MAX))?;
                work.edges(x.len())?;
                nodes.extend(x.iter().zip(y));
            }
            (
                Type::Array {
                    element: a,
                    length: n,
                },
                Type::Array {
                    element: b,
                    length: m,
                },
            )
            | (
                Type::Function {
                    parameter: a,
                    result: n,
                },
                Type::Function {
                    parameter: b,
                    result: m,
                },
            ) => {
                work.edges(2)?;
                nodes.push((a, b));
                nodes.push((n, m));
            }
            (Type::Not(a), Type::Not(b)) => {
                work.edges(1)?;
                nodes.push((a, b));
            }
            (Type::Unit, Type::Unit) => {}
            (Type::Number(a), Type::Number(b)) => {
                work.pay(
                    u64::try_from(
                        a.bit_length().max(b.bit_length()).div_ceil(64),
                    )
                    .unwrap_or(u64::MAX),
                )?;
                if a != b {
                    return Ok(false);
                }
            }
            (Type::Session(a), Type::Session(b)) if a == b => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}
pub(in crate::vm) fn select(
    tables: &hir::Tables,
    member: usize,
    receiver: &Type,
    argument: Option<&Type>,
    work: &Work,
) -> Result<Option<Selected>, Reason> {
    if let Some(meter) = &work.admission {
        meter.members(1).map_err(|_| Reason::Budget)?;
    }
    let mut found: Option<Selected> = None;
    let rows = tables
        .dispatch
        .get(member)
        .ok_or_else(|| Reason::Defect("invalid dispatch reference".into()))?;
    for (index, row) in rows.rows.iter().enumerate() {
        work.nodes(1)?;
        work.pay(1)?;
        let mut bindings = Vec::new();
        if !matches(&row.receiver, receiver, &mut bindings, work)? {
            continue;
        }
        if let (Some(pattern), Some(actual)) = (&row.argument, argument) {
            if !matches(pattern, actual, &mut bindings, work)? {
                continue;
            }
        }
        let mut selected = Selected {
            row: index,
            bindings: Vec::new(),
        };
        for (parameter, ty) in bindings {
            let mut copied = materialize(ty, &[], &[], tables, work, &mut Ok)?;
            work.edges(1)?;
            selected
                .bindings
                .push((parameter, copied.0.pop().expect("binding")));
        }
        if matches!(row.target, hir::Implementation::Field(_)) {
            return Ok(Some(selected));
        }
        if found.as_ref().is_none_or(|earlier| {
            row.target
                .replaces_derived(&rows.rows[earlier.row].target, tables)
        }) {
            found = Some(selected);
        }
    }
    Ok(found)
}
