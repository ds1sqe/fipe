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
