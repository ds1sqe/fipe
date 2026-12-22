//! Release timings of the two parts of a warm start that live inside the
//! cache: computing the key of a script, and decoding its entries.
//!
//! Run by `scripts/measure.sh`, or by hand in release:
//! `cargo test --release -p fipe-admit --lib -- --ignored --nocapture
//! admit::cache::tests::measure_warm`. Each row is one line
//! `measure<TAB>name<TAB>samples<TAB>median<TAB>least<TAB>most<TAB>unit<TAB>first`
//! (`first` is the first timed sample, before sorting; one untimed pass
//! precedes every row).
//!
//! The declarations are the std host's legacy declarations (the files of
//! `adaptor/host/host/decl` and the time texts), the ones `fipe run` uses
//! by default. The two scripts are `short` (the text of
//! `Documentation/examples/hello.fipe`) and `types-module` (the text of
//! `03-types.fipe`, 3 KB, with an added `use geometry` line and the file
//! module `geometry.fipe`; not the `03-types` of the `cli` rows); the same
//! texts as in `runner/host/tests/measure_start.rs`.
//!
//! Inside each timed region: only the named call. Outside: building the
//! declarations, the cold check that fills the store, copying the
//! inputs, and dropping the result.

use super::*;
use std::{format, fs, hint::black_box, path::Path, println, time::Instant};

const SAMPLES: usize = 21;

/// One timed call: microseconds from the start of `work` to its result;
/// the result is dropped after the clock is read.
fn timed<T>(work: impl FnOnce() -> T) -> f64 {
    let start = Instant::now();
    let value = black_box(work());
    let microseconds = start.elapsed().as_secs_f64() * 1e6;
    drop(value);
    microseconds
}

/// One untimed pass, then `work` `SAMPLES` times; print the row.
fn row<T>(name: &str, unit: &str, work: impl Fn() -> T) {
    black_box(work());
    let samples: Vec<f64> = (0..SAMPLES).map(|_| timed(&work)).collect();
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

fn host_declarations() -> Declarations {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut declarations = Declarations::new();
    for name in ["commands", "fs", "sys", "cli", "text"] {
        let path = root.join(format!("adaptor/host/host/decl/{name}.fipe"));
        let text = fs::read_to_string(path).unwrap();
        if name == "commands" {
            declarations.commands(&text).unwrap();
        } else {
            declarations.module(name, &text).unwrap();
        }
    }
    for (name, text) in fipe_host_contract::declarations::time::DECLARATIONS {
        declarations.module(name, text).unwrap();
    }
    declarations
}

/// The script's text, its home and its file modules.
type Script = (String, &'static str, Vec<(String, String)>);

fn scripts() -> [(&'static str, Script); 2] {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Documentation/examples");
    let text = |name: &str| fs::read_to_string(examples.join(name)).unwrap();
    // The file module is named after the module documentation of the text.
    let types_module =
        text("03-types.fipe").replacen("##\n\n", "##\n\nuse geometry\n\n", 1);
    [
        ("short", (text("hello.fipe"), "root", Vec::new())),
        (
            "types-module",
            (
                types_module,
                "root",
                vec![(String::from("geometry"), text("geometry.fipe"))],
            ),
        ),
    ]
}

#[test]
#[ignore = "release timings of the key and the entry decode of a warm start"]
fn measure_warm_parts() {
    let release = !cfg!(debug_assertions);
    assert!(
        release,
        "the measuring tests record release figures only: use --release"
    );
    let declarations = host_declarations();
    let limits = Limits::default();
    for (label, (source, home, files)) in scripts() {
        let options = crate::check::Options::default();
        // The key: the digest of the declarations, the files, the source
        // and the options. Inside: `Keys::script`. Outside: nothing.
        row(&format!("warm.key/{label}"), "ms", || {
            Keys::script(
                black_box(&declarations),
                black_box(&files),
                black_box(&source),
                home,
                options,
                limits,
            )
        });

        // The three entries as a cold check stores them, without the
        // header: the payloads that `decode` reads. Inside each row: the
        // decode of one payload over the base of the entries before it,
        // the checked transfer back into nodes included. Outside: the
        // header check, the store read, and the bases.
        let made = entries(&declarations, &source, home, files.clone());
        let (_, _, producer_base) =
            decode::<Rc<Producer>>(&made.producer, None).unwrap();
        let (_, _, context_base) = decode::<Rc<CheckedDeclarations>>(
            &made.context,
            Some(&producer_base),
        )
        .unwrap();
        row(&format!("warm.decode-producer/{label}"), "ms", || {
            decode::<Rc<Producer>>(black_box(&made.producer), None).unwrap()
        });
        row(&format!("warm.decode-context/{label}"), "ms", || {
            decode::<Rc<CheckedDeclarations>>(
                black_box(&made.context),
                Some(&producer_base),
            )
            .unwrap()
        });
        row(&format!("warm.decode-script/{label}"), "ms", || {
            decode::<Rc<Code>>(black_box(&made.script), Some(&context_base))
                .unwrap()
        });

        // The whole read of the three entries from the store: the store
        // get (a copy of the bytes), the header and checksum of each
        // entry, and the three decodes. The difference to the sum of the
        // rows above is the header, checksum and copy.
        let store = Memory::default();
        let cold = Executable::check_script_cached(
            &source,
            home,
            files.clone(),
            &declarations,
            options,
            limits,
            ProducerLimits::default(),
            &store,
        )
        .unwrap();
        assert!(cold.diagnostics().is_empty());
        let keys =
            Keys::script(&declarations, &files, &source, home, options, limits);
        row(&format!("warm.load-entries/{label}"), "ms", || {
            let loaded: Result<_, Miss> = keys.load(black_box(&store));
            loaded.unwrap()
        });
    }
}
