//! Compilation cache fixtures for encoding entries and observing stored checks.

extern crate std;
use super::{decode, encode, Base, Side};
use crate::admit::transfer::source::{Graph, Ref};
use crate::admit::{
    producer::{Code, Executable, Producer},
    Limits, ProducerLimits,
};
use crate::codec::{self, Codec, DecodeError, Reader, Writer};
use crate::{decl::Declarations, infer::catalog::CheckedDeclarations};
use alloc::{
    boxed::Box,
    rc::Rc,
    string::{String, ToString},
    vec,
    vec::Vec,
};

struct Entries {
    producer: Vec<u8>,
    context: Vec<u8>,
    script: Vec<u8>,
    side: Side,
}

// A cold check whose producer is encoded before it publishes, as the cache
// path encodes it: then the context over the producer, then the script.
fn entries(
    declarations: &Declarations,
    source: &str,
    home: &str,
    files: Vec<(String, String)>,
) -> Entries {
    let producer = Producer::new(
        declarations,
        None,
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let (producer_bytes, base) =
        encode(&producer, &Side::default(), None).unwrap();
    let report = Executable::script_owned(
        &producer,
        source,
        home,
        files,
        (declarations, None),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let warnings = report.warnings().to_vec();
    let executable = report.into_executable().unwrap();
    let code = Rc::clone(&executable.0);
    let (context, base) = encode(
        &code.catalog.checked_declarations,
        &Side::default(),
        Some(&base),
    )
    .unwrap();
    let side = Side {
        totals: code.charges,
        warnings,
        written: executable.1.as_deref().cloned(),
        ingress: executable.2,
        ..Side::default()
    };
    let (script, _) = encode(&code, &side, Some(&base)).unwrap();
    Entries {
        producer: producer_bytes,
        context,
        script,
        side,
    }
}

struct Decoded {
    producer: Rc<Producer>,
    context: Rc<CheckedDeclarations>,
    code: Rc<Code>,
    side: Side,
    base: Base,
}

fn decoded(entries: &Entries) -> Decoded {
    let (producer, _, base) =
        decode::<Rc<Producer>>(&entries.producer, None).unwrap();
    let (context, _, base) =
        decode::<Rc<CheckedDeclarations>>(&entries.context, Some(&base))
            .unwrap();
    let (code, side, base) =
        decode::<Rc<Code>>(&entries.script, Some(&base)).unwrap();
    Decoded {
        producer,
        context,
        code,
        side,
        base,
    }
}

// Sharing with the bases survives, and the decoded graph writes the same
// bytes again: every encoded field and every shared node came back.
fn assert_round_trip(entries: &Entries) {
    let decoded = decoded(entries);
    assert!(Rc::ptr_eq(&decoded.code.owner, &decoded.producer));
    assert!(Rc::ptr_eq(
        &decoded.code.catalog.checked_declarations,
        &decoded.context
    ));
    assert!(Rc::ptr_eq(
        &decoded.code.program.tables,
        &decoded.code.catalog.tables
    ));
    assert_eq!(decoded.side, entries.side);
    let (again, base) =
        encode(&decoded.producer, &Side::default(), None).unwrap();
    assert!(again == entries.producer, "producer bytes differ");
    let (again, base) =
        encode(&decoded.context, &Side::default(), Some(&base)).unwrap();
    assert!(again == entries.context, "context bytes differ");
    let (again, base) =
        encode(&decoded.code, &decoded.side, Some(&base)).unwrap();
    assert!(again == entries.script, "script bytes differ");
    assert_eq!(base.len(), decoded.base.len());
}

// Shard `(index, of)` decodes every `of`-th flip of the one sequence.
fn flips_shard(
    bytes: &[u8],
    count: usize,
    (index, of): (usize, usize),
    mut decode: impl FnMut(&[u8]),
) {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut copy = bytes.to_vec();
    for flip in 0..count {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        if flip % of != index {
            continue;
        }
        let at = usize::try_from(state % bytes.len() as u64).unwrap();
        let mask = u8::try_from((state >> 32) % 255 + 1).unwrap();
        copy[at] ^= mask;
        decode(&copy);
        copy[at] = bytes[at];
    }
}

// The store path. Entries are written by `check_script_cached` and
// `admit::check_cached` into an in-memory store that counts puts.

use super::{CheckedDeclarationsKey, Keys, Kind, Miss, Store};
use crate::admit::{CheckedReport, PrepareError, RunLimits};
use crate::codec::sha256;
use alloc::{collections::BTreeMap, format};
use core::cell::{Cell, RefCell};

#[derive(Default)]
struct Memory {
    entries: RefCell<BTreeMap<String, Vec<u8>>>,
    puts: Cell<usize>,
}
impl Store for Memory {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        self.entries.borrow().get(name).cloned()
    }
    fn put(&self, name: &str, bytes: &[u8]) {
        self.puts.set(self.puts.get() + 1);
        self.entries
            .borrow_mut()
            .insert(String::from(name), bytes.to_vec());
    }
}
impl Memory {
    fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        self.entries.borrow().clone()
    }
    fn edit(&self, name: &str, edit: impl FnOnce(&mut Vec<u8>)) {
        edit(self.entries.borrow_mut().get_mut(name).unwrap());
    }
}

/// A Host header with a resource type, so the VM prices a run fully
/// unless the script's ingress evidence selects ordinary pricing.
fn resource_declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module("io", "pub type resource File\npub read: () -> Integer")
        .unwrap();
    declarations
}

struct Script {
    name: &'static str,
    source: &'static str,
    files: Vec<(String, String)>,
}
fn scripts() -> Vec<Script> {
    vec![
        Script {
            name: "hello",
            source: "[1, 2, 3] | map (n => n * 2) | fold 0 (a b => a + b)",
            files: Vec::new(),
        },
        Script {
            name: "import",
            source: "use geo\ngeo.double 21",
            files: vec![(
                String::from("geo"),
                String::from("pub double: Integer -> Integer = n => n * 2"),
            )],
        },
        Script {
            name: "warnings",
            source: "g = x (y = 0) => x\ng (1, 2)",
            files: Vec::new(),
        },
    ]
}

fn check(
    declarations: &Declarations,
    script: &Script,
    limits: ProducerLimits,
    store: Option<&Memory>,
) -> Result<CheckedReport, PrepareError> {
    let options = crate::check::Options::default();
    let files = script.files.clone();
    match store {
        None => Executable::check_script(
            script.source,
            script.name,
            files,
            declarations,
            options,
            Limits::default(),
            limits,
        ),
        Some(store) => Executable::check_script_cached(
            script.source,
            script.name,
            files,
            declarations,
            options,
            Limits::default(),
            limits,
            store,
        ),
    }
}

fn keys(declarations: &Declarations, script: &Script) -> Keys {
    Keys::script(
        declarations,
        &script.files,
        script.source,
        script.name,
        crate::check::Options::default(),
        Limits::default(),
    )
}

// The gate verdict and outcome of a run of `executable` with `fuel`.
fn run(
    declarations: &Declarations,
    executable: &Executable,
    fuel: u64,
) -> Result<
    crate::embed::Outcome<Result<crate::value::Value, crate::vm::Fault>>,
    crate::admit::RunError,
> {
    let checked_declarations =
        CheckedDeclarations::check(declarations, &[], Limits::default())
            .unwrap();
    let offers: crate::admit::Offers<'static, (), crate::embed::Reply> =
        crate::admit::Offers::new(
            checked_declarations,
            Vec::new(),
            crate::admit::OfferLimits::default(),
        )
        .unwrap();
    crate::admit::CheckedMachine::new(Rc::new(offers), Some(fuel))
        .run(executable, RunLimits::default())
}

// Everything a caller can observe of a script check, its run included.
fn summary(
    declarations: &Declarations,
    result: &Result<CheckedReport, PrepareError>,
) -> String {
    let report = match result {
        Ok(report) => report,
        Err(error) => return format!("Err({error:?})"),
    };
    let executable = report.executable().map(|executable| {
        format!(
            "{:?}",
            (
                executable.source(),
                executable.preparation_charges(),
                &executable.1,
                executable.2,
                run(declarations, executable, 1_000_000),
            )
        )
    });
    format!(
        "{:?}",
        (
            report.source(),
            report.offset(),
            report.diagnostics(),
            report.warnings(),
            report.entries(),
            executable,
        )
    )
}

use super::build;

mod corruption;
mod encoding;
mod hits;
mod keys;
mod measure_warm;
mod measurement;
mod prepared;
mod scripts;
