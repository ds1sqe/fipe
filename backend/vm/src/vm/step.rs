//! One step: a statement or the terminator of the top body frame, or
//! one move of the top native frame.
use super::{
    frames::{BodyFrame, Frame, NativeFrame},
    pending::Pending,
    Fault, Flow, Input, Machine, Return,
};
use crate::{
    hir, mir,
    mir::{Operand, Statement, Terminator},
    value::{typework, Reason, Value},
};
use alloc::{rc::Rc, vec::Vec};

#[must_use]
pub fn switch_key(value: &Value) -> Option<usize> {
    match value {
        Value::Record(record) => Some(record.constructor),
        Value::Packed(packed) => Some(match packed.source_type() {
            hir::Type::Meaning { index, .. } => *index,
            _ => usize::MAX,
        }),
        Value::Int(number) => {
            Some(usize::try_from(*number).unwrap_or(usize::MAX))
        }
        _ => None,
    }
}

impl Machine {
    /// One step of the top frame.
    #[doc(hidden)]
    pub fn step(&mut self, program: &mir::Program) -> Result<Flow, Fault> {
        // For tests only (`scripts/ci.sh features`): each step runs on a copy
        // while the machine it was taken of still holds every value.
        #[cfg(fipe_copy_each_step)]
        let _before = {
            let copy = self.copy();
            core::mem::replace(self, copy)
        };
        match self.frames.last() {
            Some(Frame::Body(_)) => self.step_body(program),
            Some(Frame::Native(_)) => self.resume(program, None),
            None => unreachable!("a run has a frame"),
        }
    }

    pub(super) fn top(&mut self) -> &mut BodyFrame {
        match self.frames.last_mut() {
            Some(Frame::Body(frame)) => frame,
            _ => unreachable!("a body frame is on top"),
        }
    }

    fn step_body(&mut self, program: &mir::Program) -> Result<Flow, Fault> {
        let frame = self.top();
        let body = &program.bodies[frame.body];
        let block = &body.blocks[frame.block];
        let index = frame.statement;
        // A global no line stored runs its body first; the step then
        // runs again with the value in place.
        let node = block.nodes[index];
        let work = self.resource_work().independent();
        work.proof(1)
            .map_err(|reason| Self::fault(program, node, reason))?;
        let mut visit = |operand: &Operand| {
            work.proof(1)?;
            Ok(match operand {
                Operand::Global(definition)
                    if self.globals[*definition].is_none() =>
                {
                    Some(*definition)
                }
                _ => None,
            })
        };
        let definition = match block.statements.get(index) {
            Some(statement) => {
                super::globals::in_statement(statement, &mut visit)
            }
            None => {
                super::globals::in_terminator(&block.terminator, &mut visit)
            }
        }
        .map_err(|reason| Self::fault(program, node, reason))?;
        if let Some(definition) = definition {
            // A global only its own line stores, read before that line
            // ran to its end: an impl member used above it, or a session
            // line after one that ended early at a failed binding.
            let body = program.globals[definition].ok_or_else(|| {
                Self::fault(program, node, unset(program, definition))
            })?;
            BodyFrame::reserve(program, body, &work)
                .map_err(|reason| Self::fault(program, node, reason))?;
            let mut meanings = crate::hir::owned::Forest::default();
            self.checked_meanings(program, body, &mut meanings, None, 0, None)
                .map_err(|reason| Self::fault(program, node, reason))?;
            let frame = BodyFrame::new(
                program,
                body,
                Vec::new(),
                Vec::new(),
                core::mem::take(&mut meanings.0),
                Return::Store(definition),
            );
            self.frames.push(Frame::Body(frame));
            return Ok(Flow::Continue);
        }
        let frame = self.top();
        let body = &program.bodies[frame.body];
        let block = &body.blocks[frame.block];
        if index < block.statements.len() {
            let node = block.nodes[index];
            frame.statement += 1;
            if let Statement::Charge(nodes) = &block.statements[index] {
                return self.pay_nodes(program, nodes).map(|()| Flow::Continue);
            }
            return self
                .statement(program, &block.statements[index], node)
                .map_err(|reason| Self::fault(program, node, reason));
        }
        let node = *block.nodes.last().expect("a terminator's node");
        self.terminator(program, &block.terminator, node)
    }

    /// A statement of the top body frame; `Ok(Continue)` unless it
    /// started a native frame.
    fn statement(
        &mut self,
        program: &mir::Program,
        statement: &Statement,
        node: usize,
    ) -> Result<Flow, Reason> {
        match statement {
            Statement::Charge(_) => unreachable!("paid by the step"),
            Statement::Assign(dest, rvalue) => {
                return self.assign(program, *dest, rvalue, node);
            }
            Statement::Store { definition, value } => {
                let value = self.operand(program, *value)?;
                self.store_global(*definition, value);
            }
            Statement::Enter {
                entry,
                value: operand,
            } => {
                let value = self.operand(program, *operand)?;
                // A function value is not tested; its calls are.
                if let (Value::Function(closure), Operand::Local(local)) =
                    (&value, operand)
                {
                    let guarded = {
                        let tables = program.tables.borrow();
                        let predicate = &tables.entries[*entry].predicate;
                        matches!(predicate, hir::Predicate::Function { .. })
                            .then(|| {
                                self.guard(program, closure, *entry, predicate)
                            })
                    };
                    if let Some(guarded) = guarded {
                        let guarded = guarded?;
                        self.top().set_local(*local, guarded);
                        return Ok(Flow::Continue);
                    }
                }
                return self.enter(program, *entry, value, node);
            }
            Statement::Push { key, value } => {
                let value = self.operand(program, *value)?;
                let work = self.resource_work().independent();
                let checked = self.has_checked_context();
                if let Err(reason) = work.allocation(
                    1,
                    if checked { 5 } else { 1 },
                    if checked { 4 } else { 1 },
                ) {
                    crate::value::resource::Values::drain(value);
                    return Err(reason);
                }
                let origin = if checked {
                    Some((self.frames.len() - 1, self.top().body, node))
                } else {
                    None
                };
                self.environment.push(super::EnvironmentEntry {
                    key: *key,
                    value,
                    origin,
                });
            }
            Statement::Pop => {
                if let Some(entry) = self.environment.pop() {
                    crate::value::resource::Values::drain(entry.value);
                }
            }
            Statement::Line(value) => {
                let value = self.operand(program, *value)?;
                // The line the owed input applies to gets the result
                // then, not the function, so a stop between sees neither.
                let owed = matches!(&self.input,
                    Some(Input::Owed { line, .. }) if *line == node);
                if !owed {
                    self.lines.push((node, value));
                }
            }
        }
        Ok(Flow::Continue)
    }

    /// Read an operand in the top body frame.
    #[doc(hidden)]
    pub fn operand(
        &mut self,
        program: &mir::Program,
        operand: Operand,
    ) -> Result<Value, Reason> {
        if let Operand::Hidden(index) = operand {
            let mut work = self.resource_work();
            let result = {
                let Some(Frame::Body(frame)) = self.frames.last() else {
                    unreachable!("body frame")
                };
                let tables = program.tables.borrow();
                if !work.charges_resources(&tables) && !work.is_bounded() {
                    return Ok(Value::Meaning(Rc::new(
                        crate::hir::owned::Meaning::new(
                            frame.meanings[index].clone(),
                        ),
                    )));
                }
                if !work.charges_resources(&tables) {
                    work = work.independent();
                }
                typework::materialize(
                    &frame.meanings[index],
                    &[],
                    &[],
                    &tables,
                    &work,
                    &mut Ok,
                )
            };
            self.pay(work.spent())?;
            let mut copied = result?;
            return Ok(Value::Meaning(Rc::new(
                crate::hir::owned::Meaning::new(
                    copied.0.pop().expect("hidden meaning"),
                ),
            )));
        }
        let Some(Frame::Body(frame)) = self.frames.last() else {
            unreachable!("body frame")
        };
        Ok(match operand {
            Operand::Local(index) => frame.locals[index].clone(),
            Operand::Const(index) => program.constants[index].clone(),
            Operand::Capture(index) => frame.captures[index].clone(),
            Operand::Global(index) => self.globals[index]
                .clone()
                .unwrap_or_else(|| panic!("global {index} is stored first")),
            Operand::Hidden(_) => unreachable!("handled above"),
        })
    }
    pub(super) fn operands(
        &mut self,
        program: &mir::Program,
        operands: &[Operand],
    ) -> Result<Vec<Value>, Reason> {
        let work = self.resource_work().independent();
        work.edges(operands.len())?;
        work.proof(u64::try_from(operands.len()).unwrap_or(u64::MAX))?;
        operands
            .iter()
            .map(|operand| self.operand(program, *operand))
            .collect()
    }

    /// The type of a local of the top frame, with the witnesses in.
    pub(super) fn local_type(
        &mut self,
        program: &mir::Program,
        local: usize,
    ) -> Result<hir::Type, Reason> {
        let Some(Frame::Body(frame)) = self.frames.last() else {
            unreachable!("body frame")
        };
        let ty = &program.bodies[frame.body].locals[local].ty;
        self.substitute(program, ty)
    }

    fn terminator(
        &mut self,
        program: &mir::Program,
        terminator: &Terminator,
        node: usize,
    ) -> Result<Flow, Fault> {
        match terminator {
            Terminator::Goto(block) => {
                let frame = self.top();
                frame.block = *block;
                frame.statement = 0;
                Ok(Flow::Continue)
            }
            Terminator::Switch {
                value,
                cases,
                otherwise,
            } => {
                let key = {
                    let value = self
                        .operand(program, *value)
                        .map_err(|reason| Self::fault(program, node, reason))?;
                    switch_key(&value).unwrap_or_else(|| {
                        unreachable!("a switch on {value:?}")
                    })
                };
                let block = cases
                    .iter()
                    .find(|(case, _)| *case == key)
                    .map(|(_, block)| *block)
                    .or(*otherwise);
                let Some(block) = block else {
                    return Err(Self::fault(
                        program,
                        node,
                        Reason::Defect("an excluded block was reached".into()),
                    ));
                };
                let frame = self.top();
                frame.block = block;
                frame.statement = 0;
                Ok(Flow::Continue)
            }
            Terminator::Test {
                predicate,
                value,
                pass,
                fail,
            } => self.predicate_branch(
                program, predicate, *value, *pass, *fail, node,
            ),
            Terminator::Call {
                callee,
                args,
                meanings,
                dest,
                target,
            } => self.call_terminator(
                program, callee, args, meanings, *dest, *target, node,
            ),
            Terminator::Return => {
                let Some(Frame::Body(mut frame)) = self.frames.pop() else {
                    unreachable!()
                };
                let value = core::mem::replace(
                    frame.locals.first_mut().expect("_0"),
                    Value::Unit,
                );
                let back = frame.back;
                frame.release();
                self.deliver(program, value, back)
            }
            Terminator::Unreachable => Err(Self::fault(
                program,
                node,
                Reason::Defect("an excluded block was reached".into()),
            )),
        }
    }

    fn predicate_branch(
        &mut self,
        program: &mir::Program,
        predicate: &hir::Predicate,
        value: mir::Operand,
        pass: usize,
        fail: usize,
        node: usize,
    ) -> Result<Flow, Fault> {
        let value = self
            .operand(program, value)
            .map_err(|reason| Self::fault(program, node, reason))?;
        let witnesses = self
            .predicate_witnesses(program, predicate, false)
            .map_err(|reason| Self::fault(program, node, reason))?;
        let snapshot = self
            .snapshot_predicate(program, predicate)
            .map_err(|reason| Self::fault(program, node, reason))?;
        let run = self
            .owned_predicate_run(
                program,
                snapshot,
                alloc::vec![value],
                super::predicates::After::Branch,
                witnesses,
            )
            .map_err(|reason| Self::fault(program, node, reason))?;
        NativeFrame::reserve(&self.resource_work().independent())
            .map_err(|reason| Self::fault(program, node, reason))?;
        self.frames.push(Frame::Native(NativeFrame {
            node,
            pending: Pending::Predicate(run),
            back: Return::Branch { pass, fail },
            result: None,
        }));
        self.resume(program, None)
    }
}

impl Machine {
    /// A call terminator: the callee with its arguments and witnesses,
    /// its result into `dest`, then `target`.
    #[allow(clippy::too_many_arguments)]
    fn call_terminator(
        &mut self,
        program: &mir::Program,
        callee: &mir::Callee,
        args: &[mir::Operand],
        meanings: &[hir::Type],
        dest: usize,
        target: usize,
        node: usize,
    ) -> Result<Flow, Fault> {
        let receiver_spot = match callee {
            mir::Callee::Dispatch {
                witness: mir::Witness::Value(receiver),
                ..
            } => {
                let mut positions =
                    args.iter().enumerate().filter_map(|(spot, operand)| {
                        (operand == receiver).then_some(spot)
                    });
                let spot = positions.next().expect("a receiver is an argument");
                assert!(
                    positions.next().is_none(),
                    "a receiver operand is unique"
                );
                Some(spot)
            }
            _ => None,
        };
        let args = self
            .operands(program, args)
            .map_err(|reason| Self::fault(program, node, reason))?;
        let mut copied = crate::hir::owned::Forest::default();
        for (position, ty) in meanings.iter().enumerate() {
            let callable = position == 0
                && matches!(
                    callee,
                    mir::Callee::Dispatch {
                        witness: mir::Witness::Value(_),
                        ..
                    }
                );
            copied.0.push(
                self.substitute_charged(program, ty, callable)
                    .map_err(|reason| Self::fault(program, node, reason))?,
            );
        }
        let result = self
            .local_type(program, dest)
            .map_err(|reason| Self::fault(program, node, reason))?;
        let shape = self
            .invocation_shape(program)
            .map_err(|reason| Self::fault(program, node, reason))?;
        let meanings = core::mem::take(&mut copied.0);
        let back = Return::Into {
            dest,
            block: target,
            statement: 0,
        };
        let tail = dest == 0 && {
            let Some(Frame::Body(frame)) = self.frames.last() else {
                unreachable!()
            };
            returns(
                &program.bodies[frame.body],
                target,
                &self.resource_work().independent(),
            )
            .map_err(|reason| Self::fault(program, node, reason))?
        };
        let depth = self.frames.len();
        let flow = self.call(
            program,
            callee,
            receiver_spot,
            args,
            meanings,
            result,
            shape,
            back,
            node,
        )?;
        if tail && self.frames.len() == depth + 1 {
            self.replace_caller();
        }
        Ok(flow)
    }

    /// A call in tail position: the body frame it pushed takes its
    /// caller's place and returns where the caller would have, so a
    /// recursion as iteration keeps one frame.
    fn replace_caller(&mut self) {
        let Some(Frame::Body(_)) = self.frames.last() else {
            return;
        };
        let Some(Frame::Body(mut entered)) = self.frames.pop() else {
            unreachable!()
        };
        let Some(Frame::Body(replaced)) = self.frames.pop() else {
            unreachable!("a call's caller is a body")
        };
        entered.back = replaced.back;
        replaced.release();
        self.frames.push(Frame::Body(entered));
    }
}

/// Whether a call's result in `_0` is all that is left: from `block`,
/// empty blocks reach `Return`.
fn returns(
    body: &mir::Body,
    mut block: usize,
    work: &typework::Work,
) -> Result<bool, Reason> {
    for _ in 0..body.blocks.len() {
        work.proof(1)?;
        let next = &body.blocks[block];
        if !next.statements.is_empty() {
            return Ok(false);
        }
        match next.terminator {
            Terminator::Return => return Ok(true),
            Terminator::Goto(target) => block = target,
            _ => return Ok(false),
        }
    }
    Ok(false)
}

/// The Fault of a read of a global that has no value and no body.
fn unset(program: &mir::Program, definition: usize) -> Reason {
    let tables = program.tables.borrow();
    Reason::Message(alloc::format!(
        "`{}` has no value: the line that stores it did not run to its end",
        tables.definitions[definition].label
    ))
}

/// A record's field, a tuple's part, a sequence's element, a packed
/// value's payload, or the bytes of text (`String { bytes }`).
pub(super) fn field(value: &Value, index: usize) -> Value {
    match value {
        Value::Record(record) => record.fields[index].clone(),
        Value::Tuple(parts) | Value::Seq(parts) => parts[index].clone(),
        Value::Packed(packed) => packed.value().clone(),
        Value::Text(_) => crate::value::text::bytes(value),
        other => unreachable!("a field of {other:?}"),
    }
}

/// Whether a value is a leaf no written member can be met under.
pub(super) const fn leaf(value: &Value) -> bool {
    !matches!(
        value,
        Value::Resource(_)
            | Value::Record(_)
            | Value::Seq(_)
            | Value::Tuple(_)
            | Value::Packed(_)
    )
}
