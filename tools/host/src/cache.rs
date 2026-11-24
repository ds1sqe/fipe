//! The compilation cache's directory store.
//!
//! Checked bytes under a private directory, one file per entry, each
//! name of the shape `<build16>/<kind>-<key64>` and each file carrying
//! the name and a SHA-256 of its payload, so a torn, flipped or moved
//! entry is refused. Nothing here knows what an entry means.
use std::{
    env, error, fmt,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime},
};

/// The first bytes of every entry: the store and its format.
const MAGIC: &[u8; 8] = b"fipest01";
/// The layout version under the root.
const LAYOUT: &str = "v1";
/// The file whose modification time is the last prune.
const STAMP: &str = "pruned";
const DAY: Duration = Duration::from_hours(24);
/// An entry or a temporary file older than this is pruned.
const MAX_AGE: Duration = Duration::from_hours(30 * 24);

/// A refused cache directory or entry.
#[derive(Debug)]
pub enum CacheError {
    /// A file system operation failed.
    Io { path: PathBuf, error: io::Error },
    /// A directory another user could plant entries in: not a plain
    /// directory, group- or world-writable, or another user's.
    Unsafe { path: PathBuf, reason: &'static str },
    /// A name not of the shape `<build16>/<kind>-<key64>`.
    Name(String),
    /// A file that is not this store's entry for its name.
    Foreign(PathBuf),
    /// An entry whose payload does not match its checksum.
    Corrupt(PathBuf),
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, error } => {
                write!(f, "{}: {error}", path.display())
            }
            Self::Unsafe { path, reason } => {
                write!(f, "{}: the cache directory {reason}", path.display())
            }
            Self::Name(name) => write!(f, "{name}: not a cache entry name"),
            Self::Foreign(path) => {
                write!(f, "{}: not this cache's entry", path.display())
            }
            Self::Corrupt(path) => {
                write!(f, "{}: the cache entry is corrupt", path.display())
            }
        }
    }
}

impl error::Error for CacheError {}

/// The directory store under a root the current user owns alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cache {
    /// The canonical root; entries live under `<root>/v1/`.
    root: PathBuf,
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
    /// could write into it.
    pub fn at(root: &Path) -> Result<Self, CacheError> {
        let io = |error| CacheError::Io {
            path: root.to_path_buf(),
            error,
        };
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)
            .map_err(io)?;
        let root = fs::canonicalize(root).map_err(io)?;
        private(&root)?;
        let cache = Self { root };
        cache.directory(&cache.root.join(LAYOUT))?;
        cache.prune_daily();
        Ok(cache)
    }

    /// The canonical root, which a [`crate::Policy`] should deny.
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
        let bytes = fs::read(&path).map_err(|error| CacheError::Io {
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
        match rest.split_first_chunk::<32>() {
            Some((digest, payload)) if *digest == sha256(payload) => {
                Ok(payload.to_vec())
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
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .and_then(|mut file| {
                file.write_all(MAGIC)?;
                file.write_all(name.as_bytes())?;
                file.write_all(b"\n")?;
                file.write_all(&sha256(payload))?;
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
        match DirBuilder::new().mode(0o700).create(dir) {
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
impl fipe::admission::Store for Cache {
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

/// Refuse a directory another user could write into: a link, not a
/// directory, group- or world-writable, or (on Linux) not owned by
/// this process's user.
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
#[cfg(not(target_os = "linux"))]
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

/// SHA-256 (FIPS 180-4) of `bytes`.
#[allow(clippy::many_single_char_names)] // the standard's names
fn sha256(bytes: &[u8]) -> [u8; 32] {
    #[rustfmt::skip]
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b,
        0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01,
        0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7,
        0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc,
        0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152,
        0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147,
        0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
        0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
        0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819,
        0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116, 0x1e37_6c08,
        0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f,
        0x682e_6ff3, 0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208,
        0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
    ];
    #[rustfmt::skip]
    let mut state: [u32; 8] = [
        0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f,
        0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19,
    ];
    let (blocks, rest) = bytes.as_chunks::<64>();
    let mut tail = rest.to_vec();
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    // The message length in bits; a slice's length always fits u64.
    let bits = (bytes.len() as u64).wrapping_mul(8);
    tail.extend_from_slice(&bits.to_be_bytes());
    for block in blocks.iter().chain(tail.as_chunks::<64>().0) {
        let mut w = [0u32; 64];
        for (word, chunk) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7)
                ^ w[i - 15].rotate_right(18)
                ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17)
                ^ w[i - 2].rotate_right(19)
                ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for (k, word) in K.iter().zip(w) {
            let s1 =
                e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(*k)
                .wrapping_add(word);
            let s0 =
                a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(majority);
            (h, g, f, e) = (g, f, e, d.wrapping_add(t1));
            (d, c, b, a) = (c, b, a, t1.wrapping_add(t2));
        }
        for (value, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *value = value.wrapping_add(add);
        }
    }
    let mut digest = [0u8; 32];
    for (out, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *out = word.to_be_bytes();
    }
    digest
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fmt::Write as _, os::unix::fs::PermissionsExt, sync::Arc, thread,
    };

    const BUILD: &str = "0123456789abcdef";

    fn name(kind: &str, fill: char) -> String {
        format!("{BUILD}/{kind}-{}", fill.to_string().repeat(64))
    }

    /// A fresh directory beside the test binary, in the build's target
    /// directory, never the user's cache. Removed when dropped.
    struct Temp(PathBuf);

    impl Temp {
        fn new(label: &str) -> Self {
            let exe = env::current_exe().unwrap();
            let dir = exe
                .parent()
                .unwrap()
                .join(format!("cache-test-{}-{label}", std::process::id()));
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

    fn hex_of(digest: [u8; 32]) -> String {
        digest.iter().fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
    }

    #[test]
    fn sha256_matches_the_fips_vectors() {
        assert_eq!(
            hex_of(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_of(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex_of(sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            hex_of(sha256(&vec![b'a'; 1_000_000])),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn locate_follows_fipe_then_xdg_then_home() {
        let path = |text: &str| Some(PathBuf::from(text));
        assert_eq!(locate(path(""), path("/x"), path("/h")), None);
        assert_eq!(locate(path("/c"), path("/x"), path("/h")), path("/c"));
        assert_eq!(locate(None, path("/x"), path("/h")), path("/x/fipe"));
        assert_eq!(
            locate(None, path("rel"), path("/h")),
            path("/h/.cache/fipe")
        );
        assert_eq!(locate(None, None, path("/h")), path("/h/.cache/fipe"));
        assert_eq!(locate(None, None, None), None);
    }

    #[test]
    fn an_entry_round_trips_and_is_replaced() {
        let temp = Temp::new("round");
        let cache = Cache::at(&temp.0.join("store")).unwrap();
        let name = name("script", 'a');
        assert!(cache.get(&name).is_none());
        cache.put(&name, b"first");
        assert_eq!(cache.get(&name).unwrap(), b"first");
        cache.put(&name, b"");
        assert_eq!(cache.get(&name).unwrap(), b"");
        // Private directories, one entry file and no temporary left.
        let dir = cache.root().join("v1").join(BUILD);
        for private in [
            cache.root().to_path_buf(),
            cache.root().join("v1"),
            dir.clone(),
        ] {
            let mode = fs::metadata(&private).unwrap().mode();
            assert_eq!(mode & 0o777, 0o700, "{}", private.display());
        }
        assert_eq!(files(&dir), [format!("script-{}", "a".repeat(64))]);
        // A second store over the same root reads it.
        assert_eq!(Cache::at(cache.root()).unwrap().get(&name).unwrap(), b"");
    }

    #[test]
    fn malformed_names_are_refused_and_never_written() {
        let temp = Temp::new("names");
        let cache = Cache::at(&temp.0).unwrap();
        let key = "a".repeat(64);
        for bad in [
            format!("{BUILD}/../{key}"),
            format!("../{BUILD}/script-{key}"),
            format!("{BUILD}/script-{key}/x"),
            format!("{BUILD}/Script-{key}"),
            format!("{BUILD}/script-{}", "A".repeat(64)),
            format!("{BUILD}/script-{}", "a".repeat(63)),
            format!("0123456789abcdeF/script-{key}"),
            format!("{BUILD}/-{key}"),
            format!("/{BUILD}/script-{key}"),
            String::new(),
        ] {
            cache.put(&bad, b"x");
            assert!(
                matches!(cache.read(&bad), Err(CacheError::Name(_))),
                "{bad}"
            );
        }
        // Nothing but the layout directory and the prune stamp.
        assert_eq!(files(&temp.0), ["v1"]);
        assert_eq!(files(&temp.0.join("v1")), ["pruned"]);
    }

    #[test]
    fn concurrent_puts_leave_one_whole_entry() {
        let temp = Temp::new("concurrent");
        let cache = Arc::new(Cache::at(&temp.0).unwrap());
        let name = Arc::new(name("producer", 'b'));
        let payload = |at: u8| vec![at; 256 * 1024];
        let writers: Vec<_> = (0..8)
            .map(|at| {
                let (cache, name) = (Arc::clone(&cache), Arc::clone(&name));
                thread::spawn(move || {
                    for _ in 0..4 {
                        cache.put(&name, &payload(at));
                        // Every read sees one writer's payload whole.
                        let read = cache.read(&name).unwrap();
                        assert!(read.iter().all(|byte| *byte == read[0]));
                        assert_eq!(read.len(), 256 * 1024);
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let read = cache.get(&name).unwrap();
        assert!(read[0] < 8 && read == payload(read[0]));
        assert_eq!(
            files(&cache.root().join("v1").join(BUILD)),
            [format!("producer-{}", "b".repeat(64))]
        );
    }

    #[test]
    fn corrupt_and_foreign_entries_are_refused() {
        let temp = Temp::new("corrupt");
        let cache = Cache::at(&temp.0).unwrap();
        let (one, two) = (name("script", 'c'), name("script", 'd'));
        cache.put(&one, b"payload bytes");
        let path = |name: &str| cache.root().join("v1").join(name);
        let good = fs::read(path(&one)).unwrap();
        // Every flipped bit of the payload or its checksum is caught.
        let header = MAGIC.len() + one.len() + 1;
        for at in header..good.len() {
            let mut flipped = good.clone();
            flipped[at] ^= 0x10;
            fs::write(path(&one), &flipped).unwrap();
            assert!(
                matches!(cache.read(&one), Err(CacheError::Corrupt(_))),
                "byte {at}"
            );
            assert!(cache.get(&one).is_none());
        }
        // A flipped byte in the header is another store's file.
        for at in [0, MAGIC.len(), header - 1] {
            let mut flipped = good.clone();
            flipped[at] ^= 0x10;
            fs::write(path(&one), &flipped).unwrap();
            assert!(matches!(cache.read(&one), Err(CacheError::Foreign(_))));
        }
        // Truncated anywhere: refused.
        for len in [0, 4, header, header + 31, good.len() - 1] {
            fs::write(path(&one), &good[..len]).unwrap();
            assert!(cache.get(&one).is_none(), "length {len}");
        }
        // An intact entry moved under another name is foreign there.
        fs::write(path(&two), &good).unwrap();
        assert!(matches!(cache.read(&two), Err(CacheError::Foreign(_))));
        // A rewrite repairs it.
        cache.put(&one, b"payload bytes");
        assert_eq!(cache.get(&one).unwrap(), b"payload bytes");
    }

    #[test]
    fn a_shared_or_linked_directory_is_refused() {
        let temp = Temp::new("shared");
        let root = temp.0.join("open");
        fs::create_dir(&root).unwrap();
        for mode in [0o777, 0o770, 0o702] {
            fs::set_permissions(&root, fs::Permissions::from_mode(mode))
                .unwrap();
            assert!(
                matches!(Cache::at(&root), Err(CacheError::Unsafe { .. })),
                "{mode:o}"
            );
        }
        // Nothing was created under a refused root.
        assert!(files(&root).is_empty());
        // A file is not a root.
        fs::write(temp.0.join("file"), "").unwrap();
        assert!(Cache::at(&temp.0.join("file")).is_err());
        // A shared layout or build directory is refused too, and its
        // entries are never read or written.
        let cache = Cache::at(&temp.0.join("store")).unwrap();
        let name = name("script", 'e');
        cache.put(&name, b"x");
        let build = cache.root().join("v1").join(BUILD);
        fs::set_permissions(&build, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(cache.read(&name), Err(CacheError::Unsafe { .. })));
        cache.put(&name, b"y");
        fs::set_permissions(&build, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(cache.get(&name).unwrap(), b"x");
        let layout = cache.root().join("v1");
        fs::set_permissions(&layout, fs::Permissions::from_mode(0o757))
            .unwrap();
        assert!(Cache::at(cache.root()).is_err());
        fs::set_permissions(&layout, fs::Permissions::from_mode(0o700))
            .unwrap();
        // A build directory planted as a link is not followed.
        let elsewhere = temp.0.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o700))
            .unwrap();
        let linked = "fedcba9876543210";
        std::os::unix::fs::symlink(&elsewhere, layout.join(linked)).unwrap();
        let through = format!("{linked}/script-{}", "e".repeat(64));
        cache.put(&through, b"z");
        assert!(matches!(
            cache.read(&through),
            Err(CacheError::Unsafe { .. })
        ));
        assert!(files(&elsewhere).is_empty());
    }

    #[test]
    fn prune_removes_only_old_entries_of_its_own_names() {
        let temp = Temp::new("prune");
        let cache = Cache::at(&temp.0).unwrap();
        let (old, new) = (name("script", '1'), name("script", '2'));
        cache.put(&old, b"old");
        cache.put(&new, b"new");
        let build = cache.root().join("v1").join(BUILD);
        let entry = |name: &str| name.split_once('/').unwrap().1.to_owned();
        let stale = format!(".{}.1-0.tmp", entry(&old));
        for file in [stale.as_str(), "notes.txt"] {
            fs::write(build.join(file), "").unwrap();
        }
        // An old build directory holding only a foreign file stays.
        let other = cache.root().join("v1").join("ffffffffffffffff");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("keep"), "").unwrap();
        let month = SystemTime::now() - MAX_AGE - DAY;
        for file in [entry(&old).as_str(), stale.as_str(), "notes.txt"] {
            File::options()
                .write(true)
                .open(build.join(file))
                .unwrap()
                .set_modified(month)
                .unwrap();
        }
        // A fresh stamp: no prune.
        let cache = Cache::at(&temp.0).unwrap();
        assert!(cache.get(&old).is_some());
        // A day-old stamp: the old entry and temporary file go.
        File::options()
            .write(true)
            .open(cache.root().join("v1").join(STAMP))
            .unwrap()
            .set_modified(SystemTime::now() - DAY)
            .unwrap();
        let cache = Cache::at(&temp.0).unwrap();
        assert!(cache.get(&old).is_none());
        assert_eq!(cache.get(&new).unwrap(), b"new");
        assert_eq!(files(&build), ["notes.txt".to_owned(), entry(&new)]);
        assert_eq!(files(&other), ["keep"]);
        // An emptied build directory is removed.
        fs::remove_file(build.join(entry(&new))).unwrap();
        fs::remove_file(build.join("notes.txt")).unwrap();
        File::options()
            .write(true)
            .open(cache.root().join("v1").join(STAMP))
            .unwrap()
            .set_modified(SystemTime::now() - DAY)
            .unwrap();
        Cache::at(&temp.0).unwrap();
        assert!(!build.exists());
    }
}
