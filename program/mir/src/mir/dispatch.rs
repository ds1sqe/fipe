//! Dispatch rows: the row a receiver selects. The compiler selects by a
//! concrete type; a backend selects by the witness with the same
//! function, so the two never disagree.
use self::charge as pay;
use crate::hir::{self, Type};
use crate::meter::{RunBound, RunMeter};
use crate::value::typework;
use alloc::{rc::Rc, vec::Vec};

pub fn charge(
    meter: Option<&Rc<RunMeter>>,
    nodes: usize,
    edges: usize,
    work: u64,
) -> Result<(), RunBound> {
    if let Some(meter) = meter {
        meter.reserve(crate::meter::Charges {
            nodes,
            edges,
            work,
            members: 0,
        })?;
    }
    Ok(())
}

/// A selected row and the row's parameters bound by the match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub row: usize,
    pub bindings: Vec<(usize, Type)>,
}
impl Drop for Selected {
    fn drop(&mut self) {
        for (_, ty) in self.bindings.drain(..) {
            drop(crate::hir::owned::Forest(alloc::vec![ty]));
        }
    }
}
impl Selected {
    pub fn copied(
        &self,
        meter: Option<&Rc<RunMeter>>,
    ) -> Result<Self, RunBound> {
        pay(
            meter,
            0,
            self.bindings.len(),
            u64::try_from(self.bindings.len()).map_err(|_| RunBound::Work)?,
        )?;
        let mut result = Self {
            row: self.row,
            bindings: Vec::new(),
        };
        for (parameter, ty) in &self.bindings {
            let copied = match meter {
                Some(meter) => typework::copy_type(ty, meter)?
                    .0
                    .pop()
                    .expect("one copied binding"),
                None => ty.clone(),
            };
            result.bindings.push((*parameter, copied));
        }
        Ok(result)
    }
}

/// The row of `member` for a receiver and the first other argument:
/// matched by head meaning, then by the argument's meaning; a field row
/// wins over a member row. Written members precede derived fallbacks.
pub fn select(
    tables: &hir::Tables,
    member: usize,
    receiver: &Type,
    argument: Option<&Type>,
) -> Option<Selected> {
    select_with_meter(tables, member, receiver, argument, None)
        .expect("ordinary selector has no admission quota")
}
pub fn select_with_meter(
    tables: &hir::Tables,
    member: usize,
    receiver: &Type,
    argument: Option<&Type>,
    meter: Option<&Rc<RunMeter>>,
) -> Result<Option<Selected>, RunBound> {
    let mut found: Option<Selected> = None;
    for (index, row) in tables.dispatch[member].rows.iter().enumerate() {
        pay(meter, 1, 0, 1)?;
        let mut selected = Selected {
            row: index,
            bindings: Vec::new(),
        };
        if !unify(&row.receiver, receiver, &mut selected.bindings, meter)? {
            continue;
        }
        if let (Some(pattern), Some(actual)) = (&row.argument, argument) {
            if !unify(pattern, actual, &mut selected.bindings, meter)? {
                continue;
            }
        }
        if matches!(row.target, hir::Implementation::Field(_)) {
            return Ok(Some(selected));
        }
        if found.as_ref().is_none_or(|earlier| {
            row.target.replaces_derived(
                &tables.dispatch[member].rows[earlier.row].target,
                tables,
            )
        }) {
            found = Some(selected);
        }
    }
    Ok(found)
}

/// Original row matching order, with bounded copies of each owned binding.
#[expect(
    clippy::too_many_lines,
    reason = "one worklist unification with an arm per type pair"
)]
fn unify(
    pattern: &Type,
    actual: &Type,
    bindings: &mut Vec<(usize, Type)>,
    meter: Option<&Rc<RunMeter>>,
) -> Result<bool, RunBound> {
    pay(meter, 0, 1, 1)?;
    let mut pending = alloc::vec![(pattern, actual)];
    while let Some((pattern, actual)) = pending.pop() {
        pay(meter, 0, 0, 1)?;
        let parts = match (pattern, actual) {
            (Type::Parameter(parameter), actual) => {
                pay(
                    meter,
                    0,
                    0,
                    u64::try_from(bindings.len())
                        .map_err(|_| RunBound::Work)?,
                )?;
                if let Some((_, bound)) =
                    bindings.iter().find(|(bound, _)| bound == parameter)
                {
                    let equal = match meter {
                        Some(meter) => {
                            typework::types_equal(bound, actual, meter)?
                        }
                        None => bound == actual,
                    };
                    if !equal {
                        return Ok(false);
                    }
                } else {
                    pay(meter, 1, 1, 1)?;
                    let copied = match meter {
                        Some(meter) => typework::copy_type(actual, meter)?
                            .0
                            .pop()
                            .expect("one row binding"),
                        None => actual.clone(),
                    };
                    bindings.push((*parameter, copied));
                }
                continue;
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
            ) if a == b => (x.as_slice(), y.as_slice()),
            (Type::Tuple(x), Type::Tuple(y))
            | (Type::Packed(x), Type::Packed(y))
            | (Type::All(x), Type::All(y))
            | (Type::Sum(x), Type::Sum(y)) => (x.as_slice(), y.as_slice()),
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
                pay(meter, 0, 2, 2)?;
                pending.push((n.as_ref(), m.as_ref()));
                pending.push((a.as_ref(), b.as_ref()));
                continue;
            }
            (Type::Not(a), Type::Not(b)) => {
                pay(meter, 0, 1, 1)?;
                pending.push((a.as_ref(), b.as_ref()));
                continue;
            }
            (Type::Unit, Type::Unit) => continue,
            (Type::Number(a), Type::Number(b)) => {
                pay(
                    meter,
                    0,
                    0,
                    u64::try_from(
                        a.bit_length().max(b.bit_length()).div_ceil(64),
                    )
                    .map_err(|_| RunBound::Work)?,
                )?;
                if a != b {
                    return Ok(false);
                }
                continue;
            }
            (Type::Session(a), Type::Session(b)) if a == b => continue,
            _ => return Ok(false),
        };
        if parts.0.len() != parts.1.len() {
            return Ok(false);
        }
        pay(
            meter,
            0,
            parts.0.len(),
            u64::try_from(parts.0.len()).map_err(|_| RunBound::Work)?,
        )?;
        pending.extend(parts.0.iter().zip(parts.1).rev());
    }
    Ok(true)
}

/// Select a dispatch row without inspecting type arguments.
///
/// The row of `member` for a value known only by its tag, the head
/// meaning of its type: the first row whose receiver is that meaning,
/// a field row winning and written members preceding derived fallbacks;
/// the row's parameters stay unbound.
#[must_use]
pub fn select_by_head(
    tables: &hir::Tables,
    member: usize,
    meaning: usize,
) -> Option<Selected> {
    select_by_head_with_work(tables, member, meaning, &mut || {
        Ok::<_, core::convert::Infallible>(())
    })
    .unwrap_or_else(|never| match never {})
}

/// The same tag selector with a reservation before each candidate inspection.
pub fn select_by_head_with_work<E>(
    tables: &hir::Tables,
    member: usize,
    meaning: usize,
    work: &mut impl FnMut() -> Result<(), E>,
) -> Result<Option<Selected>, E> {
    let mut found: Option<Selected> = None;
    for (index, row) in tables.dispatch[member].rows.iter().enumerate() {
        work()?;
        let head = match &row.receiver {
            Type::Meaning { index, .. } => *index,
            _ => continue,
        };
        if head != meaning {
            continue;
        }
        let selected = Selected {
            row: index,
            bindings: Vec::new(),
        };
        if matches!(row.target, hir::Implementation::Field(_)) {
            return Ok(Some(selected));
        }
        if found.as_ref().is_none_or(|earlier| {
            row.target.replaces_derived(
                &tables.dispatch[member].rows[earlier.row].target,
                tables,
            )
        }) {
            found = Some(selected);
        }
    }
    Ok(found)
}

/// Whether a type names no parameter and no unfixed session meaning,
/// so a dispatch on it is decided at compile time.
#[must_use]
pub fn concrete(ty: &Type) -> bool {
    unbound(ty, &[], None)
        .expect("ordinary classifier has no admission quota")
        .is_none()
}
pub fn concrete_with_meter(
    ty: &Type,
    meter: Option<&Rc<RunMeter>>,
) -> Result<bool, RunBound> {
    Ok(unbound(ty, &[], meter)?.is_none())
}

/// First original meaning parameter not bound by this frame's witnesses.
pub fn unbound(
    ty: &Type,
    hidden: &[usize],
    meter: Option<&Rc<RunMeter>>,
) -> Result<Option<usize>, RunBound> {
    pay(meter, 0, 1, 1)?;
    let mut pending = alloc::vec![ty];
    while let Some(ty) = pending.pop() {
        pay(meter, 0, 0, 1)?;
        let children = match ty {
            Type::Parameter(parameter) => {
                pay(
                    meter,
                    0,
                    0,
                    u64::try_from(hidden.len()).map_err(|_| RunBound::Work)?,
                )?;
                if !hidden.contains(parameter) {
                    return Ok(Some(*parameter));
                }
                continue;
            }
            Type::Session(slot) => return Ok(Some(*slot)),
            Type::Meaning { arguments, .. }
            | Type::Tuple(arguments)
            | Type::Packed(arguments)
            | Type::All(arguments)
            | Type::Sum(arguments) => arguments.as_slice(),
            Type::Array {
                element: a,
                length: b,
            }
            | Type::Function {
                parameter: a,
                result: b,
            } => {
                pay(meter, 0, 2, 2)?;
                pending.push(b);
                pending.push(a);
                continue;
            }
            Type::Not(inner) => {
                pay(meter, 0, 1, 1)?;
                pending.push(inner);
                continue;
            }
            Type::Unit | Type::Number(_) => continue,
        };
        pay(
            meter,
            0,
            children.len(),
            u64::try_from(children.len()).map_err(|_| RunBound::Work)?,
        )?;
        pending.extend(children.iter().rev());
    }
    Ok(None)
}

/// A type with each parameter replaced by its binding.
#[must_use]
pub fn substitute(ty: &Type, bindings: &[(usize, Type)]) -> Type {
    map(ty, &|ty| match ty {
        Type::Parameter(parameter) => bindings
            .iter()
            .find(|(bound, _)| bound == parameter)
            .map(|(_, ty)| ty.clone()),
        _ => None,
    })
}

/// A type with every fixed session meaning substituted.
pub fn fixed(tables: &hir::Tables, ty: &Type) -> Type {
    map(ty, &|ty| match ty {
        Type::Session(index) => tables.session_meanings[*index]
            .as_ref()
            .map(|fixed| self::fixed(tables, fixed)),
        _ => None,
    })
}

/// A type rebuilt bottom-up, `leaf` replacing the nodes it answers.
fn map(ty: &Type, leaf: &dyn Fn(&Type) -> Option<Type>) -> Type {
    if let Some(replaced) = leaf(ty) {
        return replaced;
    }
    let parts = |parts: &[Type]| parts.iter().map(|ty| map(ty, leaf)).collect();
    match ty {
        Type::Unit
        | Type::Parameter(_)
        | Type::Session(_)
        | Type::Number(_) => ty.clone(),
        Type::Meaning { index, arguments } => Type::Meaning {
            index: *index,
            arguments: parts(arguments),
        },
        Type::Tuple(inner) => Type::Tuple(parts(inner)),
        Type::Packed(inner) => Type::Packed(parts(inner)),
        Type::All(inner) => Type::All(parts(inner)),
        Type::Sum(inner) => Type::Sum(parts(inner)),
        Type::Array { element, length } => Type::Array {
            element: alloc::boxed::Box::new(map(element, leaf)),
            length: alloc::boxed::Box::new(map(length, leaf)),
        },
        Type::Function { parameter, result } => Type::Function {
            parameter: alloc::boxed::Box::new(map(parameter, leaf)),
            result: alloc::boxed::Box::new(map(result, leaf)),
        },
        Type::Not(inner) => Type::Not(alloc::boxed::Box::new(map(inner, leaf))),
    }
}
