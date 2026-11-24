//! The compilation cache under the std host: a script loaded with
//! `load_checked_cached` and run by a `Host::with_cache` writes, leaves
//! and exits exactly as a cold run, needs exactly its fuel, and a warm
//! run stores nothing new.
use fipe::admission::Store;
use fipe_host::{
    cache::Cache, load_checked, load_checked_cached, CheckedScript, Host,
    Policy, SourceProfile,
};
use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime},
};

/// The 17 parity rows: directory under `Documentation`, name,
/// arguments, input file (`tests/parity.rs`).
const ROWS: &[(&str, &str, &[&str], Option<&str>)] = &[
    ("dogfood", "wc", &[], Some("input/poem.txt")),
    ("dogfood", "grep-log", &["ERROR"], Some("input/app.log")),
    ("dogfood", "du", &["input/tree"], None),
    ("dogfood", "csv-sum", &["units"], Some("input/sales.csv")),
    ("dogfood", "config-lint", &[], Some("input/app.conf")),
    ("dogfood", "dedupe", &[], Some("input/fruit.txt")),
    ("dogfood", "todos", &["input/src"], None),
    ("dogfood", "rename-plan", &["input/names"], None),
    ("dogfood", "rm-old", &["input/stale", "315360000"], None),
    ("dogfood", "calc", &[], Some("input/sums.txt")),
    ("examples", "01-files", &[], None),
    ("examples", "02-outcomes", &[], None),
    ("examples", "03-types", &[], None),
    ("examples", "04-text", &[], None),
    ("examples", "05-modules", &[], None),
    ("examples", "geometry", &[], None),
    ("examples", "hello", &[], None),
];

/// A fresh directory `name` under the test target's scratch directory.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("cache")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::canonicalize(dir).unwrap()
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// A fresh copy of a documentation directory, its stale files dated as
/// the parity test dates them.
fn fresh(group: &str, name: &str, route: &str) -> PathBuf {
    let dir = scratch(&format!("{name}-{route}"));
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../Documentation")
            .join(group),
        &dir,
    );
    if group == "dogfood" {
        let year = Duration::from_hours(365 * 24);
        let old = SystemTime::UNIX_EPOCH + 31 * year;
        let new = SystemTime::now() + 20 * year;
        for (file, time) in [
            ("old.log", old),
            ("cache/older.tmp", old),
            ("keep.txt", new),
            ("cache/newer.tmp", new),
        ] {
            fs::OpenOptions::new()
                .write(true)
                .open(dir.join("input/stale").join(file))
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
    }
    dir
}

/// Every file under `dir` by relative path, with its bytes.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, kept: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, kept);
            } else {
                let bytes = fs::read(&path).unwrap();
                kept.push((path.strip_prefix(root).unwrap().into(), bytes));
            }
        }
    }
    let mut kept = Vec::new();
    walk(dir, dir, &mut kept);
    kept.sort();
    kept
}

/// What a run wrote: stdout, stderr (a refusal's included), exit code
/// and the files it left.
type Ran = (Vec<u8>, Vec<u8>, u8, Vec<(PathBuf, Vec<u8>)>);

/// One parity row in a fresh directory, cold or through `cache`.
fn row(
    (group, name, args, input): (&str, &str, &[&str], Option<&str>),
    cache: Option<&Cache>,
) -> Ran {
    let route = if cache.is_some() { "cached" } else { "cold" };
    let dir = fresh(group, name, route);
    let path = dir.join(format!("{name}.fipe"));
    let script = cache
        .map_or_else(
            || load_checked(&path),
            |cache| load_checked_cached(&path, SourceProfile::Legacy, cache),
        )
        .unwrap();
    let host = Host::new(Policy::new(&dir, &[]).unwrap())
        .with_args(args.iter().map(|arg| String::from(*arg)).collect());
    let mut host = match cache {
        Some(cache) => host.with_cache(cache.clone()),
        None => host,
    };
    let input =
        input.map_or_else(Vec::new, |file| fs::read(dir.join(file)).unwrap());
    let (ran, exit) = host.run(&script, &mut &input[..], None);
    let (success, error) = match ran {
        Ok(observation) => (observation.success, observation.error),
        Err(refused) => (Vec::new(), refused.error),
    };
    (success, error, exit, files(&dir))
}

/// Each row cold, then through an empty store, then warm: the three
/// write the same bytes, leave the same files and exit alike, and the
/// warm run stores nothing.
#[test]
fn warm_equals_cold_on_the_parity_rows() {
    let rows: Vec<_> = ROWS.iter().copied().enumerate().collect();
    // Eight rows at a time; each has its own store and directories.
    thread::scope(|scope| {
        for chunk in rows.chunks(ROWS.len().div_ceil(8)) {
            scope.spawn(move || {
                for (at, (group, name, args, input)) in chunk.iter().copied() {
                    let row_of = (group, name, args, input);
                    let cold = row(row_of, None);
                    let store = scratch(&format!("store-{at}"));
                    let cache = Cache::at(&store).unwrap();
                    let filled = row(row_of, Some(&cache));
                    let entries = files(&store);
                    let kinds = entries
                        .iter()
                        .filter(|(path, _)| path.starts_with("v1/"))
                        .filter_map(|(path, _)| {
                            let file = path.file_name()?.to_str()?;
                            Some(file.split_once('-')?.0.to_owned())
                        })
                        .collect::<Vec<_>>();
                    let mut sorted = kinds.clone();
                    sorted.sort();
                    assert_eq!(
                        sorted,
                        ["context", "interface", "producer", "script"],
                        "{group}/{name}"
                    );
                    let warm = row(row_of, Some(&cache));
                    assert_eq!(files(&store), entries, "{group}/{name}");
                    assert_eq!(filled, cold, "{group}/{name} (filling)");
                    assert_eq!(warm, cold, "{group}/{name} (warm)");
                }
            });
        }
    });
}

/// A store that counts its puts.
struct Counted<'s>(&'s Cache, Cell<usize>);

impl Store for Counted<'_> {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        self.0.get(name)
    }
    fn put(&self, name: &str, bytes: &[u8]) {
        self.1.set(self.1.get() + 1);
        self.0.put(name, bytes);
    }
}

/// The least budget that runs `script` to exit 0, and the outcome one
/// below it.
fn least_fuel(script: &CheckedScript, host: &mut Host) -> (u64, Ran) {
    let mut run = |budget| {
        let (ran, exit) = host.run(script, &mut &[][..], Some(budget));
        let (success, error) = match ran {
            Ok(observation) => (observation.success, observation.error),
            Err(refused) => (Vec::new(), refused.error),
        };
        (success, error, exit, Vec::new())
    };
    let (mut low, mut high) = (0, 1u64 << 40);
    assert_eq!(run(high).2, 0);
    while low + 1 < high {
        let middle = low + (high - low) / 2;
        if run(middle).2 == 0 {
            high = middle;
        } else {
            low = middle;
        }
    }
    (high, run(low))
}

/// A hit is charged the cold totals: warm and cold need the same least
/// budget and fail alike one below it.
#[test]
fn warm_and_cold_need_the_same_fuel() {
    for name in ["hello", "03-types"] {
        let dir = fresh("examples", name, "fuel");
        let path = dir.join(format!("{name}.fipe"));
        let policy = || Policy::new(&dir, &[]).unwrap();
        let cold =
            least_fuel(&load_checked(&path).unwrap(), &mut Host::new(policy()));
        let cache = Cache::at(&scratch(&format!("fuel-{name}"))).unwrap();
        let filling = Counted(&cache, Cell::new(0));
        drop(load_checked_cached(&path, SourceProfile::Legacy, &filling));
        assert_eq!(filling.1.get(), 3, "{name}: producer, context, script");
        let warming = Counted(&cache, Cell::new(0));
        let warm = load_checked_cached(&path, SourceProfile::Legacy, &warming)
            .unwrap();
        assert_eq!(warming.1.get(), 0, "{name}: a hit puts nothing");
        let warm =
            least_fuel(&warm, &mut Host::new(policy()).with_cache(cache));
        assert_eq!(warm, cold, "{name}");
        assert!(cold.1 .2 != 0, "{name}: one below fails");
    }
}
