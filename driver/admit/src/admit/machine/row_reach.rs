#![deny(clippy::wildcard_enum_match_arm)]

//! The declared members the written rows of a member may call. A walk over a
//! packed value picks a row by the value's tag, so no static type names the
//! row: the code of every row is read instead, without an instance of it.
use super::{
    checked_native, hir, native_members, visit_predicate_tests, walked_labels,
    NativeMembers, Rc, RunMeter, Type,
};
use crate::admit::{Locator, RunError};
use crate::mir::{Callee, Operand, Rvalue, Statement, Terminator};
use crate::value::{typework, Value};
use crate::vm::shape::InvocationShape;
use alloc::vec::Vec;

/// A declared member that read code may call.
pub struct RowCall {
    pub declaration: usize,
    /// The call's body and block; `None` for a declared row, which a walk or
    /// a dispatch calls by itself.
    pub site: Option<(usize, usize)>,
    /// How many arguments the call supplies.
    pub arity: usize,
}

/// The declared members, host and prelude, that a written row of the
/// `labels` members may call, directly or through the code it runs.
///
/// Every call in read code names its target, except the call of a function
/// value. Where the calling body itself made that function ([`Made`]), its
/// body is read already. Any other function value may be any function the
/// run can hold: one made by read code or by the code of the run, whose
/// bodies are `run`, or one in a global that either reads. All of that
/// code then counts as read. Where a value came from is never asked, as no
/// type shows every way a function moves. A function in a Host reply is
/// traced when the reply arrives.
pub fn row_calls(
    prepared: &super::PreparedProgram,
    machine: &super::Machine,
    run: &[usize],
    labels: &[&'static str],
    meter: &Rc<RunMeter>,
) -> Result<Vec<RowCall>, RunError> {
    let program = prepared.program();
    let mut reach = Reach::new(program, meter)?;
    for label in labels {
        reach.label(label)?;
    }
    let mut run = run.iter();
    loop {
        if let Some(body) = reach.pending.pop() {
            reach.body(body)?;
        } else if !reach.any_function {
            return Ok(reach.calls);
        } else if let Some(&body) = run.next() {
            reach.root(body)?;
        } else if let Some(global) = reach.stored.pop() {
            if let Some(value) =
                prepared.known_global(machine, program, global, meter)?
            {
                reach.functions(value)?;
            }
        } else {
            return Ok(reach.calls);
        }
    }
}

/// What the writes of a local put there. The number is how many arguments
/// the function takes, the fewest of all writes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Made {
    /// Always a function that this body makes or names.
    Function(usize),
    /// Always such a function beside an argument admitted for it.
    Admitted(usize),
    /// Anything else.
    Other,
}

impl Made {
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Function(a), Self::Function(b)) => Self::Function(a.min(b)),
            (Self::Admitted(a), Self::Admitted(b)) => Self::Admitted(a.min(b)),
            _ => Self::Other,
        }
    }
}

pub(super) struct Reach<'a> {
    program: &'a crate::mir::Program,
    meter: &'a Rc<RunMeter>,
    /// The bodies, constants and globals met; each is read once.
    pub(super) bodies: Vec<bool>,
    constants: Vec<bool>,
    globals: Vec<bool>,
    /// For each member whose rows are met, the fewest arguments a row takes
    /// itself.
    members: Vec<Option<usize>>,
    /// Bodies met but not read.
    pending: Vec<usize>,
    /// Globals met whose stored values are not visited.
    pub(super) stored: Vec<usize>,
    calls: Vec<RowCall>,
    /// Whether read code may call a function its own body did not make.
    pub(super) any_function: bool,
}

impl<'a> Reach<'a> {
    pub(super) fn new(
        program: &'a crate::mir::Program,
        meter: &'a Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let tables = program.tables.borrow();
        let counts = [
            program.bodies.len(),
            program.constants.len(),
            tables.definitions.len(),
            tables.dispatch.len(),
        ];
        meter.nodes(4)?;
        for count in counts {
            meter.edges(count)?;
        }
        let [bodies, constants, globals, members] = counts;
        Ok(Self {
            program,
            meter,
            bodies: alloc::vec![false; bodies],
            constants: alloc::vec![false; constants],
            globals: alloc::vec![false; globals],
            members: alloc::vec![None; members],
            pending: Vec::new(),
            stored: Vec::new(),
            calls: Vec::new(),
            any_function: false,
        })
    }

    fn root(&mut self, body: usize) -> Result<(), RunError> {
        self.meter.work(1)?;
        let met = self.bodies.get_mut(body).ok_or_else(invalid)?;
        if !core::mem::replace(met, true) {
            self.meter.edges(1)?;
            self.pending.push(body);
        }
        Ok(())
    }

    /// The functions `value` holds, also as captures of another, and the
    /// tests attached to them, which their calls run.
    fn functions(&mut self, value: &Value) -> Result<(), RunError> {
        let meter = self.meter;
        crate::vm::retained::visit_values(value, meter, |value| {
            if let Value::Function(function) = value {
                self.root(function.body)?;
                for guard in &function.guards {
                    self.tests(&guard.predicate)?;
                }
            }
            Ok(())
        })
    }

    /// Code or members that are not known here: any row and any function.
    fn unknown(&mut self) -> Result<(), RunError> {
        self.any_function = true;
        for member in 0..self.members.len() {
            self.member(member)?;
        }
        Ok(())
    }

    fn call(
        &mut self,
        declaration: usize,
        site: Option<(usize, usize)>,
        arity: usize,
    ) -> Result<(), RunError> {
        self.meter.edges(1)?;
        self.calls.push(RowCall {
            declaration,
            site,
            arity,
        });
        Ok(())
    }

    /// Every row a walk of the member `label` may select.
    pub(super) fn label(&mut self, label: &str) -> Result<(), RunError> {
        let supplied = match label {
            "default" | "zero" => 0,
            "show" | "len" | "read" => 1,
            _ => 2,
        };
        let tables = self.program.tables.borrow();
        for (member, dispatch) in tables.dispatch.iter().enumerate() {
            self.meter.work(1)?;
            if dispatch.label == label {
                self.any_function |= supplied > self.member(member)?;
            }
        }
        Ok(())
    }

    /// Meet every row of `member`. Returns the fewest arguments one takes
    /// itself: more are applied to its result, a function made elsewhere.
    pub(super) fn member(&mut self, member: usize) -> Result<usize, RunError> {
        self.meter.work(1)?;
        let met = *self.members.get(member).ok_or_else(invalid)?;
        if let Some(fewest) = met {
            return Ok(fewest);
        }
        let program = self.program;
        let tables = program.tables.borrow();
        let dispatch = tables.dispatch.get(member).ok_or_else(invalid)?;
        let adapters = program
            .receiver_adapters
            .iter()
            .filter(|adapter| adapter.member == member);
        let mut fewest = usize::MAX;
        for row in &dispatch.rows {
            self.meter.work(1)?;
            fewest = fewest.min(match &row.target {
                // A member written as a value is applied to all of them.
                hir::Implementation::Definition { index, .. } => {
                    match program.definitions.get(*index).copied().flatten() {
                        Some(body) => self.arity(body)?,
                        None => 0,
                    }
                }
                hir::Implementation::Declared(_) => {
                    row.declared_arity.unwrap_or(0)
                }
                // The receiver; the field's value takes the others.
                hir::Implementation::Field(_) => 1,
                // The rows a derived walk meets are rows of this member.
                hir::Implementation::Derived { .. } => usize::MAX,
            });
        }
        self.meter.work(
            u64::try_from(program.receiver_adapters.len()).unwrap_or(1),
        )?;
        for adapter in adapters.clone() {
            fewest = fewest.min(self.arity(adapter.body)?);
        }
        // Kept first: the code of a row may call this member again.
        self.members[member] = Some(fewest);
        for row in &dispatch.rows {
            match &row.target {
                hir::Implementation::Definition { index, .. } => {
                    match program.definitions.get(*index).copied().flatten() {
                        Some(body) => self.root(body)?,
                        None => self.global(*index)?,
                    }
                }
                hir::Implementation::Declared(declaration) => {
                    let arity = row.declared_arity.unwrap_or(0);
                    self.call(*declaration, None, arity)?;
                    self.declared_row(*declaration, &row.ty, arity)?;
                }
                hir::Implementation::Field(_)
                | hir::Implementation::Derived { .. } => (),
            }
        }
        for adapter in adapters {
            self.root(adapter.body)?;
        }
        Ok(fewest)
    }

    fn arity(&self, body: usize) -> Result<usize, RunError> {
        Ok(self.program.bodies.get(body).ok_or_else(invalid)?.arity)
    }

    /// A prelude native behind a declared row. The function it calls is an
    /// argument of a call that is not known here.
    fn declared_row(
        &mut self,
        declaration: usize,
        ty: &Type,
        arity: usize,
    ) -> Result<(), RunError> {
        let tables = self.program.tables.borrow();
        let declared =
            tables.declarations.get(declaration).ok_or_else(invalid)?;
        if Some(declared.namespace) != tables.prelude_namespace {
            return Ok(());
        }
        let mut result = ty;
        for _ in 0..arity {
            self.meter.work(1)?;
            let Type::Function { result: next, .. } = result else {
                return self.unknown();
            };
            result = next;
        }
        self.native(&Callee::Native(declaration), declaration, result, None)
    }

    /// Read a global: its own body computes it, or an entry stored it.
    fn global(&mut self, index: usize) -> Result<(), RunError> {
        self.meter.work(1)?;
        let met = self.globals.get_mut(index).ok_or_else(invalid)?;
        if core::mem::replace(met, true) {
            return Ok(());
        }
        self.meter.edges(1)?;
        self.stored.push(index);
        if let Some(body) = self.program.globals.get(index).copied().flatten() {
            self.root(body)?;
        }
        Ok(())
    }

    pub(super) fn operands(
        &mut self,
        operands: &[Operand],
    ) -> Result<(), RunError> {
        let program = self.program;
        for operand in operands {
            self.meter.work(1)?;
            match operand {
                Operand::Const(index) => {
                    let met =
                        self.constants.get_mut(*index).ok_or_else(invalid)?;
                    if !core::mem::replace(met, true) {
                        self.functions(&program.constants[*index])?;
                    }
                }
                Operand::Global(index) => self.global(*index)?,
                Operand::Local(_)
                | Operand::Capture(_)
                | Operand::Hidden(_) => (),
            }
        }
        Ok(())
    }

    /// Read one body: what it calls, tests, makes and reads.
    pub(super) fn body(&mut self, index: usize) -> Result<(), RunError> {
        let program = self.program;
        let body = program.bodies.get(index).ok_or_else(invalid)?;
        let tables = program.tables.borrow();
        let contract = program
            .receiver_contexts
            .get(index)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract);
        if let Some(entry) = contract {
            let entry = tables.entries.get(entry).ok_or_else(invalid)?;
            self.tests(&entry.predicate)?;
        }
        let made = self.made(body)?;
        for (position, block) in body.blocks.iter().enumerate() {
            let mut operands = Vec::new();
            for statement in &block.statements {
                self.meter.work(1)?;
                let _ =
                    super::globals::in_statement(statement, &mut |operand| {
                        operands.push(*operand);
                        Ok(None)
                    });
                match statement {
                    Statement::Enter { entry, .. } => {
                        let entry =
                            tables.entries.get(*entry).ok_or_else(invalid)?;
                        self.tests(&entry.predicate)?;
                    }
                    Statement::Assign(_, value) => self.rvalue(value)?,
                    Statement::Charge(_)
                    | Statement::Store { .. }
                    | Statement::Push { .. }
                    | Statement::Pop
                    | Statement::Line(_) => (),
                }
            }
            let _ = super::globals::in_terminator(
                &block.terminator,
                &mut |operand| {
                    operands.push(*operand);
                    Ok(None)
                },
            );
            self.meter.edges(operands.len())?;
            self.operands(&operands)?;
            match &block.terminator {
                Terminator::Test { predicate, .. } => self.tests(predicate)?,
                Terminator::Call {
                    callee, args, dest, ..
                } => {
                    let result = body.locals.get(*dest).ok_or_else(invalid)?;
                    self.callee(
                        (index, position),
                        callee,
                        args,
                        &result.ty,
                        &made,
                    )?;
                }
                Terminator::Goto(_)
                | Terminator::Switch { .. }
                | Terminator::Return
                | Terminator::Unreachable => (),
            }
        }
        Ok(())
    }

    fn rvalue(&mut self, value: &Rvalue) -> Result<(), RunError> {
        match value {
            Rvalue::Closure { body, .. } => self.root(*body),
            Rvalue::Convert { predicate, .. } => self.tests(predicate),
            // Compile emits none; what it calls is not known here.
            Rvalue::Native { .. } => self.unknown(),
            // These move or build values and call nothing. The reader or
            // shower of a cast is a call of its own.
            Rvalue::Use(_)
            | Rvalue::Admit { .. }
            | Rvalue::Construct { .. }
            | Rvalue::Tuple(_)
            | Rvalue::Array(_)
            | Rvalue::Repeat { .. }
            | Rvalue::Field(..)
            | Rvalue::Length(_)
            | Rvalue::Wrap { .. }
            | Rvalue::Cast { .. }
            | Rvalue::Pack { .. } => Ok(()),
        }
    }

    /// What the locals of `body` hold; `None` for one that is never written.
    /// A parameter and the result of a call are [`Made::Other`]. A loop can
    /// bring a later write to an earlier read, so the body is passed over
    /// until nothing changes; each change only takes from what is known.
    fn made(
        &self,
        body: &crate::mir::Body,
    ) -> Result<Vec<Option<Made>>, RunError> {
        self.meter.nodes(1)?;
        self.meter.edges(body.locals.len())?;
        let mut made = alloc::vec![None; body.locals.len()];
        for parameter in made.iter_mut().skip(1).take(body.arity) {
            *parameter = Some(Made::Other);
        }
        loop {
            let mut changed = false;
            let mut write = |made: &mut [Option<Made>], local: usize, value| {
                let held = made.get_mut(local).ok_or_else(invalid)?;
                let joined = held.map_or(value, |held| held.and(value));
                changed |= *held != Some(joined);
                *held = Some(joined);
                Ok::<_, RunError>(())
            };
            for block in &body.blocks {
                self.meter.work(1)?;
                for statement in &block.statements {
                    self.meter.work(1)?;
                    if let Statement::Assign(dest, value) = statement {
                        let value = self.made_by(value, &made)?;
                        write(&mut made, *dest, value)?;
                    }
                }
                if let Terminator::Call { dest, .. } = &block.terminator {
                    write(&mut made, *dest, Made::Other)?;
                }
            }
            if !changed {
                return Ok(made);
            }
        }
    }

    fn made_by(
        &self,
        value: &Rvalue,
        made: &[Option<Made>],
    ) -> Result<Made, RunError> {
        let function = |operand| self.made_function(operand, made);
        Ok(match value {
            Rvalue::Use(value) => {
                function(value).map_or(Made::Other, Made::Function)
            }
            Rvalue::Closure { body, .. } => Made::Function(self.arity(*body)?),
            Rvalue::Admit { values, .. } => {
                function(&values[0]).map_or(Made::Other, Made::Admitted)
            }
            Rvalue::Field(Operand::Local(pair), 0) => {
                match made.get(*pair).copied().flatten() {
                    Some(Made::Admitted(takes)) => Made::Function(takes),
                    Some(Made::Function(_) | Made::Other) | None => Made::Other,
                }
            }
            Rvalue::Field(..)
            | Rvalue::Construct { .. }
            | Rvalue::Tuple(_)
            | Rvalue::Array(_)
            | Rvalue::Repeat { .. }
            | Rvalue::Length(_)
            | Rvalue::Wrap { .. }
            | Rvalue::Cast { .. }
            | Rvalue::Convert { .. }
            | Rvalue::Pack { .. }
            | Rvalue::Native { .. } => Made::Other,
        })
    }

    /// How many arguments the function in `operand` takes, if the body made
    /// or named it.
    fn made_function(
        &self,
        operand: &Operand,
        made: &[Option<Made>],
    ) -> Option<usize> {
        match operand {
            Operand::Local(local) => {
                match made.get(*local).copied().flatten() {
                    Some(Made::Function(takes)) => Some(takes),
                    Some(Made::Admitted(_) | Made::Other) | None => None,
                }
            }
            Operand::Const(index) => {
                let Value::Function(function) =
                    self.program.constants.get(*index)?
                else {
                    return None;
                };
                let body = self.program.bodies.get(function.body)?;
                body.arity.checked_sub(function.filled.len())
            }
            Operand::Capture(_) | Operand::Global(_) | Operand::Hidden(_) => {
                None
            }
        }
    }

    /// The bodies of the `where` tests `predicate` runs.
    fn tests(&mut self, predicate: &hir::Predicate) -> Result<(), RunError> {
        let tables = self.program.tables.borrow();
        let work = typework::Work::bounded(Rc::clone(self.meter));
        let mut tests = Vec::new();
        visit_predicate_tests(predicate, &tables, &work, &mut |test, _, _| {
            work.edges(1)?;
            tests.push(test);
            Ok(())
        })
        .map_err(|_| self.meter.exhausted().map_or_else(invalid, Into::into))?;
        for test in tests {
            match self.program.tests.get(test).copied().flatten() {
                Some(body) => self.root(body)?,
                None => self.unknown()?,
            }
        }
        Ok(())
    }

    fn callee(
        &mut self,
        site: (usize, usize),
        callee: &Callee,
        args: &[Operand],
        result: &Type,
        made: &[Option<Made>],
    ) -> Result<(), RunError> {
        let calls_made = |takes: Option<usize>, supplied: usize| {
            takes.is_some_and(|takes| supplied <= takes)
        };
        match callee {
            Callee::Body(body) => self.root(*body)?,
            // The Host cannot call a function it is given: only a reply can
            // bring it back.
            Callee::Host(declaration) => {
                self.call(*declaration, Some(site), args.len())?;
            }
            Callee::Native(declaration) => {
                self.call(*declaration, Some(site), args.len())?;
                self.native(callee, *declaration, result, Some((args, made)))?;
            }
            Callee::Derived { .. } => self.walks(callee, result)?,
            Callee::Dispatch { member, .. } => {
                self.any_function |= args.len() > self.member(*member)?;
            }
            Callee::Value(function) => {
                let takes = self.made_function(function, made);
                self.any_function |= !calls_made(takes, args.len());
            }
        }
        Ok(())
    }

    /// What a prelude native calls: rows of the members it walks, and the
    /// function among its arguments, if it takes one.
    fn native(
        &mut self,
        callee: &Callee,
        declaration: usize,
        result: &Type,
        supplied: Option<(&[Operand], &[Option<Made>])>,
    ) -> Result<(), RunError> {
        let native = checked_native(self.program, declaration, self.meter)?;
        if let Some(callback) = native.callback() {
            let takes = supplied.and_then(|(args, made)| {
                self.made_function(args.get(callback.parameter())?, made)
            });
            self.any_function |=
                takes.is_none_or(|takes| takes < callback.arity());
        }
        self.walks(callee, result)
    }

    /// The rows a native or a derived operation walks.
    fn walks(
        &mut self,
        callee: &Callee,
        result: &Type,
    ) -> Result<(), RunError> {
        let shape = InvocationShape::result_only(
            typework::copy_type(result, self.meter)?
                .0
                .pop()
                .ok_or_else(invalid)?,
        );
        if let Callee::Native(declaration) = callee {
            if matches!(
                native_members(self.program, *declaration, &shape, self.meter)?,
                NativeMembers::Unmodeled
            ) {
                self.unknown()?;
            }
        }
        for label in walked_labels(self.program, callee, &shape, self.meter)? {
            self.label(label)?;
        }
        Ok(())
    }
}

fn invalid() -> RunError {
    RunError::InvalidReference {
        at: Locator::default(),
    }
}
