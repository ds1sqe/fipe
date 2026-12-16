//! Dispatch selection, receiver adapters and selected row targets.
use super::{Fault, Flow, Invoke, Machine, Return};
use crate::{
    hir, mir,
    mir::dispatch::Selected,
    value::{typework, Closure, Reason, Value},
};
use alloc::{format, rc::Rc, vec::Vec};

/// The selected adapter's receiver and operation witnesses; the caller retains
/// ownership of the protocol callable and pays before moving that final root.
pub fn adapter_prefix(
    program: &mir::Program,
    adapter: &mir::ReceiverAdapter,
    row: &hir::DispatchRow,
    bindings: &[(usize, hir::Type)],
    work: &typework::Work,
) -> Result<crate::hir::owned::Forest, Reason> {
    use crate::hir::owned::Forest;
    let tables = program.tables.borrow();
    let invalid = || Reason::Defect("invalid selected receiver adapter".into());
    let body = program.bodies.get(adapter.body).ok_or_else(invalid)?;
    let context = program
        .receiver_contexts
        .get(adapter.body)
        .and_then(Option::as_ref)
        .ok_or_else(invalid)?;
    work.nodes(1)?;
    work.edges(1)?;
    let mut types = Forest::default();
    let receiver =
        typework::substitute_bindings(&row.receiver, bindings, &tables, work)?;
    types.0.push(receiver);
    let mut operation = Forest::default();
    if let hir::Implementation::Definition { meanings, .. } = &row.target {
        work.nodes(1)?;
        work.edges(meanings.len())?;
        for ty in meanings {
            let ty =
                typework::substitute_bindings(ty, bindings, &tables, work)?;
            operation.0.push(ty);
        }
    } else {
        let end = context
            .protocol_result
            .as_ref()
            .map_or(body.hidden.len(), |result| result.meaning);
        let hidden = body.hidden.get(1..end).ok_or_else(invalid)?;
        for id in &context.input_parameters {
            work.pay(u64::try_from(bindings.len()).unwrap_or(u64::MAX))?;
            if !bindings.iter().any(|(bound, _)| bound == id) {
                return Err(Reason::Host("missing predicate witness".into()));
            }
        }
        work.pay(u64::try_from(hidden.len()).unwrap_or(u64::MAX))?;
        work.nodes(1)?;
        work.edges(hidden.len())?;
        for id in hidden {
            let ty = typework::substitute_bindings(
                &hir::Type::Parameter(*id),
                bindings,
                &tables,
                work,
            )?;
            operation.0.push(ty);
        }
    }
    work.pay(u64::try_from(operation.0.len()).unwrap_or(u64::MAX))?;
    types.0.append(&mut operation.0);
    Ok(types)
}

impl Machine {
    pub(super) fn dispatched(
        &mut self,
        program: &mir::Program,
        (member, witness, receiver_spot): (usize, &mir::Witness, Option<usize>),
        args: Vec<Value>,
        meanings: crate::hir::owned::Forest,
        result: &mut crate::hir::owned::Forest,
        (back, node): (Return, usize),
    ) -> Result<Flow, Fault> {
        let fault = |reason| Self::fault(program, node, reason);
        let mut types = crate::hir::owned::Forest::default();
        let receiver = match witness {
            mir::Witness::Value(operand) => {
                let value = self.operand(program, *operand).map_err(&fault)?;
                if let mir::Operand::Local(local) = operand {
                    types.0.push(
                        self.local_type(program, *local).map_err(&fault)?,
                    );
                }
                Some(value)
            }
            mir::Witness::Meaning(ty) => {
                types.0.push(self.substitute(program, ty).map_err(&fault)?);
                None
            }
        };
        let work = self.resource_work();
        let selected = super::dispatch::select_for(
            &program.tables.borrow(),
            &self.prelude(),
            member,
            types.0.first(),
            receiver.as_ref(),
            &work,
        );
        self.pay(work.spent()).map_err(&fault)?;
        let selected = selected.map_err(&fault)?;
        let Some(selected) = selected else {
            let label = program.tables.borrow().dispatch[member].label.clone();
            return Err(fault(Reason::Message(format!(
                "no implementation of {label} for the value"
            ))));
        };
        self.row(
            program,
            member,
            &selected,
            receiver_spot,
            args,
            result.0.pop().expect("result"),
            meanings,
            back,
            node,
        )
    }

    fn align_receiver(
        args: &mut [Value],
        source: Option<usize>,
        row: &crate::hir::DispatchRow,
    ) {
        if let Some(from) = source {
            let to = row.receiver_spot.expect("a value row has a receiver");
            if from < to {
                args[from..=to].rotate_left(1);
            } else {
                args[to..=from].rotate_right(1);
            }
        }
    }

    /// A selected row's target with the arguments in hand.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::vm) fn row(
        &mut self,
        program: &mir::Program,
        member: usize,
        selected: &Selected,
        source_receiver: Option<usize>,
        mut args: Vec<Value>,
        result: hir::Type,
        mut callable: crate::hir::owned::Forest,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut result = crate::hir::owned::Forest(alloc::vec![result]);
        let eq = self.natives().members.eq == Some(member);
        let cmp = self.natives().members.cmp == Some(member);
        let tables = program.tables.borrow();
        let row = &tables.dispatch[member].rows[selected.row];
        if let Some(from) = source_receiver {
            if let Some(adapter) =
                program.receiver_adapters.iter().find(|adapter| {
                    adapter.member == member && adapter.row == selected.row
                })
            {
                return self.adapter_call(
                    program,
                    (adapter, row, selected),
                    &mut callable,
                    (args, from),
                    back,
                    node,
                );
            }
        }
        Self::align_receiver(&mut args, source_receiver, row);
        let receiver_spot = row.receiver_spot;
        let unpacked = self.unpack_selected_row(
            program,
            row,
            selected,
            &mut args,
            (eq, cmp),
            node,
        )?;
        if !unpacked {
            return self.deliver(program, self.prelude().bool(false), back);
        }
        match &row.target {
            hir::Implementation::Field(index) => {
                let mut args = crate::value::resource::Values(args);
                let shape = super::shape::InvocationShape::row(
                    (member, selected.row),
                    (row, &selected.bindings),
                    args.0.len(),
                    Some(&result.0[0]),
                    self.has_checked_context(),
                    &program.tables.borrow(),
                    &self.resource_work().independent(),
                )
                .map_err(|reason| Self::fault(program, node, reason))?;
                self.field_call(
                    program,
                    (*index, receiver_spot.unwrap_or(0)),
                    core::mem::take(&mut args.0),
                    shape,
                    back,
                    node,
                )
            }
            hir::Implementation::Declared(declaration) => self.declared_call(
                program,
                (row, selected, &tables),
                *declaration,
                args,
                &mut result,
                (back, node),
            ),
            hir::Implementation::Derived { kind, ty } => {
                let ty = self
                    .bound_types(
                        program,
                        core::slice::from_ref(ty),
                        &selected.bindings,
                    )
                    .map_err(|reason| Self::fault(program, node, reason))?
                    .pop()
                    .expect("derived type");
                self.derived(
                    program,
                    *kind,
                    ty,
                    args,
                    &mut result,
                    (back, node),
                )
            }
            hir::Implementation::Definition { index, meanings } => self
                .definition_call(
                    program,
                    (member, row, selected),
                    (*index, meanings),
                    args,
                    &result,
                    (back, node),
                ),
        }
    }

    fn adapter_call(
        &mut self,
        program: &mir::Program,
        (adapter, row, selected): (
            &mir::ReceiverAdapter,
            &hir::DispatchRow,
            &Selected,
        ),
        callable: &mut crate::hir::owned::Forest,
        (mut args, from): (Vec<Value>, usize),
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut types = self.adapter_meanings(
            program, adapter, row, selected, callable, node,
        )?;
        args[..=from].rotate_right(1);
        let function = self
            .receiver_closure(
                program,
                Closure {
                    body: adapter.body,
                    captures: Vec::new(),
                    meanings: core::mem::take(&mut types.0),
                    filled: Vec::new(),
                    guards: Vec::new(),
                },
            )
            .map_err(|reason| Self::fault(program, node, reason))?;
        self.call_value(program, &function, args, back, node)
    }

    fn declared_call(
        &mut self,
        program: &mir::Program,
        (row, selected, tables): (&hir::DispatchRow, &Selected, &hir::Tables),
        declaration: usize,
        args: Vec<Value>,
        result: &mut crate::hir::owned::Forest,
        (back, node): (Return, usize),
    ) -> Result<Flow, Fault> {
        if self.has_checked_context() {
            let work = self.resource_work().independent();
            let shape = super::shape::InvocationShape::selected(
                row,
                &selected.bindings,
                args.len(),
                result.0.pop().expect("actual selected result"),
                tables,
                &work,
            );
            let shape =
                shape.map_err(|reason| Self::fault(program, node, reason))?;
            self.native_shaped(
                program,
                declaration,
                args,
                Some(shape),
                back,
                node,
            )
        } else {
            self.native(
                program,
                declaration,
                args,
                Some(result.0.pop().expect("result")),
                back,
                node,
            )
        }
    }

    fn definition_call(
        &mut self,
        program: &mir::Program,
        (member, row, selected): (usize, &hir::DispatchRow, &Selected),
        (index, meanings): (usize, &[hir::Type]),
        args: Vec<Value>,
        result: &crate::hir::owned::Forest,
        (back, node): (Return, usize),
    ) -> Result<Flow, Fault> {
        let mut args = crate::value::resource::Values(args);
        let shape = super::shape::InvocationShape::row(
            (member, selected.row),
            (row, &selected.bindings),
            args.0.len(),
            Some(&result.0[0]),
            self.has_checked_context(),
            &program.tables.borrow(),
            &self.resource_work().independent(),
        )
        .map_err(|reason| Self::fault(program, node, reason))?;
        let meanings = self
            .bound_types(program, meanings, &selected.bindings)
            .map_err(|reason| Self::fault(program, node, reason))?;
        let invoke = definition_invoke(
            program,
            &self.globals,
            index,
            core::mem::take(&mut args.0),
            meanings,
        )
        .with_shape(shape);
        self.invoke(program, invoke, back, node)
    }

    fn unpack_selected_row(
        &mut self,
        program: &mir::Program,
        row: &hir::DispatchRow,
        selected: &Selected,
        args: &mut [Value],
        comparisons: (bool, bool),
        node: usize,
    ) -> Result<bool, Fault> {
        let work = self.resource_work();
        let unpacked = super::dispatch::unpack(
            args,
            row.receiver_spot.unwrap_or(0),
            row,
            &selected.bindings,
            comparisons,
            &program.tables.borrow(),
            &work,
        );
        self.pay(work.spent())
            .map_err(|reason| Self::fault(program, node, reason))?;
        unpacked.map_err(|reason| Self::fault(program, node, reason))
    }

    fn field_call(
        &mut self,
        program: &mir::Program,
        field: (usize, usize),
        args: Vec<Value>,
        shape: Option<super::shape::InvocationShape>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let (index, receiver_spot) = field;
        let mut args = crate::value::resource::Values(args);
        let shape = shape
            .map(|shape| {
                shape.without_parameter(
                    receiver_spot,
                    &self.resource_work().independent(),
                )
            })
            .transpose()
            .map_err(|reason| Self::fault(program, node, reason))?;
        let receiver = args.0.remove(receiver_spot);
        let result = {
            let value = super::step::field(&receiver, index);
            if args.0.is_empty() {
                self.deliver(program, value, back)
            } else {
                self.call_value_shaped(
                    program,
                    &value,
                    core::mem::take(&mut args.0),
                    shape.as_ref(),
                    back,
                    node,
                )
            }
        };
        crate::value::resource::Values::drain(receiver);
        result
    }

    fn adapter_meanings(
        &mut self,
        program: &mir::Program,
        adapter: &mir::ReceiverAdapter,
        row: &hir::DispatchRow,
        selected: &Selected,
        callable: &mut crate::hir::owned::Forest,
        node: usize,
    ) -> Result<crate::hir::owned::Forest, Fault> {
        let work = self.resource_work();
        let result =
            adapter_prefix(program, adapter, row, &selected.bindings, &work);
        self.pay(work.spent())
            .map_err(|reason| Self::fault(program, node, reason))?;
        let mut types =
            result.map_err(|reason| Self::fault(program, node, reason))?;
        if program.receiver_contexts[adapter.body]
            .as_ref()
            .expect("adapter context")
            .protocol_result
            .is_some()
        {
            self.pay(1)
                .map_err(|reason| Self::fault(program, node, reason))?;
            types.0.push(
                callable.0.pop().expect(
                    "a dispatched Declared call has its checked callable",
                ),
            );
        }
        Ok(types)
    }
}

/// How a definition row runs: its body with the arguments, or its
/// stored value applied to them (a member written as a value).
pub(in crate::vm) fn definition_invoke(
    program: &mir::Program,
    globals: &[Option<Value>],
    index: usize,
    args: Vec<Value>,
    meanings: Vec<hir::Type>,
) -> Invoke {
    let mut meanings = crate::hir::owned::Forest(meanings);
    if let Some(body) = program.definitions[index] {
        if args.len() != program.bodies[body].arity {
            return Invoke::Function(
                Value::Function(Rc::new(Closure {
                    body,
                    captures: Vec::new(),
                    meanings: core::mem::take(&mut meanings.0),
                    filled: Vec::new(),
                    guards: Vec::new(),
                })),
                args,
                None,
            );
        }
        return Invoke::Body {
            body,
            args,
            meanings: core::mem::take(&mut meanings.0),
            shape: None,
        };
    }
    // Generic values need each use's witnesses; monomorphic ones share
    // the same global slot as a statically selected read.
    if let (Some(None) | None, Some(body)) =
        (globals.get(index), program.globals[index])
    {
        if args.is_empty() {
            let tables = program.tables.borrow();
            let definition = &tables.definitions[index];
            if definition.parameters.is_empty() && definition.hidden.is_empty()
            {
                return Invoke::Global {
                    definition: index,
                    shape: None,
                };
            }
            return Invoke::Body {
                body,
                args,
                meanings: core::mem::take(&mut meanings.0),
                shape: None,
            };
        }
    }
    let value =
        globals.get(index).cloned().flatten().unwrap_or_else(|| {
            panic!("definition {index} has a body or a value")
        });
    if args.is_empty() {
        Invoke::Value(value)
    } else {
        Invoke::Function(value, args, None)
    }
}
