//! Checked single-read application driver and lifecycle qualification scenarios.
#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]
use fipe::{
    admit::{
        CallId, CheckedAccepted, CheckedMachine, CheckedSession, Entry,
        Executable, CheckedDeclarations, Limits, ProducerLimits, Profile, ProfileLimits,
        RunError, RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::{
        resource::{ResourceError, ResourceType},
        Value,
    },
    vm::{Fault, Stop},
};
pub use fipe_host_runtime::*;
#[cfg(test)]
use std::path::PathBuf;
use std::{io, rc::Rc};

const API: &str = "pub type resource File\npub type resource Other\npub acquire: () -> File\npub other: () -> Other\npub read: File -> String";

pub enum Progress {
    Done(Result<Value, Fault>),
    Pending(ReadJob),
}
/// The private call description an `io` entry returns. The driver applies
/// it: a trusted alias override or the Owner answers an acquisition, and a
/// read starts the Owner's native job.
enum Call {
    Acquire(Result<ResourceType, ResourceError>),
    Read(Value),
}
type Machine = CheckedMachine<'static, (), Call>;

fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("io", API).unwrap();
    declarations
}
/// Build every entry from the same checked declarations. `Profile::new`
/// refuses an entry for a different member.
fn profile() -> Rc<Profile<'static, (), Call>> {
    let checked_declarations =
        CheckedDeclarations::check(&declarations(), &[], Limits::default()).unwrap();
    let entries = ["acquire", "other", "read"]
        .into_iter()
        .map(|label| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|source| source.member.name == label)
                .unwrap();
            Entry::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Value,
                move |(), mut call| {
                    if label == "read" {
                        Call::Read(call.arguments()[0].clone())
                    } else {
                        Call::Acquire(call.pending_resource_type())
                    }
                },
            )
        })
        .collect();
    Rc::new(Profile::new(checked_declarations, entries, ProfileLimits::default()).unwrap())
}
/// One pending read per checked Machine. Rc language objects stay on this thread.
pub struct Driver {
    session: CheckedSession,
    machine: Machine,
    /// The last code this driver ran, kept for the replay probe.
    code: Option<Executable>,
    /// The last started cell's line, withdrawn by `cancel`.
    accepted: Option<CheckedAccepted>,
    lines: usize,
    /// The owed read's call; its `CallId` is the completion's association.
    pending: Option<CallId>,
    replayed: bool,
    alias: Option<Value>,
}
impl Default for Driver {
    fn default() -> Self {
        Self {
            session: CheckedSession::new(
                declarations(),
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap(),
            machine: Machine::new(profile(), Some(100_000)),
            code: None,
            accepted: None,
            lines: 0,
            pending: None,
            replayed: false,
            alias: None,
        }
    }
}
impl Driver {
    /// Check, admit and execute a cell. An alias override is a trusted
    /// application input for acquisition/refusal controls; Core still checks
    /// its witness against the owed result.
    pub fn start(
        &mut self,
        owner: &mut Owner,
        source: &str,
        alias: Option<Value>,
    ) -> Result<Progress, Refusal> {
        if self.pending.is_some() {
            return Err(Refusal::Busy);
        }
        if self.replayed {
            return Err(Refusal::Profile);
        }
        let report = match self.session.line(source) {
            Outcome::Done(report) => report.map_err(|_| Refusal::Source)?,
            Outcome::Request(_) => {
                // No source modules: settle the request; the line is refused.
                let _ = self.session.reply(Reply::File(None));
                return Err(Refusal::Profile);
            }
        };
        let (Some(code), Some(accepted)) =
            (report.executable(), report.accepted())
        else {
            return Err(Refusal::Source);
        };
        if self.machine.begin(code, RunLimits::default()).is_err() {
            // Refused before any effect; the machine never joined the line.
            self.session.withdraw(accepted).unwrap();
            return Err(Refusal::Profile);
        }
        self.lines += 1;
        self.code = Some(code.clone());
        self.accepted = Some(accepted.clone());
        self.alias = alias;
        self.pump(owner)
    }
    /// Replay a first accepted cell in a fresh second Machine for the refusal
    /// probe. Later cells/used targets return Profile; reset before source use.
    pub fn replay(
        &mut self,
        checked: &Self,
        owner: &mut Owner,
        alias: Value,
    ) -> Result<Progress, Refusal> {
        if self.pending.is_some() {
            return Err(Refusal::Busy);
        }
        let code = checked.code.as_ref().ok_or(Refusal::Association)?.clone();
        if self.code.is_some() || checked.lines != 1 {
            return Err(Refusal::Profile);
        }
        self.machine
            .begin(&code, RunLimits::default())
            .map_err(|_| Refusal::Profile)?;
        self.replayed = true;
        self.code = Some(code);
        self.alias = Some(alias);
        self.pump(owner)
    }
    /// Deliver a result to the owed call. A value Core refuses, such as an
    /// alias of the wrong resource type, becomes a Host failure at the call.
    /// Core refusing the call itself is `Association`; any other refusal is
    /// `Profile`. Neither is silently dropped.
    fn settle(
        &mut self,
        call: &CallId,
        result: Result<Value, String>,
    ) -> Result<(), Refusal> {
        let limits = RunLimits::default();
        match self.machine.answer(call, Reply::Value(result), limits) {
            Err(RunError::InvalidReply) => self.machine.answer(
                call,
                Reply::Value(Err("InvalidReply".into())),
                limits,
            ),
            answered => answered,
        }
        .map_err(|error| match error {
            RunError::InvalidCall | RunError::AlreadyDispatched => {
                Refusal::Association
            }
            _ => Refusal::Profile,
        })
    }
    // Keep the original branch and the owned path across mutable acquisition.
    #[allow(clippy::option_if_let_else, clippy::unnecessary_to_owned)]
    fn pump(&mut self, owner: &mut Owner) -> Result<Progress, Refusal> {
        let limits = RunLimits::default();
        loop {
            match self.machine.next_stop(limits).unwrap() {
                Stop::Done(result) => {
                    self.alias = None;
                    return Ok(Progress::Done(result));
                }
                Stop::Request(_) => {
                    let (call, description) = self
                        .machine
                        .dispatch(&mut (), limits)
                        .unwrap()
                        .into_parts();
                    match description {
                        Call::Acquire(witness) => {
                            let value = match self.alias.clone() {
                                Some(value) => Ok(value),
                                None => owner.open(
                                    &owner.path().to_path_buf(),
                                    witness.unwrap(),
                                ),
                            };
                            self.settle(
                                &call,
                                value.map_err(|error| format!("{error:?}")),
                            )?;
                        }
                        Call::Read(alias) => match owner.begin_read(&alias) {
                            Ok(mut job) => {
                                job.associate(call.clone());
                                self.pending = Some(call);
                                return Ok(Progress::Pending(job));
                            }
                            Err(error) => {
                                self.settle(&call, Err(format!("{error:?}")))?;
                            }
                        },
                    }
                }
                Stop::Before(_) | Stop::After(..) => {}
            }
        }
    }
    /// Refuse stale/cross-driver/duplicate completions before replying: the
    /// completion must carry this driver's owed `CallId`. Resume the accepted
    /// cell, returning its next owned read or terminal result.
    pub fn deliver(
        &mut self,
        owner: &mut Owner,
        completion: &Completion,
    ) -> Result<Progress, Refusal> {
        let Some(call) = self
            .pending
            .take_if(|call| completion.association() == Some(call))
        else {
            return Err(Refusal::Association);
        };
        let result =
            completion.result.as_ref().map_err(|error| *error).and_then(
                |bytes| {
                    std::str::from_utf8(bytes)
                        .map(Value::text)
                        .map_err(|_| io::ErrorKind::InvalidData)
                },
            );
        completion.published(result.as_ref().err().copied());
        self.settle(&call, result.map_err(|error| format!("{error:?}")))?;
        self.pump(owner)
    }
    /// Cancel the pending cell: abandon its run, so the owed `CallId` goes
    /// stale, then withdraw the cell's line. No Host effect is undone; the
    /// caller keeps and joins the `ReadJob`, whose completion is refused.
    ///
    /// A replayed run has no line in this driver's session, so abandoning
    /// it is the whole cancel.
    ///
    /// # Errors
    /// `Association` without a pending cell; `Profile` when the line cannot
    /// be withdrawn.
    pub fn cancel(&mut self) -> Result<(), Refusal> {
        if self.pending.take().is_none() {
            return Err(Refusal::Association);
        }
        self.machine.abandon();
        // A pending cell is the session's last line: new cells wait (Busy).
        let Some(accepted) = self.accepted.take() else {
            return Ok(());
        };
        let ticket = self
            .session
            .withdraw(&accepted)
            .map_err(|_| Refusal::Profile)?
            .ok_or(Refusal::Profile)?;
        self.machine
            .withdraw(&ticket)
            .map_err(|_| Refusal::Profile)?;
        self.lines -= 1;
        self.code = None;
        Ok(())
    }
    /// Dispose the owner, then abandon the run: the owed `CallId` goes stale,
    /// so a late completion cannot reach the fresh driver. The caller retains
    /// each ReadJob/Retirement and supplies peer completion before joining it.
    pub fn reset(&mut self, owner: &mut Owner) -> Result<Status, Refusal> {
        let status = owner.dispose()?;
        self.machine.abandon();
        *self = Self::default();
        Ok(status)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[test]
    fn late_reply_after_cancel_is_a_stale_call_and_the_line_is_withdrawn() {
        let mut owner =
            Owner::new(PathBuf::from("/dev/null"), Ownership::Session);
        owner.grant_read(true);
        let mut driver = Driver::default();
        assert!(matches!(
            driver.start(&mut owner, "saved = 7", None),
            Ok(Progress::Done(Ok(_)))
        ));
        let Ok(Progress::Pending(job)) =
            driver.start(&mut owner, "f = io.acquire ()\nio.read f", None)
        else {
            panic!("pending read");
        };
        driver.cancel().unwrap();
        assert_eq!(driver.cancel(), Err(Refusal::Association));
        let completion = job.finish();
        let call = completion.association().cloned().unwrap();
        // Core refuses the abandoned run's call id before any delivery.
        assert!(matches!(
            driver.machine.reply(
                &call,
                Reply::Value(Ok(Value::text(""))),
                RunLimits::default()
            ),
            Err(RunError::InvalidCall)
        ));
        assert_eq!(
            driver.deliver(&mut owner, &completion).err(),
            Some(Refusal::Association)
        );
        assert!(!owner.status().events.contains(&Event::Published));
        // The withdrawn cell's bindings are gone; the earlier line stays.
        assert_eq!(
            driver.start(&mut owner, "f", None).err(),
            Some(Refusal::Source)
        );
        assert!(matches!(
            driver.start(&mut owner, "saved", None),
            Ok(Progress::Done(Ok(Value::Int(7))))
        ));
        owner.dispose().unwrap();
    }
    #[test]
    fn a_call_core_refuses_is_a_clear_association_refusal() {
        let mut owner =
            Owner::new(PathBuf::from("/dev/null"), Ownership::Session);
        owner.grant_read(true);
        let mut driver = Driver::default();
        let Ok(Progress::Pending(job)) =
            driver.start(&mut owner, "f = io.acquire ()\nio.read f", None)
        else {
            panic!("pending read");
        };
        // The completion still matches `pending`, but Core no longer owes
        // its call: the refusal is returned, not dropped into a later panic.
        driver.machine.abandon();
        let completion = job.finish();
        assert_eq!(
            driver.deliver(&mut owner, &completion).err(),
            Some(Refusal::Association)
        );
        owner.dispose().unwrap();
    }
    #[test]
    fn cancelling_a_replayed_read_succeeds_and_refuses_its_completion() {
        let mut owner =
            Owner::new(PathBuf::from("/dev/null"), Ownership::Session);
        owner.grant_read(true);
        let mut checked = Driver::default();
        let Ok(Progress::Pending(job)) =
            checked.start(&mut owner, "f = io.acquire ()\nio.read f", None)
        else {
            panic!("pending read");
        };
        assert!(matches!(
            checked.deliver(&mut owner, &job.finish()),
            Ok(Progress::Done(Ok(_)))
        ));
        let alias = owner.alias().unwrap();
        let mut replay = Driver::default();
        let Ok(Progress::Pending(job)) =
            replay.replay(&checked, &mut owner, alias)
        else {
            panic!("pending replayed read");
        };
        assert_eq!(replay.cancel(), Ok(()));
        assert_eq!(replay.cancel(), Err(Refusal::Association));
        assert_eq!(
            replay.deliver(&mut owner, &job.finish()).err(),
            Some(Refusal::Association)
        );
        owner.dispose().unwrap();
    }
}
