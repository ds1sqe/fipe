//! Linked Linux application ownership example. See Documentation/resource-lifecycle.md.
use fipe::{
    compile,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    mir::Program,
    session::Session,
    value::{
        resource::{ResourceDomain, ResourceType},
        Value,
    },
    vm::{Fault, Machine},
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
    pub fn grant_read(&mut self, granted: bool) {
        self.read_granted = granted;
    }
    pub fn retirement(&self) -> Retirement {
        self.native.clone()
    }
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
        let buffer = match lease {
            Some(lease) => ReadBuffer::View {
                lease: Some(lease),
                retirement: self.native.clone(),
            },
            None => ReadBuffer::Legacy(Buffer {
                bytes: [0; 3],
                retirement: self.native.clone(),
            }),
        };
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
#[derive(Clone, PartialEq, Eq)]
struct Association {
    driver: ResourceDomain,
    run: u64,
    request: u64,
}
/// Own this handle outside the Machine; `finish` joins the physical worker.
/// Dropping the handle does not free native storage: the worker retains it and
/// retires automatically, and the retained Retirement still observes cleanup.
pub struct ReadJob {
    worker: JoinHandle<Result<Vec<u8>, io::ErrorKind>>,
    association: Option<Association>,
    retirement: Retirement,
}
impl ReadJob {
    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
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
    association: Option<Association>,
    pub result: Result<Vec<u8>, io::ErrorKind>,
    retirement: Retirement,
}
pub enum Progress {
    Done(Result<Value, Fault>),
    Pending(ReadJob),
}
/// One pending read per checked Machine. Rc language objects stay on this thread.
pub struct Driver {
    session: Session,
    machine: Machine,
    program: Option<Program>,
    identity: ResourceDomain,
    run: u64,
    request: u64,
    pending: Option<Association>,
    replayed: bool,
    alias: Option<Value>,
}
impl Default for Driver {
    fn default() -> Self {
        let mut declarations = Declarations::new();
        declarations.module("io", API).unwrap();
        Self {
            session: Session::new(declarations),
            machine: Machine::new(Some(100_000)),
            program: None,
            identity: ResourceDomain::new(),
            run: 0,
            request: 0,
            pending: None,
            replayed: false,
            alias: None,
        }
    }
}
impl Driver {
    /// Check/compile/execute a cell. An alias override is a trusted application
    /// input for acquisition/refusal controls; the VM still checks its witness.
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
        let run = self.run.checked_add(1).ok_or(Refusal::Exhausted)?;
        let mut session = self.session.clone();
        let Outcome::Done(report) = session.line(source) else {
            return Err(Refusal::Profile);
        };
        if !report.diagnostics.is_empty() {
            return Err(Refusal::Source);
        }
        if report.unit.is_none() {
            return Err(Refusal::Source);
        }
        // A clone has fresh nominal stamps; only preflight in it, then compile
        // accepted source in the original context that owns existing VM values.
        let Outcome::Done(report) = self.session.line(source) else {
            unreachable!("same source already passed request-free preflight");
        };
        let program = compile::compile(
            report.unit.as_ref().expect("preflight accepted unit"),
        );
        self.run = run;
        self.execute(owner, program, alias)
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
        let program = checked
            .program
            .as_ref()
            .ok_or(Refusal::Association)?
            .clone();
        if self.program.is_some() || checked.session.lines().count() != 1 {
            return Err(Refusal::Profile);
        }
        self.run = self.run.checked_add(1).ok_or(Refusal::Exhausted)?;
        self.replayed = true;
        self.execute(owner, program, Some(alias))
    }

    fn execute(
        &mut self,
        owner: &mut Owner,
        program: Program,
        alias: Option<Value>,
    ) -> Result<Progress, Refusal> {
        self.alias = alias;
        let outcome = self.machine.run(&program);
        self.pump(owner, program, outcome)
    }

    fn pump(
        &mut self,
        owner: &mut Owner,
        program: Program,
        mut outcome: Outcome<Result<Value, Fault>>,
    ) -> Result<Progress, Refusal> {
        loop {
            match outcome {
                Outcome::Done(result) => {
                    self.program = Some(program);
                    self.alias = None;
                    return Ok(Progress::Done(result));
                }
                Outcome::Request(Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    let label = program.tables.borrow().declarations
                        [declaration]
                        .label
                        .clone();
                    match label.as_str() {
                        "acquire" | "other" => {
                            let witness =
                                self.machine.pending_resource_type().unwrap();
                            let value = match self.alias.clone() {
                                Some(value) => Ok(value),
                                None => {
                                    owner.open(&owner.path.clone(), witness)
                                }
                            };
                            outcome = self.machine.reply(
                                &program,
                                Reply::Value(
                                    value.map_err(|error| format!("{error:?}")),
                                ),
                            );
                        }
                        "read" => {
                            let Some(request) = self.request.checked_add(1)
                            else {
                                outcome = self.machine.reply(
                                    &program,
                                    Reply::Value(Err(format!(
                                        "{:?}",
                                        Refusal::Exhausted
                                    ))),
                                );
                                continue;
                            };
                            self.request = request;
                            match owner.begin_read(&arguments[0]) {
                                Ok(mut job) => {
                                    let association = Association {
                                        driver: self.identity.clone(),
                                        run: self.run,
                                        request: self.request,
                                    };
                                    job.association = Some(association.clone());
                                    self.pending = Some(association);
                                    self.program = Some(program);
                                    return Ok(Progress::Pending(job));
                                }
                                Err(error) => {
                                    outcome = self.machine.reply(
                                        &program,
                                        Reply::Value(Err(format!("{error:?}"))),
                                    )
                                }
                            }
                        }
                        _ => panic!("unknown application declaration"),
                    }
                }
                _ => panic!("unexpected VM request"),
            }
        }
    }
    /// Refuse stale/cross-driver/duplicate completions before calling VM reply.
    /// Resume the accepted cell, returning its next owned read or terminal result.
    pub fn deliver(
        &mut self,
        owner: &mut Owner,
        completion: &Completion,
    ) -> Result<Progress, Refusal> {
        if self.pending.is_none() || self.pending != completion.association {
            return Err(Refusal::Association);
        }
        self.pending = None;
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
        let result = result.map_err(|error| format!("{error:?}"));
        let program = self.program.take().unwrap();
        let outcome = self.machine.reply(&program, Reply::Value(result));
        self.pump(owner, program, outcome)
    }
    /// Invalidate association before abandoning the Machine; the caller retains
    /// each ReadJob/Retirement and supplies peer completion before joining it.
    pub fn reset(&mut self, owner: &mut Owner) -> Result<Status, Refusal> {
        let run = self.run.checked_add(1).ok_or(Refusal::Exhausted)?;
        let status = owner.dispose()?;
        self.run = run;
        self.pending = None;
        let _ = self.machine.abandon();
        *self = Self {
            run,
            ..Self::default()
        };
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
    fn generation_counters_refuse_exhaustion_without_effects() {
        let mut owner =
            Owner::new(PathBuf::from("never-open"), Ownership::Session);
        let mut driver = Driver {
            run: u64::MAX,
            ..Driver::default()
        };
        assert_eq!(
            driver.start(&mut owner, "io.acquire ()", None).err(),
            Some(Refusal::Exhausted)
        );
        assert!(owner.status().events.is_empty());
        owner.session = u64::MAX;
        assert_eq!(owner.dispose(), Err(Refusal::Exhausted));
        assert_eq!(owner.status().cleanup, Cleanup::Open);
        let mut owner =
            Owner::new(PathBuf::from("/dev/null"), Ownership::Session);
        owner.grant_read(true);
        let mut driver = Driver {
            request: u64::MAX,
            ..Driver::default()
        };
        let Ok(Progress::Done(Err(fault))) =
            driver.start(&mut owner, "f = io.acquire ()\nio.read f", None)
        else {
            panic!("source-located exhaustion");
        };
        assert_eq!(fault.reason, fipe::value::Reason::Host("Exhausted".into()));
        assert_eq!(owner.status().events, [Event::Open]);
        assert!(matches!(
            driver.start(&mut owner, "7", None),
            Ok(Progress::Done(Ok(Value::Int(7))))
        ));
    }
    #[test]
    fn followup_request_exhaustion_is_terminal_and_source_located() {
        let mut owner =
            Owner::new(PathBuf::from("/dev/null"), Ownership::Session);
        owner.grant_read(true);
        let mut driver = Driver {
            request: u64::MAX - 1,
            ..Driver::default()
        };
        let source = "f = io.acquire ()\nfirst = io.read f\nio.read f";
        let Ok(Progress::Pending(job)) = driver.start(&mut owner, source, None)
        else {
            panic!("last representable request");
        };
        let completion = job.finish();
        owner.grant_read(false);
        let Ok(Progress::Done(Err(fault))) =
            driver.deliver(&mut owner, &completion)
        else {
            panic!("terminal exhaustion before owner policy");
        };
        assert_eq!(fault.reason, fipe::value::Reason::Host("Exhausted".into()));
        assert_eq!(&source[fault.span.start..fault.span.end], "io.read f");
        assert!(fault.span.start > source.find("first").unwrap());
        assert_eq!(driver.request, u64::MAX);
        assert!(driver.pending.is_none());
        assert_eq!(
            owner
                .status()
                .events
                .iter()
                .filter(|event| **event == Event::Start)
                .count(),
            1
        );
        assert_eq!(
            driver.deliver(&mut owner, &completion).err(),
            Some(Refusal::Association)
        );
        assert!(matches!(
            driver.start(&mut owner, "7", None),
            Ok(Progress::Done(Ok(Value::Int(7))))
        ));
        owner.dispose().unwrap();
    }
}

/// Bounded, application-owned completion example.
#[cfg(unix)]
pub mod work;

pub mod buffer;

/// Fixed typed record and revision-bound views.
#[cfg(unix)]
pub mod data;
