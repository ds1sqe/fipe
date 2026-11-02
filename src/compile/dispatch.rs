//! Dispatch rows: the row a receiver selects. The compiler selects by a
//! concrete type; a backend selects by the witness with the same
//! function, so the two never disagree.
use super::{builder::Builder, calls::Arguments};
use crate::{
    ir::{self, Type},
    mir::{self, Callee, Operand, Rvalue},
};
use alloc::vec::Vec;

/// A selected row and the row's parameters bound by the match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub row: usize,
    pub bindings: Vec<(usize, Type)>,
}

/// The row of `member` for a receiver and the first other argument:
/// matched by head meaning, then by the argument's meaning; a field row
/// wins over a member row.
pub fn select(
    tables: &ir::Tables,
    member: usize,
    receiver: &Type,
    argument: Option<&Type>,
) -> Option<Selected> {
    let mut found = None;
    for (index, row) in tables.dispatch[member].rows.iter().enumerate() {
        let mut bindings = Vec::new();
        if !unify(&row.receiver, receiver, &mut bindings) {
            continue;
        }
        if let (Some(pattern), Some(actual)) = (&row.argument, argument) {
            if !unify(pattern, actual, &mut bindings) {
                continue;
            }
        }
        let selected = Selected {
            row: index,
            bindings,
        };
        if matches!(row.target, ir::Implementation::Field(_)) {
            return Some(selected);
        }
        found.get_or_insert(selected);
    }
    found
}

/// Whether a row's type matches an actual one, binding the row's
/// parameters consistently.
fn unify(
    pattern: &Type,
    actual: &Type,
    bindings: &mut Vec<(usize, Type)>,
) -> bool {
    match (pattern, actual) {
        (Type::Parameter(parameter), actual) => {
            if let Some((_, bound)) =
                bindings.iter().find(|(bound, _)| bound == parameter)
            {
                bound == actual
            } else {
                bindings.push((*parameter, actual.clone()));
                true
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
        ) => a == b && all(x, y, bindings),
        (Type::Tuple(x), Type::Tuple(y))
        | (Type::Packed(x), Type::Packed(y))
        | (Type::All(x), Type::All(y))
        | (Type::Sum(x), Type::Sum(y)) => all(x, y, bindings),
        (
            Type::Array {
                element: a,
                length: n,
            },
            Type::Array {
                element: b,
                length: m,
            },
        ) => unify(a, b, bindings) && unify(n, m, bindings),
        (
            Type::Function {
                parameter: a,
                result: x,
            },
            Type::Function {
                parameter: b,
                result: y,
            },
        ) => unify(a, b, bindings) && unify(x, y, bindings),
        (Type::Not(a), Type::Not(b)) => unify(a, b, bindings),
        (Type::Unit, Type::Unit) => true,
        (Type::Number(a), Type::Number(b)) => a == b,
        (Type::Session(a), Type::Session(b)) => a == b,
        _ => false,
    }
}

fn all(
    patterns: &[Type],
    actuals: &[Type],
    bindings: &mut Vec<(usize, Type)>,
) -> bool {
    patterns.len() == actuals.len()
        && patterns
            .iter()
            .zip(actuals)
            .all(|(pattern, actual)| unify(pattern, actual, bindings))
}

/// The row of `member` for a value known only by its tag, the head
/// meaning of its type: the first row whose receiver is that meaning,
/// a field row winning; the row's parameters stay unbound.
#[must_use]
pub fn select_by_head(
    tables: &ir::Tables,
    member: usize,
    meaning: usize,
) -> Option<Selected> {
    select_by_head_with_work(tables, member, meaning, &mut || {
        Ok::<_, core::convert::Infallible>(())
    })
    .unwrap_or_else(|never| match never {})
}

/// The same tag selector with a reservation before each candidate inspection.
pub(crate) fn select_by_head_with_work<E>(
    tables: &ir::Tables,
    member: usize,
    meaning: usize,
    work: &mut impl FnMut() -> Result<(), E>,
) -> Result<Option<Selected>, E> {
    let mut found = None;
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
        if matches!(row.target, ir::Implementation::Field(_)) {
            return Ok(Some(selected));
        }
        found.get_or_insert(selected);
    }
    Ok(found)
}

/// Whether a type names no parameter and no unfixed session meaning,
/// so a dispatch on it is decided at compile time.
pub fn concrete(ty: &Type) -> bool {
    match ty {
        Type::Parameter(_) | Type::Session(_) => false,
        Type::Unit | Type::Number(_) => true,
        Type::Meaning { arguments, .. } => arguments.iter().all(concrete),
        Type::Tuple(parts)
        | Type::Packed(parts)
        | Type::All(parts)
        | Type::Sum(parts) => parts.iter().all(concrete),
        Type::Array { element, length } => {
            concrete(element) && concrete(length)
        }
        Type::Function { parameter, result } => {
            concrete(parameter) && concrete(result)
        }
        Type::Not(inner) => concrete(inner),
    }
}

/// A meaning parameter of a type that no witness of the frame binds; an
/// unfixed session meaning counts as its slot.
fn unbound(ty: &Type, hidden: &[usize]) -> Option<usize> {
    match ty {
        Type::Parameter(parameter) => {
            (!hidden.contains(parameter)).then_some(*parameter)
        }
        Type::Session(slot) => Some(*slot),
        Type::Unit | Type::Number(_) => None,
        Type::Meaning {
            arguments: parts, ..
        }
        | Type::Tuple(parts)
        | Type::Packed(parts)
        | Type::All(parts)
        | Type::Sum(parts) => {
            parts.iter().find_map(|part| unbound(part, hidden))
        }
        Type::Array {
            element: first,
            length: second,
        }
        | Type::Function {
            parameter: first,
            result: second,
        } => unbound(first, hidden).or_else(|| unbound(second, hidden)),
        Type::Not(inner) => unbound(inner, hidden),
    }
}

/// A type with each parameter replaced by its binding.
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
pub fn fixed(tables: &ir::Tables, ty: &Type) -> Type {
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

/// The type of a constructor's field for a value of `ty`, the meaning's
/// parameters replaced by the value's arguments.
pub fn field_type(
    tables: &ir::Tables,
    ty: &Type,
    meaning: usize,
    constructor: usize,
    field: usize,
) -> Type {
    let declared = &tables.meanings[meaning];
    let arguments = match ty {
        Type::Meaning { index, arguments } if *index == meaning => arguments,
        _ => &Vec::new(),
    };
    let bindings: Vec<_> = declared
        .parameters
        .iter()
        .copied()
        .zip(arguments.iter().cloned())
        .collect();
    substitute(
        &declared.constructors[constructor].fields[field].ty,
        &bindings,
    )
}

impl Builder<'_, '_> {
    fn selected_receiver_adapter(
        &mut self,
        member: usize,
        selected: &Selected,
        callable: &mut crate::value::resource::Forest,
        arguments: &mut Arguments,
        from: usize,
        node: usize,
    ) -> super::Lowered<Option<Callee>> {
        Ok({
            let row = &self.tables().dispatch[member].rows[selected.row];
            let Some(body) =
                self.lowering.receiver_adapter(member, selected.row, node)?
            else {
                return Ok(None);
            };
            let mut witnesses = alloc::vec![self
                .lowering
                .bound_type(&row.receiver, &selected.bindings)?];
            if let ir::Implementation::Definition { meanings, .. } = &row.target
            {
                witnesses.extend(
                    meanings
                        .iter()
                        .map(|ty| {
                            self.lowering.bound_type(ty, &selected.bindings)
                        })
                        .collect::<super::Lowered<Vec<_>>>()?,
                );
            } else {
                let mut hidden = super::thunks::type_parameters(&row.ty);
                if let Some(entry) = row.input_contract {
                    for id in super::thunks::input_parameters(
                        &self.tables().entries[entry].predicate,
                    ) {
                        if !hidden.contains(&id) {
                            hidden.push(id);
                        }
                    }
                }
                witnesses.extend(
                    hidden
                        .into_iter()
                        .map(|id| {
                            self.lowering.bound_type(
                                &Type::Parameter(id),
                                &selected.bindings,
                            )
                        })
                        .collect::<super::Lowered<Vec<_>>>()?,
                );
            }
            let function_type = self.lowering.copied_type(
                callable.0.first().expect("checked caller callable"),
            )?;
            if matches!(row.target, ir::Implementation::Declared(_)) {
                witnesses.push(
                    callable
                        .0
                        .pop()
                        .expect("a value dispatch has its checked callable"),
                );
            }
            let function = self.local(function_type, None)?;
            self.assign(
                function,
                Rvalue::Closure {
                    body,
                    captures: Vec::new(),
                    meanings: witnesses,
                },
                node,
            )?;
            arguments.args[..=from].rotate_right(1);
            Some(Callee::Value(Operand::Local(function)))
        })
    }

    fn selected_target(
        &mut self,
        row: &ir::DispatchRow,
        bindings: &[(usize, Type)],
        witness: &Type,
        arguments: &mut Arguments,
        dest: usize,
        node: usize,
    ) -> super::Lowered<Option<(Callee, Vec<ir::Type>)>> {
        Ok({
            Some(match &row.target {
                ir::Implementation::Field(index) => {
                    let value =
                        arguments.args.remove(row.receiver_spot.unwrap_or(0));
                    if arguments.args.is_empty() {
                        self.assign(dest, Rvalue::Field(value, *index), node)?;
                        return Ok(None);
                    }
                    let ir::Type::Meaning { index: meaning, .. } = witness
                    else {
                        unreachable!("a field dispatch receiver is a record")
                    };
                    let ty = self
                        .lowering
                        .field_type(witness, *meaning, 0, *index)?;
                    let local = self.local(ty, None)?;
                    self.assign(local, Rvalue::Field(value, *index), node)?;
                    (Callee::Value(Operand::Local(local)), Vec::new())
                }
                ir::Implementation::Definition { index, meanings } => {
                    let meanings = meanings
                        .iter()
                        .map(|ty| self.lowering.bound_type(ty, bindings))
                        .collect::<super::Lowered<Vec<_>>>()?;
                    self.lowering.function_body(*index)?.map_or_else(
                        || (Callee::Value(Operand::Global(*index)), Vec::new()),
                        |body| (Callee::Body(body), meanings),
                    )
                }
                ir::Implementation::Declared(index) => {
                    (self.declared(*index)?, Vec::new())
                }
                ir::Implementation::Derived { kind, ty } => {
                    let ty = self.lowering.bound_type(ty, bindings)?;
                    (self.derived(*kind, ty)?, Vec::new())
                }
            })
        })
    }

    /// A dispatch with every spot in hand: its row's target when the
    /// receiver is concrete, else the run-time callee with every row's
    /// body lowered. A field row is read in place.
    pub(super) fn dispatched(
        &mut self,
        member: usize,
        by: &ir::Receiver,
        mut signature: crate::value::resource::Forest,
        arguments: &mut Arguments,
        dest: usize,
        node: usize,
    ) -> super::Lowered<Option<(Callee, Vec<ir::Type>)>> {
        Ok({
            let source_receiver = if matches!(by, ir::Receiver::Value(_)) {
                arguments.receiver.map(|receiver| {
                    let mut positions =
                        arguments.args.iter().enumerate().filter_map(
                            |(spot, operand)| {
                                (*operand == receiver).then_some(spot)
                            },
                        );
                    let spot =
                        positions.next().expect("a receiver is an argument");
                    assert!(
                        positions.next().is_none(),
                        "a receiver operand is unique"
                    );
                    spot
                })
            } else {
                None
            };
            let mut callable = crate::value::resource::Forest::default();
            if let Some(from) = source_receiver {
                callable.0.push(canonical_callable(
                    signature.0.pop().expect("checked signature"),
                    arguments.args.len(),
                    from,
                ));
            }
            let tables = self.tables();
            let argument = arguments.argument.as_ref().map(|types| &types.0[0]);
            let mut witness = match by {
                ir::Receiver::Meaning(ty) => self.lowering.fixed(ty)?,
                ir::Receiver::Value(value) => {
                    self.lowering.fixed(&tables.nodes[*value].ty)?
                }
            };
            let selected = concrete(&witness.0[0])
                .then(|| select(tables, member, &witness.0[0], argument))
                .flatten()
                .filter(|selected| {
                    selected_input_witnesses_bound(tables, member, selected)
                });
            let Some(selected) = selected else {
                for (index, row) in
                    tables.dispatch[member].rows.iter().enumerate()
                {
                    self.lowering.receiver_adapter(member, index, node)?;
                    if let ir::Implementation::Definition { index, .. } =
                        row.target
                    {
                        self.lowering.function_body(index)?;
                    }
                }
                let witness = match by {
                    ir::Receiver::Value(_) => {
                        let receiver = arguments
                            .receiver
                            .expect("a value receiver is supplied");
                        // A capture needs a typed local to retain inherited meanings.
                        let receiver =
                            if matches!(receiver, Operand::Capture(_)) {
                                self.materialize(
                                    Rvalue::Use(receiver),
                                    None,
                                    &witness.0[0],
                                    node,
                                )?
                            } else {
                                receiver
                            };
                        arguments.args[source_receiver
                            .expect("a value receiver position")] = receiver;
                        arguments.receiver = Some(receiver);
                        mir::Witness::Value(receiver)
                    }
                    ir::Receiver::Meaning(_) => {
                        if let Some(parameter) =
                            unbound(&witness.0[0], &self.hidden)
                        {
                            self.lowering.unbound_witness(parameter);
                        }
                        mir::Witness::Meaning(
                            witness.0.pop().expect("meaning witness"),
                        )
                    }
                };
                return Ok(Some((
                    Callee::Dispatch { member, witness },
                    core::mem::take(&mut callable.0),
                )));
            };
            self.record_contract_row(
                member,
                selected.row,
                crate::admission::Operation::SelectedRow {
                    block: self.current,
                    dispatch: member,
                    row: selected.row,
                    receiver: self.lowering.copied_type(&witness.0[0])?,
                    bindings: selected.bindings.clone(),
                },
            )?;
            let row = &tables.dispatch[member].rows[selected.row];
            if let Some(from) = source_receiver {
                if let Some(callee) = self.selected_receiver_adapter(
                    member,
                    &selected,
                    &mut callable,
                    arguments,
                    from,
                    node,
                )? {
                    return Ok(Some((callee, Vec::new())));
                }
                let to = row.receiver_spot.expect("a value row has a receiver");
                if from < to {
                    arguments.args[from..=to].rotate_left(1);
                } else {
                    arguments.args[to..=from].rotate_right(1);
                }
            }
            self.selected_target(
                row,
                &selected.bindings,
                &witness.0[0],
                arguments,
                dest,
                node,
            )?
        })
    }
}

fn selected_input_witnesses_bound(
    tables: &ir::Tables,
    member: usize,
    selected: &Selected,
) -> bool {
    let row = &tables.dispatch[member].rows[selected.row];
    row.input_contract.is_none_or(|entry| {
        super::thunks::input_parameters(&tables.entries[entry].predicate)
            .iter()
            .all(|id| selected.bindings.iter().any(|(bound, _)| bound == id))
    })
}

/// Canonicalize exactly the actual supplied prefix; excess arrows are results.
fn canonical_callable(
    signature: Type,
    supplied: usize,
    receiver: usize,
) -> Type {
    let mut tail = crate::value::resource::Forest(alloc::vec![signature]);
    let mut parameters = crate::value::resource::Forest::default();
    for _ in 0..supplied {
        match tail.0.pop().expect("callable tail") {
            Type::Function { parameter, result } => {
                parameters.0.push(*parameter);
                tail.0.push(*result);
            }
            other => {
                tail.0.push(other);
                unreachable!("a checked callable supplies every argument type");
            }
        }
    }
    parameters.0[..=receiver].rotate_right(1);
    let mut result = tail.0.pop().expect("actual result");
    while let Some(parameter) = parameters.0.pop() {
        result = Type::Function {
            parameter: alloc::boxed::Box::new(parameter),
            result: alloc::boxed::Box::new(result),
        };
    }
    result
}
