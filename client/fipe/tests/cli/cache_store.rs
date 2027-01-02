//! Cache reuse, concurrent population and write protection for runs and builds.

use super::*;

/// `fipe ARGS...` in `dir` with this environment: `FIPE_CACHE_DIR` as
/// given (unset for `None`), `HOME` at `home` and no `XDG_CACHE_HOME`.
fn cached(
    dir: &Path,
    args: &[&str],
    cache: Option<&Path>,
    home: &Path,
) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fipe"));
    command
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env_remove("XDG_CACHE_HOME")
        .env_remove("FIPE_CACHE_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cache) = cache {
        command.env("FIPE_CACHE_DIR", cache);
    }
    command
}

/// Every file under `dir`: relative path, bytes and modification time.
fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut kept = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(at) = pending.pop() {
        for entry in fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                let bytes = fs::read(&path).unwrap();
                kept.push((
                    path.strip_prefix(dir).unwrap().into(),
                    bytes,
                    modified,
                ));
            }
        }
    }
    kept.sort();
    kept
}

/// The cache's entries: kind (`script`, ...) and path, sorted by kind.
fn entries(store: &Path) -> Vec<(String, PathBuf)> {
    let mut kinds: Vec<_> = tree(store)
        .into_iter()
        .filter_map(|(path, _, _)| {
            let file = path.file_name()?.to_str()?.to_owned();
            let (kind, _) = file.split_once('-')?;
            (path.starts_with("v1") && !file.starts_with('.'))
                .then(|| (kind.to_owned(), path.clone()))
        })
        .collect();
    kinds.sort();
    kinds
}

fn kinds(store: &Path) -> Vec<String> {
    entries(store).into_iter().map(|(kind, _)| kind).collect()
}

/// A `fipe run` caches the producer, context, script and checked
/// declarations. It reuses intact entries. Corruption, an empty
/// `FIPE_CACHE_DIR` and an unusable root all check cold
/// with the same output, exit status and restrictions on cache writes.
#[cfg(unix)]
#[test]
fn run_reuses_its_check_from_the_cache_and_falls_back_cold() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = scratch("cache-run");
    let home = dir.join("home");
    fs::create_dir(&home).unwrap();
    fs::write(dir.join("hello.fipe"), "1 + 2\n").unwrap();
    let store = dir.join("store");
    let three = ("3\n".to_owned(), String::new(), 0);
    let run = |cache: Option<&Path>, more: &[&str]| {
        let args = [&["run", "hello.fipe"][..], more].concat();
        shown(&cached(&dir, &args, cache, &home).output().unwrap())
    };
    assert_eq!(run(Some(&store), &[]), three);
    assert_eq!(
        kinds(&store),
        ["context", "interface", "producer", "script"]
    );
    let filled = tree(&store);
    // Warm: nothing is written, not even the same bytes again.
    assert_eq!(run(Some(&store), &[]), three);
    assert_eq!(tree(&store), filled);
    // A flipped byte misses; the cold check rewrites the entry whole.
    let (_, script) = entries(&store).pop().unwrap();
    let script = store.join(script);
    let good = fs::read(&script).unwrap();
    let mut flipped = good.clone();
    *flipped.last_mut().unwrap() ^= 1;
    fs::write(&script, &flipped).unwrap();
    assert_eq!(run(Some(&store), &[]), three);
    assert_eq!(fs::read(&script).unwrap(), good);
    // Disabled: nothing is written anywhere, the home included.
    assert_eq!(run(Some(Path::new("")), &[]), three);
    assert!(fs::read_dir(&home).unwrap().next().is_none());
    // A root another user could write into, or one that cannot be
    // written, is left untouched.
    for (name, mode) in [("open", 0o777), ("readonly", 0o500)] {
        let root = dir.join(name);
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(run(Some(&root), &[]), three, "{name}");
        assert!(fs::read_dir(&root).unwrap().next().is_none(), "{name}");
        let kept = fs::metadata(&root).unwrap().permissions().mode();
        assert_eq!(kept & 0o777, mode, "{name}");
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    // Unset, it is the home's `.cache/fipe`.
    assert_eq!(run(None, &[]), three);
    assert_eq!(
        kinds(&home.join(".cache/fipe")),
        ["context", "interface", "producer", "script"]
    );
    // Standard stores the same kinds.
    let standard = dir.join("standard");
    assert_eq!(run(Some(&standard), &["--host-profile", "standard"]), three);
    assert_eq!(
        kinds(&standard),
        ["context", "interface", "producer", "script"]
    );
}

/// Two runs racing on an empty cache both run correctly and leave one
/// intact entry of each kind, which a third run then reuses.
#[cfg(unix)]
#[test]
fn concurrent_runs_on_an_empty_cache_leave_valid_entries() {
    let dir = scratch("cache-concurrent");
    fs::write(dir.join("hello.fipe"), "1 + 2\n").unwrap();
    let store = dir.join("store");
    let start = || {
        cached(&dir, &["run", "hello.fipe"], Some(&store), &dir)
            .spawn()
            .unwrap()
    };
    let children = [start(), start()];
    for child in children {
        let ran = shown(&child.wait_with_output().unwrap());
        assert_eq!(ran, ("3\n".into(), String::new(), 0));
    }
    assert_eq!(
        kinds(&store),
        ["context", "interface", "producer", "script"]
    );
    let cache = cache::Cache::at(&store).unwrap();
    for (_, path) in entries(&store) {
        let name = path.strip_prefix("v1").unwrap().to_str().unwrap();
        assert!(cache.read(name).is_ok(), "{name}");
    }
    // No temporary file is left beside them.
    let files = tree(&store);
    assert_eq!(files.len(), 5, "four entries and the prune stamp");
    let ran = cached(&dir, &["run", "hello.fipe"], Some(&store), &dir)
        .output()
        .unwrap();
    assert_eq!(shown(&ran), ("3\n".into(), String::new(), 0));
    assert_eq!(tree(&store), files);
}

/// A script may not write into the cache, even inside a write root and
/// through a linked parent; with the cache disabled the same write lands.
#[cfg(unix)]
#[test]
fn a_run_cannot_write_into_the_cache() {
    let root = scratch("cache-deny");
    let (work, store) = (root.join("work"), root.join("store"));
    fs::create_dir(&work).unwrap();
    std::os::unix::fs::symlink("../store/v1", work.join("via")).unwrap();
    for (name, target) in [("direct", "../store/v1/x"), ("linked", "via/x")] {
        fs::write(
            work.join(format!("{name}.fipe")),
            format!("\"x\" | put {target}\n"),
        )
        .unwrap();
        let args =
            ["run", &format!("{name}.fipe"), "--allow-write", "../store"];
        let ran = cached(&work, &args, Some(&store), &root).output().unwrap();
        assert_eq!(
            shown(&ran),
            (
                String::new(),
                format!(
                    "fault in main at 1:7: error[RUN008] run.host: host: {target} is outside the \
                     write roots\n"
                ),
                1
            ),
            "{name}"
        );
        assert!(!store.join("v1/x").exists(), "{name}");
        let disabled = Path::new("");
        let ran = cached(&work, &args, Some(disabled), &root)
            .output()
            .unwrap();
        assert_eq!(shown(&ran), (String::new(), String::new(), 0), "{name}");
        assert_eq!(fs::read(store.join("v1/x")).unwrap(), b"x", "{name}");
        fs::remove_file(store.join("v1/x")).unwrap();
    }
}

/// `exe`'s output in `dir`, and the CPU seconds it took, as `sh`'s
/// `times` reports them on its last line.
fn timed(dir: &Path, exe: &Path) -> ((String, String, i32), f64) {
    let script = "\"$0\"; status=$?; times >&2; exit $status";
    let ran = Command::new("sh")
        .args(["-c", script])
        .arg(exe)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let (stdout, stderr, code) = shown(&ran);
    let (stderr, times) = stderr.trim_end().rsplit_once('\n').unwrap();
    let (stderr, _) = stderr.rsplit_once('\n').unwrap_or(("", stderr));
    let seconds = times
        .split_whitespace()
        .map(|time| {
            let (minutes, seconds) = time.split_once('m').unwrap();
            let seconds = seconds.trim_end_matches('s').parse::<f64>();
            minutes
                .parse::<f64>()
                .unwrap()
                .mul_add(60.0, seconds.unwrap())
        })
        .sum();
    let stderr = if stderr.is_empty() {
        String::new()
    } else {
        format!("{stderr}\n")
    };
    ((stdout, stderr, code), seconds)
}

/// An executable's startup reuses the check `fipe build` recorded in
/// it, so the CLI and the runtime archive share a build: an intact
/// executable takes a fraction of the CPU time of one whose producer
/// entry has a flipped byte, which checks cold, with the same output.
/// A loaded machine stretches single runs, so each side is the least of
/// three, and the factor asked is 2.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn a_native_start_reuses_the_entries_its_build_embedded() {
    let dir = scratch("native-embedded");
    fs::write(dir.join("hello.fipe"), "42\n").unwrap();
    fs::write(
        dir.join("p.fipe"),
        "use std.path\npath.parse \"a/b\" | { Ok p => path.components p, Err _ => [] }\n",
    )
    .unwrap();
    for (script, more, expected) in [
        ("hello.fipe", &[][..], "42\n"),
        (
            "p.fipe",
            &["--host-profile", "standard"][..],
            "[\"a\", \"b\"]\n",
        ),
    ] {
        let exe = built_with(&dir, script, more);
        let mut bytes = fs::read(&exe).unwrap();
        let label = b"/producer-";
        let at = bytes
            .windows(label.len())
            .position(|window| window == label)
            .unwrap();
        // Past the name's 64 hex digits, the entry's length and its header.
        bytes[at + label.len() + 64 + 8 + 10_000] ^= 0x40;
        let flipped = dir.join(format!("{script}.flipped"));
        fs::write(&flipped, &bytes).unwrap();
        fs::set_permissions(
            &flipped,
            fs::metadata(&exe).unwrap().permissions(),
        )
        .unwrap();
        let ok = (String::from(expected), String::new(), 0);
        let (mut hit, mut miss) = (f64::INFINITY, f64::INFINITY);
        for _ in 0..3 {
            let (intact, seconds) = timed(&dir, &exe);
            assert_eq!(intact, ok, "{script}");
            hit = hit.min(seconds);
            let (cold, seconds) = timed(&dir, &flipped);
            assert_eq!(cold, ok, "{script}");
            miss = miss.min(seconds);
        }
        assert!(hit * 2.0 < miss, "{script}: hit {hit} s, miss {miss} s");
    }
}
