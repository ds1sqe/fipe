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
    program: &fipe::vm::Standalone,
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

/// The native executable's charge over the pipe, every call refused.
fn native(
    name: &str,
    unit: &Unit,
    program: &fipe::vm::Standalone,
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
    assert!(matches!(status.code(), Some(0 | 1)));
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
        for dir in ["../host/decl", "../../tests/fixtures/host"] {
            let (_, plain) =
                Unit::new_checked(&main, header(dir, false), vec![]).unwrap();
            let (unit, timed) =
                Unit::new_checked(&main, header(dir, true), vec![]).unwrap();
            let baseline = vm(&plain, None);
            let measured = vm(&timed, Some(expected));
            assert_eq!(baseline, measured, "{name}");
            assert_eq!(measured.1, expected);
            assert_eq!(native(name, &unit, &timed), measured);
            let (_, short) =
                Unit::new_checked(&main, header(dir, true), vec![]).unwrap();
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
    assert!(lower::lower(&ordinary).is_ok());
    assert!(lower::listing(&ordinary).is_ok());
    assert!(lower::object(&ordinary, b"").is_ok());
    assert!(fipe_llvm::module(&ordinary, b"").is_ok());
    let source = "use api\napi.get ()";
    let (_, text) = &host[0];
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("api", text).unwrap();
    let code = fipe::vm::Standalone::check(
        &fipe::parse::parse(fipe::lex::lex(source)).unwrap(),
        &declarations,
        &[],
        fipe::check::Options::default(),
        None,
    )
    .unwrap();
    let expected = Unit::new_checked(source, host, vec![]).unwrap_err();
    assert!(expected.contains(" at api bytes "), "{expected}");
    assert_eq!(code.with_native_transport(|_| ()).unwrap_err(), expected);
    assert_eq!(lower::lower(&code).unwrap_err(), expected);
    assert_eq!(lower::listing(&code).unwrap_err(), expected);
    assert_eq!(lower::object(&code, b"").unwrap_err(), expected);
    assert_eq!(fipe_llvm::module(&code, b"").unwrap_err(), expected);
}
