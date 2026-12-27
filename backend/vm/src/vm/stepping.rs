//! A stepped run: the same steps as `run`, handed out as stops before
//! each statement and terminator and after each write.
//! `checked_meanings` and `apply_instantiation` fill in a body's meanings.
//! `specialize_meanings` specializes them or returns `SpecializationError`.

use super::shape::{
    normalize_projected, project_context, project_frame, InvocationShape,
};
use super::{Fault, Frame, Input, InputError, Machine, Stop};
use crate::{
    embed::{Outcome, Reply},
    hir::{self, owned::Forest, Type},
    mir,
    mir::Statement,
    value::{resource::Values, typework, Value},
};

impl Machine {
    /// Begin a stepped run of a program, as `run` would run it, without
    /// stepping yet: [`Machine::next_stop`] advances it.
    pub fn begin(&mut self, program: &mir::Program) {
        self.open(program);
        self.stepping = true;
    }

    /// Begin a stepped run as [`Machine::run_with_input`] would run it:
    /// the function the last line makes is applied to `input` at the
    /// end, and input without the shape of its spot Faults `Host` at
    /// that line at the first stop.
    ///
    /// # Errors
    /// [`InputError`], before any effect, when the last line is not a
    /// function of one open spot.
    pub fn begin_with_input(
        &mut self,
        program: &mir::Program,
        input: Value,
    ) -> Result<(), InputError> {
        // A refused input is let go without a deep stack.
        let mut input = Values(alloc::vec![input]);
        {
            let tables = program.tables.borrow();
            super::borrowed_input_spot(program, &tables)?;
        }
        let line = program.bodies[program.main].node;
        self.begin(program);
        let program = self.joined();
        if let Err(reason) = self.admit_input(&program, &input.0[0]) {
            self.end();
            self.queue(Some(Outcome::Done(Err(Self::fault(
                &program, line, reason,
            )))));
            return Ok(());
        }
        self.input = Some(Input::Owed {
            value: input.take(0),
            line,
        });
        Ok(())
    }

    /// Advance a stepped run to its next stop.
    ///
    /// # Panics
    /// When no stepped run is in progress or a host reply is owed, a
    /// driver defect; on a checker or compiler invariant broken by the
    /// program, a crate defect.
    pub fn next_stop(&mut self) -> Stop {
        let program = self.joined();
        loop {
            if let Some(stop) = self.stops.pop_front() {
                return stop;
            }
            assert!(self.stepping, "no stepped run is in progress");
            assert!(self.waiting.is_none(), "a host reply is owed");
            if self.frames.is_empty() {
                if let Err(fault) = self.enter_next(&program) {
                    let settled = self.settle(&program, Err(fault));
                    self.queue(settled);
                    continue;
                }
                if !self.stops.is_empty() {
                    continue;
                }
            }
            if let Some(node) = self.announce(&program) {
                return Stop::Before(node);
            }
            let assigned = self.assigned(&program);
            let queued = self.stops.len();
            let flow = self.step(&program);
            let settled = self.settle(&program, flow);
            if settled.is_none() {
                if let Some((depth, dest, node)) = assigned {
                    if self.frames.len() == depth && self.stops.len() == queued
                    {
                        let value = self.top().locals[dest].clone();
                        self.stops.push_back(Stop::After(node, value));
                    }
                }
            }
            self.queue(settled);
        }
    }

    /// Answer the host request a stepped run stopped on; the next
    /// [`Machine::next_stop`] continues from it. A value goes where the
    /// call wanted it; a failure, or a value that does not have the
    /// shape of the type the call declared, Faults `Host` at the call.
    ///
    /// # Panics
    /// When no host request is owed, or on a reply of another kind.
    pub fn answer(&mut self, reply: Reply) {
        let program = self.joined();
        let flow = self.replied(&program, reply);
        let settled = self.settle(&program, flow);
        self.queue(settled);
    }

    /// Hand out what a step ended with, after the stops it queued.
    #[doc(hidden)]
    pub fn queue(&mut self, settled: Option<Outcome<Result<Value, Fault>>>) {
        match settled {
            None => {}
            Some(Outcome::Request(request)) => {
                self.stops.push_back(Stop::Request(request));
            }
            Some(Outcome::Done(result)) => {
                self.stepping = false;
                self.stops.push_back(Stop::Done(result));
            }
        }
    }

    /// The node the top body frame stops before, unless it stopped
    /// there already or the next statement is a charge.
    fn announce(&mut self, program: &mir::Program) -> Option<usize> {
        let Some(Frame::Body(frame)) = self.frames.last_mut() else {
            return None;
        };
        let position = (frame.block, frame.statement);
        let block = &program.bodies[frame.body].blocks[frame.block];
        let charge = matches!(
            block.statements.get(frame.statement),
            Some(Statement::Charge(_))
        );
        if charge || frame.announced == Some(position) {
            return None;
        }
        frame.announced = Some(position);
        Some(block.nodes[frame.statement])
    }

    /// The frame depth, destination and node of the assignment the top
    /// body frame runs next, if that is what it runs.
    fn assigned(
        &self,
        program: &mir::Program,
    ) -> Option<(usize, usize, usize)> {
        let Some(Frame::Body(frame)) = self.frames.last() else {
            return None;
        };
        let block = &program.bodies[frame.body].blocks[frame.block];
        match block.statements.get(frame.statement) {
            Some(Statement::Assign(dest, _)) => {
                Some((self.frames.len(), *dest, block.nodes[frame.statement]))
            }
            _ => None,
        }
    }

    /// A value landing in the top body frame from a call or a started
    /// native: the stop after the node that made it. The frame still
    /// stands where it made the call; `(block, statement)` is where it
    /// continues, its own position when an assignment made it.
    pub(super) fn landed(
        &mut self,
        program: &mir::Program,
        block: usize,
        statement: usize,
        value: &Value,
    ) {
        let Some(Frame::Body(frame)) = self.frames.last() else {
            return;
        };
        let current = &program.bodies[frame.body].blocks[frame.block];
        let node = if (block, statement) == (frame.block, frame.statement)
            && statement > 0
        {
            current.nodes[statement - 1]
        } else {
            *current.nodes.last().expect("a terminator's node")
        };
        self.stops.push_back(Stop::After(node, value.clone()));
    }
}

impl Machine {
    /// Push the stage's next body as a fresh frame.
    #[doc(hidden)]
    pub fn enter_next(&mut self, program: &mir::Program) -> Result<(), Fault> {
        let fault = |reason| {
            Self::fault(program, program.bodies[program.main].node, reason)
        };
        let (stage, body) = self.next_body(program).map_err(fault)?;
        if stage == Some(super::Stage::Main) && self.retained_entry.is_some() {
            self.stage = stage;
            self.enter_retained(program);
            return Ok(());
        }
        super::BodyFrame::reserve(
            program,
            body,
            &self.resource_work().independent(),
        )
        .map_err(fault)?;
        let mut meanings = crate::hir::owned::Forest::default();
        self.checked_meanings(program, body, &mut meanings, None, 0, None)
            .map_err(fault)?;
        let frame = super::BodyFrame::new(
            program,
            body,
            alloc::vec::Vec::new(),
            alloc::vec::Vec::new(),
            core::mem::take(&mut meanings.0),
            super::Return::Finish,
        );
        self.stage = stage;
        self.frames.push(Frame::Body(frame));
        Ok(())
    }
}

impl super::Machine {
    /// Extend the original meanings owner; never change hidden-driven evaluation.
    pub(super) fn checked_meanings(
        &self,
        program: &crate::mir::Program,
        body_index: usize,
        meanings: &mut Forest,
        invocation: Option<&InvocationShape>,
        filled: usize,
        explicit: Option<&hir::Instantiation>,
    ) -> Result<(), crate::value::Reason> {
        use crate::value::Reason;
        if self.admission_shapes.is_empty() {
            return Ok(());
        }
        let work = self.resource_work().independent();
        let body = program
            .bodies
            .get(body_index)
            .ok_or_else(|| Reason::Defect("invalid checked body".into()))?;
        let shape = self
            .admission_shapes
            .get(body_index)
            .and_then(Option::as_ref)
            .ok_or_else(|| {
                Reason::Defect("missing checked body shape".into())
            })?;
        if shape.source_node != body.node {
            return Err(Reason::Defect("mismatched checked body shape".into()));
        }
        let prefix = body.hidden.len();
        let total = work.sum(prefix, shape.parameters.len())?;
        if meanings.0.len() == prefix {
            work.edges(shape.parameters.len())?;
            for (position, parameter) in shape.parameters.iter().enumerate() {
                let creator = if position < shape.creator {
                    self.frames.last()
                } else {
                    None
                };
                let mut projected =
                    if let Some(super::Frame::Body(frame)) = creator {
                        project_frame(
                            self,
                            frame,
                            program,
                            &Type::Parameter(*parameter),
                            &work,
                        )?
                    } else {
                        work.nodes(1)?;
                        Forest(alloc::vec![Type::Parameter(*parameter)])
                    };
                meanings.0.append(&mut projected.0);
            }
        } else if meanings.0.len() != total {
            return Err(Reason::Defect(
                "invalid checked closure witnesses".into(),
            ));
        }
        if shape.parameters.is_empty() {
            return Ok(());
        }
        if let Some(explicit) = explicit
            .or_else(|| {
                invocation
                    .and_then(|invocation| invocation.instantiation.as_ref())
            })
            .filter(|explicit| shape.owner == Some(explicit.target))
        {
            apply_instantiation(
                body,
                shape,
                meanings,
                explicit,
                &program.tables.borrow(),
                &work,
            )?;
        }
        let Some(invocation) = invocation else {
            return Ok(());
        };
        let tables = program.tables.borrow();
        let actual = invocation.callable(&work, &tables)?;
        specialize_meanings(
            (body, shape),
            meanings,
            &actual.0[0],
            filled,
            &tables,
            body.hidden.len(),
            &work,
        )?;
        Ok(())
    }
}

pub fn apply_instantiation(
    body: &crate::mir::Body,
    shape: &crate::mir::shape::BodyShape,
    meanings: &mut Forest,
    explicit: &hir::Instantiation,
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<(), crate::value::Reason> {
    use crate::value::Reason;
    let prefix = body.hidden.len();
    let bindings = &explicit.bindings;
    if bindings.parameters.len() != bindings.arguments.0.len() {
        return Err(Reason::Defect(
            "invalid checked instantiation count".into(),
        ));
    }
    work.edges(bindings.parameters.len())?;
    work.proof(
        u64::try_from(bindings.parameters.len())
            .map_err(|_| work.overflow())?,
    )?;
    let mut actual: alloc::vec::Vec<(usize, &Type)> = alloc::vec::Vec::new();
    for (parameter, ty) in bindings.parameters.iter().zip(&bindings.arguments.0)
    {
        work.proof(u64::try_from(actual.len()).map_err(|_| work.overflow())?)?;
        if let Some((_, known)) =
            actual.iter().find(|(known, _)| known == parameter)
        {
            if !typework::equal_current(known, ty, work)? {
                return Err(Reason::Defect(
                    "inconsistent checked source binder".into(),
                ));
            }
        } else {
            actual.push((*parameter, ty));
        }
    }
    let mut suffix = Forest::default();
    work.edges(shape.parameters.len())?;
    for (parameter, ty) in shape.parameters.iter().zip(&meanings.0[prefix..]) {
        work.proof(u64::try_from(actual.len()).map_err(|_| work.overflow())?)?;
        let source = actual
            .iter()
            .find_map(|(id, ty)| (id == parameter).then_some(*ty));
        let mut copied = if let Some(source) = source {
            // Explicit arguments already belong to the caller's scope.
            super::resource::materialize_borrowed(source, &[], tables, work)?
        } else {
            super::resource::materialize_borrowed(ty, &actual, tables, work)?
        };
        suffix.0.append(&mut copied.0);
    }
    while meanings.0.len() > prefix {
        drop(Forest(alloc::vec![meanings.0.pop().expect("suffix")]));
    }
    meanings.0.append(&mut suffix.0);
    Ok(())
}

pub enum SpecializationError {
    ShapeMismatch,
    Reason(crate::value::Reason),
}

impl From<crate::value::Reason> for SpecializationError {
    fn from(reason: crate::value::Reason) -> Self {
        Self::Reason(reason)
    }
}

#[doc(hidden)]
impl From<SpecializationError> for crate::value::Reason {
    fn from(error: SpecializationError) -> Self {
        match error {
            SpecializationError::ShapeMismatch => {
                Self::Host("checked callable shape mismatch".into())
            }
            SpecializationError::Reason(reason) => reason,
        }
    }
}

pub fn specialize_meanings(
    (body, shape): (&crate::mir::Body, &crate::mir::shape::BodyShape),
    meanings: &mut Forest,
    actual: &Type,
    filled: usize,
    tables: &hir::Tables,
    from: usize,
    work: &typework::Work,
) -> Result<(), SpecializationError> {
    use crate::value::Reason;
    let mut callable = shape
        .callable
        .0
        .first()
        .ok_or_else(|| Reason::Defect("missing checked callable".into()))?;
    for _ in 0..filled {
        work.proof(1)?;
        let Type::Function { result, .. } = callable else {
            return Err(Reason::Defect(
                "invalid checked filled callable".into(),
            )
            .into());
        };
        callable = result;
    }
    let pattern =
        project_context(callable, body, shape, &meanings.0, tables, work)?;
    let mut actual = typework::materialize(
        actual,
        &[],
        &[],
        tables,
        &work.independent(),
        &mut Ok,
    )?;
    normalize_projected(&mut actual, tables, work)?;
    let mut bindings = alloc::vec::Vec::new();
    if !super::resource::matches(
        &pattern.0[0],
        &actual.0[0],
        &mut bindings,
        work,
    )? {
        return Err(SpecializationError::ShapeMismatch);
    }
    let mut projected = Forest::default();
    let parts = meanings.0.get(from..).ok_or_else(|| {
        Reason::Defect("invalid witness specialization range".into())
    })?;
    work.edges(parts.len())?;
    for ty in parts {
        let mut copied =
            super::resource::materialize_borrowed(ty, &bindings, tables, work)?;
        projected.0.append(&mut copied.0);
    }
    while meanings.0.len() > from {
        drop(Forest(alloc::vec![meanings
            .0
            .pop()
            .expect("specialized witness")]));
    }
    meanings.0.append(&mut projected.0);
    Ok(())
}
