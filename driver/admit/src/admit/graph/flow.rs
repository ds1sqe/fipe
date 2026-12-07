//! Block flow of a body: the run entry's constructor facts, the feasible blocks
//! and edges they leave, and each block's incoming edges.
use super::super::machine;
use crate::hir;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::OnceCell;

/// Generation-checked constructor facts at the start of one run. Re-proofs
/// revisit main from its entry, so paused machine slots are not that entry.
#[derive(Default)]
pub(in super::super) struct EntryFacts(pub(super) Vec<(usize, usize)>);
impl EntryFacts {
    pub(in super::super) fn collect(
        prepared: &machine::PreparedProgram,
        machine: &crate::vm::Machine,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let program = prepared.program();
        let mut facts = Self::default();
        if !machine::idle(machine)
            || prepared.has_initializers(machine, meter)?
        {
            return Ok(facts);
        }
        for global in
            machine::constructor_globals(program, program.main, meter)?
        {
            meter.work(1)?;
            if let Some(key) = prepared
                .known_global(machine, program, global, meter)?
                .and_then(machine::switch_value_key)
            {
                if facts.0.is_empty() {
                    meter.nodes(1)?;
                }
                meter.edges(2)?;
                facts.0.push((global, key));
            }
        }
        Ok(facts)
    }
}

/// Settled constructor flow. An absent input is unreachable; an absent key in
/// an entered input is unknown. Joining different keys loses precision only.
#[derive(Default)]
pub(super) struct Feasible {
    // None is the fast path for bodies without switches.
    blocks: Option<Vec<bool>>,
    edges: Vec<(usize, usize)>,
}
impl Feasible {
    pub(super) fn block(&self, block: usize) -> bool {
        self.blocks
            .as_ref()
            .is_none_or(|blocks| blocks.get(block) == Some(&true))
    }
    pub(super) fn edge(
        &self,
        from: usize,
        to: usize,
        meter: &RunMeter,
    ) -> Result<bool, RunError> {
        if self.blocks.is_none() {
            return Ok(true);
        }
        meter.work(
            u64::try_from(self.edges.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        Ok(self.edges.contains(&(from, to)))
    }

    pub(super) fn build(
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
        meanings: &[hir::Type],
        index: usize,
        retained: Option<&EntryFacts>,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        use crate::mir::Terminator;
        let invalid = || invalid_body(index);
        let body = program.bodies.get(index).ok_or_else(invalid)?;
        let mut switches = false;
        for block in &body.blocks {
            meter.work(1)?;
            switches |= matches!(block.terminator, Terminator::Switch { .. });
        }
        if !switches {
            return Ok(Self::default());
        }
        meter.nodes(1)?;
        let globals =
            tracked_globals(program, body, index, retained.is_some(), meter)?;
        let extent = body
            .locals
            .len()
            .checked_add(globals.len())
            .ok_or_else(|| meter.refuse(RunBound::Edges))?;
        meter.nodes(4)?;
        meter.edges(
            body.blocks
                .len()
                .checked_add(extent)
                .ok_or_else(|| meter.refuse(RunBound::Edges))?,
        )?;
        let mut inputs = alloc::vec![None; body.blocks.len()];
        *inputs.first_mut().ok_or_else(invalid)? =
            Some(alloc::vec![None; extent]);
        let mut flow = ConstructorFlow {
            program,
            shapes,
            meanings,
            index,
            body,
            globals,
            inputs,
            edges: Vec::new(),
            pending: Vec::new(),
            restricted: false,
        };
        if let Some(facts) = retained.filter(|_| index == program.main) {
            flow.seed(facts, meter)?;
        }
        meter.edges(1)?;
        flow.pending.push(0);
        while let Some(from) = flow.pending.pop() {
            flow.visit(from, meter)?;
        }
        let ConstructorFlow {
            inputs,
            edges,
            restricted,
            ..
        } = flow;
        meter.nodes(1)?;
        meter.edges(inputs.len())?;
        meter.work(
            u64::try_from(inputs.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if !restricted {
            meter.work(
                u64::try_from(inputs.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if inputs.iter().all(Option::is_some) {
                return Ok(Self::default());
            }
        }
        Ok(Self {
            blocks: Some(inputs.iter().map(Option::is_some).collect()),
            edges,
        })
    }
}

/// One body's constructor-flow worklist. A block's state holds a key per
/// local, then one per tracked global.
struct ConstructorFlow<'p> {
    program: &'p crate::mir::Program,
    shapes: &'p [Option<Rc<crate::mir::shape::BodyShape>>],
    meanings: &'p [hir::Type],
    index: usize,
    body: &'p crate::mir::Body,
    globals: Vec<usize>,
    inputs: Vec<Option<Vec<Option<usize>>>>,
    edges: Vec<(usize, usize)>,
    pending: Vec<usize>,
    restricted: bool,
}

impl ConstructorFlow<'_> {
    fn copy(
        state: &[Option<usize>],
        meter: &RunMeter,
    ) -> Result<Vec<Option<usize>>, RunError> {
        meter.nodes(1)?;
        meter.edges(state.len())?;
        meter.work(
            u64::try_from(state.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        Ok(state.to_vec())
    }

    /// The constructor key `value` holds in `state`, when known.
    fn operand(
        &self,
        value: crate::mir::Operand,
        state: &[Option<usize>],
        meter: &RunMeter,
    ) -> Result<Option<usize>, RunError> {
        use crate::mir::Operand;
        meter.work(1)?;
        Ok(match value {
            Operand::Local(local) => {
                *state.get(local).ok_or_else(|| invalid_body(self.index))?
            }
            Operand::Global(global) => {
                meter.work(
                    u64::try_from(self.globals.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                self.globals
                    .iter()
                    .position(|index| *index == global)
                    .and_then(|slot| state[self.body.locals.len() + slot])
            }
            Operand::Const(constant) => machine::switch_value_key(
                self.program
                    .constants
                    .get(constant)
                    .ok_or_else(|| invalid_body(self.index))?,
            ),
            Operand::Capture(_) | Operand::Hidden(_) => None,
        })
    }

    fn forget_globals(
        &self,
        state: &mut [Option<usize>],
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        meter.work(
            u64::try_from(self.globals.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        state[self.body.locals.len()..].fill(None);
        Ok(())
    }

    /// Main's entry state starts from the retained facts of its globals.
    fn seed(
        &mut self,
        facts: &EntryFacts,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        let state = self.inputs[0]
            .as_mut()
            .ok_or_else(|| invalid_body(self.index))?;
        for (slot, global) in self.globals.iter().enumerate() {
            meter.work(
                u64::try_from(facts.0.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            state[self.body.locals.len() + slot] = facts
                .0
                .iter()
                .find_map(|(index, key)| (index == global).then_some(*key));
        }
        Ok(())
    }

    /// Runs block `from` from its input and joins the resulting state into
    /// each block it may reach.
    fn visit(
        &mut self,
        from: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let body = self.body;
        meter.work(1)?;
        let block = body
            .blocks
            .get(from)
            .ok_or_else(|| invalid_body(self.index))?;
        let mut state = Self::copy(
            self.inputs[from]
                .as_ref()
                .ok_or_else(|| invalid_body(self.index))?,
            meter,
        )?;
        for statement in &block.statements {
            meter.work(1)?;
            self.apply_statement(
                statement,
                &block.terminator,
                &mut state,
                meter,
            )?;
        }
        if !self.globals.is_empty()
            && machine::may_initialize(
                self.program,
                None,
                &block.terminator,
                meter,
            )?
        {
            self.forget_globals(&mut state, meter)?;
        }
        let targets =
            self.successors(from, &block.terminator, &mut state, meter)?;
        for target in targets {
            self.join(from, target, &state, meter)?;
        }
        Ok(())
    }

    /// One statement's effect on `state`, the block's state before it.
    fn apply_statement(
        &self,
        statement: &crate::mir::Statement,
        terminator: &crate::mir::Terminator,
        state: &mut [Option<usize>],
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        use crate::mir::{Rvalue, Statement};
        if !self.globals.is_empty()
            && machine::may_initialize(
                self.program,
                Some(statement),
                terminator,
                meter,
            )?
        {
            self.forget_globals(state, meter)?;
        }
        match statement {
            Statement::Assign(local, value) => {
                let key = match value {
                    Rvalue::Use(value) => self.operand(*value, state, meter)?,
                    Rvalue::Construct { constructor, .. }
                    | Rvalue::Wrap { constructor, .. } => Some(*constructor),
                    _ => None,
                };
                if matches!(
                    value,
                    Rvalue::Admit { .. }
                        | Rvalue::Convert { .. }
                        | Rvalue::Cast { .. }
                        | Rvalue::Native { .. }
                ) {
                    self.forget_globals(state, meter)?;
                }
                *state
                    .get_mut(*local)
                    .ok_or_else(|| invalid_body(self.index))? = key;
            }
            Statement::Store { definition, value } => {
                let key = self.operand(*value, state, meter)?;
                meter.work(
                    u64::try_from(self.globals.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                let slot = self
                    .globals
                    .iter()
                    .position(|index| index == definition)
                    .ok_or_else(|| invalid_body(self.index))?;
                state[self.body.locals.len() + slot] = key;
            }
            Statement::Enter { .. } => self.forget_globals(state, meter)?,
            _ => (),
        }
        Ok(())
    }

    /// The blocks `terminator` of block `from` may reach from `state`. A known
    /// switch key restricts them to its case.
    fn successors(
        &mut self,
        from: usize,
        terminator: &crate::mir::Terminator,
        state: &mut [Option<usize>],
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<usize>, RunError> {
        use crate::mir::Terminator;
        meter.nodes(1)?;
        let mut targets = Vec::new();
        match terminator {
            Terminator::Goto(target) => {
                meter.edges(1)?;
                targets.push(*target);
            }
            Terminator::Call {
                callee,
                dest,
                target,
                ..
            } => {
                meter.work(
                    u64::try_from(self.globals.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                if !self.call_keeps_globals(callee, from, state, meter)? {
                    self.forget_globals(state, meter)?;
                }
                *state
                    .get_mut(*dest)
                    .ok_or_else(|| invalid_body(self.index))? = None;
                meter.edges(1)?;
                targets.push(*target);
            }
            Terminator::Test { pass, fail, .. } => {
                self.forget_globals(state, meter)?;
                meter.edges(2)?;
                targets.extend([*pass, *fail]);
            }
            Terminator::Switch {
                value,
                cases,
                otherwise,
            } => {
                meter.work(
                    u64::try_from(cases.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                if let Some(key) = self.operand(*value, state, meter)? {
                    self.restricted = true;
                    if let Some(target) = cases
                        .iter()
                        .find_map(|(case, target)| {
                            (*case == key).then_some(*target)
                        })
                        .or(*otherwise)
                    {
                        meter.edges(1)?;
                        targets.push(target);
                    }
                } else {
                    meter.edges(
                        cases
                            .len()
                            .checked_add(usize::from(otherwise.is_some()))
                            .ok_or_else(|| meter.refuse(RunBound::Edges))?,
                    )?;
                    targets.extend(cases.iter().map(|case| case.1));
                    targets.extend(*otherwise);
                }
            }
            Terminator::Return | Terminator::Unreachable => (),
        }
        Ok(targets)
    }

    /// Whether a call from block `from` keeps the known global facts: none
    /// is known, or the callee is a host function or a native one without a
    /// callback or members.
    fn call_keeps_globals(
        &self,
        callee: &crate::mir::Callee,
        from: usize,
        state: &[Option<usize>],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        // A call cannot invalidate a global fact when none is known.
        Ok(state[self.body.locals.len()..].iter().all(Option::is_none)
            || match callee {
                crate::mir::Callee::Host(_) => true,
                crate::mir::Callee::Native(declaration)
                    if self
                        .shapes
                        .get(self.index)
                        .is_some_and(Option::is_some) =>
                {
                    let shape = machine::call_context(
                        self.program,
                        self.shapes,
                        (self.index, from),
                        self.meanings,
                        meter,
                    )?;
                    machine::native_callback(self.program, *declaration, meter)?
                        .is_none()
                        && matches!(
                            machine::native_members(
                                self.program,
                                *declaration,
                                &shape,
                                meter
                            )?,
                            machine::NativeMembers::None
                        )
                }
                _ => false,
            })
    }

    /// Records the edge `from -> target`, merges `state` into the target's
    /// input and queues the target when its input changed.
    fn join(
        &mut self,
        from: usize,
        target: usize,
        state: &[Option<usize>],
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        meter.work(
            u64::try_from(self.edges.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if !self.edges.contains(&(from, target)) {
            meter.edges(1)?;
            self.edges.push((from, target));
        }
        let input = self
            .inputs
            .get_mut(target)
            .ok_or_else(|| invalid_body(self.index))?;
        let mut changed = false;
        if let Some(input) = input {
            for (old, new) in input.iter_mut().zip(state) {
                meter.work(1)?;
                if old.is_some() && old != new {
                    *old = None;
                    changed = true;
                }
            }
        } else {
            *input = Some(Self::copy(state, meter)?);
            changed = true;
        }
        if changed {
            meter.edges(1)?;
            self.pending.push(target);
        }
        Ok(())
    }
}

fn invalid_body(index: usize) -> RunError {
    RunError::InvalidReference {
        at: Locator {
            body: Some(index),
            ..Locator::default()
        },
    }
}

/// Globals the flow of body `index` tracks: those it stores and, when it
/// stores any or facts are retained, its constructor globals.
fn tracked_globals(
    program: &crate::mir::Program,
    body: &crate::mir::Body,
    index: usize,
    retained: bool,
    meter: &RunMeter,
) -> Result<Vec<usize>, RunError> {
    use crate::mir::Statement;
    let mut globals = Vec::new();
    for block in &body.blocks {
        for statement in &block.statements {
            meter.work(1)?;
            if let Statement::Store { definition, .. } = statement {
                meter.work(
                    u64::try_from(globals.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                if !globals.contains(definition) {
                    meter.edges(1)?;
                    globals.push(*definition);
                }
            }
        }
    }
    if !globals.is_empty() || retained {
        for global in machine::constructor_globals(program, index, meter)? {
            meter.work(
                u64::try_from(globals.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if !globals.contains(&global) {
                meter.edges(1)?;
                globals.push(global);
            }
        }
    }
    Ok(globals)
}

/// Incoming edges of authenticated blocks, in reference discovery order.
#[derive(Default)]
pub(super) struct Predecessors {
    bodies: Vec<Vec<Vec<usize>>>,
}

impl Predecessors {
    fn add(
        &mut self,
        program: &crate::mir::Program,
        (body, block): (usize, usize),
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        use crate::mir::Terminator;
        let invalid = || RunError::InvalidReference {
            at: Locator {
                body: Some(body),
                block: Some(block),
                ..Locator::default()
            },
        };
        meter.work(1)?;
        let blocks = &program.bodies.get(body).ok_or_else(invalid)?.blocks;
        let terminator = &blocks.get(block).ok_or_else(invalid)?.terminator;
        let mut edge = |target: usize| -> Result<(), RunError> {
            meter.work(1)?;
            if target >= blocks.len() {
                return Err(invalid());
            }
            if body >= self.bodies.len() {
                meter.nodes(body + 1 - self.bodies.len())?;
                self.bodies.resize_with(body + 1, Vec::new);
            }
            let targets = &mut self.bodies[body];
            if target >= targets.len() {
                meter.nodes(target + 1 - targets.len())?;
                targets.resize_with(target + 1, Vec::new);
            }
            let incoming = &mut targets[target];
            // Several switch arms (or both test arms) may lead here.
            if incoming.last() != Some(&block) {
                meter.edges(1)?;
                incoming.push(block);
            }
            Ok(())
        };
        match terminator {
            Terminator::Goto(target) | Terminator::Call { target, .. } => {
                edge(*target)?;
            }
            Terminator::Test { pass, fail, .. } => {
                edge(*pass)?;
                edge(*fail)?;
            }
            Terminator::Switch {
                cases, otherwise, ..
            } => {
                for (_, target) in cases {
                    edge(*target)?;
                }
                if let Some(target) = otherwise {
                    edge(*target)?;
                }
            }
            Terminator::Return | Terminator::Unreachable => (),
        }
        Ok(())
    }

    pub(super) fn extend(
        mut index: Option<&mut OnceCell<Self>>,
        program: &crate::mir::Program,
        references: &mut Vec<(usize, usize)>,
        discovered: Vec<(usize, usize)>,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        for site in discovered {
            meter.work(
                u64::try_from(references.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if !references.contains(&site) {
                meter.edges(1)?;
                if let Some(index) =
                    index.as_deref_mut().and_then(OnceCell::get_mut)
                {
                    index.add(program, site, meter)?;
                }
                references.push(site);
            }
        }
        Ok(())
    }

    pub(super) fn get<'p>(
        index: Option<&'p OnceCell<Self>>,
        program: &'p crate::mir::Program,
        references: &'p [(usize, usize)],
        body: usize,
        target: usize,
        meter: &'p RunMeter,
    ) -> Result<impl Iterator<Item = Result<usize, RunError>> + 'p, RunError>
    {
        // Short lists can be scanned without allocating an incoming-edge table.
        let (scan, indexed): (&[_], &[usize]) =
            if let Some(cell) = index.filter(|_| references.len() > 32) {
                if cell.get().is_none() {
                    meter.nodes(1)?;
                    let mut incoming = Self::default();
                    for &site in references {
                        incoming.add(program, site, meter)?;
                    }
                    let _ = cell.set(incoming);
                }
                meter.work(1)?;
                (
                    &[],
                    cell.get()
                        .and_then(|index| index.bodies.get(body))
                        .and_then(|targets| targets.get(target))
                        .map_or(&[], Vec::as_slice),
                )
            } else {
                (references, &[])
            };
        let scanned = scan
            .iter()
            .map(move |&(owner, block)| {
                use crate::mir::Terminator;
                meter.work(1)?;
                if owner != body {
                    return Ok(None);
                }
                let prior = program
                    .bodies
                    .get(body)
                    .and_then(|b| b.blocks.get(block))
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?;
                let reaches = match &prior.terminator {
                    Terminator::Goto(to)
                    | Terminator::Call { target: to, .. } => *to == target,
                    Terminator::Test { pass, fail, .. } => {
                        *pass == target || *fail == target
                    }
                    Terminator::Switch {
                        cases, otherwise, ..
                    } => {
                        meter.work(
                            u64::try_from(cases.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        *otherwise == Some(target)
                            || cases.iter().any(|(_, to)| *to == target)
                    }
                    Terminator::Return | Terminator::Unreachable => false,
                };
                Ok(reaches.then_some(block))
            })
            .filter_map(Result::transpose);
        Ok(scanned.chain(indexed.iter().map(|&p| {
            meter.work(1)?;
            Ok(p)
        })))
    }
}
