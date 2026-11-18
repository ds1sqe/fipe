//! Native lifecycle ownership, scoped work and physical debt retirement.
//! This optional std runtime retains accepted native storage until physical
//! return and provides the existing checked Work, Scope and metadata engines;
//! application scenarios and the fixed single-read Driver live in the fixture.
//! The off-by-default `test-support` feature exposes fixture fault/probe controls.
#![cfg_attr(
    not(feature = "test-support"),
    doc = r"
These controls exist only with the `test-support` feature:

```compile_fail,E0599
let _ = fipe_host_runtime::Owner::inject_cleanup_failure;
```

```compile_fail,E0599
let _ = fipe_host_runtime::work::Host::inject_setup_failure;
```

```compile_fail,E0599
let _ = fipe_host_runtime::work::Host::inject_cleanup_failure;
```

```compile_fail,E0599
let _ = fipe_host_runtime::work::Host::set_metadata_available;
```

```compile_fail,E0599
let _ = fipe_host_runtime::work::MetadataReply::universal_positive;
```

```compile_fail,E0599
let _ = fipe_host_runtime::Retirement::drain_failed;
```
"
)]
//!
//! The source-declaration length probe is private to unit tests, regardless of
//! the `test-support` feature; declarations do not establish a runtime length.
//!
//! ```compile_fail,E0425
//! let _ = fipe_host_runtime::data::declared_length;
//! ```
// The refusal contracts of this proof fixture are its typed `Refusal` enums
// and the resource-lifecycle, work-completion and metadata-facts pages under
// Documentation/. Panics enforce internal call, alias, borrow and lock invariants.
#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]
// Guards are held across the whole state transition they protect; the
// suggested early drops would split those updates.
#![allow(clippy::significant_drop_tightening)]
use fipe::{
    admission::CallId,
    value::{
        resource::{ResourceDomain, ResourceType},
        Value,
    },
};
pub mod time;
use std::{
    fs::File,
    io::{self, Read},
    os::fd::AsRawFd,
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
    generation: u64,
    session: u64,
    issued_session: u64,
    read_granted: bool,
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

/// Bounded, application-owned completion example.
#[cfg(unix)]
pub mod work;

pub mod buffer;

/// Fixed typed record and revision-bound views.
#[cfg(unix)]
pub mod data;
