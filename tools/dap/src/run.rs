//! The checked machine a launched program runs on, with the host its
//! profile binds: a replayed trace, or the std host live.
//!
//! Every run is admitted by Core's gate before its first stop
//! ([`CheckedMachine::begin_with_input_from`]), and every host call is
//! dispatched to the profile entry admission bound it to. The adapter
//! reads the run only through the machine's observation API (frames,
//! globals, lines, charges and [`RunView`]).
use crate::replay::Replay;
use fipe::{
    admission::{
        AcquireError, CheckedMachine, Entry, Executable, InputDescriptor,
        Interface, Invocation, Profile, ProfileLimits, RunError, RunLimits,
        RunView, Transport,
    },
    embed::Reply,
    value::Value,
    vm::{Frame, Stop},
};
use std::rc::Rc;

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
    /// Dispatch the owed host call to its entry and deliver the reply;
    /// the reply delivered.
    ///
    /// # Errors
    /// A dispatch or reply the machine refuses, a host defect.
    fn call(&mut self) -> Result<Result<Value, String>, RunError>;
    /// The live std host, beside the machine, to write its output.
    fn live(&mut self) -> Option<(&mut fipe_host::Host, &dyn Observe)>;
}

/// A host the adapter runs a program against.
pub trait Answers: 'static {
    fn live(&mut self) -> Option<&mut fipe_host::Host> {
        None
    }
}
impl Answers for Replay {}
impl Answers for fipe_host::Host {
    fn live(&mut self) -> Option<&mut fipe_host::Host> {
        Some(self)
    }
}

struct Hosted<H: 'static> {
    machine: CheckedMachine<'static, H, Reply>,
    host: H,
}

impl<H: Answers> Run for Hosted<H> {
    fn machine(&self) -> &dyn Observe {
        &self.machine
    }
    fn next_stop(&mut self) -> Result<Stop, RunError> {
        self.machine.next_stop(RunLimits::default())
    }
    fn call(&mut self) -> Result<Result<Value, String>, RunError> {
        let limits = RunLimits::default();
        let (call, reply) =
            self.machine.dispatch(&mut self.host, limits)?.into_parts();
        let Reply::Value(reply) = reply else {
            return Err(RunError::InvalidReply);
        };
        match self
            .machine
            .answer(&call, Reply::Value(reply.clone()), limits)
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
                    &call,
                    Reply::Value(failure.clone()),
                    limits,
                )?;
                Ok(failure)
            }
            Err(error) => Err(error),
        }
    }
    fn live(&mut self) -> Option<(&mut fipe_host::Host, &dyn Observe)> {
        let machine = &self.machine;
        self.host.live().map(|host| (host, machine as &dyn Observe))
    }
}

/// Admit and begin `code` against `host`'s profile.
///
/// A `String` or `Vec<U8>` spot takes `input`, read only after the pure
/// gate passed; without `input` the run begins without host input.
///
/// # Errors
/// The gate's refusal, or the input the spot cannot take, before any
/// effect.
pub fn begin(
    code: &Executable,
    host: Host,
    input: Option<String>,
    budget: Option<u64>,
) -> Result<Box<dyn Run>, AcquireError<String>> {
    match host {
        Host::Replay(replay, interface) => {
            let profile = replay_profile(interface)?;
            hosted(code, profile, replay, input, budget)
        }
        Host::Live(live, interface) => {
            let profile = fipe_host::Host::profile(interface)?;
            hosted(code, profile, *live, input, budget)
        }
    }
}

/// Who answers a launched program's host calls.
pub enum Host {
    /// A trace, under the interface of the declarations the program was
    /// checked against.
    Replay(Replay, Interface),
    /// The std host on this machine, bound over the interface of its
    /// source profile.
    Live(Box<fipe_host::Host>, Interface),
}

fn hosted<H: Answers>(
    code: &Executable,
    profile: Profile<'static, H, Reply>,
    host: H,
    input: Option<String>,
    budget: Option<u64>,
) -> Result<Box<dyn Run>, AcquireError<String>> {
    let mut machine = CheckedMachine::new(Rc::new(profile), budget);
    let limits = RunLimits::default();
    match input {
        None => machine.begin(code, limits)?,
        Some(input) => {
            machine.begin_with_input_from(code, limits, |spot| match spot {
                InputDescriptor::Text => Ok(Value::text(&input)),
                InputDescriptor::Bytes => Ok(Value::bytes(input.as_bytes())),
                _ => Err(String::from(
                    "host input enters only a String or Vec<U8> spot",
                )),
            })?;
        }
    }
    Ok(Box::new(Hosted { machine, host }))
}

/// The replay profile: an entry for every provider member of
/// `interface`, each answering its call with the trace's next recorded
/// reply, or with the replay's failure when the trace records another
/// call or none.
fn replay_profile(
    interface: Interface,
) -> Result<Profile<'static, Replay, Reply>, RunError> {
    let entries = (0..interface.members().len())
        .filter_map(|selector| interface.provider(selector))
        .map(|member| {
            Entry::new(
                member,
                Transport::Value,
                |replay: &mut Replay, call: Invocation<'_>| {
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
    Profile::new(interface, entries, ProfileLimits::default())
}
