//! The compilation cache's directory store.
//!
//! Checked bytes under a private directory, one file per entry, each
//! name of the shape `<build16>/<kind>-<key64>` and each file carrying
//! the name and a checksum of its payload, so a torn, flipped or moved
//! entry is refused. Nothing here knows what an entry means.
//!
//! The store works on Unix. On another platform the owner of a directory
//! cannot be checked, so [`Cache::at`] refuses each one with
//! [`CacheError::Unsafe`] and creates nothing.
#![deny(clippy::wildcard_enum_match_arm)]
use fipe_admit::admit;
use fipe_base::error::{hst, Entry, Kind};
use fipe_host::display_path;
use fipe_semantic::decl::visible;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::{
    env, error, fmt,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime},
};

/// The first bytes of every entry: the store and its format.
const MAGIC: &[u8; 8] = b"fipest02";
/// The layout version under the root.
const LAYOUT: &str = "v1";
/// The file whose modification time is the last prune.
const STAMP: &str = "pruned";
const DAY: Duration = Duration::from_hours(24);
/// An entry or a temporary file older than this is pruned.
const MAX_AGE: Duration = Duration::from_hours(30 * 24);

/// A refused cache directory or entry. Paths use [`display_path`].
/// An entry name is text supplied to [`Cache::read`].
///
/// ```
/// use fipe_host_runner::cache::CacheError;
/// let error = CacheError::Name("item".into());
/// assert_eq!(error.to_string(), "item: error[HST011] host.cache.name: not a cache entry name");
/// let error = CacheError::Io {
///     path: r"store\n".into(), error: std::io::Error::other("busy"),
/// };
/// assert_eq!(error.to_string(), r"store\\n: error[HST009] host.cache.io: busy");
/// ```
#[derive(Debug)]
pub enum CacheError {
    /// A file system operation failed.
    Io { path: PathBuf, error: io::Error },
    /// A directory another user could plant entries in: not a plain
    /// directory, group- or world-writable, or another user's. Outside
    /// Unix, any directory.
    Unsafe { path: PathBuf, reason: &'static str },
    /// A name not of the shape `<build16>/<kind>-<key64>`.
    Name(String),
    /// A file that is not this store's entry for its name.
    Foreign(PathBuf),
    /// An entry whose payload does not match its checksum.
    Corrupt(PathBuf),
}

impl CacheError {
    /// The entry for this directory or file error.
    ///
    /// ```
    /// use fipe_host_runner::cache::CacheError;
    /// let error = CacheError::Foreign("item".into());
    /// assert_eq!(error.entry().id, "HST012");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Io { .. } => &hst::CACHE_IO,
            Self::Unsafe { .. } => &hst::CACHE_DIRECTORY,
            Self::Name(_) => &hst::CACHE_NAME,
            Self::Foreign(_) => &hst::CACHE_HEADER,
            Self::Corrupt(_) => &hst::CACHE_CHECKSUM,
        }
    }

    /// The kind of this cache error.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_host_runner::cache::CacheError;
    /// let error = CacheError::Name("item".into());
    /// assert_eq!(error.kind(), Kind::Usage);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = self.entry().label();
        match self {
            Self::Io { path, error } => {
                write!(
                    f,
                    "{}: {label}: {}",
                    display_path(path),
                    visible(&error.to_string())
                )
            }
            Self::Unsafe { path, reason } => {
                write!(
                    f,
                    "{}: {label}: the cache directory {}",
                    display_path(path),
                    visible(reason)
                )
            }
            Self::Name(name) => {
                write!(f, "{}: {label}: not a cache entry name", visible(name))
            }
            Self::Foreign(path) => {
                write!(
                    f,
                    "{}: {label}: not this cache's entry",
                    display_path(path)
                )
            }
            Self::Corrupt(path) => {
                write!(
                    f,
                    "{}: {label}: the cache entry is corrupt",
                    display_path(path)
                )
            }
        }
    }
}

impl error::Error for CacheError {}

/// The directory store under a root the current user owns alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cache {
    /// The canonical root; entries live under `<root>/v1/`.
    pub(super) root: PathBuf,
}

impl Cache {
    /// The user's cache: `FIPE_CACHE_DIR`, where empty disables it; else
    /// `$XDG_CACHE_HOME/fipe`; else `~/.cache/fipe`. `None` when it is
    /// disabled or no home is known.
    ///
    /// # Errors
    /// As [`Cache::at`].
    pub fn user() -> Result<Option<Self>, CacheError> {
        locate(
            env::var_os("FIPE_CACHE_DIR").map(PathBuf::from),
            env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
            env::var_os("HOME").map(PathBuf::from),
        )
        .map(|root| Self::at(&root))
        .transpose()
    }

    /// The store under `root`, created with mode 0700 when missing, and
    /// pruned when the last prune is a day old.
    ///
    /// # Errors
    /// When the root cannot be created or resolved, or another user
    /// could write into it. Always outside Unix, before anything is
    /// created.
    pub fn at(root: &Path) -> Result<Self, CacheError> {
        #[cfg(not(unix))]
        private(root)?;
        let io = |error| CacheError::Io {
            path: root.to_path_buf(),
            error,
        };
        create(root, true).map_err(io)?;
        let root = fs::canonicalize(root).map_err(io)?;
        private(&root)?;
        let cache = Self { root };
        cache.directory(&cache.root.join(LAYOUT))?;
        cache.prune_daily();
        Ok(cache)
    }

    /// The canonical root, which a [`fipe_host::Policy`] should deny.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The payload stored under `name`, or `None` when it is missing or
    /// refused.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Vec<u8>> {
        self.read(name).ok()
    }

    /// The payload stored under `name`.
    ///
    /// # Errors
    /// When the name is malformed, its directory unsafe, the file
    /// unreadable, or the file is not this store's intact entry for it.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, CacheError> {
        let (build, _) =
            split(name).ok_or_else(|| CacheError::Name(name.into()))?;
        private(&self.root.join(LAYOUT).join(build))?;
        let path = self.root.join(LAYOUT).join(name);
        let mut bytes = fs::read(&path).map_err(|error| CacheError::Io {
            path: path.clone(),
            error,
        })?;
        let Some(rest) = bytes
            .strip_prefix(MAGIC.as_slice())
            .and_then(|rest| rest.strip_prefix(name.as_bytes()))
            .and_then(|rest| rest.strip_prefix(b"\n"))
        else {
            return Err(CacheError::Foreign(path));
        };
        match rest.split_first_chunk::<8>() {
            Some((sum, payload)) if *sum == checksum(payload).to_le_bytes() => {
                // In place: a copy of a large entry costs fresh pages.
                let header = bytes.len() - payload.len();
                bytes.drain(..header);
                Ok(bytes)
            }
            _ => Err(CacheError::Corrupt(path)),
        }
    }

    /// Store `payload` under `name`: written to a fresh temporary file,
    /// then renamed over the entry, so a reader sees the old entry or
    /// the new one whole. Failures are ignored; a cache that cannot
    /// write only misses.
    pub fn put(&self, name: &str, payload: &[u8]) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let Some((build, entry)) = split(name) else {
            return;
        };
        let dir = self.root.join(LAYOUT).join(build);
        if self.directory(&dir).is_err() {
            return;
        }
        let temp = dir.join(format!(
            ".{entry}.{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        options.mode(0o600);
        let written = options
            .write(true)
            .create_new(true)
            .open(&temp)
            .and_then(|mut file| {
                file.write_all(MAGIC)?;
                file.write_all(name.as_bytes())?;
                file.write_all(b"\n")?;
                file.write_all(&checksum(payload).to_le_bytes())?;
                file.write_all(payload)
            })
            .and_then(|()| fs::rename(&temp, dir.join(entry)));
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        }
    }

    /// Create a directory of the store with mode 0700 when missing,
    /// then check it as the root is checked.
    fn directory(&self, dir: &Path) -> Result<(), CacheError> {
        match create(dir, false) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                return Err(CacheError::Io {
                    path: dir.to_path_buf(),
                    error,
                });
            }
            _ => {}
        }
        debug_assert!(dir.starts_with(&self.root));
        private(dir)
    }

    /// Prune when the stamp is missing or a day old, stamping first so
    /// concurrent runs rarely prune together. Failures are ignored.
    fn prune_daily(&self) {
        let layout = self.root.join(LAYOUT);
        let stamp = layout.join(STAMP);
        let now = SystemTime::now();
        let due = fs::metadata(&stamp)
            .and_then(|meta| meta.modified())
            // A stamp in the future (a clock set back) is due too.
            .map_or(true, |at| {
                now.duration_since(at).map_or(true, |age| age >= DAY)
            });
        if !due
            || File::create(&stamp)
                .and_then(|file| file.set_modified(now))
                .is_err()
        {
            return;
        }
        let Ok(builds) = fs::read_dir(&layout) else {
            return;
        };
        for build in builds.flatten() {
            let name = build.file_name();
            if !name.to_str().is_some_and(|name| hex(name, 16)) {
                continue;
            }
            // Only a plain directory: a planted link is never followed.
            if !build.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            prune(&build.path(), now);
            // Succeeds only once the directory is empty.
            let _ = fs::remove_dir(build.path());
        }
    }
}

/// The store Core's cached checks read and write, under Core's own
/// `<build16>/<kind>-<key64>` names.
impl admit::Store for Cache {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        Self::get(self, name)
    }

    fn put(&self, name: &str, bytes: &[u8]) {
        Self::put(self, name, bytes);
    }
}

/// Remove the entries and temporary files older than [`MAX_AGE`] from
/// one build directory; any other file is left alone.
fn prune(dir: &Path, now: SystemTime) {
    let Ok(files) = fs::read_dir(dir) else {
        return;
    };
    for file in files.flatten() {
        let name = file.file_name();
        let ours = name
            .to_str()
            .is_some_and(|name| entry(name) || temporary(name));
        let old = file.metadata().is_ok_and(|meta| {
            meta.is_file()
                && meta.modified().is_ok_and(|at| {
                    now.duration_since(at).is_ok_and(|age| age > MAX_AGE)
                })
        });
        if ours && old {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// The root a cache lives under, from `FIPE_CACHE_DIR`,
/// `XDG_CACHE_HOME` and `HOME`; a relative XDG directory is ignored,
/// as the XDG specification says.
fn locate(
    fipe: Option<PathBuf>,
    xdg: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = fipe {
        return (!dir.as_os_str().is_empty()).then_some(dir);
    }
    if let Some(xdg) = xdg.filter(|dir| dir.is_absolute()) {
        return Some(xdg.join("fipe"));
    }
    home.filter(|dir| dir.is_absolute())
        .map(|home| home.join(".cache").join("fipe"))
}

/// Create a directory with mode 0700, and its parents when `recursive`.
fn create(dir: &Path, recursive: bool) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(recursive).create(dir)
}

/// Refuse every directory outside Unix, where std gives neither its owner
/// nor who may write into it. So no store opens and no entry is read.
#[cfg(not(unix))]
fn private(dir: &Path) -> Result<(), CacheError> {
    Err(CacheError::Unsafe {
        path: dir.to_path_buf(),
        reason: "has an owner that cannot be checked on this platform",
    })
}

/// Refuse a directory another user could write into: a link, not a
/// directory, group- or world-writable, or (on Linux) not owned by
/// this process's user.
#[cfg(unix)]
fn private(dir: &Path) -> Result<(), CacheError> {
    let refuse = |reason| CacheError::Unsafe {
        path: dir.to_path_buf(),
        reason,
    };
    let meta = fs::symlink_metadata(dir).map_err(|error| CacheError::Io {
        path: dir.to_path_buf(),
        error,
    })?;
    if !meta.is_dir() {
        return Err(refuse("is not a directory"));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(refuse("is group- or world-writable"));
    }
    if owner().is_some_and(|uid| uid != meta.uid()) {
        return Err(refuse("is owned by another user"));
    }
    Ok(())
}

/// This process's user: the owner of its `/proc` directory.
#[cfg(target_os = "linux")]
fn owner() -> Option<u32> {
    fs::metadata("/proc/self").ok().map(|meta| meta.uid())
}

/// ponytail: no owner check off Linux; reading the uid there needs
/// `unsafe` (`getuid`) or a crate. The mode check still refuses a
/// shared directory.
#[cfg(all(unix, not(target_os = "linux")))]
fn owner() -> Option<u32> {
    None
}

/// A name's build directory and entry file, when it has the shape
/// `<build16>/<kind>-<key64>`.
fn split(name: &str) -> Option<(&str, &str)> {
    let (build, file) = name.split_once('/')?;
    (hex(build, 16) && entry(file)).then_some((build, file))
}

/// An entry file name: `<kind>-<key64>`, `kind` 1 to 16 lowercase
/// letters.
fn entry(file: &str) -> bool {
    file.split_once('-').is_some_and(|(kind, key)| {
        (1..=16).contains(&kind.len())
            && kind.bytes().all(|byte| byte.is_ascii_lowercase())
            && hex(key, 64)
    })
}

/// A temporary file [`Cache::put`] made: `.<entry>.<pid>-<n>.tmp`.
fn temporary(file: &str) -> bool {
    file.strip_prefix('.')
        .and_then(|rest| rest.split_once('.'))
        .is_some_and(|(name, rest)| {
            entry(name) && rest.strip_suffix(".tmp").is_some()
        })
}

/// `len` lowercase hexadecimal digits.
fn hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// A multiply-rotate sum over 64-bit words, seeded with the length.
/// Each step is a bijection of the sum and of the word, so a change
/// confined to one word always changes it. It catches torn and flipped
/// files; it is not a keyed or cryptographic hash, and the payload's
/// reader checks its own.
fn checksum(bytes: &[u8]) -> u64 {
    const ODD: u64 = 0x9e37_79b9_7f4a_7c15;
    let (words, tail) = bytes.as_chunks::<8>();
    let mut last = [0; 8];
    last[..tail.len()].copy_from_slice(tail);
    words
        .iter()
        .chain([&last])
        .fold(bytes.len() as u64, |sum, word| {
            (sum ^ u64::from_le_bytes(*word))
                .wrapping_mul(ODD)
                .rotate_left(29)
        })
}

#[cfg(all(test, unix))]
#[path = "cache_tests.rs"]
mod tests;

#[cfg(all(test, not(unix)))]
#[path = "cache_refusal_tests.rs"]
mod refusal_tests;
