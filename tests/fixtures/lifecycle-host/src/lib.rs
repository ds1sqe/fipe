//! Linked Linux application ownership example. See Documentation/resource-lifecycle.md.
// The refusal contracts of this proof fixture are its typed `Refusal` enums
// and the resource-lifecycle, work-completion and metadata-facts pages under
// Documentation/. Panics enforce internal call, alias, borrow and lock invariants.
#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]
// Guards are held across the whole state transition they protect; the
// suggested early drops would split those updates.
#![allow(clippy::significant_drop_tightening)]
use fipe::{
    admission::{
        CallId, CheckedAccepted, CheckedMachine, CheckedSession, Entry,
        Executable, Interface, Limits, ProducerLimits, Profile, ProfileLimits,
        RunError, RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::{
        resource::{ResourceDomain, ResourceError, ResourceType},
        Value,
    },
    vm::{Fault, Stop},
};
use std::{
    fs::File,
    io::{self, Read},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

const API: &str = "pub type resource File\npub type resource Other\npub acquire: () -> File\npub other: () -> Other\npub read: File -> String";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ownership {
    Session,
    Borrowed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cleanup {
    Open,
    Pending,
    Closed,
    Failed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Grant,
    Path,
    Issuer,
    Type,
    Key,
    Slot,
    Generation,
    Session,
    Closed,
    Busy,
    Exhausted,
    Association,
    Worker,
    Source,
    Profile,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Open,
    Start,
    StartFailed(io::ErrorKind),
    Worker { task: String, fd: i32 },
    ObservationUnavailable(io::ErrorKind),
    Returned,
    BufferRetired,
    Close,
    CleanupFailed,
    Released,
    Published,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub cleanup: Cleanup,
    pub active: bool,
    pub primary_error: Option<io::ErrorKind>,
    pub cleanup_error: Option<&'static str>,
    pub events: Vec<Event>,
}
struct Native {
    file: Option<File>,
    status: Status,
    fail_cleanup: bool,
}
impl Native {
    fn observe_worker(&mut self, task: io::Result<PathBuf>, fd: i32) {
        self.status.events.push(match task {
            Ok(task) => Event::Worker {
                task: task.to_string_lossy().into_owned(),
                fd,
            },
            Err(error) => Event::ObservationUnavailable(error.kind()),
        });
    }
    fn cleanup(&mut self) {
        if self.status.cleanup != Cleanup::Pending || self.status.active {
            return;
        }
        if self.fail_cleanup {
            self.status.cleanup = Cleanup::Failed;
            self.status.cleanup_error = Some("injected cleanup failure");
            self.status.events.push(Event::CleanupFailed);
        } else {
            if let Some(file) = self.file.take() {
                drop(file);
                self.status.events.push(Event::Released);
            }
            self.status.cleanup = Cleanup::Closed;
        }
    }
    fn close(&mut self) {
        if self.status.cleanup == Cleanup::Open {
            self.status.events.push(Event::Close);
            self.status.cleanup = Cleanup::Pending;
        }
        self.cleanup();
    }
}
/// Retained outside language/owner wrappers. A worker also holds this storage.
/// Failed hook payloads stay here until explicit `drain_failed`, without retry.
#[derive(Clone)]
pub struct Retirement(Arc<Mutex<Native>>);
impl Retirement {
    #[must_use]
    pub fn status(&self) -> Status {
        self.0.lock().unwrap().status.clone()
    }
    /// Explicit final release of an injected failed payload; preserves its error.
    pub fn drain_failed(&self) -> Result<(), Refusal> {
        let mut native = self.0.lock().unwrap();
        if native.status.cleanup != Cleanup::Failed {
            return Err(Refusal::Closed);
        }
        if let Some(file) = native.file.take() {
            drop(file);
            native.status.events.push(Event::Released);
        }
        Ok(())
    }
}
/// Single-entry application authority. Values contain identity only.
/// Opening may block at the OS boundary; the caller coordinates its FIFO peer.
pub struct Owner {
    path: PathBuf,
    ownership: Ownership,
    domain: ResourceDomain,
    witness: Option<ResourceType>,
    generation: u64,
    session: u64,
    issued_session: u64,
    read_granted: bool,
    native: Retirement,
}
impl Owner {
    #[must_use]
    pub fn new(path: PathBuf, ownership: Ownership) -> Self {
        Self {
            path,
            ownership,
            domain: ResourceDomain::new(),
            witness: None,
            generation: 1,
            session: 1,
            issued_session: 1,
            read_granted: false,
            native: Retirement(Arc::new(Mutex::new(Native {
                file: None,
                fail_cleanup: false,
                status: Status {
                    cleanup: Cleanup::Open,
                    active: false,
                    primary_error: None,
                    cleanup_error: None,
                    events: Vec::new(),
                },
            }))),
        }
    }
    pub const fn grant_read(&mut self, granted: bool) {
        self.read_granted = granted;
    }
    #[must_use]
    pub fn retirement(&self) -> Retirement {
        self.native.clone()
    }
    #[must_use]
    pub fn status(&self) -> Status {
        self.native.status()
    }
    /// Controlled adapter only: Rust File destruction cannot report close errors.
    pub fn inject_cleanup_failure(&mut self) {
        self.native.0.lock().unwrap().fail_cleanup = true;
    }
    pub fn open(
        &mut self,
        path: &Path,
        witness: ResourceType,
    ) -> Result<Value, Refusal> {
        if !self.read_granted {
            return Err(Refusal::Grant);
        }
        if path != self.path {
            return Err(Refusal::Path);
        }
        if self.session != self.issued_session {
            return Err(Refusal::Session);
        }
        let mut native = self.native.0.lock().unwrap();
        if native.status.cleanup != Cleanup::Open {
            return Err(Refusal::Closed);
        }
        if let Some(existing) = &self.witness {
            if existing != &witness {
                return Err(Refusal::Type);
            }
        } else {
            // Only this exact application-controlled path is authorized; no confinement claim.
            native.file = Some(File::open(path).map_err(|_| Refusal::Path)?);
            native.status.events.push(Event::Open);
            self.witness = Some(witness);
        }
        drop(native);
        Ok(self.alias().unwrap())
    }
    #[must_use]
    pub fn alias(&self) -> Option<Value> {
        let witness = self.witness.as_ref()?;
        let mut bytes = 0_u64.to_le_bytes().to_vec();
        bytes.extend(self.generation.to_le_bytes());
        Some(self.domain.issue(witness, Rc::from(bytes)))
    }
    fn identity(&self, alias: &Value) -> Result<(), Refusal> {
        let Value::Resource(reference) = alias else {
            return Err(Refusal::Type);
        };
        if reference.domain() != &self.domain {
            return Err(Refusal::Issuer);
        }
        if Some(reference.resource_type()) != self.witness.as_ref() {
            return Err(Refusal::Type);
        }
        let bytes: [u8; 16] =
            reference.key().try_into().map_err(|_| Refusal::Key)?;
        if bytes[..8] != 0_u64.to_le_bytes() {
            return Err(Refusal::Slot);
        }
        if bytes[8..] != self.generation.to_le_bytes() {
            return Err(Refusal::Generation);
        }
        Ok(())
    }
    /// Cleanup authority is independent of the current read grant/session.
    pub fn close(&self, alias: &Value) -> Result<Cleanup, Refusal> {
        self.identity(alias)?;
        let mut native = self.native.0.lock().unwrap();
        native.close();
        Ok(native.status.cleanup)
    }
    /// Invalidates session use before revoking owned payloads; accepted reads continue.
    /// Returned active=true reports physical debt even when borrowed cleanup stays Open.
    pub fn dispose(&mut self) -> Result<Status, Refusal> {
        self.session = self.session.checked_add(1).ok_or(Refusal::Exhausted)?;
        if self.ownership == Ownership::Session {
            self.native.0.lock().unwrap().close();
        }
        Ok(self.status())
    }
    /// Return application-borrowed storage explicitly, only after physical retirement.
    pub fn take_borrowed(&mut self) -> Result<File, Refusal> {
        if self.ownership != Ownership::Borrowed {
            return Err(Refusal::Closed);
        }
        let mut native = self.native.0.lock().unwrap();
        if native.status.active {
            return Err(Refusal::Busy);
        }
        let file = native.file.take().ok_or(Refusal::Closed)?;
        native.status.cleanup = Cleanup::Closed;
        Ok(file)
    }
    pub fn begin_read(&self, alias: &Value) -> Result<ReadJob, Refusal> {
        self.begin_read_buffer(alias, None)
    }
    pub(crate) fn begin_read_into(
        &self,
        alias: &Value,
        lease: buffer::Lease,
    ) -> Result<ReadJob, Refusal> {
        self.begin_read_buffer(alias, Some(lease))
    }
    fn begin_read_buffer(
        &self,
        alias: &Value,
        lease: Option<buffer::Lease>,
    ) -> Result<ReadJob, Refusal> {
        self.identity(alias)?;
        if self.session != self.issued_session {
            return Err(Refusal::Session);
        }
        if !self.read_granted {
            return Err(Refusal::Grant);
        }
        let mut native = self.native.0.lock().unwrap();
        if native.status.cleanup != Cleanup::Open {
            return Err(Refusal::Closed);
        }
        if native.status.active {
            return Err(Refusal::Busy);
        }
        let file = native.file.take().ok_or(Refusal::Closed)?;
        let buffer = lease.map_or_else(
            || {
                ReadBuffer::Legacy(Buffer {
                    bytes: [0; 3],
                    retirement: self.native.clone(),
                })
            },
            |lease| ReadBuffer::View {
                lease: Some(lease),
                retirement: self.native.clone(),
            },
        );
        native.status.active = true;
        native.status.events.push(Event::Start);
        let retirement = self.native.clone();
        drop(native);
        let storage = Arc::new(Mutex::new(Some((file, buffer))));
        let worker_storage = storage.clone();
        let worker = match thread::Builder::new().spawn(move || {
            let (mut file, mut buffer) =
                worker_storage.lock().unwrap().take().unwrap();
            retirement.0.lock().unwrap().observe_worker(
                std::fs::read_link("/proc/thread-self"),
                file.as_raw_fd(),
            );
            let result = buffer.read(&mut file);
            {
                let mut native = retirement.0.lock().unwrap();
                native.status.events.push(Event::Returned);
                native.status.primary_error =
                    result.as_ref().err().map(io::Error::kind);
            }
            drop(buffer);
            let mut native = retirement.0.lock().unwrap();
            native.file = Some(file);
            native.status.active = false;
            native.cleanup();
            result.map_err(|error| error.kind())
        }) {
            Ok(worker) => worker,
            Err(error) => {
                let (file, buffer) = storage.lock().unwrap().take().unwrap();
                self.reject_worker_start(file, buffer, error.kind());
                return Err(Refusal::Worker);
            }
        };
        Ok(ReadJob {
            worker,
            association: None,
            retirement: self.native.clone(),
        })
    }
    fn reject_worker_start<B: Into<ReadBuffer>>(
        &self,
        file: File,
        buffer: B,
        error: io::ErrorKind,
    ) {
        drop(buffer.into());
        let mut native = self.native.0.lock().unwrap();
        native.file = Some(file);
        native.status.active = false;
        native.status.primary_error = Some(error);
        native.status.events.push(Event::StartFailed(error));
        native.cleanup();
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        if self.ownership == Ownership::Session {
            self.native.0.lock().unwrap().close();
        }
    }
}
enum ReadBuffer {
    Legacy(Buffer),
    View {
        lease: Option<buffer::Lease>,
        retirement: Retirement,
    },
}
impl From<Buffer> for ReadBuffer {
    fn from(buffer: Buffer) -> Self {
        Self::Legacy(buffer)
    }
}
impl ReadBuffer {
    fn read(&mut self, file: &mut File) -> io::Result<Vec<u8>> {
        match self {
            Self::Legacy(buffer) => file
                .read(&mut buffer.bytes)
                .map(|size| buffer.bytes[..size].to_vec()),
            Self::View { lease, .. } => lease.as_mut().unwrap().read(file),
        }
    }
}
impl Drop for ReadBuffer {
    fn drop(&mut self) {
        if let Self::View { lease, retirement } = self {
            drop(lease.take());
            retirement
                .0
                .lock()
                .unwrap()
                .status
                .events
                .push(Event::BufferRetired);
        }
    }
}
struct Buffer {
    bytes: [u8; 3],
    retirement: Retirement,
}
impl Drop for Buffer {
    fn drop(&mut self) {
        self.retirement
            .0
            .lock()
            .unwrap()
            .status
            .events
            .push(Event::BufferRetired);
    }
}
/// Own this handle outside the Machine; `finish` joins the physical worker.
///
/// Dropping the handle does not free native storage: the worker retains it and
/// retires automatically, and the retained Retirement still observes cleanup.
pub struct ReadJob {
    worker: JoinHandle<Result<Vec<u8>, io::ErrorKind>>,
    association: Option<CallId>,
    retirement: Retirement,
}
impl ReadJob {
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
    #[must_use]
    pub fn finish(self) -> Completion {
        Completion {
            association: self.association,
            result: self.worker.join().expect("read worker"),
            retirement: self.retirement,
        }
    }
}
#[derive(Clone)]
pub struct Completion {
    association: Option<CallId>,
    pub result: Result<Vec<u8>, io::ErrorKind>,
    retirement: Retirement,
}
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
/// The interface and every entry come from the same declarations here;
/// `Profile::new` refuses an entry built for another interface's member.
fn profile() -> Rc<Profile<'static, (), Call>> {
    let interface =
        Interface::check(&declarations(), &[], Limits::default()).unwrap();
    let entries = ["acquire", "other", "read"]
        .into_iter()
        .map(|label| {
            let selector = interface
                .members()
                .iter()
                .position(|source| source.member.name == label)
                .unwrap();
            Entry::new(
                interface.provider(selector).unwrap(),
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
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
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
                                    &owner.path.clone(),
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
                                job.association = Some(call.clone());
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
            .take_if(|call| completion.association.as_ref() == Some(call))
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
        let mut native = completion.retirement.0.lock().unwrap();
        if let Err(error) = &result {
            native.status.primary_error = Some(*error);
        }
        native.status.events.push(Event::Published);
        drop(native);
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
    fn injected_spawn_refusal_retires_buffer_and_preserves_file() {
        let mut owner =
            Owner::new(PathBuf::from("/dev/null"), Ownership::Session);
        owner.grant_read(true);
        let mut driver = Driver::default();
        assert!(matches!(
            driver.start(&mut owner, "io.acquire ()", None),
            Ok(Progress::Done(Ok(_)))
        ));
        let file = {
            let mut native = owner.native.0.lock().unwrap();
            native.status.active = true;
            native.status.events.push(Event::Start);
            native.file.take().unwrap()
        };
        let buffer = Buffer {
            bytes: [0; 3],
            retirement: owner.retirement(),
        };
        // Controlled refused-spawn path; do not exhaust host OS threads.
        owner.reject_worker_start(file, buffer, io::ErrorKind::WouldBlock);
        let status = owner.status();
        assert!(!status.active);
        assert_eq!(status.primary_error, Some(io::ErrorKind::WouldBlock));
        assert_eq!(
            status.events,
            [
                Event::Open,
                Event::Start,
                Event::BufferRetired,
                Event::StartFailed(io::ErrorKind::WouldBlock)
            ]
        );
        let alias = owner.alias().unwrap();
        assert_eq!(
            owner.begin_read(&alias).unwrap().finish().result,
            Ok(Vec::new())
        );
        owner.dispose().unwrap();
        assert_eq!(owner.status().cleanup, Cleanup::Closed);
        assert_eq!(
            owner
                .status()
                .events
                .iter()
                .filter(|event| **event == Event::Released)
                .count(),
            1
        );
    }
    #[test]
    fn unavailable_proc_diagnostic_does_not_strand_a_real_read() {
        let mut owner =
            Owner::new(PathBuf::from("/dev/null"), Ownership::Session);
        owner.grant_read(true);
        owner.native.0.lock().unwrap().observe_worker(
            Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            -1,
        );
        let Progress::Pending(job) = Driver::default()
            .start(&mut owner, "f = io.acquire ()\nio.read f", None)
            .unwrap()
        else {
            panic!("read");
        };
        assert_eq!(job.finish().result, Ok(Vec::new()));
        owner.dispose().unwrap();
        let status = owner.status();
        assert!(!status.active);
        assert_eq!(status.cleanup, Cleanup::Closed);
        assert!(status.events.contains(&Event::ObservationUnavailable(
            io::ErrorKind::PermissionDenied
        )));
        assert!(status.events.contains(&Event::Released));
    }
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
        let call = completion.association.clone().unwrap();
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
    #[test]
    fn owner_session_counter_refuses_exhaustion_without_effects() {
        let mut owner =
            Owner::new(PathBuf::from("never-open"), Ownership::Session);
        owner.session = u64::MAX;
        assert_eq!(owner.dispose(), Err(Refusal::Exhausted));
        assert_eq!(owner.status().cleanup, Cleanup::Open);
        assert!(owner.status().events.is_empty());
    }
}

/// Bounded, application-owned completion example.
#[cfg(unix)]
pub mod work;

pub mod buffer;

/// Fixed typed record and revision-bound views.
#[cfg(unix)]
pub mod data;
