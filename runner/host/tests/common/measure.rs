//! Shared by the measuring tests (`measure_*.rs`): the row printer, the
//! clock, the guard against a debug build, an in-memory store and the
//! two scripts every row of a script uses.
//!
//! A row is one line, fields separated by a tab:
//! `measure<TAB>name<TAB>samples<TAB>median<TAB>least<TAB>most<TAB>unit`.
//! The three figures are per operation, in the unit named last.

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

/// The one-line script and the 3 KB script with one file module. The
/// text of `short` is the same as in the cache tests of `fipe-admit`
/// (`measure_warm.rs`); `big` is `Documentation/examples/03-types.fipe`
/// importing `geometry`, the file `geometry.fipe`, in both.
pub fn scripts() -> [Script; 2] {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Documentation/examples");
    let text = |name: &str| fs::read_to_string(examples.join(name)).unwrap();
    // The import sits after the module documentation, which must come first.
    let big =
        text("03-types.fipe").replacen("##\n\n", "##\n\nuse geometry\n\n", 1);
    [
        Script {
            label: "short",
            text: "[1, 2, 3] | map (n => n * 2) | fold 0 (a b => a + b)".into(),
            home: "root",
            files: vec![],
        },
        Script {
            label: "big",
            text: big,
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
/// or already in the unit when it is not a time.
pub fn print(name: &str, unit: &str, mut samples: Vec<f64>) {
    let scale = if unit == "ms" { 1e-3 } else { 1.0 };
    samples.sort_by(f64::total_cmp);
    let at = |index: usize| samples[index] * scale;
    println!(
        "measure\t{name}\t{}\t{:.3}\t{:.3}\t{:.3}\t{unit}",
        samples.len(),
        at(samples.len() / 2),
        at(0),
        at(samples.len() - 1),
    );
}

/// `samples` samples of one run of `work` each, after `setup` made its
/// input outside the clock.
pub fn row_with<S, T>(
    name: &str,
    unit: &str,
    samples: usize,
    mut setup: impl FnMut() -> S,
    mut work: impl FnMut(S) -> T,
) {
    let figures = (0..samples)
        .map(|_| {
            let input = setup();
            timed(|| work(input))
        })
        .collect();
    print(name, unit, figures);
}

/// `samples` samples, each the mean of `batch` runs of `work`.
pub fn row_batch<T>(
    name: &str,
    unit: &str,
    (samples, batch): (usize, usize),
    mut work: impl FnMut() -> T,
) {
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
