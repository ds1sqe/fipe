extern crate std;
use super::{
    codec, decode, encode, Base, Codec, DecodeError, Reader, Side, Writer,
};
use crate::admission::transfer::source::{Graph, Ref};
use crate::admission::{
    producer::{Code, Executable, Producer},
    Interface, Limits, ProducerLimits,
};
use crate::decl::Declarations;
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
    let (context, base) =
        encode(&code.catalog.interface, &Side::default(), Some(&base)).unwrap();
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
    context: Rc<Interface>,
    code: Rc<Code>,
    side: Side,
    base: Base,
}

fn decoded(entries: &Entries) -> Decoded {
    let (producer, _, base) =
        decode::<Rc<Producer>>(&entries.producer, None).unwrap();
    let (context, _, base) =
        decode::<Rc<Interface>>(&entries.context, Some(&base)).unwrap();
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
        &decoded.code.catalog.interface,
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

fn small() -> (Declarations, &'static str, Vec<(String, String)>) {
    let mut declarations = Declarations::new();
    declarations
        .module("io", "pub echo: Integer -> Integer")
        .unwrap();
    let files = vec![(
        String::from("geo"),
        String::from("pub double: Integer -> Integer = n => n * 2"),
    )];
    let source = "use io\nuse geo\nf: Integer -> String = n => (geo.double n).show\nf (io.echo 21)";
    (declarations, source, files)
}

#[test]
fn entries_round_trip_over_their_bases() {
    let (declarations, source, files) = small();
    let first = entries(&declarations, source, "main", files.clone());
    assert_round_trip(&first);
    // A second cold build in this process writes identical bytes.
    let second = entries(&declarations, source, "main", files);
    assert_eq!(first.producer, second.producer);
    assert_eq!(first.context, second.context);
    assert_eq!(first.script, second.script);
}

// A tiny xorshift keeps the flip positions reproducible.
fn flips(bytes: &[u8], count: usize, decode: impl FnMut(&[u8])) {
    flips_shard(bytes, count, (0, 1), decode);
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

#[test]
fn corrupt_truncated_and_foreign_entries_refuse() {
    let (declarations, source, files) = small();
    let entries = entries(&declarations, source, "main", files);
    let (_, _, base) = decode::<Rc<Producer>>(&entries.producer, None).unwrap();
    let (_, _, base) =
        decode::<Rc<Interface>>(&entries.context, Some(&base)).unwrap();
    for end in 0..entries.script.len() {
        assert!(
            decode::<Rc<Code>>(&entries.script[..end], Some(&base)).is_err(),
            "prefix {end}"
        );
    }
    // The release measurement flips 10,000 bytes of each hello entry.
    let mut accepted = 0;
    flips(&entries.script, 2_000, |bytes| {
        if let Ok((code, ..)) = decode::<Rc<Code>>(bytes, Some(&base)) {
            accepted += 1;
            drop(code);
        }
    });
    assert!(accepted < 2_000);
    let mut foreign = entries.script.clone();
    foreign[0] ^= 2;
    assert_eq!(
        decode::<Rc<Code>>(&foreign, Some(&base)).err(),
        Some(DecodeError::Format)
    );
    assert_eq!(
        decode::<Rc<Code>>(&entries.script, None).err(),
        Some(DecodeError::Base)
    );
    let mut trailing = entries.script.clone();
    trailing.push(0);
    assert_eq!(
        decode::<Rc<Code>>(&trailing, Some(&base)).err(),
        Some(DecodeError::Trailing)
    );
    // The script's root is a Code node; read as a producer, the transfer
    // reconstruction refuses the kind.
    assert!(matches!(
        decode::<Rc<Producer>>(&entries.script, Some(&base)).err(),
        Some(DecodeError::Thaw(_))
    ));
}

#[test]
fn numbers_texts_and_nesting_are_canonical_and_bounded() {
    fn bytes(value: &impl Codec) -> Vec<u8> {
        let mut out = Writer::new();
        value.put(&mut out);
        out.finish().unwrap()
    }
    fn read<T: Codec>(bytes: &[u8]) -> codec::Result<T> {
        let mut input = Reader::new(bytes);
        let value = T::get(&mut input)?;
        if input.is_empty() {
            Ok(value)
        } else {
            Err(DecodeError::Trailing)
        }
    }
    for value in [0, 1, 127, 128, 300, u64::MAX] {
        assert_eq!(read::<u64>(&bytes(&value)), Ok(value));
    }
    for value in [0, -1, 1, i64::MIN, i64::MAX] {
        assert_eq!(read::<i64>(&bytes(&value)), Ok(value));
    }
    // A padded zero group, an eleventh group and a two in a bool.
    assert_eq!(read::<u64>(&[0x80, 0x00]), Err(DecodeError::Malformed));
    assert_eq!(read::<u64>(&[0xff; 10]), Err(DecodeError::Malformed));
    assert_eq!(read::<u64>(&[0x80]), Err(DecodeError::Truncated));
    assert_eq!(read::<bool>(&[2]), Err(DecodeError::Malformed));
    assert_eq!(
        read::<u32>(&bytes(&(1_u64 << 32))),
        Err(DecodeError::Malformed)
    );
    // A repeated text is one index byte after its first spelling.
    let texts = vec![String::from("Integer"), String::from("Integer")];
    let encoded = bytes(&texts);
    assert_eq!(encoded.len(), 1 + 2 + 7 + 1);
    assert_eq!(read::<Vec<String>>(&encoded), Ok(texts));
    assert_eq!(read::<String>(&[2]), Err(DecodeError::Malformed));
    assert_eq!(read::<String>(&[0, 1, 0xff]), Err(DecodeError::Malformed));
    // A length longer than the input is refused before any allocation.
    assert_eq!(
        read::<Vec<u8>>(&bytes(&u64::MAX)),
        Err(DecodeError::Truncated)
    );
    let magnitude =
        crate::token::Magnitude::parse("18446744073709551616", 10).unwrap();
    assert_eq!(read(&bytes(&magnitude)), Ok(magnitude));
    assert_eq!(
        read::<crate::token::Magnitude>(&bytes(&vec![1_u64, 0])),
        Err(DecodeError::Malformed)
    );
    // Nesting past the bound neither encodes nor decodes, on any stack.
    let mut deep = crate::types::Type::Unit;
    for _ in 0..1000 {
        deep = crate::types::Type::Not(Box::new(deep));
    }
    let mut out = Writer::new();
    deep.put(&mut out);
    assert!(out.finish().is_none());
    drop(crate::types::SourceTypes(vec![deep]));
    let not =
        bytes(&crate::types::Type::Not(Box::new(crate::types::Type::Unit)))[0];
    assert_eq!(
        read::<crate::types::Type>(&vec![not; 100_000]),
        Err(DecodeError::Depth)
    );
    let side = Side {
        totals: crate::admission::Charges {
            nodes: 1,
            edges: 2,
            members: 3,
            work: 4,
        },
        warnings: vec![crate::typed::Warning {
            span: crate::token::Span { start: 5, end: 6 },
            style: crate::ast::CallStyle::Parenthesized,
        }],
        written: Some(vec![7]),
        ingress: Some(crate::compile::resources::Assessment {
            ingress: crate::compile::resources::Ingress::Data,
            namespace: 9,
            span: crate::token::Span { start: 10, end: 11 },
        }),
        next_generation: 8,
    };
    assert_eq!(read::<Side>(&bytes(&side)), Ok(side));
    assert_eq!(
        "x".to_string(),
        read::<String>(&bytes(&"x".to_string())).unwrap()
    );
}

fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}
fn time<T>(runs: usize, mut run: impl FnMut() -> T) -> f64 {
    median(
        (0..runs)
            .map(|_| {
                let start = std::time::Instant::now();
                let value = run();
                let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                drop(value);
                elapsed
            })
            .collect(),
    )
}

// The design's U1 gates, measured in release only:
// `cargo test --release --lib -- --ignored --nocapture admission::cache`.
#[test]
#[ignore = "release measurement of the cache gates"]
#[expect(
    clippy::too_many_lines,
    reason = "one measurement walks every parity row, then the fuzz suite"
)]
fn measure_entries_against_the_gates() {
    use std::{format, fs, path::Path, println, time::Instant};
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = |path: &Path| fs::read_to_string(path).unwrap();
    let mut declarations = Declarations::new();
    for name in ["commands", "fs", "sys", "cli", "text"] {
        let source = text(&root.join(format!("tools/host/decl/{name}.fipe")));
        if name == "commands" {
            declarations.commands(&source).unwrap();
        } else {
            declarations.module(name, &source).unwrap();
        }
    }
    let mut digest = 0xcbf2_9ce4_8422_2325_u64;
    let mut hash = |bytes: &[u8]| {
        for byte in bytes {
            digest = (digest ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
        }
    };
    let interface = Rc::new(
        Interface::check(&declarations, &[], Limits::default()).unwrap(),
    );
    let (std_bytes, _) = encode(&interface, &Side::default(), None).unwrap();
    hash(&std_bytes);
    let std_ms = time(9, || decode::<Rc<Interface>>(&std_bytes, None).unwrap());
    println!(
        "std interface: {} bytes, decode {std_ms:.2} ms",
        std_bytes.len()
    );
    let mut rows = Vec::new();
    for (group, name) in [
        ("dogfood", "wc"),
        ("dogfood", "grep-log"),
        ("dogfood", "du"),
        ("dogfood", "csv-sum"),
        ("dogfood", "config-lint"),
        ("dogfood", "dedupe"),
        ("dogfood", "todos"),
        ("dogfood", "rename-plan"),
        ("dogfood", "rm-old"),
        ("dogfood", "calc"),
        ("examples", "01-files"),
        ("examples", "02-outcomes"),
        ("examples", "03-types"),
        ("examples", "04-text"),
        ("examples", "05-modules"),
        ("examples", "geometry"),
        ("examples", "hello"),
        ("usejson", "usejson"),
    ] {
        let (source, files) = if group == "usejson" {
            (
                String::from("use json\nlimits = json.ParseLimits { input_bytes: 1000, depth: 64, nodes: 1000, work: 100000 }\nout = json.EncodeLimits { output_bytes: 100000, depth: 64, nodes: 1000, work: 100000 }\njson.parse limits \"[1, 2, {\\\"a\\\": true}]\" | { Ok v => json.stringify out v | { Ok s => s, Err _ => \"encode failed\" }, Err _ => \"parse failed\" }"),
                vec![(
                    String::from("json"),
                    text(&root.join("library/std/codec/json.fipe")),
                )],
            )
        } else {
            let directory = root.join("Documentation").join(group);
            let source = text(&directory.join(format!("{name}.fipe")));
            let files = source
                .lines()
                .filter_map(|line| line.strip_prefix("use "))
                .filter_map(|names| names.split(['.', ' ']).next())
                .map(|stem| (stem, directory.join(format!("{stem}.fipe"))))
                .filter(|(_, path)| path.exists())
                .map(|(stem, path)| (String::from(stem), text(&path)))
                .collect();
            (source, files)
        };
        let entries = entries(&declarations, &source, name, files);
        assert_round_trip(&entries);
        for bytes in [&entries.producer, &entries.context, &entries.script] {
            hash(bytes);
        }
        let producer_ms = time(9, || {
            decode::<Rc<Producer>>(&entries.producer, None).unwrap()
        });
        // The byte layer alone, before the transfer reconstruction.
        let producer_bytes_ms = time(9, || {
            Graph::<Ref<Producer>>::decode::<Side>(&entries.producer, 0)
                .unwrap()
        });
        let (_, _, base) =
            decode::<Rc<Producer>>(&entries.producer, None).unwrap();
        let context_ms = time(9, || {
            decode::<Rc<Interface>>(&entries.context, Some(&base)).unwrap()
        });
        let context_bytes_ms = time(9, || {
            Graph::<Ref<Interface>>::decode::<Side>(
                &entries.context,
                base.len(),
            )
            .unwrap()
        });
        let (_, _, base) =
            decode::<Rc<Interface>>(&entries.context, Some(&base)).unwrap();
        let script_ms = time(9, || {
            decode::<Rc<Code>>(&entries.script, Some(&base)).unwrap()
        });
        println!(
            "{group}/{name}: producer {} B {producer_ms:.2} ms (bytes {producer_bytes_ms:.2}), context {} B {context_ms:.2} ms (bytes {context_bytes_ms:.2}), script {} B {script_ms:.2} ms",
            entries.producer.len(),
            entries.context.len(),
            entries.script.len(),
        );
        rows.push((name, entries));
    }
    println!("digest {digest:016x}");
    // Every truncation prefix of hello's script, strided prefixes of the
    // other entries, and 10,000 seeded flips of each entry of hello.
    let start = Instant::now();
    let (_, hello) = rows.iter().find(|(name, _)| *name == "hello").unwrap();
    let mut prefixes = 0_usize;
    for (name, entries) in &rows {
        let (_, _, producer) =
            decode::<Rc<Producer>>(&entries.producer, None).unwrap();
        let (_, _, base) =
            decode::<Rc<Interface>>(&entries.context, Some(&producer)).unwrap();
        let step = if *name == "hello" { 1 } else { 97 };
        for end in (0..entries.script.len()).step_by(step) {
            prefixes += 1;
            assert!(decode::<Rc<Code>>(&entries.script[..end], Some(&base))
                .is_err());
        }
        if *name == "hello" {
            let step = hello.producer.len() / 1000;
            for end in (0..hello.producer.len()).step_by(step) {
                prefixes += 1;
                assert!(decode::<Rc<Producer>>(&hello.producer[..end], None)
                    .is_err());
            }
            let step = hello.context.len() / 1000;
            for end in (0..hello.context.len()).step_by(step) {
                prefixes += 1;
                assert!(decode::<Rc<Interface>>(
                    &hello.context[..end],
                    Some(&producer)
                )
                .is_err());
            }
        }
    }
    println!(
        "truncation prefixes refused: {prefixes} in {:.1} s",
        start.elapsed().as_secs_f64()
    );
    let start = Instant::now();
    let shards = 8;
    let accepted = std::thread::scope(|scope| {
        #[expect(
            clippy::needless_collect,
            reason = "every shard starts before the first join"
        )]
        let workers: Vec<_> = (0..shards)
            .map(|shard| {
                let (producer, context, script) =
                    (&hello.producer, &hello.context, &hello.script);
                scope.spawn(move || {
                    let mut accepted = [0_usize; 3];
                    let (_, _, producer_base) =
                        decode::<Rc<Producer>>(producer, None).unwrap();
                    let (_, _, context_base) =
                        decode::<Rc<Interface>>(context, Some(&producer_base))
                            .unwrap();
                    flips_shard(producer, 10_000, (shard, shards), |bytes| {
                        accepted[0] += usize::from(
                            decode::<Rc<Producer>>(bytes, None).is_ok(),
                        );
                    });
                    flips_shard(context, 10_000, (shard, shards), |bytes| {
                        accepted[1] += usize::from(
                            decode::<Rc<Interface>>(
                                bytes,
                                Some(&producer_base),
                            )
                            .is_ok(),
                        );
                    });
                    flips_shard(script, 10_000, (shard, shards), |bytes| {
                        accepted[2] += usize::from(
                            decode::<Rc<Code>>(bytes, Some(&context_base))
                                .is_ok(),
                        );
                    });
                    accepted
                })
            })
            .collect();
        workers.into_iter().fold([0_usize; 3], |mut total, worker| {
            for (sum, part) in total.iter_mut().zip(worker.join().unwrap()) {
                *sum += part;
            }
            total
        })
    });
    println!(
        "flips accepted (producer, context, script): {accepted:?} in {:.1} s",
        start.elapsed().as_secs_f64()
    );
}

// The store path. Entries are written by `check_script_cached` and
// `Interface::check_cached` into an in-memory store that counts puts.

use super::{sha256, InterfaceKey, Keys, Kind, Miss, Store};
use crate::admission::{CheckedReport, PrepareError, RunLimits};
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

#[test]
fn sha256_matches_the_standard_vectors() {
    let hex = |bytes: &[u8]| {
        let mut digest = sha256::Sha256::new();
        // Uneven pieces cross the block boundary.
        for piece in bytes.chunks(37) {
            digest.update(piece);
        }
        String::from_utf8(sha256::hex(&digest.finish()).to_vec()).unwrap()
    };
    assert_eq!(
        hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    assert_eq!(
        hex(&vec![b'a'; 1_000_000]),
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
    );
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
    crate::admission::RunError,
> {
    let interface =
        Interface::check(declarations, &[], Limits::default()).unwrap();
    let profile: crate::admission::Profile<'static, (), crate::embed::Reply> =
        crate::admission::Profile::new(
            interface,
            Vec::new(),
            crate::admission::ProfileLimits::default(),
        )
        .unwrap();
    crate::admission::CheckedMachine::new(Rc::new(profile), Some(fuel))
        .run(executable, RunLimits::default())
}

// The least fuel with which the run finishes with a value.
fn fuel(declarations: &Declarations, executable: &Executable) -> u64 {
    let done = |fuel| {
        matches!(
            run(declarations, executable, fuel),
            Ok(crate::embed::Outcome::Done(Ok(_)))
        )
    };
    let (mut low, mut high) = (0, 1_000_000);
    assert!(done(high));
    while low < high {
        let middle = low + (high - low) / 2;
        if done(middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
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

fn set(limits: &mut ProducerLimits, counter: usize, value: u64) {
    let value_size = usize::try_from(value).unwrap();
    match counter {
        0 => limits.nodes = value_size,
        1 => limits.edges = value_size,
        2 => limits.members = value_size,
        _ => limits.work = value,
    }
}
fn counters(charges: crate::admission::Charges) -> [u64; 4] {
    [
        charges.nodes as u64,
        charges.edges as u64,
        charges.members as u64,
        charges.work,
    ]
}

#[test]
fn hit_equals_cold_and_misfit_falls_back() {
    let declarations = resource_declarations();
    for script in scripts() {
        let name = script.name;
        let plain =
            check(&declarations, &script, ProducerLimits::default(), None);
        let expected = summary(&declarations, &plain);
        let plain = plain.unwrap().into_executable().unwrap();
        let store = Memory::default();
        let cold = check(
            &declarations,
            &script,
            ProducerLimits::default(),
            Some(&store),
        );
        assert_eq!(summary(&declarations, &cold), expected, "{name} cold");
        assert_eq!(store.puts.get(), 3, "{name}: three entries");
        let hit = check(
            &declarations,
            &script,
            ProducerLimits::default(),
            Some(&store),
        );
        assert_eq!(store.puts.get(), 3, "{name}: a hit puts nothing");
        assert_eq!(summary(&declarations, &hit), expected, "{name} hit");
        let hit = hit.unwrap().into_executable().unwrap();
        // The hit is a real decode, not a fallback with equal results.
        let decoded = keys(&declarations, &script).load(&store).unwrap();
        let producer = counters(decoded.producer_totals);
        Executable::cached(decoded, script.source, ProducerLimits::default())
            .unwrap();
        assert_eq!(hit.2, plain.2, "{name} ingress");
        assert_eq!(
            fuel(&declarations, &hit),
            fuel(&declarations, &plain),
            "{name} fuel"
        );
        if name == "hello" {
            // Without its ingress evidence the hit would cost more fuel.
            assert_eq!(
                plain.2.map(|proof| proof.ingress),
                Some(crate::compile::resources::Ingress::Ordinary)
            );
            let bare =
                Executable(Rc::clone(&hit.0), hit.1.clone(), None, hit.3);
            assert!(fuel(&declarations, &bare) > fuel(&declarations, &plain));
        }
        if name != "hello" {
            continue;
        }
        // Each producer limit at either phase's total admits the hit; one
        // less makes the cold check refuse, and the hit is dropped for it.
        let script_totals = counters(plain.preparation_charges());
        for counter in 0..4 {
            for total in [producer[counter], script_totals[counter]] {
                for limit in [Some(total), total.checked_sub(1)] {
                    let Some(limit) = limit else { continue };
                    let mut limits = ProducerLimits::default();
                    set(&mut limits, counter, limit);
                    let fits =
                        limit >= producer[counter].max(script_totals[counter]);
                    let expected = summary(
                        &declarations,
                        &check(&declarations, &script, limits, None),
                    );
                    let direct = keys(&declarations, &script)
                        .load(&store)
                        .and_then(|decoded| {
                            Executable::cached(decoded, script.source, limits)
                        });
                    assert_eq!(
                        direct.err(),
                        (!fits).then_some(Miss::Misfit),
                        "{name} counter {counter} limit {limit}"
                    );
                    let got =
                        check(&declarations, &script, limits, Some(&store));
                    assert_eq!(
                        summary(&declarations, &got),
                        expected,
                        "{name} counter {counter} limit {limit}"
                    );
                    assert_eq!(got.is_ok(), fits);
                }
            }
        }
    }
}

/// An edit of a stored entry, given the length of its header.
type Corrupt = fn(&mut Vec<u8>, usize);
/// The inputs of a script check's keys.
type Input<'a> = (
    &'a Declarations,
    Vec<(String, String)>,
    &'a str,
    &'a str,
    crate::check::Options,
    Limits,
);
type Change = fn(&mut Input<'_>);

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one walk over every way an entry can be wrong"
)]
fn corrupt_stale_and_swapped_entries_check_cold() {
    let declarations = resource_declarations();
    let [hello, _, warnings] = <[Script; 3]>::try_from(scripts()).ok().unwrap();
    let limits = ProducerLimits::default();
    let expected =
        summary(&declarations, &check(&declarations, &hello, limits, None));
    let store = Memory::default();
    check(&declarations, &hello, limits, Some(&store)).unwrap();
    let good = store.snapshot();
    let keys = keys(&declarations, &hello);
    let names = [Kind::Producer, Kind::Context, Kind::Script]
        .map(|kind| keys.name(kind));
    // Header: magic 8, format 8, kind 1, build 32, key 32, base count 1,
    // then 8 per base, payload length 8 and payload checksum 8.
    let header = |bases: usize| 82 + 8 * bases + 16;
    let corruptions: [(&str, Corrupt, Miss); 10] = [
        ("empty", |bytes, _| bytes.clear(), Miss::Header),
        ("cut header", |bytes, _| bytes.truncate(40), Miss::Header),
        ("magic", |bytes, _| bytes[0] ^= 1, Miss::Header),
        ("format", |bytes, _| bytes[8] ^= 1, Miss::Format),
        ("kind", |bytes, _| bytes[16] ^= 7, Miss::Kind),
        ("build", |bytes, _| bytes[17] ^= 1, Miss::Build),
        ("key", |bytes, _| bytes[49] ^= 1, Miss::Key),
        (
            "cut payload",
            |bytes, h| bytes.truncate(h + 3),
            Miss::Length,
        ),
        ("oversized", |bytes, _| bytes.push(0), Miss::Length),
        ("payload", |bytes, h| bytes[h + 5] ^= 0x40, Miss::Checksum),
    ];
    let mut cases: Vec<(String, usize, Corrupt, Miss)> = Vec::new();
    for (entry, _) in names.iter().enumerate() {
        for (label, edit, miss) in corruptions.clone() {
            cases.push((String::from(label), entry, edit, miss));
        }
        if entry > 0 {
            // The last base checksum: the entry was encoded over another
            // producer or context entry than the one it is read over.
            cases.push((
                String::from("base"),
                entry,
                |bytes, h| bytes[h - 17] ^= 1,
                Miss::Base,
            ));
        }
    }
    for (label, entry, edit, miss) in cases {
        let case = format!("{label} in {}", names[entry]);
        store.edit(&names[entry], |bytes| edit(bytes, header(entry)));
        assert_eq!(keys.load(&store).err(), Some(miss), "{case}");
        let got = check(&declarations, &hello, limits, Some(&store));
        assert_eq!(summary(&declarations, &got), expected, "{case}");
        // The cold check put every entry back, byte for byte.
        assert!(store.snapshot() == good, "{case}: entries rewritten");
    }
    // A missing entry, and the other script's entries under hello's names.
    store.entries.borrow_mut().remove(&names[1]);
    assert_eq!(keys.load(&store).err(), Some(Miss::Absent));
    check(&declarations, &warnings, limits, Some(&store)).unwrap();
    let other = super::Keys::script(
        &declarations,
        &warnings.files,
        warnings.source,
        warnings.name,
        crate::check::Options::default(),
        Limits::default(),
    );
    let swapped = store.get(&other.name(Kind::Script)).unwrap();
    store.put(&names[1], &good[&names[1]]);
    store.put(&names[2], &swapped);
    assert_eq!(keys.load(&store).err(), Some(Miss::Key));
    let context = good[&names[1]].clone();
    store.put(&names[2], &context);
    assert_eq!(keys.load(&store).err(), Some(Miss::Kind));
    assert_eq!(
        summary(
            &declarations,
            &check(&declarations, &hello, limits, Some(&store))
        ),
        expected
    );
    assert!(store.snapshot()[&names[2]] == good[&names[2]], "rewritten");

    // Stale: every input the cold check reads is in some key, and only in
    // the keys of the entries that depend on it.
    let name_of = |input: &Input<'_>| {
        let keys = super::Keys::script(
            input.0, &input.1, input.2, input.3, input.4, input.5,
        );
        [Kind::Producer, Kind::Context, Kind::Script]
            .map(|kind| keys.name(kind))
    };
    let mut documented = Declarations::new();
    documented
        .module(
            "io",
            "pub type resource File\n## Reads.\npub read: () -> Integer",
        )
        .unwrap();
    let base: Input<'_> = (
        &declarations,
        vec![
            (String::from("a"), String::from("pub x = 1")),
            (String::from("b"), String::from("pub y = 2")),
        ],
        hello.source,
        hello.name,
        crate::check::Options::default(),
        Limits::default(),
    );
    let reference = name_of(&base);
    let context = [false, true, true];
    let script = [false, false, true];
    let all = [true; 3];
    let variants: [(&str, Change, [bool; 3]); 13] = [
        ("no files", |input| input.1.clear(), context),
        ("file order", |input| input.1.swap(0, 1), context),
        ("stem", |input| input.1[0].0 = String::from("c"), context),
        ("file text", |input| input.1[0].1.push(' '), context),
        ("source", |input| input.2 = "1", script),
        ("home", |input| input.3 = "other", script),
        ("strict", |input| input.4.strict = true, script),
        ("budget", |input| input.4.compile_budget = 7, script),
        ("modules", |input| input.5.modules -= 1, all),
        ("members", |input| input.5.members -= 1, all),
        ("nodes", |input| input.5.nodes -= 1, all),
        ("work", |input| input.5.work -= 1, all),
        ("declarations", |_| {}, all),
    ];
    let mut seen = alloc::collections::BTreeSet::new();
    for (label, change, changed) in variants {
        let mut input = base.clone();
        change(&mut input);
        if label == "declarations" {
            input.0 = &documented;
        }
        let names = name_of(&input);
        for kind in 0..3 {
            assert_eq!(
                names[kind] != reference[kind],
                changed[kind],
                "{label}: entry {kind}"
            );
        }
        assert!(seen.insert(names[2].clone()), "{label}");
    }
    let build = sha256::hex(&super::build());
    assert!(names
        .iter()
        .all(|name| name.as_bytes()[..16] == build[..16]));
    let producer = String::from_utf8(sha256::hex(&keys.producer).to_vec());
    assert!(names[0].ends_with(&producer.unwrap()));
}

#[test]
fn foreign_producer_and_catalog_states_are_refused() {
    let declarations = resource_declarations();
    let [hello, ..] = <[Script; 3]>::try_from(scripts()).ok().unwrap();
    let limits = ProducerLimits::default();
    let keys = keys(&declarations, &hello);
    let cold = |owner: &Rc<Producer>| {
        Executable::script_owned(
            owner,
            hello.source,
            hello.name,
            Vec::new(),
            (&declarations, None),
            crate::check::Options::default(),
            Limits::default(),
            limits,
        )
        .unwrap()
        .into_executable()
        .unwrap()
    };
    let side = |executable: &Executable, next_generation| Side {
        totals: executable.0.charges,
        written: executable.1.as_deref().cloned(),
        ingress: executable.2,
        next_generation,
        ..Side::default()
    };
    // A script whose stored next generation does not cover its catalog.
    let store = Memory::default();
    let owner =
        Producer::new(&declarations, None, Limits::default(), limits).unwrap();
    let producing = keys
        .put_producer(&store, &owner, crate::admission::Charges::default())
        .unwrap();
    let executable = cold(&owner);
    keys.put_script(&store, &producing, &executable.0, &side(&executable, 1));
    let decoded = keys.load(&store).unwrap();
    assert_eq!(
        Executable::cached(decoded, hello.source, limits).err(),
        Some(Miss::Catalog)
    );
    // A producer encoded after the script published into it: its entry
    // holds the catalog, so the hit cannot own it as a cold publish does.
    let store = Memory::default();
    check(&declarations, &hello, limits, Some(&store)).unwrap();
    let next_generation = keys.load(&store).unwrap().side.next_generation;
    let owner =
        Producer::new(&declarations, None, Limits::default(), limits).unwrap();
    let executable = cold(&owner);
    let producing = keys
        .put_producer(&store, &owner, crate::admission::Charges::default())
        .unwrap();
    keys.put_script(
        &store,
        &producing,
        &executable.0,
        &side(&executable, next_generation),
    );
    let decoded = keys.load(&store).unwrap();
    assert_eq!(
        Executable::cached(decoded, hello.source, limits).err(),
        Some(Miss::Shared)
    );
    // Staging: a diagnosed script stores only its producer, and a refused
    // producer stores nothing.
    let store = Memory::default();
    let typo = Script {
        name: "typo",
        source: "1 + \"x\"",
        files: Vec::new(),
    };
    let report = check(&declarations, &typo, limits, Some(&store)).unwrap();
    assert!(!report.diagnostics().is_empty());
    assert_eq!(store.puts.get(), 1);
    let store = Memory::default();
    let tight = ProducerLimits { work: 1, ..limits };
    assert!(check(&declarations, &hello, tight, Some(&store)).is_err());
    assert_eq!(store.puts.get(), 0);
}

#[test]
fn interface_entries_hit_and_refuse_corruption() {
    let declarations = resource_declarations();
    let files = vec![(
        String::from("geo"),
        crate::parse::parse(crate::lex::lex("pub double: Integer -> Integer"))
            .unwrap(),
    )];
    let plain =
        Interface::check(&declarations, &files, Limits::default()).unwrap();
    let store = Memory::default();
    let check = || {
        Interface::check_cached(
            &declarations,
            &files,
            Limits::default(),
            &store,
        )
        .unwrap()
    };
    // Compared in the narrowed form an entry keeps: the decoded interface
    // drops documentation and comments that nothing checked reads.
    let narrowed = |interface: Interface| {
        encode(&Rc::new(interface), &Side::default(), None)
            .unwrap()
            .0
    };
    let expected = narrowed(plain);
    let cold = check();
    assert_eq!(store.puts.get(), 1);
    let hit = check();
    assert_eq!(store.puts.get(), 1, "a hit puts nothing");
    assert_eq!(hit.members().len(), cold.members().len());
    assert!(narrowed(cold) == expected, "cold differs");
    assert!(narrowed(hit) == expected, "hit differs");
    let key = InterfaceKey::new(&declarations, &files, Limits::default());
    let good = store.snapshot();
    store.edit(&key.name(), |bytes| {
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
    });
    assert_eq!(key.load(&store).err(), Some(Miss::Checksum));
    assert!(narrowed(check()) == expected, "fallback differs");
    assert!(store.snapshot() == good, "entry rewritten");
    // Another file tree, documentation included, is another entry.
    let documented = vec![(
        String::from("geo"),
        crate::parse::parse(crate::lex::lex(
            "## Doubles.\npub double: Integer -> Integer",
        ))
        .unwrap(),
    )];
    assert_ne!(
        InterfaceKey::new(&declarations, &documented, Limits::default()).name(),
        key.name()
    );
}

#[test]
fn bound_scripts_hit_as_prepared_checks_do_and_key_their_library() {
    use crate::library;
    let declarations = Declarations::new();
    let source = "use std.path\nuse helper\n\
        path.parse helper.text | { Ok p => path.components p, Err _ => [] }";
    let files =
        vec![(String::from("helper"), String::from("pub text = \"a/b\""))];
    let roots = ["std"];
    let (options, limits) =
        (crate::check::Options::default(), ProducerLimits::default());
    let all = library::Limits {
        modules: library::SOURCES.len(),
        source_bytes: usize::MAX,
    };
    let prepared = library::prepare_bound(
        library::SOURCES,
        &roots,
        &declarations,
        all,
        &[],
    )
    .unwrap();
    let plain = Executable::check_prepared_script(
        source,
        "main",
        files.clone(),
        &prepared,
        options,
        Limits::default(),
        limits,
    );
    let expected = summary(&declarations, &plain);
    assert!(plain.unwrap().executable().is_some());
    let bound = |files: Vec<(String, String)>, roots: &[&str], store| {
        Executable::check_bound_script_cached(
            source,
            "main",
            files,
            library::SOURCES,
            roots,
            &[],
            &declarations,
            options,
            Limits::default(),
            limits,
            store,
        )
    };
    let store = Memory::default();
    let cold = bound(files.clone(), &roots, &store);
    assert_eq!(summary(&declarations, &cold), expected, "cold");
    assert_eq!(store.puts.get(), 3, "three entries");
    let hit = bound(files.clone(), &roots, &store);
    assert_eq!(store.puts.get(), 3, "a hit puts nothing");
    assert_eq!(summary(&declarations, &hit), expected, "hit");
    // A library that does not prepare, and a file named as a library
    // source, are refused as `check_prepared_script` refuses the file.
    let refused = Some(PrepareError::InvalidSource {
        site: crate::token::Span::default(),
    });
    let store = Memory::default();
    assert_eq!(bound(files, &["missing"], &store).err(), refused);
    let stem = vec![(String::from("std.path"), String::from("pub x = 1"))];
    assert_eq!(bound(stem, &roots, &store).err(), refused);
    assert_eq!(store.puts.get(), 0);
}

/// Every library input is in the context and script keys only; a bound
/// key shares its producer, never its context, with an unbound one.
#[test]
fn bound_keys_take_every_library_input() {
    use crate::library::{self, Binding, Source};
    let declarations = Declarations::new();
    let source = "use std.path\n1";
    let files = vec![(String::from("helper"), String::from("pub x = 1"))];
    let roots = ["std"];
    let options = crate::check::Options::default();
    let names =
        |sources: &[Source<'_>], roots: &[&str], rows: &[Binding<'_>]| {
            let keys = Keys::bound(
                &declarations,
                (sources, roots, rows),
                &files,
                source,
                "main",
                options,
                Limits::default(),
            );
            [Kind::Producer, Kind::Context, Kind::Script]
                .map(|kind| keys.name(kind))
        };
    let reference = names(library::SOURCES, &roots, &[]);
    let unbound = Keys::script(
        &declarations,
        &files,
        source,
        "main",
        options,
        Limits::default(),
    );
    assert_eq!(unbound.name(Kind::Producer), reference[0]);
    assert_ne!(unbound.name(Kind::Context), reference[1]);
    let edited = format!("{} ", library::SOURCES[1].text);
    let mut text = library::SOURCES.to_vec();
    text[1].text = &edited;
    let mut dependency = library::SOURCES.to_vec();
    dependency[0].dependencies = &["std.path"];
    let mut order = library::SOURCES.to_vec();
    order.swap(1, 2);
    let row = [Binding {
        owner: "std",
        local: "p",
        target: "std.path",
    }];
    for (label, changed) in [
        ("text", names(&text, &roots, &[])),
        ("dependencies", names(&dependency, &roots, &[])),
        ("order", names(&order, &roots, &[])),
        ("roots", names(library::SOURCES, &["std.path"], &[])),
        ("bindings", names(library::SOURCES, &roots, &row)),
    ] {
        assert_eq!(changed[0], reference[0], "{label}: producer");
        assert_ne!(changed[1], reference[1], "{label}: context");
        assert_ne!(changed[2], reference[2], "{label}: script");
    }
}

#[cfg(feature = "checkpoint")]
#[test]
fn a_bounded_reader_charges_every_decoded_text_before_copying_it() {
    use crate::admission::{Locator, TransferBound, TransferError};
    let texts = vec![String::from("abc"); 3];
    let mut out = Writer::new();
    texts.put(&mut out);
    let bytes = out.finish().unwrap();
    // One new text, then two references to it: nine decoded bytes.
    assert_eq!(bytes, [3, 0, 3, b'a', b'b', b'c', 1, 1]);
    let read = |text| {
        let mut input = Reader::bounded(&bytes, text);
        Vec::<String>::get(&mut input).map(|texts| (texts, input.text_left()))
    };
    assert_eq!(read(9), Ok((texts.clone(), Some(0))));
    assert_eq!(read(10), Ok((texts.clone(), Some(1))));
    for text in [8, 3, 0] {
        assert_eq!(
            read(text),
            Err(DecodeError::Thaw(TransferError::LimitExceeded {
                bound: TransferBound::Payload,
                at: Locator::default(),
            }))
        );
    }
    // The cache's reader stays unbounded.
    let mut input = Reader::new(&bytes);
    assert_eq!(Vec::<String>::get(&mut input), Ok(texts));
}
