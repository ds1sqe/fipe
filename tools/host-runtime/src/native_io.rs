//! Native File ownership, read jobs and physical retirement.
use crate::buffer;
use fipe::{
    admission::CallId,
    value::{
        resource::{ResourceDomain, ResourceType},
        Value,
    },
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsRawFd, OwnedFd},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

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
/// The descriptor an Owner holds; unit tests may script a provider instead.
// These crate items stay `pub(crate)`: `pub` would leak them through the
// crate root's glob re-export of this module.
#[allow(clippy::redundant_pub_crate)]
pub(crate) enum Stream {
    File(File),
    #[cfg(test)]
    Fake(Box<dyn Fake>),
}
#[cfg(test)]
#[allow(clippy::redundant_pub_crate)]
pub(crate) trait Fake: Read + Write + Send {}
#[cfg(test)]
impl<T: Read + Write + Send> Fake for T {}
impl Stream {
    fn raw_fd(&self) -> i32 {
        match self {
            Self::File(file) => file.as_raw_fd(),
            #[cfg(test)]
            Self::Fake(_) => -1,
        }
    }
}
impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(file) => file.read(buf),
            #[cfg(test)]
            Self::Fake(fake) => fake.read(buf),
        }
    }
}
impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::File(file) => file.write(buf),
            #[cfg(test)]
            Self::Fake(fake) => fake.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::File(file) => file.flush(),
            #[cfg(test)]
            Self::Fake(fake) => fake.flush(),
        }
    }
}
/// The right an alias carries: a Reader reads, a Writer writes and flushes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(clippy::redundant_pub_crate)]
pub(crate) enum Right {
    Read,
    Write,
}
struct Native {
    file: Option<Stream>,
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
/// Test-injected failed payloads stay here until drained through `test-support`.
#[derive(Clone)]
pub struct Retirement(Arc<Mutex<Native>>);
impl Retirement {
    #[must_use]
    pub fn status(&self) -> Status {
        self.0.lock().unwrap().status.clone()
    }
    /// Explicit final release of an injected failed payload; preserves its error.
    #[cfg(any(test, feature = "test-support"))]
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
    writer: Option<ResourceType>,
    generation: u64,
    session: u64,
    issued_session: u64,
    read_granted: bool,
    write_granted: bool,
    native: Retirement,
}
impl Owner {
    /// Read the configured path for the application's checked acquisition driver.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn new(path: PathBuf, ownership: Ownership) -> Self {
        Self::build(path, ownership, None)
    }
    /// Own an already open descriptor the application supplies, such as a
    /// `File` or a `UnixStream`. There is no path to open; [`Self::open`]
    /// refuses with `Path`.
    #[must_use]
    pub fn supplied(stream: impl Into<OwnedFd>, ownership: Ownership) -> Self {
        let file = File::from(stream.into());
        Self::build(PathBuf::new(), ownership, Some(Stream::File(file)))
    }
    #[cfg(test)]
    pub(crate) fn scripted(fake: impl Fake + 'static) -> Self {
        let stream = Stream::Fake(Box::new(fake));
        Self::build(PathBuf::new(), Ownership::Session, Some(stream))
    }
    fn build(
        path: PathBuf,
        ownership: Ownership,
        file: Option<Stream>,
    ) -> Self {
        Self {
            path,
            ownership,
            domain: ResourceDomain::new(),
            witness: None,
            writer: None,
            generation: 1,
            session: 1,
            issued_session: 1,
            read_granted: false,
            write_granted: false,
            native: Retirement(Arc::new(Mutex::new(Native {
                file,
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
    /// The current write and flush right of Writer aliases.
    pub const fn grant_write(&mut self, granted: bool) {
        self.write_granted = granted;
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
    #[cfg(any(test, feature = "test-support"))]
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
        if path != self.path || path.as_os_str().is_empty() {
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
            if self.writer.as_ref() == Some(&witness) {
                return Err(Refusal::Type);
            }
            // Only this exact application-controlled path is authorized; no confinement claim.
            let file = File::open(path).map_err(|_| Refusal::Path)?;
            native.file = Some(Stream::File(file));
            native.status.events.push(Event::Open);
            self.witness = Some(witness);
        }
        drop(native);
        Ok(self.alias().unwrap())
    }
    #[must_use]
    pub fn alias(&self) -> Option<Value> {
        self.witness.as_ref().map(|witness| self.issue(witness))
    }
    fn issue(&self, witness: &ResourceType) -> Value {
        let mut bytes = 0_u64.to_le_bytes().to_vec();
        bytes.extend(self.generation.to_le_bytes());
        self.domain.issue(witness, Rc::from(bytes))
    }
    /// Bind the Reader or Writer witness of this entry and issue its alias.
    ///
    /// The two witnesses must differ; a later bind must repeat the first.
    pub(crate) fn bind(
        &mut self,
        right: Right,
        witness: &ResourceType,
    ) -> Result<Value, Refusal> {
        let alias = self.issue(witness);
        let (granted, slot, other) = match right {
            Right::Read => (self.read_granted, &mut self.witness, &self.writer),
            Right::Write => {
                (self.write_granted, &mut self.writer, &self.witness)
            }
        };
        if !granted {
            return Err(Refusal::Grant);
        }
        if self.session != self.issued_session {
            return Err(Refusal::Session);
        }
        if self.native.0.lock().unwrap().status.cleanup != Cleanup::Open {
            return Err(Refusal::Closed);
        }
        match slot {
            Some(existing) if existing != witness => return Err(Refusal::Type),
            Some(_) => {}
            None if other.as_ref() == Some(witness) => {
                return Err(Refusal::Type)
            }
            None => *slot = Some(witness.clone()),
        }
        Ok(alias)
    }
    /// Whether this entry issued `alias`, whatever its type, key or state.
    pub(crate) fn issued(&self, alias: &Value) -> bool {
        matches!(alias, Value::Resource(r) if r.domain() == &self.domain)
    }
    /// Validate an alias and return the right its witness carries.
    fn identity(&self, alias: &Value) -> Result<Right, Refusal> {
        let Value::Resource(reference) = alias else {
            return Err(Refusal::Type);
        };
        if reference.domain() != &self.domain {
            return Err(Refusal::Issuer);
        }
        let right = if Some(reference.resource_type()) == self.witness.as_ref()
        {
            Right::Read
        } else if Some(reference.resource_type()) == self.writer.as_ref() {
            Right::Write
        } else {
            return Err(Refusal::Type);
        };
        let bytes: [u8; 16] =
            reference.key().try_into().map_err(|_| Refusal::Key)?;
        if bytes[..8] != 0_u64.to_le_bytes() {
            return Err(Refusal::Slot);
        }
        if bytes[8..] != self.generation.to_le_bytes() {
            return Err(Refusal::Generation);
        }
        Ok(right)
    }
    /// Take the descriptor for one inline attempt under `right`.
    ///
    /// The refusal order is the job's: identity, session, grant, cleanup,
    /// busy. The descriptor comes back when the guard drops, and a close
    /// that arrived meanwhile retires it then.
    pub(crate) fn begin_use(
        &self,
        alias: &Value,
        right: Right,
    ) -> Result<Active<'_>, Refusal> {
        if self.identity(alias)? != right {
            return Err(Refusal::Type);
        }
        if self.session != self.issued_session {
            return Err(Refusal::Session);
        }
        let granted = match right {
            Right::Read => self.read_granted,
            Right::Write => self.write_granted,
        };
        if !granted {
            return Err(Refusal::Grant);
        }
        let mut native = self.native.0.lock().unwrap();
        if native.status.cleanup != Cleanup::Open {
            return Err(Refusal::Closed);
        }
        if native.status.active {
            return Err(Refusal::Busy);
        }
        let stream = native.file.take().ok_or(Refusal::Closed)?;
        native.status.active = true;
        Ok(Active {
            native: &self.native,
            stream: Some(stream),
        })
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
        let Some(Stream::File(file)) = native.file.take() else {
            return Err(Refusal::Closed);
        };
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
        if self.identity(alias)? != Right::Read {
            return Err(Refusal::Type);
        }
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
                file.raw_fd(),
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
        file: Stream,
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
/// One inline use of an Owner's descriptor; dropping it gives it back.
#[allow(clippy::redundant_pub_crate)]
pub(crate) struct Active<'a> {
    native: &'a Retirement,
    stream: Option<Stream>,
}
impl Active<'_> {
    pub(crate) const fn stream(&mut self) -> &mut Stream {
        self.stream.as_mut().unwrap()
    }
}
impl Drop for Active<'_> {
    fn drop(&mut self) {
        let mut native = self
            .native
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        native.file = self.stream.take();
        native.status.active = false;
        native.cleanup();
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        if self.ownership == Ownership::Session {
            self.native
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .close();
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
    fn read(&mut self, file: &mut Stream) -> io::Result<Vec<u8>> {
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
                .unwrap_or_else(std::sync::PoisonError::into_inner)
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
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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
    /// Associate this accepted native job with the checked driver's owed call.
    pub fn associate(&mut self, call: CallId) {
        self.association = Some(call);
    }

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
impl Completion {
    /// Read the original owed call before the checked driver publishes a result.
    #[must_use]
    pub const fn association(&self) -> Option<&CallId> {
        self.association.as_ref()
    }
    /// Record checked publication and its original native error on retirement.
    pub fn published(&self, error: Option<io::ErrorKind>) {
        let mut native = self.retirement.0.lock().unwrap();
        if let Some(error) = error {
            native.status.primary_error = Some(error);
        }
        native.status.events.push(Event::Published);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[test]
    fn poisoned_native_storage_still_retires() {
        let owner = Owner::new(PathBuf::from("never-open"), Ownership::Session);
        let retirement = owner.retirement();
        assert!(std::panic::catch_unwind(|| {
            let _guard = retirement.0.lock().unwrap();
            panic!("poison native storage");
        })
        .is_err());
        drop(Buffer {
            bytes: [0; 3],
            retirement: retirement.clone(),
        });
        drop(ReadBuffer::View {
            lease: None,
            retirement: retirement.clone(),
        });
        drop(owner);
        let native = retirement
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(native.status.cleanup, Cleanup::Closed);
        assert_eq!(
            native.status.events,
            [Event::BufferRetired, Event::BufferRetired, Event::Close]
        );
    }

    #[test]
    fn injected_spawn_refusal_retires_buffer_and_preserves_file() {
        let mut owner =
            Owner::new(PathBuf::from("/dev/null"), Ownership::Session);
        owner.grant_read(true);
        let mut declarations = fipe::decl::Declarations::new();
        declarations
            .module("io", "pub type resource File\npub acquire: () -> File")
            .unwrap();
        let mut session = fipe::session::Session::new(declarations);
        let fipe::embed::Outcome::Done(report) = session.line("io.acquire ()")
        else {
            panic!("checked File witness");
        };
        let witness = ResourceType::registered(
            &report.unit.unwrap().tables(),
            "io",
            "File",
        )
        .unwrap();
        owner.open(&owner.path.clone(), witness).unwrap();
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
        let mut declarations = fipe::decl::Declarations::new();
        declarations
            .module("io", "pub type resource File\npub acquire: () -> File")
            .unwrap();
        let mut session = fipe::session::Session::new(declarations);
        let fipe::embed::Outcome::Done(report) = session.line("io.acquire ()")
        else {
            panic!("checked File witness");
        };
        let witness = ResourceType::registered(
            &report.unit.unwrap().tables(),
            "io",
            "File",
        )
        .unwrap();
        owner.open(&owner.path.clone(), witness).unwrap();
        let job = owner.begin_read(&owner.alias().unwrap()).unwrap();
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
    fn owner_session_counter_refuses_exhaustion_without_effects() {
        let mut owner =
            Owner::new(PathBuf::from("never-open"), Ownership::Session);
        owner.session = u64::MAX;
        assert_eq!(owner.dispose(), Err(Refusal::Exhausted));
        assert_eq!(owner.status().cleanup, Cleanup::Open);
        assert!(owner.status().events.is_empty());
    }
}
