//! Shared by the measuring tests (`measure_*.rs`): the row printer, the
//! clock, the guard against a debug build, an in-memory store and the
//! two scripts every row of a script uses.
//!
//! A row is one line, fields separated by a tab:
//! `measure<TAB>name<TAB>samples<TAB>median<TAB>least<TAB>most<TAB>unit<TAB>first`.
//! The four figures are per operation, in the unit; `first` is the first
//! timed sample, before sorting, so a cost of the first run is seen.
//! Every timed loop makes one untimed pass first, so `first` is not the
//! first run of the work in the process.

use fipe_admit::admit::Store;
use std::{
    cell::RefCell, collections::BTreeMap, fs, hint::black_box, path::Path,
    time::Instant,
};

/// The text of a script, its home and its file modules by stem.
pub struct Script {
    pub label: &'static str,
    pub text: String,
    pub home: &'static str,
    pub files: Vec<(String, String)>,
}

/// The two scripts of the in-process rows, the same in the cache tests of
/// `fipe-admit` (`measure_warm.rs`). `short` is the text of
/// `Documentation/examples/hello.fipe`, the script of the `cli.*/hello`
/// rows. `types-module` is NOT the `03-types` of the `cli.*/03-types`
/// rows: it is that text with one added line `use geometry` and the file
/// module `geometry.fipe` beside it, so no row of it adds to a `cli` row.
pub fn scripts() -> [Script; 2] {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Documentation/examples");
    let text = |name: &str| fs::read_to_string(examples.join(name)).unwrap();
    // The import sits after the module documentation, which must come first.
    let types_module =
        text("03-types.fipe").replacen("##\n\n", "##\n\nuse geometry\n\n", 1);
    [
        Script {
            label: "short",
            text: text("hello.fipe"),
            home: "root",
            files: vec![],
        },
        Script {
            label: "types-module",
            text: types_module,
            home: "root",
            files: vec![("geometry".into(), text("geometry.fipe"))],
        },
    ]
}

/// Stop at once in a debug build: only release figures are recorded.
pub fn release_only() {
    let release = !cfg!(debug_assertions);
    assert!(
        release,
        "the measuring tests record release figures only: use --release"
    );
}

/// Microseconds from the start of `work` to its result. The result goes
/// through `black_box` and is dropped after the clock is read.
pub fn timed<T>(work: impl FnOnce() -> T) -> f64 {
    let start = Instant::now();
    let value = black_box(work());
    let microseconds = start.elapsed().as_secs_f64() * 1e6;
    drop(value);
    microseconds
}

/// Print a row from `samples` given in microseconds (unit `us` or `ms`),
/// or already in the unit when it is not a time, in the order taken.
pub fn print(name: &str, unit: &str, samples: Vec<f64>) {
    let scale = if unit == "ms" { 1e-3 } else { 1.0 };
    let first = samples[0] * scale;
    let mut sorted = samples;
    sorted.sort_by(f64::total_cmp);
    let at = |index: usize| sorted[index] * scale;
    println!(
        "measure\t{name}\t{}\t{:.3}\t{:.3}\t{:.3}\t{unit}\t{first:.3}",
        sorted.len(),
        at(sorted.len() / 2),
        at(0),
        at(sorted.len() - 1),
    );
}

/// One untimed pass, then `samples` samples of one run of `work` each,
/// after `setup` made its input outside the clock.
pub fn row_with<S, T>(
    name: &str,
    unit: &str,
    samples: usize,
    mut setup: impl FnMut() -> S,
    mut work: impl FnMut(S) -> T,
) {
    drop(work(setup()));
    let figures = (0..samples)
        .map(|_| {
            let input = setup();
            timed(|| work(input))
        })
        .collect();
    print(name, unit, figures);
}

/// One untimed pass, then `samples` samples, each the mean of `batch`
/// runs of `work`.
pub fn row_batch<T>(
    name: &str,
    unit: &str,
    (samples, batch): (usize, usize),
    mut work: impl FnMut() -> T,
) {
    black_box(work());
    let figures = (0..samples)
        .map(|_| {
            timed(|| {
                for _ in 0..batch {
                    black_box(work());
                }
            }) / f64::from(u32::try_from(batch).unwrap())
        })
        .collect();
    print(name, unit, figures);
}

/// One untimed pass, then `samples` samples, each the mean of `batch`
/// runs of `work`, for work too short for one clock reading. The inputs
/// of a batch are made before its clock starts, and the results of a
/// batch are dropped after it; the work of one run is inside.
pub fn row_each<S, T>(
    name: &str,
    unit: &str,
    (samples, batch): (usize, usize),
    mut setup: impl FnMut() -> S,
    mut work: impl FnMut(S) -> T,
) {
    drop(work(setup()));
    let figures = (0..samples)
        .map(|_| {
            let inputs: Vec<S> = (0..batch).map(|_| setup()).collect();
            timed(|| inputs.into_iter().map(&mut work).collect::<Vec<T>>())
                / f64::from(u32::try_from(batch).unwrap())
        })
        .collect();
    print(name, unit, figures);
}

/// A store in memory, as the cache tests use.
#[derive(Default)]
pub struct Memory(RefCell<BTreeMap<String, Vec<u8>>>);

impl Store for Memory {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        self.0.borrow().get(name).cloned()
    }
    fn put(&self, name: &str, bytes: &[u8]) {
        self.0.borrow_mut().insert(name.into(), bytes.to_vec());
    }
}
