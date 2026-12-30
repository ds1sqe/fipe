use super::*;
use std::{os::unix::fs::PermissionsExt, sync::Arc, thread};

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
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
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
fn cache_errors_label_each_directory_and_entry_check() {
    let temp = Temp::new("entries");
    let cache = Cache::at(&temp.0).unwrap();
    let key = name("script", 'a');
    let check = |name: &str, entry: &Entry| {
        let error = cache.read(name).unwrap_err();
        assert_eq!(error.entry(), entry);
        assert_eq!(error.kind(), entry.kind);
        let message = error.to_string();
        assert!(
            message.contains(&format!(": {}: ", entry.label())),
            "{message}"
        );
        assert_eq!(message.matches("error[").count(), 1);
        assert!(cache.get(name).is_none());
    };
    check("x", &hst::CACHE_NAME);
    let named = cache.read("one two\nthree").unwrap_err();
    assert_eq!(named.to_string(), "one two\\nthree: error[HST011] host.cache.name: not a cache entry name");
    assert!(
        matches!(named, CacheError::Name(name) if name == "one two\nthree")
    );
    check(&key, &hst::CACHE_IO);
    cache.put(&key, b"stored");
    let path = cache.root().join(LAYOUT).join(&key);
    let stored = fs::read(&path).unwrap();
    let header = MAGIC.len() + key.len() + 1;
    for (size, entry) in [
        (header - 1, &hst::CACHE_HEADER),
        (header, &hst::CACHE_CHECKSUM),
        (header + 7, &hst::CACHE_CHECKSUM),
        (stored.len() - 1, &hst::CACHE_CHECKSUM),
    ] {
        fs::write(&path, &stored[..size]).unwrap();
        check(&key, entry);
    }
    fs::write(&path, &stored).unwrap();
    let build = path.parent().unwrap();
    fs::set_permissions(build, fs::Permissions::from_mode(0o720)).unwrap();
    check(&key, &hst::CACHE_DIRECTORY);
    fs::set_permissions(build, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(cache.read(&key).unwrap(), b"stored");
}

#[test]
fn cache_errors_keep_the_path_of_each_store() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let temp = Temp::new("paths");
    let key = name("script", 'a');
    let mut stores = Vec::new();
    for (bytes, shown) in [
        (&b"room\xfe"[..], r"room\xfe"),
        ("room�".as_bytes(), "room�"),
        (br"room\xfe", r"room\\xfe"),
    ] {
        let root = temp.0.join(OsStr::from_bytes(bytes));
        let cache = match Cache::at(&root) {
            // macOS refuses a name that is not UTF-8 (os error 92).
            Err(CacheError::Io { error, .. })
                if cfg!(target_os = "macos")
                    && std::str::from_utf8(bytes).is_err()
                    && error.raw_os_error() == Some(92) =>
            {
                eprintln!("skipped: no directory {shown}: {error}");
                continue;
            }
            opened => opened.unwrap(),
        };
        assert_eq!(cache.root(), root.canonicalize().unwrap());
        let directory = cache.root().join(LAYOUT).join(BUILD);
        let path = cache.root().join(LAYOUT).join(&key);
        let named = |entry: &Entry, suffix: &str| {
            let error = cache.read(&key).unwrap_err();
            assert_eq!(error.entry(), entry);
            let message = error.to_string();
            let expected =
                format!("{shown}/{LAYOUT}/{suffix}: {}:", entry.label());
            assert!(message.contains(&expected), "{message}");
            assert_eq!(message.lines().count(), 1);
            error
        };
        assert!(matches!(
            named(&hst::CACHE_IO, BUILD),
            CacheError::Io { path, error }
                if path == directory && error.kind() == io::ErrorKind::NotFound
        ));
        cache.put(&key, bytes);
        let contents = fs::read(&path).unwrap();
        fs::write(&path, []).unwrap();
        assert!(matches!(
            named(&hst::CACHE_HEADER, &key),
            CacheError::Foreign(file) if file == path
        ));
        fs::write(&path, &contents[..contents.len() - 1]).unwrap();
        assert!(matches!(
            named(&hst::CACHE_CHECKSUM, &key),
            CacheError::Corrupt(file) if file == path
        ));
        fs::write(&path, &contents).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o720))
            .unwrap();
        assert!(matches!(
            named(&hst::CACHE_DIRECTORY, BUILD),
            CacheError::Unsafe { path, .. } if path == directory
        ));
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .unwrap();
        stores.push((cache, bytes));
    }
    for (cache, bytes) in stores {
        assert_eq!(cache.read(&key).unwrap(), bytes);
        let error = cache.read(r"item\n").unwrap_err();
        assert_eq!(
            error.to_string(),
            r"item\n: error[HST011] host.cache.name: not a cache entry name"
        );
    }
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
    for len in [0, 4, header, header + 7, good.len() - 1] {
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
        fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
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
    fs::set_permissions(&layout, fs::Permissions::from_mode(0o757)).unwrap();
    assert!(Cache::at(cache.root()).is_err());
    fs::set_permissions(&layout, fs::Permissions::from_mode(0o700)).unwrap();
    // A build directory planted as a link is not followed.
    let elsewhere = temp.0.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o700)).unwrap();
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
