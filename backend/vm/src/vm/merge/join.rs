//! Number the bodies joining a kept program and renumber their references.
use super::{copy_receiver_context, mir_body, BodyCopy};
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::mir::{
    Body, Callee, Operand, Program, Rvalue, Statement, Terminator,
};
use crate::value::copy::Copier;
use alloc::{rc::Rc, vec, vec::Vec};

pub(super) struct Joining<'a> {
    kept: &'a mut Program,
    program: &'a Program,
    /// Each body of `program` by its index in `kept`, once known.
    bodies: Vec<Option<usize>>,
    /// Each constant of `program` by its index in `kept`, once used.
    constants: Vec<Option<usize>>,
    meter: Option<Rc<RunMeter>>,
}

impl<'a> Joining<'a> {
    pub(super) fn new(
        kept: &'a mut Program,
        program: &'a Program,
        meter: Option<Rc<RunMeter>>,
    ) -> Result<Self, RunError> {
        if let Some(meter) = &meter {
            meter.nodes(1)?;
            let added = program
                .definitions
                .len()
                .saturating_sub(kept.definitions.len())
                .checked_add(
                    program
                        .definitions
                        .len()
                        .saturating_sub(kept.globals.len()),
                )
                .and_then(|count| {
                    count.checked_add(
                        program.tests.len().saturating_sub(kept.tests.len()),
                    )
                })
                .and_then(|count| count.checked_add(program.bodies.len()))
                .and_then(|count| count.checked_add(program.constants.len()))
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            meter.edges(added)?;
        }
        let size = program.definitions.len();
        if kept.definitions.len() < size {
            kept.definitions.resize(size, None);
            kept.globals.resize(size, None);
        }
        if kept.tests.len() < program.tests.len() {
            kept.tests.resize(program.tests.len(), None);
        }
        Ok(Self {
            kept,
            program,
            bodies: vec![None; program.bodies.len()],
            constants: vec![None; program.constants.len()],
            meter,
        })
    }

    pub(super) fn join(mut self) -> Result<Vec<Option<usize>>, RunError> {
        let program = self.program;
        self.reuse_bodies()?;
        let mut order = Vec::new();
        let mut pending = self.roots()?;
        self.number_bodies(&mut pending, &mut order)?;
        self.append_bodies(order)?;
        self.fill_roots()?;
        self.receiver_contexts()?;
        self.receiver_adapters()?;
        self.host_contracts()?;
        if let Some(meter) = &self.meter {
            meter.work(
                u64::try_from(self.kept.inits.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            meter.edges(program.inits.len())?;
        }
        self.kept.inits = program
            .inits
            .iter()
            .map(|(module, body)| {
                (*module, Self::joined_body(*body, &self.bodies))
            })
            .collect();
        self.kept.main = Self::joined_body(program.main, &self.bodies);
        self.kept.input = program.input;
        Ok(self.bodies)
    }

    fn reuse_bodies(&mut self) -> Result<(), RunError> {
        let program = self.program;
        // A body the kept program holds already is the same body: the
        // tables are shared and a definition never changes.
        let known = |kept: &[Option<usize>],
                     own: &[Option<usize>]|
         -> Result<Vec<_>, RunError> {
            if let Some(meter) = &self.meter {
                meter.work(
                    u64::try_from(own.len().min(kept.len()))
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                meter.edges(own.len().min(kept.len()))?;
            }
            Ok(own
                .iter()
                .zip(kept)
                .filter_map(|(own, kept)| Some(((*own)?, (*kept)?)))
                .collect())
        };
        for (own, kept) in known(&self.kept.definitions, &program.definitions)?
            .into_iter()
            .chain(known(&self.kept.tests, &program.tests)?)
            .chain(known(&self.kept.globals, &program.globals)?)
        {
            if self.meter.is_some()
                && (own >= self.bodies.len() || kept >= self.kept.bodies.len())
            {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            self.bodies[own] = Some(kept);
        }
        Ok(())
    }

    fn roots(&self) -> Result<Vec<usize>, RunError> {
        let program = self.program;
        if let Some(meter) = &self.meter {
            let roots = program
                .definitions
                .len()
                .checked_add(program.tests.len())
                .and_then(|count| count.checked_add(program.globals.len()))
                .and_then(|count| count.checked_add(program.inits.len()))
                .and_then(|count| {
                    count.checked_add(program.receiver_adapters.len())
                })
                .and_then(|count| count.checked_add(1))
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            meter.edges(roots)?;
        }
        let roots = program
            .definitions
            .iter()
            .chain(&program.tests)
            .chain(&program.globals)
            .filter_map(|body| *body)
            .chain(program.inits.iter().map(|(_, body)| *body))
            .chain(program.receiver_adapters.iter().map(|adapter| adapter.body))
            .chain([program.main]);
        Ok(roots.collect())
    }

    fn number_bodies(
        &mut self,
        pending: &mut Vec<usize>,
        order: &mut Vec<usize>,
    ) -> Result<(), RunError> {
        let program = self.program;
        while !pending.is_empty() {
            if let Some(meter) = &self.meter {
                meter.work(1)?;
            }
            let body = pending.pop().expect("pending reachable body");
            if self.meter.is_some() && body >= self.bodies.len() {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            if self.bodies[body].is_some() {
                continue;
            }
            if let Some(meter) = &self.meter {
                meter.edges(2)?;
            }
            self.bodies[body] = Some(
                self.kept.bodies.len().checked_add(order.len()).ok_or_else(
                    || RunError::InvalidReference {
                        at: Locator::default(),
                    },
                )?,
            );
            order.push(body);
            each_body(&program.bodies[body], self.meter.as_ref(), |next| {
                if let Some(meter) = &self.meter {
                    meter.edges(1)?;
                }
                pending.push(next);
                Ok(())
            })?;
        }
        Ok(())
    }

    fn append_bodies(&mut self, order: Vec<usize>) -> Result<(), RunError> {
        let program = self.program;
        if let Some(meter) = &self.meter {
            meter.edges(order.len())?;
        }
        for body in order {
            let renumbered = self.renumbered(&program.bodies[body])?;
            self.kept.bodies.push(renumbered);
        }
        Ok(())
    }

    const fn joined_body(body: usize, bodies: &[Option<usize>]) -> usize {
        bodies[body].expect("every root is joined")
    }

    fn fill_roots(&mut self) -> Result<(), RunError> {
        let program = self.program;
        if let Some(meter) = &self.meter {
            for own in [&program.definitions, &program.tests, &program.globals]
            {
                meter.work(
                    u64::try_from(own.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
            }
        }
        for (map, own) in [
            (&mut self.kept.definitions, &program.definitions),
            (&mut self.kept.tests, &program.tests),
            (&mut self.kept.globals, &program.globals),
        ] {
            for (kept, own) in map.iter_mut().zip(own) {
                if kept.is_none() {
                    *kept =
                        own.map(|body| Self::joined_body(body, &self.bodies));
                }
            }
        }
        Ok(())
    }

    fn receiver_contexts(&mut self) -> Result<(), RunError> {
        let program = self.program;
        if let Some(meter) = &self.meter {
            if self.kept.receiver_contexts.len() > self.kept.bodies.len()
                || program.receiver_contexts.len() > self.bodies.len()
            {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            meter.edges(
                self.kept.bodies.len() - self.kept.receiver_contexts.len(),
            )?;
            meter.work(
                u64::try_from(program.receiver_contexts.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        self.kept
            .receiver_contexts
            .resize(self.kept.bodies.len(), None);
        for (own, context) in program.receiver_contexts.iter().enumerate() {
            if let Some(kept) = self.bodies[own] {
                if let Some(context) = context {
                    self.kept.receiver_contexts[kept] =
                        self.joined_context(kept, context)?;
                }
            }
        }
        Ok(())
    }

    fn joined_context(
        &self,
        kept: usize,
        context: &crate::mir::ReceiverContext,
    ) -> Result<Option<crate::mir::ReceiverContext>, RunError> {
        Ok(match &self.meter {
            Some(meter) => {
                if let Some(old) = &self.kept.receiver_contexts[kept] {
                    meter.work(
                        u64::try_from(old.input_parameters.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                }
                copy_receiver_context(
                    Some(context),
                    &crate::value::copy::Copier {
                        meter: Rc::clone(meter),
                    },
                )?
            }
            None => Some(context.clone()),
        })
    }

    fn receiver_adapters(&mut self) -> Result<(), RunError> {
        let program = self.program;
        if let Some(meter) = &self.meter {
            meter.work(
                u64::try_from(program.receiver_adapters.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        for adapter in &program.receiver_adapters {
            if let Some(meter) = &self.meter {
                meter.work(
                    u64::try_from(self.kept.receiver_adapters.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
            }
            let mut adapter = adapter.clone();
            adapter.body = Self::joined_body(adapter.body, &self.bodies);
            if !self.kept.receiver_adapters.iter().any(|kept| {
                kept.member == adapter.member
                    && kept.row == adapter.row
                    && kept.target == adapter.target
                    && kept.receiver_spot == adapter.receiver_spot
            }) {
                if let Some(meter) = &self.meter {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                }
                self.kept.receiver_adapters.push(adapter);
            }
        }
        Ok(())
    }

    fn host_contracts(&mut self) -> Result<(), RunError> {
        let program = self.program;
        let kept = self.kept.host_contracts.as_deref();
        let incoming = program.host_contracts.as_deref();
        let size = self.kept.bodies.len();
        self.kept.host_contracts = {
            let tables = self.kept.tables.borrow();
            match &self.meter {
                Some(meter) => kept.map_or(Ok(None), |kept| {
                    kept.joined_bounded(
                        incoming,
                        &self.bodies,
                        size,
                        &tables,
                        Rc::clone(meter),
                    )
                })?,
                None => kept.and_then(|kept| {
                    kept.joined(incoming, &self.bodies, size, &tables)
                }),
            }
        };
        Ok(())
    }

    /// A body of `program` with its body and constant indices in `kept`.
    fn renumbered(&mut self, body: &Body) -> Result<Body, RunError> {
        let mut owned = match &self.meter {
            Some(meter) => mir_body(
                &Copier {
                    meter: Rc::clone(meter),
                },
                body,
            )?,
            None => BodyCopy(Some(body.clone())),
        };
        let body = owned.0.as_mut().expect("owned renumbered body");
        if let Some(meter) = &self.meter {
            meter.work(
                u64::try_from(body.blocks.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        for block in &mut body.blocks {
            if let Some(meter) = &self.meter {
                meter.work(
                    u64::try_from(block.statements.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                meter.work(1)?;
            }
            for statement in &mut block.statements {
                match statement {
                    Statement::Assign(_, rvalue) => self.rvalue(rvalue)?,
                    Statement::Store { value, .. }
                    | Statement::Enter { value, .. }
                    | Statement::Push { value, .. }
                    | Statement::Line(value) => self.operand(value)?,
                    Statement::Charge(_) | Statement::Pop => {}
                }
            }
            match &mut block.terminator {
                Terminator::Switch { value, .. }
                | Terminator::Test { value, .. } => self.operand(value)?,
                Terminator::Call { callee, args, .. } => {
                    match callee {
                        Callee::Body(index) => *index = self.body(*index)?,
                        Callee::Value(value)
                        | Callee::Dispatch {
                            witness: crate::mir::Witness::Value(value),
                            ..
                        } => self.operand(value)?,
                        Callee::Native(_)
                        | Callee::Host(_)
                        | Callee::Derived { .. }
                        | Callee::Dispatch { .. } => {}
                    }
                    if let Some(meter) = &self.meter {
                        meter.work(
                            u64::try_from(args.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                    }
                    for arg in args.iter_mut() {
                        self.operand(arg)?;
                    }
                }
                Terminator::Goto(_)
                | Terminator::Return
                | Terminator::Unreachable => {}
            }
        }
        Ok(owned.0.take().expect("completed renumbered body"))
    }

    fn rvalue(&mut self, rvalue: &mut Rvalue) -> Result<(), RunError> {
        match rvalue {
            Rvalue::Admit { values, .. } => {
                for value in values {
                    self.operand(value)?;
                }
            }
            Rvalue::Use(value)
            | Rvalue::Repeat { value, .. }
            | Rvalue::Field(value, _)
            | Rvalue::Length(value)
            | Rvalue::Wrap { value, .. }
            | Rvalue::Cast { value, .. }
            | Rvalue::Convert { value, .. }
            | Rvalue::Pack { value, .. } => self.operand(value)?,
            Rvalue::Construct { fields: values, .. }
            | Rvalue::Tuple(values)
            | Rvalue::Array(values)
            | Rvalue::Native { args: values, .. } => {
                if let Some(meter) = &self.meter {
                    meter.work(
                        u64::try_from(values.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                }
                for value in values.iter_mut() {
                    self.operand(value)?;
                }
            }
            Rvalue::Closure { body, captures, .. } => {
                *body = self.body(*body)?;
                if let Some(meter) = &self.meter {
                    meter.work(
                        u64::try_from(captures.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                }
                for value in captures.iter_mut() {
                    self.operand(value)?;
                }
            }
        }
        Ok(())
    }

    fn operand(&mut self, operand: &mut Operand) -> Result<(), RunError> {
        if let Operand::Const(index) = operand {
            let own = *index;
            if self.meter.is_some()
                && (own >= self.constants.len()
                    || own >= self.program.constants.len())
            {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            *index = if let Some(kept) = self.constants[own] {
                kept
            } else {
                if let Some(meter) = &self.meter {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                }
                self.kept
                    .constants
                    .push(self.program.constants[own].clone());
                let kept = self.kept.constants.len() - 1;
                self.constants[own] = Some(kept);
                kept
            };
        }
        Ok(())
    }

    fn body(&self, index: usize) -> Result<usize, RunError> {
        if self.meter.is_some() {
            return self.bodies.get(index).copied().flatten().ok_or_else(
                || RunError::InvalidReference {
                    at: Locator::default(),
                },
            );
        }
        Ok(self.bodies[index].expect("a reachable body is joined"))
    }
}

/// Every body a body names: a closure's and a direct call's.
fn each_body(
    body: &Body,
    meter: Option<&Rc<RunMeter>>,
    mut found: impl FnMut(usize) -> Result<(), RunError>,
) -> Result<(), RunError> {
    if let Some(meter) = meter {
        meter.work(
            u64::try_from(body.blocks.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
    }
    for block in &body.blocks {
        if let Some(meter) = meter {
            meter.work(
                u64::try_from(block.statements.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            meter.work(1)?;
        }
        for statement in &block.statements {
            if let Statement::Assign(_, Rvalue::Closure { body, .. }) =
                statement
            {
                found(*body)?;
            }
        }
        if let Terminator::Call {
            callee: Callee::Body(body),
            ..
        } = &block.terminator
        {
            found(*body)?;
        }
    }
    Ok(())
}
