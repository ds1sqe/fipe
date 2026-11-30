//! The checkpoint generation store: sealed `.fipec` bytes, each published
//! once as `gen-<n>.fipec` in a private directory.
//!
//! [`CheckpointStore::commit`] writes a fresh temporary file and syncs
//! it, hard-links it to the next generation name (a taken name is never
//! replaced), checks that the name holds the written file, syncs the
//! directory, then unlinks the temporary file. Nothing here overwrites,
//! truncates or deletes a name the store did not just create, and no
//! generation is ever deleted or issued twice.
use crate::cache::{self, CacheError};
use fipe::admission::{inspect, Checkpoint, CheckpointLimits, TransferLimits};
use std::{
    error, fmt,
    fs::{self, DirBuilder, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex, PoisonError,
    },
};

/// Generation names one commit tries before [`StoreError::Collision`].
const ATTEMPTS: usize = 16;

/// Why the store refused to open, commit or read.
#[derive(Debug)]
pub enum StoreError {
    /// The directory cannot hard-link a file or sync itself. Refused by
    /// [`CheckpointStore::open`] before any checkpoint is written.
    Unsupported,
    /// Every generation name tried was taken, or the counter is spent.
    /// The taken names are left as they are.
    Collision,
    /// The directory sync failed after the checkpoint was linked to the
    /// candidate path, so the candidate may not survive a crash. Carries
    /// the candidate, the sync error and a cleanup error. No receipt is
    /// issued; the candidate is the caller's to reconcile.
    Uncertain(PathBuf, io::Error, Option<io::Error>),
    /// A file system operation failed, or a file is not the committed
    /// one. Carries the error and a cleanup error.
    Io(io::Error, Option<io::Error>),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str(
                "the checkpoint directory cannot hard-link or sync itself",
            ),
            Self::Collision => f.write_str("no free checkpoint generation"),
            Self::Uncertain(path, error, _) => write!(
                f,
                "{}: the checkpoint may not be durable: {error}",
                path.display()
            ),
            Self::Io(error, _) => error.fmt(f),
        }
    }
}

impl error::Error for StoreError {}

/// The receipt for one committed generation, issued only once its
/// directory entry was synced.
#[derive(Debug)]
pub struct Committed {
    generation: u64,
    /// The written file's device and inode.
    file: (u64, u64),
    len: usize,
    /// The checkpoint's section 6: SHA-256 of every byte before it.
    sum: [u8; 32],
    cleanup: Option<io::Error>,
}

impl Committed {
    /// The error unlinking the temporary file after the commit. The
    /// commit stands either way.
    #[must_use]
    pub const fn cleanup(&self) -> Option<&io::Error> {
        self.cleanup.as_ref()
    }
}

/// Checkpoint generations in a directory the current user owns alone.
#[derive(Debug)]
pub struct CheckpointStore {
    /// The canonical directory.
    dir: PathBuf,
    /// The next generation to try, `None` once spent. Every issuance
    /// holds this lock.
    next: Mutex<Option<u64>>,
}

impl CheckpointStore {
    /// The store in `dir`, created with mode 0700 when missing. The next
    /// generation is above every `gen-<n>.fipec` already there.
    ///
    /// # Errors
    /// [`StoreError::Unsupported`] when the directory cannot hard-link
    /// or sync itself; [`StoreError::Io`] when it cannot be created or
    /// read, or another user could write into it.
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        let io = |error| StoreError::Io(error, None);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(io)?;
        let dir = fs::canonicalize(dir).map_err(io)?;
        cache::private(&dir).map_err(|error| match error {
            CacheError::Io { error, .. } => io(error),
            error => io(io::Error::new(io::ErrorKind::PermissionDenied, error)),
        })?;
        probe(&dir).map_err(|_| StoreError::Unsupported)?;
        let mut last = None;
        for entry in fs::read_dir(&dir).map_err(io)? {
            let name = entry.map_err(io)?.file_name();
            last = last.max(name.to_str().and_then(generation));
        }
        let next = last.map_or(Some(1), |last: u64| last.checked_add(1));
        Ok(Self {
            dir,
            next: Mutex::new(next),
        })
    }

    /// Publish `checkpoint` as the next free generation.
    ///
    /// # Errors
    /// [`StoreError::Collision`] after [`ATTEMPTS`] taken names or a
    /// spent counter; [`StoreError::Uncertain`] when the directory sync
    /// fails; [`StoreError::Io`] for any other failure. Only the
    /// temporary file this call created is removed.
    #[allow(
        clippy::significant_drop_tightening,
        reason = "one issuance lock covers the whole commit"
    )]
    pub fn commit(
        &self,
        checkpoint: &Checkpoint,
    ) -> Result<Committed, StoreError> {
        let bytes = checkpoint.bytes();
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let temp = self.dir.join(scratch("commit"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .map_err(|error| StoreError::Io(error, None))?;
        // Without the inode the name cannot be proven ours, so it stays.
        let id = identity(
            &file
                .metadata()
                .map_err(|error| StoreError::Io(error, None))?,
        );
        let fail = |error| StoreError::Io(error, remove(&temp, id).err());
        fault(Step::Write, &temp)
            .and_then(|()| file.write_all(bytes))
            .map_err(fail)?;
        fault(Step::Sync, &temp)
            .and_then(|()| file.sync_all())
            .map_err(fail)?;
        drop(file);

        let mut attempts = 0;
        let generation = loop {
            // ponytail: the collision path drops a failed temp unlink,
            // since 17a gives `Collision` no payload.
            let collision = || {
                let _ = remove(&temp, id);
                StoreError::Collision
            };
            let Some(generation) = *next else {
                return Err(collision());
            };
            *next = generation.checked_add(1);
            match fault(Step::Link, &temp)
                .and_then(|()| fs::hard_link(&temp, self.path(generation)))
            {
                Ok(()) => break generation,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    attempts += 1;
                    if attempts == ATTEMPTS {
                        return Err(collision());
                    }
                }
                Err(error) => return Err(fail(error)),
            }
        };
        let path = self.path(generation);
        let linked = fs::symlink_metadata(&path).map_err(fail)?;
        if identity(&linked) != id {
            return Err(fail(foreign(&path)));
        }

        // Staged before the sync, so publishing it cannot fail.
        let mut committed = Committed {
            generation,
            file: id,
            len: bytes.len(),
            sum: bytes.last_chunk().copied().unwrap_or_default(),
            cleanup: None,
        };
        if let Err(error) = sync(&self.dir) {
            let cleanup = remove(&temp, id).err();
            return Err(StoreError::Uncertain(path, error, cleanup));
        }
        committed.cleanup = remove(&temp, id).err();
        Ok(committed)
    }

    /// The committed checkpoint's bytes, at most `max` of them.
    ///
    /// # Errors
    /// [`StoreError::Io`] when the file is longer than `max`, cannot be
    /// read, or is not the file and bytes `committed` names.
    pub fn read(
        &self,
        committed: &Committed,
        max: usize,
    ) -> Result<Vec<u8>, StoreError> {
        let path = self.path(committed.generation);
        let io = |error| StoreError::Io(error, None);
        if committed.len > max {
            return Err(io(io::Error::new(
                io::ErrorKind::FileTooLarge,
                format!("{}: longer than {max} bytes", path.display()),
            )));
        }
        let file = File::open(&path).map_err(io)?;
        let meta = file.metadata().map_err(io)?;
        if identity(&meta) != committed.file
            || meta.len() != committed.len as u64
        {
            return Err(io(foreign(&path)));
        }
        let mut bytes = Vec::with_capacity(committed.len);
        // One byte over the receipt: a file grown since is refused.
        file.take(committed.len as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        // Section 6 is the SHA-256 of the bytes before it, so a valid
        // file ending in the receipt's section 6 is the committed one.
        let limits = CheckpointLimits {
            transfer: TransferLimits::default(),
            file: max,
            provider: max,
        };
        if bytes.len() != committed.len
            || inspect(&bytes, limits).is_err()
            || bytes.last_chunk() != Some(&committed.sum)
        {
            return Err(io(foreign(&path)));
        }
        Ok(bytes)
    }

    fn path(&self, generation: u64) -> PathBuf {
        self.dir.join(format!("gen-{generation}.fipec"))
    }
}

/// The generation a `gen-<n>.fipec` name holds; digits past `u64::MAX`
/// count as `u64::MAX`, which spends the counter.
fn generation(name: &str) -> Option<u64> {
    let digits = name.strip_prefix("gen-")?.strip_suffix(".fipec")?;
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| digits.parse().unwrap_or(u64::MAX))
}

/// A fresh hidden name for one temporary file of this process.
fn scratch(kind: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!(
        ".{kind}-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Hard-link a fresh file and sync the directory under owned names, then
/// remove both names.
fn probe(dir: &Path) -> io::Result<()> {
    let file = dir.join(scratch("probe"));
    let link = dir.join(scratch("probe"));
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)?;
    let id = identity(&created.metadata()?);
    let linked = fault(Step::Link, &file)
        .and_then(|()| fs::hard_link(&file, &link))
        .and_then(|()| {
            let synced = sync(dir);
            let removed = remove(&link, id);
            synced.and(removed)
        });
    let removed = remove(&file, id);
    linked.and(removed)
}

fn sync(dir: &Path) -> io::Result<()> {
    fault(Step::Dirsync, dir).and_then(|()| File::open(dir)?.sync_all())
}

/// Unlink `path` only while it still names the file `id`.
fn remove(path: &Path, id: (u64, u64)) -> io::Result<()> {
    fault(Step::Unlink, path)?;
    if identity(&fs::symlink_metadata(path)?) != id {
        return Err(foreign(path));
    }
    fs::remove_file(path)
}

fn identity(meta: &Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

fn foreign(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{}: not the store's file", path.display()),
    )
}

/// A file system step a test may fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Write,
    Sync,
    Link,
    Dirsync,
    Unlink,
}

#[cfg(not(test))]
#[allow(clippy::unnecessary_wraps, reason = "the test build's seam can fail")]
const fn fault(_: Step, _: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
type Hook = Box<dyn FnMut(Step, &Path) -> io::Result<()>>;

#[cfg(test)]
thread_local! {
    /// The fault seam: called before each step on this thread.
    static FAULT: std::cell::RefCell<Option<Hook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn fault(step: Step, path: &Path) -> io::Result<()> {
    FAULT.with_borrow_mut(|hook| {
        hook.as_mut().map_or(Ok(()), |hook| hook(step, path))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fipe::{
        admission::{
            CheckedMachine, CheckedSession, Interface, Limits, ProducerLimits,
            Profile, ProfileLimits, RunLimits,
        },
        check,
        decl::Declarations,
        embed::{Outcome, Reply},
        value::Value,
    };
    use std::{
        cell::RefCell,
        env,
        os::unix::fs::{FileExt, PermissionsExt},
        rc::Rc,
    };

    /// A checkpoint of a machine that ran one global, carrying
    /// `provider`.
    fn checkpoint(provider: &[u8]) -> Checkpoint {
        let interface =
            Interface::check(&Declarations::new(), &[], Limits::default())
                .unwrap();
        let profile: Rc<Profile<'static, (), Reply>> = Rc::new(
            Profile::new(interface, vec![], ProfileLimits::default()).unwrap(),
        );
        let mut session = CheckedSession::new(
            Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(report) = session.line("one = 1") else {
            panic!("no files")
        };
        let code = report.unwrap().into_executable().unwrap();
        let mut machine = CheckedMachine::new(profile, None);
        assert!(matches!(
            machine.run(&code, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(Value::Unit))
        ));
        let limits = CheckpointLimits {
            transfer: TransferLimits::default(),
            file: 64 << 20,
            provider: 1 << 10,
        };
        machine.save_checkpoint(provider, limits).unwrap()
    }

    /// A fresh directory beside the test binary, removed when dropped.
    struct Temp(PathBuf);

    impl Temp {
        fn new(label: &str) -> Self {
            let exe = env::current_exe().unwrap();
            let dir = exe.parent().unwrap().join(format!(
                "checkpoint-test-{}-{label}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
                .unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn hook(hook: impl FnMut(Step, &Path) -> io::Result<()> + 'static) {
        FAULT.set(Some(Box::new(hook)));
    }

    /// Fail `at` on this thread from now on.
    fn failing(at: Step) {
        hook(move |step, _| {
            if step == at {
                Err(io::Error::other("injected"))
            } else {
                Ok(())
            }
        });
    }

    fn injected(error: &io::Error) -> bool {
        error.to_string() == "injected"
    }

    #[test]
    fn a_commit_reads_back_and_generations_accumulate() {
        let temp = Temp::new("roundtrip");
        let root = temp.0.join("store");
        let store = CheckpointStore::open(&root).unwrap();
        let (one, two) = (checkpoint(b"one"), checkpoint(b"two"));
        let first = store.commit(&one).unwrap();
        assert!(first.cleanup().is_none());
        assert_eq!(store.read(&first, usize::MAX).unwrap(), one.bytes());
        let second = store.commit(&two).unwrap();
        assert_eq!(files(&root), ["gen-1.fipec", "gen-2.fipec"]);
        assert_eq!(store.read(&first, usize::MAX).unwrap(), one.bytes());
        assert_eq!(store.read(&second, usize::MAX).unwrap(), two.bytes());
        let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&root.join("gen-1.fipec")), 0o600);
        // A store reopened over them goes on above the last.
        let again = CheckpointStore::open(&root).unwrap();
        again.commit(&one).unwrap();
        assert_eq!(files(&root), ["gen-1.fipec", "gen-2.fipec", "gen-3.fipec"]);
    }

    #[test]
    fn the_steps_run_in_order() {
        let temp = Temp::new("order");
        let store = CheckpointStore::open(&temp.0).unwrap();
        let steps = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&steps);
        hook(move |step, _| {
            seen.borrow_mut().push(step);
            Ok(())
        });
        store.commit(&checkpoint(b"one")).unwrap();
        assert_eq!(
            *steps.borrow(),
            [
                Step::Write,
                Step::Sync,
                Step::Link,
                Step::Dirsync,
                Step::Unlink
            ]
        );
    }

    #[test]
    fn taken_names_are_never_touched_or_reused() {
        let temp = Temp::new("taken");
        let store = CheckpointStore::open(&temp.0).unwrap();
        let one = checkpoint(b"one");
        let plant = |generation: u64| {
            fs::write(temp.0.join(format!("gen-{generation}.fipec")), "x")
                .unwrap();
        };
        plant(1);
        let committed = store.commit(&one).unwrap();
        assert_eq!(store.read(&committed, usize::MAX).unwrap(), one.bytes());
        assert_eq!(files(&temp.0), ["gen-1.fipec", "gen-2.fipec"]);
        // Sixteen taken names in a row: refused, none of them touched.
        (3..19).for_each(plant);
        assert!(matches!(store.commit(&one), Err(StoreError::Collision)));
        let mut expected: Vec<String> =
            (1..19).map(|n| format!("gen-{n}.fipec")).collect();
        expected.sort();
        assert_eq!(files(&temp.0), expected);
        for n in (1..19).filter(|n| *n != 2) {
            let path = temp.0.join(format!("gen-{n}.fipec"));
            assert_eq!(fs::read(path).unwrap(), b"x");
        }
        // The refused names are spent; the next commit goes past them.
        store.commit(&one).unwrap();
        assert!(temp.0.join("gen-19.fipec").exists());
    }

    #[test]
    fn a_spent_counter_is_a_collision() {
        let temp = Temp::new("spent");
        let one = checkpoint(b"one");
        let last = format!("gen-{}.fipec", u64::MAX - 1);
        fs::write(temp.0.join(&last), "x").unwrap();
        let store = CheckpointStore::open(&temp.0).unwrap();
        store.commit(&one).unwrap();
        assert!(matches!(store.commit(&one), Err(StoreError::Collision)));
        let mut expected = vec![last, format!("gen-{}.fipec", u64::MAX)];
        expected.sort();
        assert_eq!(files(&temp.0), expected);
        // Digits past `u64::MAX` spend the counter too.
        let other = Temp::new("spent-wide");
        fs::write(other.0.join("gen-99999999999999999999.fipec"), "x").unwrap();
        let store = CheckpointStore::open(&other.0).unwrap();
        assert!(matches!(store.commit(&one), Err(StoreError::Collision)));
        assert_eq!(files(&other.0), ["gen-99999999999999999999.fipec"]);
    }

    #[test]
    fn a_failed_step_removes_only_the_temporary_file() {
        let temp = Temp::new("faults");
        fs::write(temp.0.join("notes"), "keep").unwrap();
        let store = CheckpointStore::open(&temp.0).unwrap();
        let one = checkpoint(b"one");
        for step in [Step::Write, Step::Sync, Step::Link] {
            failing(step);
            match store.commit(&one) {
                Err(StoreError::Io(error, None)) => {
                    assert!(injected(&error), "{step:?}");
                }
                other => panic!("{step:?}: {other:?}"),
            }
            assert_eq!(files(&temp.0), ["notes"], "{step:?}");
        }
        FAULT.set(None);
        // The failed link spent generation 1.
        store.commit(&one).unwrap();
        assert_eq!(files(&temp.0), ["gen-2.fipec", "notes"]);
        assert_eq!(fs::read(temp.0.join("notes")).unwrap(), b"keep");
    }

    #[test]
    fn a_failed_directory_sync_is_uncertain() {
        let temp = Temp::new("dirsync");
        let store = CheckpointStore::open(&temp.0).unwrap();
        let one = checkpoint(b"one");
        failing(Step::Dirsync);
        match store.commit(&one) {
            Err(StoreError::Uncertain(path, error, None)) => {
                assert_eq!(path, store.dir.join("gen-1.fipec"));
                assert!(injected(&error));
            }
            other => panic!("{other:?}"),
        }
        // The candidate stays for reconciliation; the temporary goes.
        assert_eq!(files(&temp.0), ["gen-1.fipec"]);
        assert_eq!(fs::read(temp.0.join("gen-1.fipec")).unwrap(), one.bytes());
        FAULT.set(None);
        store.commit(&one).unwrap();
        assert_eq!(files(&temp.0), ["gen-1.fipec", "gen-2.fipec"]);
    }

    #[test]
    fn a_failed_unlink_keeps_the_receipt() {
        let temp = Temp::new("unlink");
        let store = CheckpointStore::open(&temp.0).unwrap();
        let one = checkpoint(b"one");
        failing(Step::Unlink);
        let committed = store.commit(&one).unwrap();
        assert!(committed.cleanup().is_some_and(injected));
        let names = files(&temp.0);
        assert_eq!(names.len(), 2);
        assert_eq!(names[1], "gen-1.fipec");
        assert!(names[0].starts_with(".commit-"), "{}", names[0]);
        assert_eq!(store.read(&committed, usize::MAX).unwrap(), one.bytes());
    }

    #[test]
    fn a_replaced_temporary_file_is_refused_and_kept() {
        let temp = Temp::new("replaced");
        let store = CheckpointStore::open(&temp.0).unwrap();
        // Just before the link, another file takes the temporary name.
        hook(|step, path| {
            if step == Step::Link {
                fs::remove_file(path)?;
                fs::write(path, "foreign")?;
            }
            Ok(())
        });
        match store.commit(&checkpoint(b"one")) {
            Err(StoreError::Io(error, Some(_))) => {
                assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            }
            other => panic!("{other:?}"),
        }
        // Neither name is the store's, so neither is removed.
        let names = files(&temp.0);
        assert_eq!(names.len(), 2);
        for name in names {
            assert_eq!(fs::read(temp.0.join(name)).unwrap(), b"foreign");
        }
    }

    #[test]
    fn read_refuses_a_replaced_or_altered_file() {
        let temp = Temp::new("read");
        let store = CheckpointStore::open(&temp.0).unwrap();
        let (one, two) = (checkpoint(b"one"), checkpoint(b"two"));
        assert_eq!(one.bytes().len(), two.bytes().len());
        let len = one.bytes().len();
        let committed = store.commit(&one).unwrap();
        let path = temp.0.join("gen-1.fipec");
        let refused = |max| match store.read(&committed, max) {
            Err(StoreError::Io(error, None)) => error.kind(),
            other => panic!("{other:?}"),
        };
        assert_eq!(refused(len - 1), io::ErrorKind::FileTooLarge);
        assert_eq!(refused(0), io::ErrorKind::FileTooLarge);
        assert_eq!(store.read(&committed, len).unwrap(), one.bytes());
        let edit = |at: u64, bytes: &[u8]| {
            let file = OpenOptions::new().write(true).open(&path).unwrap();
            file.write_all_at(bytes, at).unwrap();
        };
        // A flipped byte inside the graph: section 6 no longer holds.
        let middle = one.bytes()[len / 2];
        edit(len as u64 / 2, &[middle ^ 1]);
        assert_eq!(refused(len), io::ErrorKind::InvalidData);
        // Another valid checkpoint of the same length in the same inode.
        edit(0, two.bytes());
        assert_eq!(refused(len), io::ErrorKind::InvalidData);
        edit(0, one.bytes());
        assert_eq!(store.read(&committed, len).unwrap(), one.bytes());
        // One byte appended.
        edit(len as u64, b"x");
        assert_eq!(refused(len + 1), io::ErrorKind::InvalidData);
        // The same bytes under a new inode.
        fs::remove_file(&path).unwrap();
        fs::write(&path, one.bytes()).unwrap();
        assert_eq!(refused(len), io::ErrorKind::InvalidData);
    }

    #[test]
    fn open_refuses_a_directory_that_cannot_link_or_sync() {
        let temp = Temp::new("open");
        for step in [Step::Link, Step::Dirsync] {
            failing(step);
            let dir = temp.0.join(format!("{step:?}"));
            assert!(matches!(
                CheckpointStore::open(&dir),
                Err(StoreError::Unsupported)
            ));
            assert!(files(&dir).is_empty(), "{step:?}");
        }
        FAULT.set(None);
        // A directory another user could write into: nothing is made.
        let shared = temp.0.join("shared");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o777))
            .unwrap();
        match CheckpointStore::open(&shared) {
            Err(StoreError::Io(error, None)) => {
                assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            }
            other => panic!("{other:?}"),
        }
        assert!(files(&shared).is_empty());
    }
}
