//! A launched program runs on a checked machine with offers from either
//! a replayed trace or the live std host.
//!
//! Every run is admitted by Core's gate before its first stop
//! ([`CheckedMachine::begin_with_input_from`]), and every host call is
//! dispatched to the handler selected at admission. The adapter
//! reads the run only through the machine's observation API (frames,
//! globals, lines, charges and [`RunView`]).
#![deny(clippy::wildcard_enum_match_arm)]
use crate::replay::Replay;
use fipe_admit::admit::{
    AcquireError, CallId, CheckedDeclarations, CheckedMachine, Checkpoint,
    Executable, HostCall, InputDescriptor, Offer, OfferLimits, Offers,
    RunError, RunLimits, RunView, Transport,
};
use fipe_embed::embed::Reply;
use fipe_hir::hir;
use fipe_host_runner::{HostRun, Refusal};
use fipe_value::value::Value;
use fipe_vm::vm::{Frame, Stop};
use std::{any::Any, rc::Rc, time::Duration};

/// What the adapter reads of a run.
pub trait Observe {
    fn frames(&self) -> &[Frame];
    fn globals(&self) -> Box<dyn Iterator<Item = (usize, &Value)> + '_>;
    fn lines(&self) -> &[(usize, Value)];
    fn charged(&self) -> u64;
    fn budget(&self) -> Option<u64>;
    fn view(&self) -> Option<RunView<'_>>;
}

impl<H> Observe for CheckedMachine<'static, H, Reply> {
    fn frames(&self) -> &[Frame] {
        Self::frames(self)
    }
    fn globals(&self) -> Box<dyn Iterator<Item = (usize, &Value)> + '_> {
        Box::new(Self::globals(self))
    }
    fn lines(&self) -> &[(usize, Value)] {
        Self::lines(self)
    }
    fn charged(&self) -> u64 {
        Self::charged(self)
    }
    fn budget(&self) -> Option<u64> {
        Self::budget(self)
    }
    fn view(&self) -> Option<RunView<'_>> {
        Self::view(self)
    }
}

/// A begun run and the host that answers it.
pub trait Run {
    fn machine(&self) -> &dyn Observe;
    /// The run's next stop.
    ///
    /// # Errors
    /// A host call admission did not bind, a Core defect.
    fn next_stop(&mut self) -> Result<Stop, RunError>;
    /// Dispatch the owed call to its handler. Return the delivered reply
    /// or [`Called::Parked`] if the host parked the call. A parked call
    /// stays owed until [`Run::poll`] delivers its reply. No handler runs
    /// for a call that was made before the run went back: `made` is the
    /// reply it got, or the host still works on it.
    ///
    /// # Errors
    /// A dispatch or reply the machine refuses, a host defect.
    fn call(
        &mut self,
        made: Option<Result<Value, String>>,
    ) -> Result<Called, RunError>;
    /// The machine as it is, to go back to. The type of the checkpoint names
    /// the host, which a `dyn Run` does not.
    fn checkpoint(&self) -> Box<dyn Any>;
    /// Go on from a `checkpoint` of this run. The host does not go back and
    /// keeps its parked work.
    fn go_back(&mut self, checkpoint: &dyn Any);
    /// Deliver the parked call's reply once the host has it: the reply
    /// delivered, or the machine's refusal of it; `None` while it is
    /// not ready or nothing is parked.
    fn poll(&mut self) -> Option<Result<Result<Value, String>, RunError>>;
    /// How long the adapter may wait for requests before polling the
    /// parked call again; `None` when nothing is parked.
    fn park_timeout(&self) -> Option<Duration>;
    /// Block until the parked call may be ready; at once when nothing
    /// is parked.
    fn wait(&self);
    /// End the run: abandon the owed call, stop the host's parked work
    /// and join every job it started.
    fn terminate(&mut self);
    /// The live std host, beside the machine, to write its output.
    fn live(&mut self) -> Option<(&mut fipe_host::Host, &dyn Observe)>;
}

/// What dispatching a host call gave.
#[derive(Debug)]
pub enum Called {
    /// The reply, delivered.
    Now(Result<Value, String>),
    /// The host parked the call: it stays owed.
    Parked,
}

/// A host the adapter runs a program against. Only the live std host
/// parks a call (a sleep); a replay answers every call at once.
pub trait Answers: 'static + Sized {
    fn live(&mut self) -> Option<&mut fipe_host::Host> {
        None
    }
    /// Dispatch the owed call: its id, and its reply unless parked.
    ///
    /// # Errors
    /// The machine's dispatch refusals.
    fn dispatch(
        &mut self,
        machine: &mut CheckedMachine<'static, Self, Reply>,
        limits: RunLimits,
    ) -> Result<(CallId, Option<Reply>), RunError> {
        let (call, reply) = machine.dispatch(self, limits)?.into_parts();
        Ok((call, Some(reply)))
    }
    fn poll(&mut self, _tables: &hir::Tables) -> Option<Reply> {
        None
    }
    fn park_timeout(&self) -> Option<Duration> {
        None
    }
    fn wait(&self) {}
    fn drain(&mut self) {}
}
impl Answers for Replay {}
impl Answers for fipe_host::Host {
    fn live(&mut self) -> Option<&mut fipe_host::Host> {
        Some(self)
    }
    fn dispatch(
        &mut self,
        machine: &mut CheckedMachine<'static, Self, Reply>,
        limits: RunLimits,
    ) -> Result<(CallId, Option<Reply>), RunError> {
        HostRun::dispatch(self, machine, limits)
    }
    fn poll(&mut self, tables: &hir::Tables) -> Option<Reply> {
        Self::poll(self, tables)
    }
    fn park_timeout(&self) -> Option<Duration> {
        Self::park_timeout(self)
    }
    fn wait(&self) {
        Self::wait(self);
    }
    fn drain(&mut self) {
        Self::drain(self);
    }
}

struct Hosted<H: 'static> {
    machine: CheckedMachine<'static, H, Reply>,
    host: H,
    /// The call the host parked, owed until its reply is delivered. `None`
    /// also while the run stands before that call after it went back.
    parked: Option<CallId>,
    /// Whether the host still works on the last call it was given.
    working: bool,
}

impl<H: Answers> Hosted<H> {
    /// Deliver `reply` to `call`; the reply delivered.
    fn deliver(
        &mut self,
        call: &CallId,
        reply: Reply,
    ) -> Result<Result<Value, String>, RunError> {
        let limits = RunLimits::default();
        let Reply::Value(reply) = reply else {
            return Err(RunError::InvalidReply);
        };
        match self
            .machine
            .answer(call, Reply::Value(reply.clone()), limits)
        {
            Ok(()) => Ok(reply),
            // A recorded reply that does not fit the call's declared
            // result Faults the run at the call, as a diverging trace
            // does; the refused reply left the call owed.
            Err(RunError::InvalidReply) => {
                let failure = Err(String::from(
                    "replay: the recorded reply does not fit the call's result",
                ));
                self.machine.answer(
                    call,
                    Reply::Value(failure.clone()),
                    limits,
                )?;
                Ok(failure)
            }
            Err(error) => Err(error),
        }
    }
}

impl<H: Answers> Run for Hosted<H> {
    fn machine(&self) -> &dyn Observe {
        &self.machine
    }
    fn next_stop(&mut self) -> Result<Stop, RunError> {
        self.machine.next_stop(RunLimits::default())
    }
    fn call(
        &mut self,
        made: Option<Result<Value, String>>,
    ) -> Result<Called, RunError> {
        let limits = RunLimits::default();
        let (call, reply) = if made.is_some() || self.working {
            (self.machine.take_call(limits)?, made.map(Reply::Value))
        } else {
            self.host.dispatch(&mut self.machine, limits)?
        };
        let Some(reply) = reply else {
            self.working = true;
            self.parked = Some(call);
            return Ok(Called::Parked);
        };
        self.deliver(&call, reply).map(Called::Now)
    }
    fn checkpoint(&self) -> Box<dyn Any> {
        let checkpoint = self.machine.checkpoint();
        Box::new(checkpoint.expect("no external engine runs the program"))
    }
    fn go_back(&mut self, checkpoint: &dyn Any) {
        let checkpoint: &Checkpoint<'static, H, Reply> =
            checkpoint.downcast_ref().expect("a checkpoint of this run");
        self.machine = checkpoint.start(self.machine.budget());
        self.parked = None;
    }
    fn poll(&mut self) -> Option<Result<Result<Value, String>, RunError>> {
        self.parked.as_ref()?;
        let view = self.machine.view()?;
        let reply = self.host.poll(view.tables());
        drop(view);
        let reply = reply?;
        self.working = false;
        let call = self.parked.take()?;
        Some(self.deliver(&call, reply))
    }
    fn park_timeout(&self) -> Option<Duration> {
        self.parked.as_ref().and_then(|_| self.host.park_timeout())
    }
    fn wait(&self) {
        if self.parked.is_some() {
            self.host.wait();
        }
    }
    fn terminate(&mut self) {
        self.parked = None;
        self.working = false;
        self.machine.abandon();
        self.host.drain();
    }
    fn live(&mut self) -> Option<(&mut fipe_host::Host, &dyn Observe)> {
        let machine = &self.machine;
        self.host.live().map(|host| (host, machine as &dyn Observe))
    }
}

/// Admit and begin `code` with the offers from `host`.
///
/// A `String` or `Vec<U8>` spot takes `input`, read only after the pure
/// gate passed; without `input` the run begins without host input.
///
/// ```
/// use fipe_dap::run::{begin, Host};
/// use fipe_admit::admit::{AcquireError, Executable};
/// use fipe_host::{Host as StdHost, Policy};
/// use fipe_host_runner::Refusal;
/// let code = Executable::check_script("n => n + 1", "owner", vec![],
///     &fipe_host::declarations(), Default::default(), Default::default(),
///     Default::default()).unwrap().into_executable().unwrap();
/// let host = Host::Live(Box::new(StdHost::new(Policy::none())),
///     fipe_host::checked_declarations());
/// let error = begin(&code, host, Some("1".into()), None).err();
/// assert_eq!(error, Some(AcquireError::Reader(Refusal::InputSpot)));
/// ```
///
/// # Errors
/// The gate's refusal, or the input the spot cannot take, before any
/// effect.
pub fn begin(
    code: &Executable,
    host: Host,
    input: Option<String>,
    budget: Option<u64>,
) -> Result<Box<dyn Run>, AcquireError<Refusal>> {
    match host {
        Host::Replay(replay, checked_declarations) => {
            let offers = replay_offers(checked_declarations)?;
            hosted(code, offers, replay, input, budget)
        }
        Host::Live(live, checked_declarations) => {
            let offers = fipe_host::Host::offers(checked_declarations)?;
            hosted(code, offers, *live, input, budget)
        }
    }
}

/// Who answers a launched program's host calls.
pub enum Host {
    /// A trace and the declarations checked for the program.
    Replay(Replay, CheckedDeclarations),
    /// The local std host and the checked declarations for its source profile.
    Live(Box<fipe_host::Host>, CheckedDeclarations),
}

fn hosted<H: Answers>(
    code: &Executable,
    offers: Offers<'static, H, Reply>,
    host: H,
    input: Option<String>,
    budget: Option<u64>,
) -> Result<Box<dyn Run>, AcquireError<Refusal>> {
    let mut machine = CheckedMachine::new(Rc::new(offers), budget);
    let limits = RunLimits::default();
    match input {
        None => machine.begin(code, limits)?,
        Some(input) => {
            machine.begin_with_input_from(code, limits, |spot| match spot {
                InputDescriptor::Text => Ok(Value::text(&input)),
                InputDescriptor::Bytes => Ok(Value::bytes(input.as_bytes())),
                // InputDescriptor::Other and future forms cannot use this text.
                InputDescriptor::Other | _ => Err(Refusal::InputSpot),
            })?;
        }
    }
    Ok(Box::new(Hosted {
        machine,
        host,
        parked: None,
        working: false,
    }))
}

/// Offer each external declaration in `checked_declarations` with a
/// handler that returns the next recorded reply. Replay fails if the
/// trace names another call or has ended.
fn replay_offers(
    checked_declarations: CheckedDeclarations,
) -> Result<Offers<'static, Replay, Reply>, RunError> {
    let offer_rows = (0..checked_declarations.members().len())
        .filter_map(|selector| checked_declarations.declaration(selector))
        .map(|member| {
            Offer::new(
                member,
                Transport::Value,
                |replay: &mut Replay, call: HostCall<'_>| {
                    let tables = call.tables();
                    let declared = &tables.declarations[call.declaration()];
                    let callee = format!(
                        "{}.{}",
                        tables.namespaces[declared.namespace], declared.label
                    );
                    Reply::Value(replay.answer(&callee, tables))
                },
            )
        })
        .collect();
    Offers::new(checked_declarations, offer_rows, OfferLimits::default())
}
