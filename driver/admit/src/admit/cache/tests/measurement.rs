//! Release measurements of cache size, timings and corruption detection.

use super::*;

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
// The design's U1 gates, measured in release only: `cargo test
// --release -p fipe-admit --lib -- --ignored --nocapture admit::cache`.
#[test]
#[ignore = "release measurement of the cache gates"]
#[expect(
    clippy::too_many_lines,
    reason = "one measurement walks every parity row, then the fuzz suite"
)]
fn measure_entries_against_the_gates() {
    use std::{format, fs, path::Path, println, time::Instant};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = |path: &Path| fs::read_to_string(path).unwrap();
    let mut declarations = Declarations::new();
    for name in ["commands", "fs", "sys", "cli", "text"] {
        let path = format!("adaptor/host/host/decl/{name}.fipe");
        let source = text(&root.join(path));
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
    let checked_declarations = Rc::new(
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap(),
    );
    let (std_bytes, _) =
        encode(&checked_declarations, &Side::default(), None).unwrap();
    hash(&std_bytes);
    let std_ms = time(9, || {
        decode::<Rc<CheckedDeclarations>>(&std_bytes, None).unwrap()
    });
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
                [
                    ("json", "json"),
                    ("std_codec_json_types", "json/types"),
                    ("std_codec_json_scan", "json/scan"),
                    ("json.parser", "json/parser"),
                    ("json.encoder", "json/encoder"),
                    ("json.numbers", "json/numbers"),
                ]
                .into_iter()
                .map(|(stem, file)| {
                    let path = format!("driver/library/library/std/codec/{file}.fipe");
                    (String::from(stem), text(&root.join(path)))
                })
                .collect(),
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
            decode::<Rc<CheckedDeclarations>>(&entries.context, Some(&base))
                .unwrap()
        });
        let context_bytes_ms = time(9, || {
            Graph::<Ref<CheckedDeclarations>>::decode::<Side>(
                &entries.context,
                base.len(),
            )
            .unwrap()
        });
        let (_, _, base) =
            decode::<Rc<CheckedDeclarations>>(&entries.context, Some(&base))
                .unwrap();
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
        let (_, _, base) = decode::<Rc<CheckedDeclarations>>(
            &entries.context,
            Some(&producer),
        )
        .unwrap();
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
                assert!(decode::<Rc<CheckedDeclarations>>(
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
                        decode::<Rc<CheckedDeclarations>>(
                            context,
                            Some(&producer_base),
                        )
                        .unwrap();
                    flips_shard(producer, 10_000, (shard, shards), |bytes| {
                        accepted[0] += usize::from(
                            decode::<Rc<Producer>>(bytes, None).is_ok(),
                        );
                    });
                    flips_shard(context, 10_000, (shard, shards), |bytes| {
                        accepted[1] += usize::from(
                            decode::<Rc<CheckedDeclarations>>(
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
