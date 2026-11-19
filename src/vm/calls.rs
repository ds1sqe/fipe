//! Calls: the callee kinds, eval/apply of a function value, the casts.
use super::{
    drive::Start,
    frames::{BodyFrame, Frame},
    natives::{Ctx, Step},
    pending::Pending,
    walk::Walk,
    Fault, Flow, Machine, Return,
};
use crate::{
    compile::dispatch::Selected,
    ir, mir,
    mir::Callee,
    value::{Closure, Reason, Value},
};
use alloc::{format, rc::Rc, vec::Vec};

pub(super) const fn receiver_row(receiver: ir::Type) -> ir::DispatchRow {
    ir::DispatchRow {
        input_contract: None,
        ty: ir::Type::Unit,
        declared_arity: None,
        receiver,
        receiver_spot: Some(0),
        argument: None,
        target: ir::Implementation::Derived {
            kind: ir::Derived::Default,
            ty: ir::Type::Unit,
        },
    }
}

/// The selected adapter's receiver and operation witnesses; the caller retains
/// ownership of the protocol callable and pays before moving that final root.
pub(super) fn adapter_prefix(
    program: &mir::Program,
    adapter: &mir::ReceiverAdapter,
    row: &ir::DispatchRow,
    bindings: &[(usize, ir::Type)],
    work: &super::resource::Work,
) -> Result<crate::value::resource::Forest, Reason> {
    use crate::value::resource::Forest;
    let tables = program.tables.borrow();
    let invalid = || Reason::Host("invalid selected receiver adapter".into());
    let body = program.bodies.get(adapter.body).ok_or_else(invalid)?;
    let context = program
        .receiver_contexts
        .get(adapter.body)
        .and_then(Option::as_ref)
        .ok_or_else(invalid)?;
    work.nodes(1)?;
    work.edges(1)?;
    let mut types = Forest::default();
    let receiver = super::resource::substitute_bindings(
        &row.receiver,
        bindings,
        &tables,
        work,
    )?;
    types.0.push(receiver);
    let mut operation = Forest::default();
    if let ir::Implementation::Definition { meanings, .. } = &row.target {
        work.nodes(1)?;
        work.edges(meanings.len())?;
        for ty in meanings {
            let ty = super::resource::substitute_bindings(
                ty, bindings, &tables, work,
            )?;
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
            let ty = super::resource::substitute_bindings(
                &ir::Type::Parameter(*id),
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

/// What a native or a dispatch asks the machine to run.
#[derive(Debug)]
pub(super) enum Invoke {
    /// A function value applied to arguments, by eval/apply.
    Function(Value, Vec<Value>, Option<super::admission::InvocationShape>),
    /// A body entered with its spots and witnesses.
    Body {
        body: usize,
        args: Vec<Value>,
        meanings: Vec<ir::Type>,
        shape: Option<super::admission::InvocationShape>,
    },
    /// An unset monomorphic value member, computed into its global slot.
    Global {
        definition: usize,
        shape: Option<super::admission::InvocationShape>,
    },
    /// A supplied Host row with the exact result known by its native caller.
    Declared {
        declaration: usize,
        args: Vec<Value>,
        shape: super::admission::InvocationShape,
    },
    /// A value already in hand.
    Value(Value),
    /// A native in its own frame, answering to the one that asked.
    Native(alloc::boxed::Box<super::pending::Pending>),
}

impl Invoke {
    pub(super) fn with_shape(
        mut self,
        shape: Option<super::admission::InvocationShape>,
    ) -> Self {
        match &mut self {
            Self::Function(_, _, current)
            | Self::Body { shape: current, .. }
            | Self::Global { shape: current, .. } => *current = shape,
            Self::Value(_) | Self::Declared { .. } | Self::Native(_) => (),
        }
        self
    }
}

impl Machine {
    /// A call terminator's callee with its arguments in hand.
    #[allow(clippy::too_many_arguments)]
    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive match over callee kinds"
    )]
    pub(super) fn call(
        &mut self,
        program: &mir::Program,
        callee: &Callee,
        receiver_spot: Option<usize>,
        args: Vec<Value>,
        meanings: Vec<ir::Type>,
        result: ir::Type,
        shape: Option<super::admission::InvocationShape>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut result = crate::value::resource::Forest(alloc::vec![result]);
        let mut meanings = crate::value::resource::Forest(meanings);
        let fault = |reason| Self::fault(program, node, reason);
        match callee {
            Callee::Body(body) => {
                self.checked_meanings(
                    program,
                    *body,
                    &mut meanings,
                    shape.as_ref(),
                    0,
                    None,
                )
                .map_err(fault)?;
                BodyFrame::reserve(
                    program,
                    *body,
                    &self.resource_work().independent(),
                )
                .map_err(fault)?;
                let frame = BodyFrame::new(
                    program,
                    *body,
                    args,
                    Vec::new(),
                    core::mem::take(&mut meanings.0),
                    back,
                );
                self.frames.push(Frame::Body(frame));
                Ok(Flow::Continue)
            }
            Callee::Native(op) => self.native_shaped(
                program,
                *op,
                args,
                shape.or_else(|| {
                    Some(super::admission::InvocationShape::result_only(
                        result.0.pop().expect("result"),
                    ))
                }),
                back,
                node,
            ),
            Callee::Host(declaration) => self.host_shaped(
                program,
                *declaration,
                args,
                shape.unwrap_or_else(|| {
                    super::admission::InvocationShape::result_only(
                        result.0.pop().expect("result"),
                    )
                }),
                back,
                node,
            ),
            Callee::Derived { kind, ty } => {
                let ty = { self.substitute(program, ty).map_err(&fault)? };
                let checked = self.has_checked_context();
                let mut owned = crate::value::resource::Forest(alloc::vec![ty]);
                let projected = if checked
                    && !matches!(kind, ir::Derived::Default)
                {
                    let work = self.resource_work().independent();
                    Some(
                        super::resource::materialize(
                            &owned.0[0],
                            &[],
                            &[],
                            &program.tables.borrow(),
                            &work,
                            &mut Ok,
                        )
                        .map_err(|reason| Self::fault(program, node, reason))?,
                    )
                } else {
                    None
                };
                let walk = Walk::derived(
                    *kind,
                    args,
                    owned.0.pop().expect("derived type"),
                )
                .with_type(projected);
                let start = Start::new(
                    back,
                    node,
                    Some(result.0.pop().expect("result")),
                );
                self.start(program, Pending::Walk(walk), start)
            }
            Callee::Dispatch { member, witness } => {
                let mut types = crate::value::resource::Forest::default();
                let receiver = match witness {
                    mir::Witness::Value(operand) => {
                        let value =
                            self.operand(program, *operand).map_err(&fault)?;
                        if let mir::Operand::Local(local) = operand {
                            types.0.push(
                                self.local_type(program, *local)
                                    .map_err(&fault)?,
                            );
                        }
                        Some(value)
                    }
                    mir::Witness::Meaning(ty) => {
                        types.0.push(
                            self.substitute(program, ty).map_err(&fault)?,
                        );
                        None
                    }
                };
                let work = self.resource_work();
                let selected = super::dispatch::select_for(
                    &program.tables.borrow(),
                    &self.prelude(),
                    *member,
                    types.0.first(),
                    receiver.as_ref(),
                    &work,
                );
                self.pay(work.spent()).map_err(&fault)?;
                let selected = selected.map_err(&fault)?;
                let Some(selected) = selected else {
                    let label =
                        program.tables.borrow().dispatch[*member].label.clone();
                    return Err(fault(Reason::Message(format!(
                        "no implementation of {label} for the value"
                    ))));
                };
                self.row(
                    program,
                    *member,
                    &selected,
                    receiver_spot,
                    args,
                    result.0.pop().expect("result"),
                    meanings,
                    back,
                    node,
                )
            }
            Callee::Value(operand) => {
                let function =
                    self.operand(program, *operand).map_err(&fault)?;
                self.call_value_shaped(
                    program,
                    &function,
                    args,
                    shape.as_ref(),
                    back,
                    node,
                )
            }
        }
    }

    fn align_receiver(
        args: &mut [Value],
        source: Option<usize>,
        row: &crate::ir::DispatchRow,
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

    /// A native: its value at once, or its frame started.
    pub(super) fn native(
        &mut self,
        program: &mir::Program,
        op: usize,
        args: Vec<Value>,
        result: Option<ir::Type>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        self.native_shaped(
            program,
            op,
            args,
            result.map(super::admission::InvocationShape::result_only),
            back,
            node,
        )
    }
    pub(super) fn native_shaped(
        &mut self,
        program: &mir::Program,
        op: usize,
        args: Vec<Value>,
        shape: Option<super::admission::InvocationShape>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut args = crate::value::resource::Values(args);
        let natives = self.natives();
        // A declared row of a host's namespace is a host call.
        let Some(native) = natives
            .routed(op, &program.tables.borrow())
            .map_err(|reason| Self::fault(program, node, reason))?
        else {
            let shape = shape.expect("a host call has an actual result");
            return self.host_shaped(
                program,
                op,
                core::mem::take(&mut args.0),
                shape,
                back,
                node,
            );
        };
        self.pay_native(native, &args.0)
            .map_err(|reason| Self::fault(program, node, reason))?;
        let work = self.resource_work();
        let step = {
            let prelude = self.prelude();
            let tables = program.tables.borrow();
            let ctx = Ctx {
                program,
                tables: &tables,
                prelude: &prelude,
                natives: &natives,
                globals: &self.globals,
                result: shape
                    .as_ref()
                    .map(super::admission::InvocationShape::result),
                shape: if self.has_checked_context() {
                    shape.as_ref()
                } else {
                    None
                },
                checked: self.has_checked_context(),
                work: &work,
            };
            natives.call(op, core::mem::take(&mut args.0), &ctx)
        };
        self.pay(work.spent())
            .map_err(|reason| Self::fault(program, node, reason))?;
        match step {
            Ok(Step::Done(value)) => self.deliver(program, value, back),
            Ok(Step::Start(pending)) => {
                self.start(program, pending, Start::shaped(back, node, shape))
            }
            Ok(Step::Call(_)) => unreachable!("a native starts as a frame"),
            Ok(Step::AdmitArgument { .. }) => unreachable!(
                "argument guards start only in their private queue"
            ),
            Ok(Step::Fault(reason)) | Err(reason) => {
                Err(Self::fault(program, node, reason))
            }
        }
    }

    /// A selected row's target with the arguments in hand.
    #[allow(clippy::too_many_arguments)]
    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive match over row targets"
    )]
    pub(super) fn row(
        &mut self,
        program: &mir::Program,
        member: usize,
        selected: &Selected,
        source_receiver: Option<usize>,
        mut args: Vec<Value>,
        result: ir::Type,
        mut callable: crate::value::resource::Forest,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut result = crate::value::resource::Forest(alloc::vec![result]);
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
                let mut types = self.adapter_meanings(
                    program,
                    adapter,
                    row,
                    selected,
                    &mut callable,
                    node,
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
                return self.call_value(program, &function, args, back, node);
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
            ir::Implementation::Field(index) => {
                let mut args = crate::value::resource::Values(args);
                let shape = super::admission::InvocationShape::row(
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
            ir::Implementation::Declared(declaration) => {
                if self.has_checked_context() {
                    let work = self.resource_work().independent();
                    let shape = super::admission::InvocationShape::selected(
                        row,
                        &selected.bindings,
                        args.len(),
                        result.0.pop().expect("actual selected result"),
                        &tables,
                        &work,
                    );
                    let shape = shape
                        .map_err(|reason| Self::fault(program, node, reason))?;
                    self.native_shaped(
                        program,
                        *declaration,
                        args,
                        Some(shape),
                        back,
                        node,
                    )
                } else {
                    self.native(
                        program,
                        *declaration,
                        args,
                        Some(result.0.pop().expect("result")),
                        back,
                        node,
                    )
                }
            }
            ir::Implementation::Derived { kind, ty } => {
                let ty = self
                    .bound_types(
                        program,
                        core::slice::from_ref(ty),
                        &selected.bindings,
                    )
                    .map_err(|reason| Self::fault(program, node, reason))?
                    .pop()
                    .expect("derived type");
                let checked = self.has_checked_context();
                let mut owned = crate::value::resource::Forest(alloc::vec![ty]);
                let projected = if checked
                    && !matches!(kind, ir::Derived::Default)
                {
                    let work = self.resource_work().independent();
                    Some(
                        super::resource::materialize(
                            &owned.0[0],
                            &[],
                            &[],
                            &program.tables.borrow(),
                            &work,
                            &mut Ok,
                        )
                        .map_err(|reason| Self::fault(program, node, reason))?,
                    )
                } else {
                    None
                };
                let walk = Walk::derived(
                    *kind,
                    args,
                    owned.0.pop().expect("derived type"),
                )
                .with_type(projected);
                let start = Start::new(
                    back,
                    node,
                    Some(result.0.pop().expect("result")),
                );
                self.start(program, Pending::Walk(walk), start)
            }
            ir::Implementation::Definition { index, meanings } => {
                let mut args = crate::value::resource::Values(args);
                let shape = super::admission::InvocationShape::row(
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
                    *index,
                    core::mem::take(&mut args.0),
                    meanings,
                )
                .with_shape(shape);
                self.invoke(program, invoke, back, node)
            }
        }
    }

    fn unpack_selected_row(
        &mut self,
        program: &mir::Program,
        row: &ir::DispatchRow,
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
        shape: Option<super::admission::InvocationShape>,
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

    fn bound_types(
        &mut self,
        program: &mir::Program,
        types: &[ir::Type],
        bindings: &[(usize, ir::Type)],
    ) -> Result<Vec<ir::Type>, Reason> {
        let work = self.resource_work();
        let mut copied = crate::value::resource::Forest::default();
        let result = (|| {
            let tables = program.tables.borrow();
            for ty in types {
                let ty = super::resource::substitute_bindings(
                    ty, bindings, &tables, &work,
                )?;
                copied.0.push(ty);
            }
            Ok::<_, Reason>(())
        })();
        self.pay(work.spent())?;
        result?;
        Ok(core::mem::take(&mut copied.0))
    }

    /// Peel only at full invocation; retain every temporary on failure.
    fn project_protocol_result(
        &mut self,
        meanings: &mut crate::value::resource::Forest,
        result: &mir::ReceiverResult,
    ) -> Result<(), Reason> {
        let work = self.resource_work();
        let projected = peel_protocol_result(meanings, result, &work);
        self.pay(work.spent())?;
        let mut tail = projected?;
        meanings.0[result.meaning] = tail.0.pop().expect("protocol result");
        Ok(())
    }

    fn adapter_meanings(
        &mut self,
        program: &mir::Program,
        adapter: &mir::ReceiverAdapter,
        row: &ir::DispatchRow,
        selected: &Selected,
        callable: &mut crate::value::resource::Forest,
        node: usize,
    ) -> Result<crate::value::resource::Forest, Fault> {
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

    fn call_meanings(
        &mut self,
        program: &mir::Program,
        closure: &Closure,
        node: usize,
        guarded_partial: bool,
    ) -> Result<crate::value::resource::Forest, Fault> {
        let callable = program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
            .and_then(|context| context.protocol_result.as_ref())
            .map(|result| result.meaning);
        let mut meanings = crate::value::resource::Forest::default();
        let prefix = program.bodies[closure.body].hidden.len();
        for (position, ty) in closure.meanings.iter().enumerate() {
            if position >= prefix && !self.admission_shapes.is_empty() {
                let work = self.resource_work().independent();
                let mut copied = super::resource::materialize(
                    ty,
                    &[],
                    &[],
                    &program.tables.borrow(),
                    &work,
                    &mut Ok,
                )
                .map_err(|reason| Self::fault(program, node, reason))?;
                meanings.0.append(&mut copied.0);
            } else if callable == Some(position) || guarded_partial {
                let work = self.resource_work();
                let copied = {
                    let tables = program.tables.borrow();
                    super::resource::materialize(
                        ty,
                        &[],
                        &[],
                        &tables,
                        &work,
                        &mut Ok,
                    )
                };
                self.pay(work.spent())
                    .map_err(|reason| Self::fault(program, node, reason))?;
                let mut copied = copied
                    .map_err(|reason| Self::fault(program, node, reason))?;
                meanings.0.push(copied.0.pop().expect("callable witness"));
            } else {
                meanings.0.extend(
                    self.bound_types(program, core::slice::from_ref(ty), &[])
                        .map_err(|reason| Self::fault(program, node, reason))?,
                );
            }
        }
        Ok(meanings)
    }

    pub(super) fn admit_receiver_only(
        &mut self,
        program: &mir::Program,
        context: &mir::ReceiverContext,
        meanings: &[ir::Type],
        spots: &mut [Value],
        node: usize,
    ) -> Result<bool, Fault> {
        let mut expected = crate::value::resource::Forest(
            self.bound_types(
                program,
                core::slice::from_ref(&meanings[context.receiver_meaning]),
                &[],
            )
            .map_err(|reason| Self::fault(program, node, reason))?,
        );
        let mut row = receiver_row(expected.0.pop().expect("receiver witness"));
        let work = self.resource_work();
        let admitted = super::dispatch::unpack(
            spots,
            0,
            &row,
            &[],
            (
                context.comparison == mir::ReceiverComparison::Eq,
                context.comparison == mir::ReceiverComparison::Cmp,
            ),
            &program.tables.borrow(),
            &work,
        );
        expected
            .0
            .push(core::mem::replace(&mut row.receiver, ir::Type::Unit));
        self.pay(work.spent())
            .map_err(|reason| Self::fault(program, node, reason))?;
        admitted.map_err(|reason| Self::fault(program, node, reason))
    }

    fn admit_call_receiver(
        &mut self,
        program: &mir::Program,
        context: &mir::ReceiverContext,
        meanings: &mut crate::value::resource::Forest,
        spots: &mut [Value],
        back: Return,
        node: usize,
    ) -> Result<Option<Flow>, Fault> {
        if !self.admit_receiver_only(
            program,
            context,
            &meanings.0,
            spots,
            node,
        )? {
            return self
                .deliver(program, self.prelude().bool(false), back)
                .map(Some);
        }
        if let Some(result) = &context.protocol_result {
            self.project_protocol_result(meanings, result)
                .map_err(|reason| Self::fault(program, node, reason))?;
        }
        Ok(None)
    }

    fn prepay_partial_slots(
        &mut self,
        closure: &Closure,
        extra: usize,
    ) -> Result<(), Reason> {
        if closure.guards.is_empty() {
            return Ok(());
        }
        let work = self.resource_work();
        let paid = (|| {
            work.pay(1)?;
            work.pay(
                u64::try_from(closure.captures.len()).unwrap_or(u64::MAX),
            )?;
            work.pay(
                u64::try_from(closure.filled.len().saturating_add(extra))
                    .unwrap_or(u64::MAX),
            )
        })();
        self.pay(work.spent())?;
        paid
    }

    fn partial_call(
        &mut self,
        program: &mir::Program,
        closure: &Rc<Closure>,
        args: Vec<Value>,
        mut meanings: crate::value::resource::Forest,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut args = crate::value::resource::Values(args);
        self.prepay_partial_slots(closure, args.0.len())
            .map_err(|reason| Self::fault(program, node, reason))?;
        let mut filled = crate::value::resource::Values(closure.filled.clone());
        filled.0.append(&mut args.0);
        if let Some(context) = program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
        {
            if context.input_contract.is_some_and(|entry| {
                closure.guards.iter().any(|guard| {
                    guard.entry == entry
                        && guard.spot >= closure.filled.len()
                        && guard.spot < filled.0.len()
                })
            }) && !self.admit_receiver_only(
                program,
                context,
                &meanings.0,
                &mut filled.0,
                node,
            )? {
                return self.deliver(program, self.prelude().bool(false), back);
            }
        }
        // Keep copied meanings owned until every fallible guard copy succeeds.
        let work = self.resource_work();
        let copied = super::resource::copy_guards(
            &closure.guards,
            &program.tables.borrow(),
            &work,
        );
        self.pay(work.spent())
            .map_err(|reason| Self::fault(program, node, reason))?;
        let guards =
            copied.map_err(|reason| Self::fault(program, node, reason))?;
        let input = program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract);
        let guarded = self
            .guard_jobs(closure, |guard| {
                (input == Some(guard.entry)
                    && guard.spot >= closure.filled.len()
                    && guard.spot < filled.0.len())
                .then_some(guard.spot)
            })
            .map_err(|reason| Self::fault(program, node, reason))?;
        let partial = Value::Function(Rc::new(Closure {
            body: closure.body,
            captures: closure.captures.clone(),
            meanings: core::mem::take(&mut meanings.0),
            filled: core::mem::take(&mut filled.0),
            guards,
        }));
        if !guarded.is_empty() {
            let Value::Function(partial) = partial else {
                unreachable!()
            };
            let pending = super::pending::Arguments::partial(partial, guarded)
                .map_err(|reason| Self::fault(program, node, reason))?;
            super::frames::NativeFrame::reserve(
                &self.resource_work().independent(),
            )
            .map_err(|reason| Self::fault(program, node, reason))?;
            self.frames.push(Frame::Native(super::frames::NativeFrame {
                node,
                pending: Pending::Arguments(pending),
                back,
                result: None,
            }));
            return Ok(Flow::Continue);
        }
        self.deliver(program, partial, back)
    }

    /// Eval/apply: fewer arguments than the closure still needs fill it
    /// into a new closure; equal enter its body; more enter with the
    /// first and apply the rest to the result.
    pub(super) fn call_value(
        &mut self,
        program: &mir::Program,
        function: &Value,
        args: Vec<Value>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        self.call_value_shaped(program, function, args, None, back, node)
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one closure application from arity check to entry"
    )]
    pub(super) fn call_value_shaped(
        &mut self,
        program: &mir::Program,
        function: &Value,
        args: Vec<Value>,
        shape: Option<&super::admission::InvocationShape>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut args = crate::value::resource::Values(args);
        let Value::Function(closure) = function else {
            unreachable!("a function value, not {function:?}")
        };
        let arity = program.bodies[closure.body].arity;
        let remaining = arity - closure.filled.len();
        let mut meanings = self.call_meanings(
            program,
            closure,
            node,
            args.0.len() < remaining && !closure.guards.is_empty(),
        )?;
        self.checked_meanings(
            program,
            closure.body,
            &mut meanings,
            shape,
            closure.filled.len(),
            None,
        )
        .map_err(|reason| Self::fault(program, node, reason))?;
        if args.0.len() < remaining {
            return self.partial_call(
                program,
                closure,
                core::mem::take(&mut args.0),
                meanings,
                back,
                node,
            );
        }
        let work = self.resource_work().independent();
        BodyFrame::reserve(program, closure.body, &work)
            .map_err(|reason| Self::fault(program, node, reason))?;
        for count in [
            args.0.len() - remaining,
            closure.filled.len(),
            arity,
            closure.captures.len(),
        ] {
            work.edges(count)
                .and_then(|()| {
                    work.proof(
                        u64::try_from(count).map_err(|_| Reason::Budget)?,
                    )
                })
                .map_err(|reason| Self::fault(program, node, reason))?;
        }
        let mut rest =
            crate::value::resource::Values(args.0.split_off(remaining));
        let mut spots = crate::value::resource::Values(closure.filled.clone());
        spots.0.append(&mut args.0);
        if let Some(context) = program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
        {
            if let Some(flow) = self.admit_call_receiver(
                program,
                context,
                &mut meanings,
                &mut spots.0,
                back,
                node,
            )? {
                return Ok(flow);
            }
        }
        // A guard past the body's parameters tests the function it
        // returns, at the spot that function takes.
        let beyond = self
            .guard_jobs(closure, |guard| {
                (guard.spot >= arity).then(|| guard.spot - arity)
            })
            .map_err(|reason| Self::fault(program, node, reason))?;
        let back = if rest.0.is_empty() && beyond.is_empty() {
            back
        } else {
            super::frames::NativeFrame::reserve(
                &self.resource_work().independent(),
            )
            .map_err(|reason| Self::fault(program, node, reason))?;
            let remaining_shape = if let Some(shape) = shape {
                Some(
                    shape
                        .remainder(remaining, &program.tables.borrow(), &work)
                        .map_err(|reason| Self::fault(program, node, reason))?,
                )
            } else {
                None
            };
            self.frames.push(Frame::Native(super::frames::NativeFrame {
                node,
                pending: Pending::Apply {
                    rest: (!rest.0.is_empty())
                        .then(|| core::mem::take(&mut rest.0)),
                    guards: beyond,
                },
                back,
                result: remaining_shape,
            }));
            Return::Resume
        };
        let input = program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract);
        let guarded = self
            .guard_jobs(closure, |guard| {
                ((input != Some(guard.entry)
                    || guard.spot >= closure.filled.len())
                    && guard.spot < spots.0.len())
                .then_some(guard.spot)
            })
            .map_err(|reason| Self::fault(program, node, reason))?;
        if !guarded.is_empty() {
            work.edges(spots.0.len())
                .and_then(|()| {
                    work.proof(
                        u64::try_from(spots.0.len())
                            .map_err(|_| Reason::Budget)?,
                    )
                })
                .map_err(|reason| Self::fault(program, node, reason))?;
        }
        if !guarded.is_empty() {
            super::frames::NativeFrame::reserve(
                &self.resource_work().independent(),
            )
            .map_err(|reason| Self::fault(program, node, reason))?;
        }
        let pending = (!guarded.is_empty())
            .then(|| super::pending::Arguments::new(spots.0.clone(), guarded));
        let frame = BodyFrame::new(
            program,
            closure.body,
            core::mem::take(&mut spots.0),
            closure.captures.clone(),
            core::mem::take(&mut meanings.0),
            back,
        );
        self.frames.push(Frame::Body(frame));
        if let Some(pending) = pending {
            self.frames.push(Frame::Native(super::frames::NativeFrame {
                node,
                pending: Pending::Arguments(pending),
                back: Return::Arguments {
                    body: closure.body,
                    arity,
                    node,
                },
                result: None,
            }));
        }
        Ok(Flow::Continue)
    }
}

/// How a definition row runs: its body with the arguments, or its
/// stored value applied to them (a member written as a value).
pub(super) fn definition_invoke(
    program: &mir::Program,
    globals: &[Option<Value>],
    index: usize,
    args: Vec<Value>,
    meanings: Vec<ir::Type>,
) -> Invoke {
    let mut meanings = crate::value::resource::Forest(meanings);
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

/// Move the stored caller callable to its protocol result without publishing it.
/// The runtime pays before installing the returned root; graph callers use scratch.
pub(super) fn peel_protocol_result(
    meanings: &mut crate::value::resource::Forest,
    result: &mir::ReceiverResult,
    work: &super::resource::Work,
) -> Result<crate::value::resource::Forest, Reason> {
    work.allocation(2, 1, 0)?;
    let source = meanings
        .0
        .get_mut(result.meaning)
        .ok_or_else(|| Reason::Host("missing method callable".into()))?;
    let mut tail =
        crate::value::resource::Forest(alloc::vec![core::mem::replace(
            source,
            ir::Type::Unit
        )]);
    let mut discarded = crate::value::resource::Forest::default();
    for _ in 0..result.arity {
        work.pay(2)?;
        work.edges(1)?;
        match core::mem::replace(&mut tail.0[0], ir::Type::Unit) {
            ir::Type::Function { parameter, result } => {
                discarded.0.push(*parameter);
                tail.0[0] = *result;
            }
            other => {
                tail.0[0] = other;
                return Err(Reason::Host(
                    "the method callable is not known".into(),
                ));
            }
        }
    }
    Ok(tail)
}
