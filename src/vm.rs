//! The machine: an interpreter over [`mir::Program`], the first backend
//! and the oracle the others must equal.
//!
//! A frame per body with its locals, on a heap vector; no operand stack
//! and no recursion, so a deep recursion grows the frames, never the
//! Rust stack, and nothing of the machine is on the Rust stack between
//! two steps. A native that calls back into the program (`map`, a
//! written `show` met on a walk) is a state machine in a native frame,
//! driven by the same loop. One machine serves a session: its globals
//! are the accepted lines' values and each line's program indexes the
//! shared tables.
pub(crate) mod admission;
mod assign;
mod budget;
mod calls;
mod casts;
mod defaults;
mod dispatch;
mod drive;
mod entries;
mod fits;
mod frames;
mod globals;
mod immediate;
mod merge;
mod natives;
mod order;
mod pending;
mod predicates;
mod resource;
mod standalone;
pub use standalone::{Execution, NativeRoute, Standalone};
mod step;
mod stepping;
mod walk;

use crate::{
    embed::{Outcome, Reply, Request},
    ir, mir,
    session::Withdrawn,
    token::Span,
    value::{Prelude, Reason, Value},
};
use alloc::{collections::VecDeque, rc::Rc, vec::Vec};
pub use frames::{BodyFrame, Frame, NativeFrame};
pub use natives::Natives;

/// A run that ended: the reason, at the node whose span this is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    /// The node's span, in the source `namespace` names.
    pub span: Span,
    /// The source the span is in, by `tables.namespaces`: `main` or
    /// `line N` for a session's lines, a file module's stem, a host
    /// module's name, `commands`, or `prelude`.
    pub namespace: usize,
    pub reason: Reason,
}

/// What a run observably did.
///
/// Every backend must reproduce it from the same unit and host replies
/// on a run no budget stops (`09-host.md` §Backend equivalence); where
/// a budget stops a run, and what it charged, are not part of it. A
/// host driver assembles it: the success and error output are the
/// bytes its sink policy wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub result: Result<Value, Fault>,
    pub trace: Vec<(Request, Reply)>,
    pub success: Vec<u8>,
    pub error: Vec<u8>,
}

/// Where a stepped run stopped ([`Machine::begin`]).
///
/// Stops are not observations: a stepped run makes the same host
/// requests, in the same order, and charges the same units as `run`.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    /// The top body frame is about to run the statement or terminator
    /// of IR node `node`; a block's charge is not a stop.
    Before(usize),
    /// The statement or call of IR node `node` wrote this value into
    /// its frame: an assignment, or a call's result landing in its
    /// destination. A marked pipe's or `||`'s result is one, whichever
    /// side it took.
    After(usize, Value),
    /// The run waits on a host request; [`Machine::answer`] replies.
    Request(Request),
    /// The run ended with its value or Fault.
    Done(Result<Value, Fault>),
}

/// Why a run cannot take host input: its last top-level line is not a
/// function of one open spot.
///
/// `spots` is how many open spots the line
/// has: `0` for a value that is not a function, a binding, or no line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputError {
    pub spots: usize,
}

/// The type of the spot host input enters: the program's last
/// top-level line must be a function of one open spot
/// (`09-host.md` §Input, output and observation).
///
/// # Errors
/// [`InputError`] with the line's open spots when it has another
/// number of them.
pub fn input_spot(program: &mir::Program) -> Result<ir::Type, InputError> {
    let tables = program.tables.borrow();
    borrowed_input_spot(program, &tables).cloned()
}

fn borrowed_input_spot<'a>(
    program: &'a mir::Program,
    tables: &'a ir::Tables,
) -> Result<&'a ir::Type, InputError> {
    let mut ty = &program.bodies[program.main].locals[0].ty;
    let mut spots = 0;
    let mut spot = None;
    loop {
        match ty {
            ir::Type::Session(index) => {
                match tables.session_meanings.get(*index) {
                    Some(Some(fixed)) => ty = fixed,
                    _ => break,
                }
            }
            ir::Type::Function { parameter, result } => {
                spots += 1;
                spot.get_or_insert(parameter);
                ty = result;
            }
            _ => break,
        }
    }
    match spot {
        Some(spot) if spots == 1 => Ok(spot.as_ref()),
        _ => Err(InputError { spots }),
    }
}

/// Host input over the run in progress: owed to the function the last
/// line of node `line` makes, or applied to it.
#[derive(Debug)]
enum Input {
    Owed { value: Value, line: usize },
    Applied { line: usize },
}

/// Which body of a run is in progress: a module's init, by its
/// position in `Program.inits`, or the main.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Init(usize),
    Main,
}

#[derive(Debug)]
struct EnvironmentEntry {
    key: usize,
    value: Value,
    /// Original live frame index, body and With node; absent in legacy mode.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "read only by the test-only `vm::admission::visit_environment`"
        )
    )]
    origin: Option<(usize, usize, usize)>,
}

/// The machine of one session.
#[derive(Debug)]
pub struct Machine {
    /// Each value definition's stored value, by definition index.
    globals: Vec<Option<Value>>,
    /// Which modules ran their init body, by module index.
    initialized: Vec<bool>,
    /// The units each run may spend; `None` is unbounded.
    budget: Option<u64>,
    charged: u64,
    pub(crate) ordinary_resources: bool,
    admission_meter: Option<Rc<crate::admission::RunMeter>>,
    admission_shapes: Vec<Option<Rc<crate::compile::admission::BodyShape>>>,
    frames: frames::Frames,
    /// The natives, chosen once per tables; rebuilt when the tables grew.
    natives: Option<(usize, Rc<Natives>)>,
    /// The prelude's meanings, found once per tables.
    prelude: Option<(usize, Rc<Prelude>)>,
    /// The body of the run in progress; `None` between runs.
    stage: Option<Stage>,
    /// The host call an owed reply answers.
    waiting: Option<Owed>,
    /// The `with` keys and values open, outermost first.
    environment: Vec<EnvironmentEntry>,
    /// Every program run so far, joined: the bodies frames and function
    /// values index.
    program: Option<Rc<mir::Program>>,
    /// Whether the run in progress was begun stepped.
    stepping: bool,
    /// The stops a stepped run reached and has not handed out yet.
    stops: VecDeque<Stop>,
    /// Each main expression line's value in the run in progress or the
    /// last one, with the line's IR node.
    lines: Vec<(usize, Value)>,
    /// The host input of the run in progress, if it takes one.
    input: Option<Input>,
    retained_entry: Option<admission::RetainedCall>,
}

impl Drop for Machine {
    fn drop(&mut self) {
        self.truncate_globals(0);
        self.admission_meter = None;
        self.admission_shapes.clear();
        self.frames.clear();
        self.natives = None;
        self.prelude = None;
        self.waiting = None;
        self.clear_environment();
        release_program(&mut self.program);
        self.clear_stops();
        self.clear_lines();
        self.clear_input();
        self.retained_entry = None;
    }
}

fn release_program(program: &mut Option<Rc<mir::Program>>) {
    if let Some(mut program) = program.take() {
        if Rc::strong_count(&program) == 1 {
            crate::compile::admission::drain_program(Rc::make_mut(
                &mut program,
            ));
        }
    }
}

/// What a frame's caller does with the returned value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Return {
    /// Write the local of the body frame below and continue there.
    Into {
        dest: usize,
        block: usize,
        statement: usize,
    },
    /// Continue the body frame below at `pass` or `fail` by the Bool.
    Branch { pass: usize, fail: usize },
    /// Publish guarded spots to the existing callee without a source stop.
    Arguments {
        body: usize,
        arity: usize,
        node: usize,
    },
    /// Resume the native frame below with the value.
    Resume,
    /// Continue the body frame below where it stands; the value is
    /// dropped (a passed entry).
    Continue,
    /// Store a global the body frame below read unset, then let it
    /// retry the step that read it.
    Store(usize),
    /// The run's result.
    Finish,
}

/// A host call waiting on its reply: where the value goes, the call's
/// node, and the type its declaration gives the value at this call.
#[derive(Debug)]
pub(crate) struct Owed {
    back: Return,
    expected: resource::Frozen,
    shape: Option<admission::InvocationShape>,
    refused: bool,
    site: Fault,
}

/// What a step decided.
pub(crate) enum Flow {
    /// Keep stepping.
    Continue,
    /// The last frame returned this value.
    Done(Value),
    /// A host call: the run waits for its reply.
    Request(Request),
}

impl Machine {
    fn truncate_globals(&mut self, from: usize) {
        let from = from.min(self.globals.len());
        for value in self.globals.drain(from..).flatten() {
            crate::value::resource::Values::drain(value);
        }
    }
    fn store_global(&mut self, definition: usize, value: Value) {
        if let Some(old) = self.globals[definition].take() {
            crate::value::resource::Values::drain(old);
        }
        self.globals[definition] = Some(value);
    }
    fn clear_environment(&mut self) {
        for entry in self.environment.drain(..) {
            crate::value::resource::Values::drain(entry.value);
        }
    }
    fn clear_lines(&mut self) {
        for (_, value) in self.lines.drain(..) {
            crate::value::resource::Values::drain(value);
        }
    }
    fn clear_input(&mut self) {
        if let Some(Input::Owed { value, .. }) = self.input.take() {
            crate::value::resource::Values::drain(value);
        }
    }
    fn clear_stops(&mut self) {
        while let Some(stop) = self.stops.pop_front() {
            match stop {
                Stop::After(_, value) | Stop::Done(Ok(value)) => {
                    crate::value::resource::Values::drain(value);
                }
                Stop::Request(Request::Call {
                    arguments,
                    environment,
                    ..
                }) => {
                    drop(crate::value::resource::Values(arguments));
                    for (_, value) in environment {
                        crate::value::resource::Values::drain(value);
                    }
                }
                Stop::Before(_)
                | Stop::Done(Err(_))
                | Stop::Request(Request::File { .. }) => (),
            }
        }
    }

    /// A machine with a budget of charge units for each run it makes,
    /// or none for unbounded runs; a run that cannot pay Faults
    /// `Budget` at the first unpaid node.
    #[must_use]
    pub const fn new(budget: Option<u64>) -> Self {
        Self {
            globals: Vec::new(),
            initialized: Vec::new(),
            budget,
            charged: 0,
            ordinary_resources: false,
            admission_meter: None,
            admission_shapes: Vec::new(),
            frames: frames::Frames::new(),
            natives: None,
            prelude: None,
            stage: None,
            waiting: None,
            environment: Vec::new(),
            program: None,
            stepping: false,
            stops: VecDeque::new(),
            lines: Vec::new(),
            input: None,
            retained_entry: None,
        }
    }

    /// The charge units of the run in progress, or of the last run.
    #[must_use]
    pub const fn charged(&self) -> u64 {
        self.charged
    }

    /// The budget of each run; `None` is unbounded.
    #[must_use]
    pub const fn budget(&self) -> Option<u64> {
        self.budget
    }

    /// The budget of the runs to come; `None` is unbounded.
    pub const fn set_budget(&mut self, budget: Option<u64>) {
        self.budget = budget;
    }

    /// Stop unfinished execution without invoking the host or undoing effects.
    ///
    /// Returns true only when an active run was abandoned. False leaves an
    /// already queued stepped terminal result intact: consume that `Stop::Done`
    /// as success or Fault, not abandonment. Repeated abandonment is a no-op.
    /// Prior globals, module initialization, program, lines and charges remain;
    /// a session driver separately withdraws an abandoned line when needed.
    /// Invalidate the driver's pending-call association first and discard late
    /// replies before starting another run; this method does not identify replies.
    #[must_use]
    pub fn abandon(&mut self) -> bool {
        if self.stage.is_none() {
            return false;
        }
        self.end();
        self.clear_stops();
        self.stepping = false;
        true
    }

    /// Forget what a withdrawn session line added, whether its run
    /// completed or Faulted: its values and the module inits it ran,
    /// so that giving the line again runs them again.
    pub fn withdraw(&mut self, withdrawn: &Withdrawn) {
        self.truncate_globals(withdrawn.definitions);
        self.initialized.truncate(withdrawn.modules);
        if let Some(program) = self.program.as_mut() {
            merge::forget(
                Rc::make_mut(program),
                withdrawn.definitions,
                withdrawn.tests,
            );
        }
        // Both are found per tables length, which the next line may
        // reach again with other contents.
        self.natives = None;
        self.prelude = None;
    }

    /// The frames of the run in progress, the innermost last; empty
    /// between runs.
    #[must_use]
    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    /// The values the runs so far stored for value definitions, by
    /// index into `Tables.definitions`, in that order; a definition not
    /// yet run, or withdrawn, is absent. Reading changes no run.
    pub fn globals(&self) -> impl Iterator<Item = (usize, &Value)> {
        self.globals
            .iter()
            .enumerate()
            .filter_map(|(definition, value)| {
                Some((definition, value.as_ref()?))
            })
    }

    /// Run a program: each module's init body not yet run, then the
    /// main; its value, the Fault that ended it, or the host request it
    /// waits on.
    ///
    /// # Panics
    /// On a checker or compiler invariant broken by the program, a
    /// crate defect.
    pub fn run(
        &mut self,
        program: &mir::Program,
    ) -> Outcome<Result<Value, Fault>> {
        let program = self.open(program);
        self.advance(&program)
    }

    /// Run a program as [`Machine::run`] does, then apply the function
    /// its last line makes to host input: the run's value, and that
    /// line's in `lines`, is the function's result. Input without the
    /// shape of the spot's type ([`input_spot`]) Faults `Host` "the
    /// input is not a T" at that line before the run starts; input that
    /// fails the spot's own limit ([`mir::Program::input`]) Faults
    /// `Failed` at that line once the modules have run, before the body.
    ///
    /// # Errors
    /// [`InputError`], before any effect, when the last line is not a
    /// function of one open spot.
    ///
    /// # Panics
    /// As [`Machine::run`].
    pub fn run_with_input(
        &mut self,
        program: &mir::Program,
        input: Value,
    ) -> Result<Outcome<Result<Value, Fault>>, InputError> {
        {
            let tables = program.tables.borrow();
            borrowed_input_spot(program, &tables)?;
        }
        let line = program.bodies[program.main].node;
        let program = self.open(program);
        if let Err(reason) = self.admit_input(&program, &input) {
            self.end();
            return Ok(Outcome::Done(Err(Self::fault(&program, line, reason))));
        }
        self.clear_input();
        self.input = Some(Input::Owed { value: input, line });
        Ok(self.advance(&program))
    }

    fn admit_input(
        &mut self,
        program: &mir::Program,
        input: &Value,
    ) -> Result<(), Reason> {
        let work = self.resource_work();
        let result = {
            let tables = program.tables.borrow();
            let spot = borrowed_input_spot(program, &tables)
                .expect("validated input arity");
            resource::Frozen::capture(spot, &tables, self.prelude(), &work)
                .and_then(|expected| {
                    if expected.fits(input, &tables, &work)? {
                        Ok(())
                    } else {
                        Err(expected.input_mismatch())
                    }
                })
        };
        self.pay(work.spent())?;
        result
    }

    /// Join a run's program, size the machine to it and reset the run.
    fn open(&mut self, program: &mir::Program) -> Rc<mir::Program> {
        self.open_prepared(program, |_, _, _| {
            Ok::<(), core::convert::Infallible>(())
        })
        .expect("ordinary preparation cannot fail")
    }

    fn open_prepared<E>(
        &mut self,
        program: &mir::Program,
        prepare: impl FnOnce(
            &mut Self,
            &mir::Program,
            &[Option<usize>],
        ) -> Result<(), E>,
    ) -> Result<Rc<mir::Program>, E> {
        let (fresh, mapping) =
            merge::merge_with_map(&mut self.program, program);
        if fresh {
            self.truncate_globals(0);
            self.initialized.clear();
            self.natives = None;
            self.prelude = None;
        }
        let program = self.joined();
        prepare(self, &program, &mapping)?;
        self.prepare(&program);
        self.reset_run();
        Ok(program)
    }

    const fn has_checked_context(&self) -> bool {
        self.admission_meter.is_some() || !self.admission_shapes.is_empty()
    }

    fn reset_run(&mut self) {
        self.retained_entry = None;
        self.charged = 0;
        self.frames.clear();
        self.clear_environment();
        self.waiting = None;
        self.stage = Some(Stage::Init(0));
        self.stepping = false;
        self.clear_stops();
        self.clear_lines();
        self.clear_input();
    }

    /// Each main expression line's value, with the line's IR node, in
    /// line order: the run in progress or the last one. A line whose
    /// run ended before it is absent. Reading changes nothing.
    #[must_use]
    pub fn lines(&self) -> &[(usize, Value)] {
        &self.lines
    }

    /// Every program run so far, joined: the bodies that frames and
    /// function values index, renumbered from each run's program.
    #[must_use]
    pub fn program(&self) -> Option<&mir::Program> {
        self.program.as_deref()
    }

    fn joined(&self) -> Rc<mir::Program> {
        Rc::clone(self.program.as_ref().expect("a program ran"))
    }

    /// Answer the owed host request and continue the run, with the
    /// program `run` was given: the value goes where the call wanted
    /// it; a failure, or a value that does not have the shape of the
    /// type the call declared, Faults `Host` at the call.
    ///
    /// # Panics
    /// When no host request is owed, or on a reply of another kind.
    pub fn reply(
        &mut self,
        program: &mir::Program,
        reply: Reply,
    ) -> Outcome<Result<Value, Fault>> {
        let joined = self.joined();
        debug_assert!(Rc::ptr_eq(&joined.tables, &program.tables));
        let program = &*joined;
        let flow = self.replied(program, reply);
        self.settle(program, flow)
            .unwrap_or_else(|| self.advance(program))
    }

    /// The owed call's reply delivered, or the Fault it makes.
    fn replied(
        &mut self,
        program: &mir::Program,
        reply: Reply,
    ) -> Result<Flow, Fault> {
        let Owed {
            back,
            expected,
            shape: _,
            refused,
            mut site,
        } = self.waiting.take().expect("a host request is owed");
        match reply {
            Reply::Value(_) if refused => {
                site.reason = Reason::Budget;
                Err(site)
            }
            Reply::Value(Ok(value)) => {
                let work = self.resource_work();
                let fits =
                    expected.fits(&value, &program.tables.borrow(), &work);
                let paid = self.pay(work.spent());
                let reason = match paid.and(fits) {
                    Ok(true) => None,
                    Ok(false) => Some(expected.mismatch()),
                    Err(reason) => Some(reason),
                };
                if let Some(reason) = reason {
                    site.reason = reason;
                    return Err(site);
                }
                self.deliver(program, value, back)
            }
            Reply::Value(Err(message)) => {
                site.reason = Reason::Host(message);
                Err(site)
            }
            Reply::File(_) => panic!("a host call takes a value reply"),
        }
    }

    /// Step the run until it ends or asks the host; each body of the
    /// stage in turn, from an empty frame stack.
    fn advance(
        &mut self,
        program: &mir::Program,
    ) -> Outcome<Result<Value, Fault>> {
        if self.retained_entry.is_some() {
            let fault = Self::fault(
                program,
                program.bodies[program.main].node,
                Reason::Host(
                    "a retained entry requires the stepping driver".into(),
                ),
            );
            self.end();
            return Outcome::Done(Err(fault));
        }
        loop {
            if self.frames.is_empty() {
                if let Err(fault) = self.enter_next(program) {
                    return self
                        .settle(program, Err(fault))
                        .expect("a fault settles the run");
                }
            }
            let flow = self.step(program);
            if let Some(outcome) = self.settle(program, flow) {
                return outcome;
            }
        }
    }

    /// The body the stage runs next: the first init not yet run from
    /// the stage's position, else the main.
    fn next_body(
        &self,
        program: &mir::Program,
    ) -> Result<(Option<Stage>, usize), Reason> {
        let work = self.resource_work().independent();
        work.proof(1)?;
        if let Some(Stage::Init(position)) = self.stage {
            for (offset, (module, body)) in
                program.inits[position..].iter().enumerate()
            {
                work.proof(1)?;
                if self
                    .retained_entry
                    .as_ref()
                    .is_some_and(|entry| !entry.allows_module(*module))
                {
                    continue;
                }
                if !self.initialized[*module] {
                    return Ok((Some(Stage::Init(position + offset)), *body));
                }
            }
            return Ok((Some(Stage::Main), program.main));
        }
        Ok((self.stage, program.main))
    }

    /// What a step means for the run: keep going (`None`), or the
    /// outcome to return.
    fn settle(
        &mut self,
        program: &mir::Program,
        flow: Result<Flow, Fault>,
    ) -> Option<Outcome<Result<Value, Fault>>> {
        match flow {
            Ok(Flow::Continue) => None,
            Ok(Flow::Request(request)) => Some(Outcome::Request(request)),
            Ok(Flow::Done(value)) => {
                self.frames.clear();
                if let Some(Stage::Init(position)) = self.stage {
                    let (module, _) = program.inits[position];
                    self.initialized[module] = true;
                    self.stage = Some(Stage::Init(position + 1));
                    return None;
                }
                match self.input.take() {
                    Some(Input::Owed { value: input, line }) => {
                        return self.apply_input(program, &value, input, line);
                    }
                    Some(Input::Applied { line }) => {
                        self.lines.push((line, value.clone()));
                    }
                    None => {}
                }
                self.end();
                Some(Outcome::Done(Ok(value)))
            }
            Err(fault) => {
                self.end();
                Some(Outcome::Done(Err(fault)))
            }
        }
    }

    fn end(&mut self) {
        self.retained_entry = None;
        self.frames.clear();
        self.clear_environment();
        self.waiting = None;
        self.stage = None;
        self.clear_input();
    }

    /// Call the main's function value with the host input; its result
    /// takes the place of the function as the last line's value.
    fn apply_input(
        &mut self,
        program: &mir::Program,
        function: &Value,
        input: Value,
        line: usize,
    ) -> Option<Outcome<Result<Value, Fault>>> {
        self.clear_input();
        self.input = Some(Input::Applied { line });
        // The input passes its spot's own limit as an argument would: the
        // guarded copy tests it before the body runs (09-host).
        let guarded = match (program.input, function) {
            (Some(entry), Value::Function(closure)) => {
                let predicate =
                    program.tables.borrow().entries[entry].predicate.clone();
                match self.guard_with_witnesses(
                    program,
                    closure,
                    entry,
                    &predicate,
                    &Rc::from(Vec::new()),
                ) {
                    Ok(guarded) => Some(guarded),
                    Err(reason) => {
                        return self.settle(
                            program,
                            Err(Self::fault(program, line, reason)),
                        );
                    }
                }
            }
            _ => None,
        };
        let flow = self.call_value(
            program,
            guarded.as_ref().unwrap_or(function),
            alloc::vec![input],
            Return::Finish,
            line,
        );
        self.settle(program, flow)
    }

    pub(super) fn host_shaped(
        &mut self,
        program: &mir::Program,
        declaration: usize,
        arguments: Vec<Value>,
        shape: admission::InvocationShape,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut arguments = crate::value::resource::Values(arguments);
        let work = self.resource_work();
        let expected = resource::Frozen::capture(
            shape.result(),
            &program.tables.borrow(),
            self.prelude(),
            &work,
        );
        self.pay(work.spent())
            .map_err(|reason| Self::fault(program, node, reason))?;
        let expected =
            expected.map_err(|reason| Self::fault(program, node, reason))?;
        work.allocation(1, self.environment.len(), self.environment.len())
            .map_err(|reason| Self::fault(program, node, reason))?;
        self.waiting = Some(Owed {
            back,
            expected,
            shape: self.has_checked_context().then_some(shape),
            refused: false,
            site: Self::fault(program, node, Reason::Budget),
        });
        Ok(Flow::Request(Request::Call {
            declaration,
            arguments: core::mem::take(&mut arguments.0),
            environment: self
                .environment
                .iter()
                .map(|entry| (entry.key, entry.value.clone()))
                .collect(),
        }))
    }

    fn resource_work(&self) -> resource::Work {
        let left = self.budget.map(|limit| limit.saturating_sub(self.charged));
        self.admission_meter
            .as_ref()
            .map_or_else(
                || resource::Work::new(left),
                |meter| {
                    resource::Work::bounded_with_left(Rc::clone(meter), left)
                },
            )
            .with_pricing(self.ordinary_resources)
    }

    /// The exact frozen direct resource result of the currently pending Host call.
    ///
    /// # Errors
    /// Returns `NoPendingCall` outside a Call or `NotResourceResult` for a
    /// composite/ordinary result. It never guesses a nested resource position.
    pub fn pending_resource_type(
        &self,
    ) -> Result<
        crate::value::resource::ResourceType,
        crate::value::resource::ResourceError,
    > {
        let owed = self
            .waiting
            .as_ref()
            .ok_or(crate::value::resource::ResourceError::NoPendingCall)?;
        if owed.refused {
            return Err(crate::value::resource::ResourceError::Budget);
        }
        owed.expected.direct()
    }

    /// Select a resource type from the same frozen expectation used to admit a reply.
    ///
    /// # Errors
    /// A bad ordinal/kind reports its zero-based path step. An expectation which
    /// cannot expose resources returns `NotResourceResult` before path validation.
    /// Budget refusal remains pending until reply/answer or abandonment; stop Host
    /// work and submit the normal reply to observe the captured Budget terminal.
    ///
    /// # Panics
    /// On an internal defect which removes the owed call during projection.
    pub fn pending_resource_type_at(
        &mut self,
        path: &[crate::value::resource::ResourceStep],
    ) -> Result<
        crate::value::resource::ResourceType,
        crate::value::resource::ResourceError,
    > {
        use crate::value::resource::ResourceError;
        let owed = self.waiting.as_ref().ok_or(ResourceError::NoPendingCall)?;
        if owed.refused {
            return Err(ResourceError::Budget);
        }
        if path.is_empty() {
            return owed.expected.direct();
        }
        let work = self.resource_work();
        let result = owed.expected.project(path, &work);
        let paid = self.pay(work.spent());
        if paid.is_err() || matches!(result, Err(ResourceError::Budget)) {
            self.waiting
                .as_mut()
                .expect("projection keeps the call pending")
                .refused = true;
            return Err(ResourceError::Budget);
        }
        result
    }

    /// Size the globals and modules to the tables; refresh the natives
    /// and the prelude when the tables grew.
    fn prepare(&mut self, program: &mir::Program) {
        let tables = program.tables.borrow();
        if self.globals.len() < tables.definitions.len() {
            self.globals.resize(tables.definitions.len(), None);
        }
        if self.initialized.len() < tables.modules.len() {
            self.initialized.resize(tables.modules.len(), false);
        }
        let declarations = tables.declarations.len();
        // A later entry can first reach a member without a new declaration.
        if self
            .natives
            .as_ref()
            .map(|(len, natives)| (*len, natives.dispatches))
            != Some((declarations, tables.dispatch.len()))
        {
            self.natives = Some((declarations, Rc::new(Natives::new(&tables))));
        }
        let meanings = tables.meanings.len();
        if self.prelude.as_ref().map(|(len, _)| *len) != Some(meanings) {
            self.prelude = Some((meanings, Rc::new(Prelude::new(&tables))));
        }
    }

    pub(crate) fn natives(&self) -> Rc<Natives> {
        Rc::clone(&self.natives.as_ref().expect("prepared").1)
    }

    pub(crate) fn prelude(&self) -> Rc<Prelude> {
        Rc::clone(&self.prelude.as_ref().expect("prepared").1)
    }

    /// A Fault at a node, located in the node's source.
    pub(crate) fn fault(
        program: &mir::Program,
        node: usize,
        reason: Reason,
    ) -> Fault {
        let tables = program.tables.borrow();
        let node = &tables.nodes[node];
        Fault {
            span: node.span,
            namespace: node.namespace,
            reason,
        }
    }

    /// A type with the frame's witnesses, charged before resource-capable copies.
    pub(crate) fn substitute(
        &mut self,
        program: &mir::Program,
        ty: &ir::Type,
    ) -> Result<ir::Type, Reason> {
        self.substitute_charged(program, ty, false)
    }

    pub(super) fn substitute_charged(
        &mut self,
        program: &mir::Program,
        ty: &ir::Type,
        callable: bool,
    ) -> Result<ir::Type, Reason> {
        let budgeted = callable
            || (!self.ordinary_resources
                && program.tables.borrow().has_resources);
        let work = if budgeted {
            self.resource_work()
        } else {
            self.resource_work().independent()
        };
        let copied = {
            let Some(Frame::Body(frame)) = self.frames.last() else {
                unreachable!("body frame")
            };
            let body = &program.bodies[frame.body];
            let tables = program.tables.borrow();
            resource::materialize(
                ty,
                &body.hidden,
                &frame.meanings,
                &tables,
                &work,
                &mut Ok,
            )
        };
        if budgeted {
            self.pay(work.spent())?;
        }
        Ok(copied?.0.pop().expect("copied type"))
    }
}

#[cfg(test)]
mod machine_owner_tests {
    extern crate std;
    use super::*;
    use crate::value::resource::Values;

    #[test]
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn original_machine_release_sites_drain_deep_values_after_exhaustion() {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                for owner in 0..9 {
                    let leaf = Rc::new(alloc::vec![Value::Int(7)]);
                    let weak = Rc::downgrade(&leaf);
                    let mut value = Value::Seq(leaf);
                    for _ in 0..20_000 {
                        value = Value::Tuple(Rc::new(alloc::vec![value]));
                    }
                    let meter = Rc::new(crate::admission::RunMeter::new(
                        crate::admission::RunLimits {
                            work: 0,
                            ..crate::admission::RunLimits::default()
                        },
                    ));
                    assert!(meter.work(1).is_err());
                    let charges = meter.charges();
                    let mut machine = Machine::new(None);
                    machine.admission_meter = Some(Rc::clone(&meter));
                    // Mechanical owner stress only: no synthetic state is admitted or run.
                    match owner {
                        0 => {
                            machine.globals.push(Some(value));
                            machine.store_global(0, Value::Unit);
                        }
                        1 => {
                            machine.globals.push(Some(value));
                            machine.truncate_globals(0);
                        }
                        2 => {
                            machine.environment.push(EnvironmentEntry {
                                key: 0,
                                value,
                                origin: None,
                            });
                            machine.clear_environment();
                        }
                        3 => {
                            machine.stops.push_back(Stop::After(0, value));
                            machine.clear_stops();
                        }
                        4 => {
                            machine.stops.push_back(Stop::Request(
                                Request::Call {
                                    declaration: 0,
                                    arguments: alloc::vec![value.clone()],
                                    environment: alloc::vec![(0, value)],
                                },
                            ));
                            machine.clear_stops();
                        }
                        5 => {
                            machine.lines.push((0, value));
                            machine.clear_lines();
                        }
                        6 => {
                            machine.input =
                                Some(Input::Owed { value, line: 0 });
                            machine.clear_input();
                        }
                        7 => {
                            machine.globals.push(Some(value.clone()));
                            machine.environment.push(EnvironmentEntry {
                                key: 0,
                                value: value.clone(),
                                origin: None,
                            });
                            machine
                                .stops
                                .push_back(Stop::Done(Ok(value.clone())));
                            machine.lines.push((0, value.clone()));
                            machine.input =
                                Some(Input::Owed { value, line: 0 });
                        }
                        _ => {
                            let program = Rc::new(mir::Program {
                                tables: Rc::new(core::cell::RefCell::new(
                                    ir::Tables::default(),
                                )),
                                host_contracts: None,
                                bodies: Vec::new(),
                                receiver_adapters: Vec::new(),
                                receiver_contexts: Vec::new(),
                                constants: alloc::vec![value],
                                definitions: Vec::new(),
                                tests: Vec::new(),
                                inits: Vec::new(),
                                globals: Vec::new(),
                                main: 0,
                                input: None,
                            });
                            let weak_program = Rc::downgrade(&program);
                            machine.program = Some(program);
                            release_program(&mut machine.program);
                            assert!(weak_program.upgrade().is_none());
                        }
                    }
                    drop(machine);
                    assert!(weak.upgrade().is_none());
                    assert_eq!(meter.charges(), charges);
                    assert_eq!(
                        meter.exhausted(),
                        Some(crate::admission::RunBound::Work)
                    );
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn dropping_machine_preserves_deep_external_alias_until_its_owner_releases()
    {
        std::thread::Builder::new().stack_size(64 * 1024).spawn(|| {
            for machine_first in [false,true] {
                let leaf = Rc::new(alloc::vec![Value::Int(42)]);
                let weak = Rc::downgrade(&leaf);
                let mut value = Value::Seq(leaf);
                for _ in 0..20_000 { value = Value::Tuple(Rc::new(alloc::vec![value])); }
                let mut machine = Machine::new(None);
                machine.globals.push(Some(value.clone()));
                machine.lines.push((0,value.clone()));
                if machine_first {
                    drop(machine);
                    let mut held = &value;
                    for _ in 0..20_000 { let Value::Tuple(parts) = held else { panic!("tuple") }; held=&parts[0]; }
                    assert!(matches!(held,Value::Seq(parts) if parts.as_slice()==[Value::Int(42)]));
                    Values::drain(value);
                } else {
                    Values::drain(value);
                    assert!(weak.upgrade().is_some());
                    drop(machine);
                }
                assert!(weak.upgrade().is_none());
            }
        }).unwrap().join().unwrap();
    }
}
