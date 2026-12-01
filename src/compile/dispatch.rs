//! Dispatch rows: the row a receiver selects. The compiler selects by a
//! concrete type; a backend selects by the witness with the same
//! function, so the two never disagree.
use super::admission::charge as pay;
use super::{builder::Builder, calls::Arguments};
use crate::admission::{RunBound, RunMeter};
use crate::{
    ir::{self, Type},
    mir::{self, Callee, Operand, Rvalue},
};
use alloc::{rc::Rc, vec::Vec};

/// A selected row and the row's parameters bound by the match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub row: usize,
    pub bindings: Vec<(usize, Type)>,
}
impl Drop for Selected {
    fn drop(&mut self) {
        for (_, ty) in self.bindings.drain(..) {
            drop(crate::value::resource::Forest(alloc::vec![ty]));
        }
    }
}
impl Selected {
    fn copied(&self, meter: Option<&Rc<RunMeter>>) -> super::Lowered<Self> {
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
                Some(meter) => crate::vm::admission::copy_type(ty, meter)?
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
    tables: &ir::Tables,
    member: usize,
    receiver: &Type,
    argument: Option<&Type>,
) -> Option<Selected> {
    select_with_meter(tables, member, receiver, argument, None)
        .expect("ordinary selector has no admission quota")
}
pub(super) fn select_with_meter(
    tables: &ir::Tables,
    member: usize,
    receiver: &Type,
    argument: Option<&Type>,
    meter: Option<&Rc<RunMeter>>,
) -> super::Lowered<Option<Selected>> {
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
        if matches!(row.target, ir::Implementation::Field(_)) {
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
#[allow(
    clippy::too_many_lines,
    reason = "one worklist unification with an arm per type pair"
)]
fn unify(
    pattern: &Type,
    actual: &Type,
    bindings: &mut Vec<(usize, Type)>,
    meter: Option<&Rc<RunMeter>>,
) -> super::Lowered<bool> {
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
                        Some(meter) => crate::vm::admission::types_equal(
                            bound, actual, meter,
                        )?,
                        None => bound == actual,
                    };
                    if !equal {
                        return Ok(false);
                    }
                } else {
                    pay(meter, 1, 1, 1)?;
                    let copied = match meter {
                        Some(meter) => {
                            crate::vm::admission::copy_type(actual, meter)?
                                .0
                                .pop()
                                .expect("one row binding")
                        }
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

/// The row of `member` for a value known only by its tag, the head
/// meaning of its type: the first row whose receiver is that meaning,
/// a field row winning and written members preceding derived fallbacks;
/// the row's parameters stay unbound.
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
pub fn select_by_head_with_work<E>(
    tables: &ir::Tables,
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
        if matches!(row.target, ir::Implementation::Field(_)) {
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
pub fn concrete(ty: &Type) -> bool {
    unbound(ty, &[], None)
        .expect("ordinary classifier has no admission quota")
        .is_none()
}
fn concrete_with_meter(
    ty: &Type,
    meter: Option<&Rc<RunMeter>>,
) -> super::Lowered<bool> {
    Ok(unbound(ty, &[], meter)?.is_none())
}

/// First original meaning parameter not bound by this frame's witnesses.
fn unbound(
    ty: &Type,
    hidden: &[usize],
    meter: Option<&Rc<RunMeter>>,
) -> super::Lowered<Option<usize>> {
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

impl Builder<'_, '_> {
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn selected_receiver_adapter(
        &mut self,
        member: usize,
        selected: &Selected,
        callable: &mut crate::value::resource::Forest,
        operands: (&mut Arguments, &mut crate::value::resource::Forest),
        from: usize,
        node: usize,
    ) -> super::Lowered<Option<Callee>> {
        let (arguments, parameters) = operands;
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
                let mut hidden = super::thunks::type_parameters(
                    &row.ty,
                    self.lowering.admission_meter.as_ref(),
                )?;
                if let Some(entry) = row.input_contract {
                    for id in super::thunks::input_parameters(
                        &self.tables().entries[entry].predicate,
                        self.lowering.admission_meter.as_ref(),
                    )? {
                        self.lowering.charge(
                            0,
                            0,
                            u64::try_from(hidden.len())
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        if !hidden.contains(&id) {
                            self.lowering.charge(0, 1, 1)?;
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
            if !parameters.0.is_empty() {
                self.lowering.charge(
                    0,
                    0,
                    u64::try_from(from.checked_add(1).ok_or(RunBound::Work)?)
                        .map_err(|_| RunBound::Work)?,
                )?;
                parameters.0[..=from].rotate_right(1);
            }
            Some(Callee::Value(Operand::Local(function)))
        })
    }

    fn selected_target(
        &mut self,
        row: &ir::DispatchRow,
        bindings: &[(usize, Type)],
        witness: &Type,
        operands: (&mut Arguments, &mut crate::value::resource::Forest),
        dest: usize,
        node: usize,
    ) -> super::Lowered<Option<(Callee, Vec<ir::Type>)>> {
        let (arguments, parameters) = operands;
        Ok({
            Some(match &row.target {
                ir::Implementation::Field(index) => {
                    let receiver = row.receiver_spot.unwrap_or(0);
                    let value = arguments.args.remove(receiver);
                    if !parameters.0.is_empty() {
                        self.lowering.charge(
                            0,
                            0,
                            u64::try_from(parameters.0.len() - receiver)
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        drop(crate::value::resource::Forest(alloc::vec![
                            parameters.0.remove(receiver)
                        ]));
                    }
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
    #[allow(
        clippy::too_many_lines,
        reason = "one dispatch lowering whose row cases share the spot state"
    )]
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
            let meter = self.lowering.admission_meter.as_ref().map(Rc::clone);
            let mut parameters = if let Some(meter) = &meter {
                self.copy_call_parameters(
                    &arguments.args,
                    signature.0.first(),
                    meter,
                )?
            } else {
                crate::value::resource::Forest::default()
            };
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
            let mut selected = if concrete_with_meter(
                &witness.0[0],
                self.lowering.admission_meter.as_ref(),
            )? {
                select_with_meter(
                    tables,
                    member,
                    &witness.0[0],
                    argument,
                    self.lowering.admission_meter.as_ref(),
                )?
            } else {
                None
            };
            if let Some(found) = &selected {
                if !selected_input_witnesses_bound(
                    tables,
                    member,
                    found,
                    self.lowering.admission_meter.as_ref(),
                )? {
                    selected = None;
                }
            }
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
                        if let Some(parameter) = unbound(
                            &witness.0[0],
                            &self.hidden,
                            self.lowering.admission_meter.as_ref(),
                        )? {
                            self.lowering.unbound_witness(parameter);
                        }
                        mir::Witness::Meaning(
                            witness.0.pop().expect("meaning witness"),
                        )
                    }
                };
                if let Some(meter) = &meter {
                    self.record_call_parameters(parameters, None, meter)?;
                }
                return Ok(Some((
                    Callee::Dispatch { member, witness },
                    core::mem::take(&mut callable.0),
                )));
            };
            let mut copied_bindings =
                selected.copied(self.lowering.admission_meter.as_ref())?;
            self.record_contract_row(
                member,
                selected.row,
                crate::admission::Operation::SelectedRow {
                    block: self.current,
                    dispatch: member,
                    row: selected.row,
                    receiver: self.lowering.copied_type(&witness.0[0])?,
                    bindings: core::mem::take(&mut copied_bindings.bindings),
                },
            )?;
            let row = &tables.dispatch[member].rows[selected.row];
            if let Some(from) = source_receiver {
                if let Some(callee) = self.selected_receiver_adapter(
                    member,
                    &selected,
                    &mut callable,
                    (&mut *arguments, &mut parameters),
                    from,
                    node,
                )? {
                    if let Some(meter) = &meter {
                        self.record_call_parameters(parameters, None, meter)?;
                    }
                    return Ok(Some((callee, Vec::new())));
                }
                let to = row.receiver_spot.expect("a value row has a receiver");
                if from < to {
                    arguments.args[from..=to].rotate_left(1);
                    if !parameters.0.is_empty() {
                        self.lowering.charge(
                            0,
                            0,
                            u64::try_from(to - from + 1)
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        parameters.0[from..=to].rotate_left(1);
                    }
                } else {
                    arguments.args[to..=from].rotate_right(1);
                    if !parameters.0.is_empty() {
                        self.lowering.charge(
                            0,
                            0,
                            u64::try_from(from - to + 1)
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        parameters.0[to..=from].rotate_right(1);
                    }
                }
            }
            let result = self.selected_target(
                row,
                &selected.bindings,
                &witness.0[0],
                (&mut *arguments, &mut parameters),
                dest,
                node,
            )?;
            if result.is_some() {
                if let Some(meter) = &meter {
                    self.record_call_parameters(parameters, None, meter)?;
                }
            }
            result
        })
    }
}

fn selected_input_witnesses_bound(
    tables: &ir::Tables,
    member: usize,
    selected: &Selected,
    meter: Option<&Rc<RunMeter>>,
) -> super::Lowered<bool> {
    let row = &tables.dispatch[member].rows[selected.row];
    if let Some(entry) = row.input_contract {
        for id in super::thunks::input_parameters(
            &tables.entries[entry].predicate,
            meter,
        )? {
            pay(
                meter,
                0,
                0,
                u64::try_from(selected.bindings.len())
                    .map_err(|_| RunBound::Work)?,
            )?;
            if !selected.bindings.iter().any(|(bound, _)| *bound == id) {
                return Ok(false);
            }
        }
    }
    Ok(true)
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

#[cfg(test)]
mod default_precedence_tests {
    use super::*;

    #[test]
    fn session_default_precedence_is_shared_by_both_compiler_selectors() {
        use crate::{decl::Declarations, embed::Outcome, session::Session};

        let mut session = Session::new(Declarations::new());
        let mut checks = 0;
        for entry in [
            "type Leaf: Default { n: Integer = 5 }",
            "item = Leaf 13\nb = Bool.default",
            "(item.default).n",
            "impl Leaf: Default { default = Leaf 73 }",
        ] {
            let Outcome::Done(report) = session.line(entry) else {
                panic!("no files")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            let unit = report.unit.unwrap();
            let tables = unit.tables();
            let Some((member, rows)) = tables
                .dispatch
                .iter()
                .enumerate()
                .find(|(_, member)| member.label == "default")
            else {
                continue;
            };
            let generated = rows.rows.iter().position(|row| match row.target {
                ir::Implementation::Definition { index, .. } => {
                    tables.definitions[index].derived_default
                }
                _ => false,
            });
            let Some(generated) = generated else { continue };
            let receiver = &rows.rows[generated].receiver;
            let ir::Type::Meaning { index: meaning, .. } = receiver else {
                panic!("Leaf receiver")
            };
            let expected = if entry.starts_with("impl") {
                rows.rows
                    .iter()
                    .position(|row| {
                        row.receiver == *receiver
                            && match row.target {
                                ir::Implementation::Definition {
                                    index,
                                    ..
                                } => !tables.definitions[index].derived_default,
                                _ => false,
                            }
                    })
                    .unwrap()
            } else {
                generated
            };
            assert_eq!(
                select(&tables, member, receiver, None).unwrap().row,
                expected
            );
            assert_eq!(
                select_by_head(&tables, member, *meaning).unwrap().row,
                expected
            );
            checks += 1;
        }
        assert_eq!(checks, 2, "both generated and written stages were checked");
    }
}
