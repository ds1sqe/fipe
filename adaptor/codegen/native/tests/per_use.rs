//! Compiler-owned transport and VM prices with unused resource declarations.
use fipe::embed::{Outcome, Reply};
use fipe_native::codec::{Frame, Unit};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
};

mod common;

fn header(directory: &str, time: bool) -> Vec<(String, String)> {
    let mut host = fipe_native::host_declarations(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join(directory),
    )
    .unwrap();
    if time {
        host.extend(
            fipe::library::time::DECLARATIONS
                .iter()
                .map(|(name, source)| (name.to_string(), source.to_string())),
        );
    }
    host
}

fn vm(
    program: &fipe::check::Standalone,
    budget: Option<u64>,
) -> (String, u64, usize) {
    program.with_data_machine(budget, |_, machine| {
        let mut outcome = machine.start(None).unwrap();
        let mut calls = 0;
        let result = loop {
            match outcome {
                Outcome::Done(result) => break result,
                Outcome::Request(_) => {
                    calls += 1;
                    outcome = machine.reply(Reply::Value(Err("probe".into())));
                }
            }
        };
        (format!("{result:?}"), machine.charged(), calls)
    })
}

/// The drift fixtures whose host calls admission cannot follow: the
/// std host refuses them at startup, as `fipe run` does, and the pipe,
/// unadmitted, still runs them.
const INCOMPLETE: [&str; 2] = ["sequences", "sums"];

/// The refusal of an [`INCOMPLETE`] fixture on the std host, which
/// names the executable as `fipe run` names its entry.
fn not_admitted(executable: &Path) -> Vec<u8> {
    format!(
        "the run is not admitted for {}: admission cannot follow every \
         host call this code may make\n",
        executable.display()
    )
    .into_bytes()
}

/// The native executable's charge over the pipe, every call refused.
fn native(
    name: &str,
    unit: &Unit,
    program: &impl fipe_native::codec::NativeInput,
) -> (String, u64, usize) {
    let executable = common::executable(name, unit, program);
    let mut child = Command::new("sh")
        .args(["-c", "exec \"$0\" 3>&1 4<&0 1>&2 0</dev/null"])
        .arg(&executable)
        .env("FIPE_BUDGET", (u64::MAX / 4).to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut frames = child.stdout.take().unwrap();
    let mut replies = child.stdin.take().unwrap();
    let mut calls = 0;
    let out = loop {
        let mut length = [0; 8];
        if frames.read_exact(&mut length).is_err() {
            break (String::from("<no frame>"), 0, calls);
        }
        let mut payload =
            vec![0; usize::try_from(u64::from_le_bytes(length)).unwrap()];
        frames.read_exact(&mut payload).unwrap();
        match Frame::decode(&payload).unwrap() {
            Frame::Call { .. } => {
                calls += 1;
                let bytes =
                    fipe_native::codec::encode_reply(&Err("probe".into()))
                        .unwrap();
                replies
                    .write_all(&(bytes.len() as u64).to_le_bytes())
                    .unwrap();
                replies.write_all(&bytes).unwrap();
            }
            Frame::Done {
                result, charged, ..
            } => break (format!("{result:?}"), charged, calls),
        }
    };
    drop(replies);
    let status = child.wait().unwrap();
    // A run that sent no frame was refused at startup.
    assert!(matches!(
        (status.code(), out.0.as_str()),
        (Some(0 | 1), _) | (Some(2), "<no frame>")
    ));
    out
}

#[test]
fn drift_prices_survive_an_unused_time_header() {
    for (name, expected) in [
        ("closures", 412),
        ("conversions", 285),
        ("dispatch", 168),
        ("functions", 14),
        ("gates", 307),
        ("guards", 165),
        ("higher-order", 496),
        ("packs", 75),
        ("prelude", 120),
        ("returned-guards", 236),
        ("sequences", 32),
        ("sums", 57),
        ("witnesses", 513),
    ] {
        let main = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("tests/fixtures/drift/{name}.fipe")),
        )
        .unwrap();
        for dir in [
            "../../../adaptor/host/host/decl",
            "../../../tests/fixtures/host",
        ] {
            let (plain, _) =
                Unit::new_checked(&main, header(dir, false), vec![]).unwrap();
            let (unit, code) =
                Unit::new_checked(&main, header(dir, true), vec![]).unwrap();
            let baseline = vm(&plain.standalone().unwrap(), None);
            let measured = vm(&unit.standalone().unwrap(), Some(expected));
            assert_eq!(baseline, measured, "{name}");
            assert_eq!(measured.1, expected);
            // The pipe runs every fixture, INCOMPLETE ones too.
            assert_eq!(native(name, &unit, &code), measured);
            let short = unit.standalone().unwrap();
            let (fault, charged, _) = vm(&short, Some(expected - 1));
            assert!(fault.contains("Budget"), "{name}: {fault}");
            assert_eq!(charged, expected - 1);
        }
    }
}

#[test]
fn standalone_emitters_check_transport() {
    use fipe_native::{codec::NativeInput, lower};
    let host = vec![(
        "api".into(),
        "pub type resource Table\npub get: () -> Eq".into(),
    )];
    let (_, ordinary) = Unit::new_checked("1", host.clone(), vec![]).unwrap();
    assert!(ordinary.with_native_transport(lower::lower).is_ok());
    assert!(ordinary.with_native_transport(lower::listing).is_ok());
    assert!(ordinary
        .with_native_transport(|p| lower::object(p, b""))
        .is_ok());
    assert!(ordinary
        .with_native_transport(|p| fipe_llvm::module(p, b""))
        .is_ok());
    let source = "use api\napi.get ()";
    let (_, text) = &host[0];
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("api", text).unwrap();
    let code = fipe::check::Standalone::check(
        &fipe::parse::parse(fipe::lex::lex(source)).unwrap(),
        &declarations,
        &[],
        fipe::check::Options::default(),
        None,
    )
    .unwrap();
    let Err(expected) = Unit::new_checked(source, host, vec![]) else {
        panic!("a refused transport");
    };
    assert!(expected.contains(" at api bytes "), "{expected}");
    assert_eq!(code.with_native_transport(|_| ()).unwrap_err(), expected);
    assert_eq!(
        code.with_native_transport(lower::lower).unwrap_err(),
        expected
    );
    assert_eq!(
        code.with_native_transport(lower::listing).unwrap_err(),
        expected
    );
    assert_eq!(
        code.with_native_transport(|p| lower::object(p, b""))
            .unwrap_err(),
        expected
    );
    assert_eq!(
        code.with_native_transport(|p| fipe_llvm::module(p, b""))
            .unwrap_err(),
        expected
    );
}

/// The native executable under the std host, no pipe, within `budget`,
/// in an empty directory: its exit code, output and error output.
fn standalone(
    executable: &Path,
    budget: u64,
) -> (Option<i32>, Vec<u8>, Vec<u8>) {
    let out = Command::new(executable)
        .current_dir(common::scratch("empty"))
        .env("FIPE_BUDGET", budget.to_string())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (out.status.code(), out.stdout, out.stderr)
}

/// An unused function over `Instant` makes each drift program Carried:
/// it pays the VM's full resource price, natively too, under the std
/// host; the pipe refuses it before any frame. The prices include the
/// reply fit's lookup of each allocation of a reply.
#[test]
fn carried_drift_fixtures_pay_the_full_price_natively() {
    const UNUSED: &str = "f: time_types.Instant -> Integer = _ => 1\n";
    for (name, expected) in [
        ("closures", 1042),
        ("conversions", 324),
        ("dispatch", 281),
        ("functions", 231),
        ("gates", 363),
        ("guards", 206),
        ("higher-order", 851),
        ("packs", 453),
        ("prelude", 201),
        ("returned-guards", 255),
        ("sequences", 58),
        ("sums", 194),
        ("witnesses", 1365),
    ] {
        let plain = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("tests/fixtures/drift/{name}.fipe")),
        )
        .unwrap();
        let main = format!("{UNUSED}{plain}");
        for dir in [
            "../../../adaptor/host/host/decl",
            "../../../tests/fixtures/host",
        ] {
            let (unit, _) =
                Unit::new_checked(&main, header(dir, true), vec![]).unwrap();
            let code = unit.standalone().unwrap();
            assert_eq!(
                code.native_route(&[]),
                Ok(fipe::check::NativeRoute::Carried),
                "{name}"
            );
            assert_eq!(vm(&code, None).1, expected, "{name}");
            let (fault, short, _) = vm(&code, Some(expected - 1));
            assert!(fault.contains("Budget"), "{name}: {fault}");
            assert_eq!(short, expected - 1);
        }
        // The std host reads input for a last line that is a function.
        let tail = if name == "functions" { "0\n" } else { "" };
        let header = header("../../../adaptor/host/host/decl", true);
        let (unit, code) =
            Unit::new_checked(&format!("{main}{tail}"), header.clone(), vec![])
                .unwrap();
        let (ordinary, plain) =
            Unit::new_checked(&format!("{plain}{tail}"), header, vec![])
                .unwrap();
        let checked = unit.standalone().unwrap();
        // `functions` reads `./` and lists it, empty, on the std host.
        let replies = if name == "functions" {
            checked.inspect(|program| {
                let tables = program.tables.borrow();
                let prelude = fipe::value::Prelude::new(&tables);
                let read = prelude.ok(fipe::value::Value::text("./"));
                vec![read, fipe::value::Value::seq(Vec::new())]
            })
        } else {
            Vec::new()
        };
        let price = answered(&checked, None, replies);
        let executable = common::executable(name, &unit, &code);
        let unbounded = standalone(&executable, u64::MAX / 4);
        let plain_executable = common::executable(name, &ordinary, &plain);
        let baseline = standalone(&plain_executable, u64::MAX / 4);
        if INCOMPLETE.contains(&name) {
            // Refused at startup, before the budget or any output.
            let refused = (Some(2), Vec::new(), not_admitted(&executable));
            assert_eq!(unbounded, refused, "{name}");
            assert_eq!(standalone(&executable, 0), refused, "{name}");
            let refused =
                (Some(2), Vec::new(), not_admitted(&plain_executable));
            assert_eq!(baseline, refused, "{name}");
        } else {
            assert_eq!(standalone(&executable, price), unbounded, "{name}");
            assert_ne!(standalone(&executable, price - 1), unbounded, "{name}");
            assert_eq!(unbounded.0, baseline.0, "{name}");
            assert_eq!(unbounded.1, baseline.1, "{name}");
        }
        assert_eq!(
            native(name, &unit, &code),
            (String::from("<no frame>"), 0, 0),
            "{name}"
        );
    }
}

/// The VM's full charge for `program` under the std host's answers:
/// `input` applied to the last line, each host call answered in turn.
fn answered(
    program: &fipe::check::Standalone,
    input: Option<fipe::value::Value>,
    mut replies: Vec<fipe::value::Value>,
) -> u64 {
    program.with_machine(None, |_, machine| {
        let mut outcome = machine.start(input).unwrap();
        loop {
            match outcome {
                Outcome::Done(_) => break machine.charged(),
                Outcome::Request(_) => {
                    outcome =
                        machine.reply(Reply::Value(Ok(replies.remove(0))));
                }
            }
        }
    })
}

/// A Carried program's frozen reply and input expectations: the VM's
/// full price natively, for a data member's reply and the std input.
#[test]
fn carried_replies_and_input_pay_the_full_price_natively() {
    use fipe::value::Value;
    let header = header("../../../adaptor/host/host/decl", true);
    let replies = "use cli\nf: time_types.Instant -> Integer = _ => 1\n\
        (cli.args, cli.env \"FIPE_UNSET_PROBE\")\n";
    let input = "f: time_types.Instant -> Integer = _ => 1\n\
        t: String -> Integer = s => 1\nt\n";
    for (name, main) in [("replies", replies), ("input", input)] {
        let (unit, code) =
            Unit::new_checked(main, header.clone(), vec![]).unwrap();
        let checked = unit.standalone().unwrap();
        assert_eq!(
            checked.native_route(&[]),
            Ok(fipe::check::NativeRoute::Carried)
        );
        let price = checked.inspect(|program| {
            let tables = program.tables.borrow();
            let prelude = fipe::value::Prelude::new(&tables);
            if name == "replies" {
                vec![Value::seq(Vec::new()), prelude.nothing()]
            } else {
                Vec::new()
            }
        });
        let price = if name == "replies" {
            answered(&checked, None, price)
        } else {
            answered(&checked, Some(Value::text("abc")), price)
        };
        let executable = common::executable(name, &unit, &code);
        let run = |budget: u64| {
            let mut child = Command::new(&executable)
                .env("FIPE_BUDGET", budget.to_string())
                .env_remove("FIPE_UNSET_PROBE")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(b"abc").unwrap();
            let out = child.wait_with_output().unwrap();
            (out.status.code(), out.stdout, out.stderr)
        };
        let unbounded = run(u64::MAX / 4);
        assert_eq!(unbounded.0, Some(0), "{name}: {unbounded:?}");
        assert_eq!(run(price), unbounded, "{name}");
        assert_ne!(run(price - 1), unbounded, "{name}");
    }
}

/// Resource values the std host issues: an `Instant` held in a global,
/// a tuple, a sequence and a pack, fitted as a reply and passed back to
/// the host, at the VM's full price natively.
#[test]
fn issued_resources_run_natively_at_the_vm_price() {
    use fipe::value::{
        resource::{ResourceDomain, ResourceType},
        Value,
    };
    let header = header("../../../adaptor/host/host/decl", true);
    let global = "use time_effects\nstart = time_effects.monotonic_now ()\n\
        start | { Ok i => time_effects.elapsed i i, Err e => Err e }\n";
    let aliases = "use time_effects\npair = time_effects.monotonic_now () \
        | { Ok i => Ok (i, [i]), Err e => Err e }\n\
        pair | { Ok (i, j) => time_effects.elapsed i i, Err e => Err e }\n";
    // A pack of the Instant, unpacked by its tag: the VM's association,
    // validation and price (`Packed::pack_current`).
    let pack = "use time_effects\nuse time_types.[Instant]\n\
        d: Instant | Integer -> Integer = { Instant i => \
        time_effects.elapsed i i | { Ok _ => 0, Err _ => 2 }, \
        Integer n => n }\n\
        time_effects.monotonic_now () | { Ok i => d i, Err _ => 3 }\n";
    for (name, main) in
        [("global", global), ("aliases", aliases), ("pack", pack)]
    {
        let (unit, code) =
            Unit::new_checked(main, header.clone(), vec![]).unwrap();
        let checked = unit.standalone().unwrap();
        assert_eq!(
            checked.native_route(&[]),
            Ok(fipe::check::NativeRoute::Carried)
        );
        let packs = checked.inspect(|program| {
            program.bodies.iter().any(|body| {
                body.blocks.iter().any(|block| {
                    block.statements.iter().any(|statement| {
                        matches!(
                            statement,
                            fipe::mir::Statement::Assign(
                                _,
                                fipe::mir::Rvalue::Pack { .. }
                            )
                        )
                    })
                })
            })
        });
        assert_eq!(packs, name == "pack", "{name}");
        // The VM's price with the std host's answers: an Instant of the
        // registered type, as its clock issues one, then a zero Duration.
        let price = checked.with_machine(None, |program, machine| {
            let mut outcome = machine.start(None).unwrap();
            let mut calls = 0;
            loop {
                match outcome {
                    Outcome::Done(result) => {
                        assert!(result.is_ok(), "{name}: {result:?}");
                        break machine.charged();
                    }
                    Outcome::Request(_) => {
                        let tables = program.tables.borrow();
                        let prelude = fipe::value::Prelude::new(&tables);
                        let reply = if calls == 0 {
                            let ty = ResourceType::registered(
                                &tables,
                                "time_types",
                                "Instant",
                            )
                            .unwrap();
                            ResourceDomain::new()
                                .issue(&ty, std::rc::Rc::from(&b"t"[..]))
                        } else {
                            Value::Int(0)
                        };
                        drop(tables);
                        calls += 1;
                        outcome =
                            machine.reply(Reply::Value(Ok(prelude.ok(reply))));
                    }
                }
            }
        });
        let executable = common::executable(name, &unit, &code);
        let unbounded = standalone(&executable, u64::MAX / 4);
        assert_eq!(unbounded, (Some(0), b"0\n".to_vec(), Vec::new()), "{name}");
        assert_eq!(standalone(&executable, price), unbounded, "{name}");
        assert_ne!(standalone(&executable, price - 1), unbounded, "{name}");
        // The pipe's peer prices nothing: refused before any frame.
        assert_eq!(
            native(name, &unit, &code),
            (String::from("<no frame>"), 0, 0),
            "{name}"
        );
    }
}
