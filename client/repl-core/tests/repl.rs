//! REPL drivers, shared host fixtures, source locations and renderer inspection.

use fipe_admit::admit::{
    CheckedDeclarations, HostCall, Offer, OfferLimits, Offers, RunError,
    Transport,
};
use fipe_base::token;
use fipe_embed::embed::Reply;
use fipe_format::format;
use fipe_host_runner::{HostRun, PrepareProfile};
use fipe_lex::lex;
use fipe_parse::parse;
use fipe_repl_core::{DriveError, Out, Repl, RequestId};
use fipe_value::value::{self, Value};
use std::collections::VecDeque;

/// Legacy transcript tests acknowledge only boundaries, never File/Call requests.
fn drain<H>(repl: &mut Repl<H>, outs: Vec<Out>) -> Vec<Out> {
    let mut pending = VecDeque::from(outs);
    let mut result = Vec::new();
    while let Some(out) = pending.pop_front() {
        match out {
            Out::Start { resume, .. }
            | Out::End { resume, .. }
            | Out::Reset { resume, .. } => {
                pending.extend(repl.resume(&resume).unwrap());
            }
            Out::Write(bytes) => match result.last_mut() {
                Some(Out::Write(prior)) => prior.extend(bytes),
                _ => result.push(Out::Write(bytes)),
            },
            other => result.push(other),
        }
    }
    result
}
fn test_feed<H>(repl: &mut Repl<H>, bytes: &[u8]) -> Vec<Out> {
    let outs = repl.feed(bytes);
    drain(repl, outs)
}

fn test_file<H>(
    repl: &mut Repl<H>,
    id: &RequestId,
    path: &str,
    text: Option<&str>,
) -> Result<Vec<Out>, DriveError> {
    let outs = repl.file(id, path, text)?;
    Ok(drain(repl, outs))
}

/// The host of the hosted tests: each call goes to the answer set for
/// it, and is counted.
type Answer = Box<dyn FnOnce(&HostCall<'_>) -> Reply>;
#[derive(Default)]
struct Answers {
    next: Option<Answer>,
    calls: usize,
}
type Hosted = Repl<Answers>;

/// Each handler returns the configured answer for its external declaration.
fn answers(
    checked_declarations: CheckedDeclarations,
) -> Result<Offers<'static, Answers, Reply>, RunError> {
    let offer_rows = (0..checked_declarations.members().len())
        .filter_map(|selector| checked_declarations.declaration(selector))
        .map(|member| {
            Offer::new(member, Transport::Value, |host: &mut Answers, call| {
                host.calls += 1;
                (host.next.take().expect("an answer is set"))(&call)
            })
        })
        .collect();
    Offers::new(checked_declarations, offer_rows, OfferLimits::default())
}
fn hosted() -> Hosted {
    Repl::with_host(Answers::default(), answers)
}
/// Answer the call `id` with `answer`, which is dropped unless it ran.
fn answer(
    repl: &mut Hosted,
    id: &RequestId,
    answer: impl FnOnce(&HostCall<'_>) -> Reply + 'static,
) -> Result<Vec<Out>, DriveError> {
    repl.host_mut().next = Some(Box::new(answer));
    let outs = repl.answer(id);
    repl.host_mut().next = None;
    outs
}
fn test_answer(
    repl: &mut Hosted,
    id: &RequestId,
    reply: impl FnOnce(&HostCall<'_>) -> Reply + 'static,
) -> Result<Vec<Out>, DriveError> {
    let outs = answer(repl, id, reply)?;
    Ok(drain(repl, outs))
}

fn test_host_sources<H>(
    repl: &mut Repl<H>,
    dir: &str,
    sources: &[(&str, &str)],
) -> Result<Vec<Out>, DriveError> {
    let outs = repl.host_sources(dir, sources)?;
    Ok(drain(repl, outs))
}

const GEOMETRY: &str =
    include_str!("../../../Documentation/examples/geometry.fipe");
const HOST: [(&str, &str); 6] = [
    (
        "tests/fixtures/host/commands.fipe",
        include_str!("../../../tests/fixtures/host/commands.fipe"),
    ),
    (
        "tests/fixtures/host/fs.fipe",
        include_str!("../../../tests/fixtures/host/fs.fipe"),
    ),
    (
        "tests/fixtures/host/sys.fipe",
        include_str!("../../../tests/fixtures/host/sys.fipe"),
    ),
    (
        "tests/fixtures/host/cli.fipe",
        include_str!("../../../tests/fixtures/host/cli.fipe"),
    ),
    (
        "tests/fixtures/host/text.fipe",
        include_str!("../../../tests/fixtures/host/text.fipe"),
    ),
    (
        "tests/fixtures/host/config.fipe",
        include_str!("../../../tests/fixtures/host/config.fipe"),
    ),
];

/// Extract a real request token while checking the output kind and exact path.
fn file_request(outs: &[Out], expected: &str) -> RequestId {
    let [Out::File { id, path }] = outs else {
        panic!("expected file {expected}: {outs:?}")
    };
    assert_eq!(path, expected);
    id.clone()
}

fn call_request(outs: &[Out]) -> RequestId {
    let [Out::Call { id }] = outs else {
        panic!("expected call: {outs:?}")
    };
    id.clone()
}

/// The written bytes, with any other output a test failure.
fn written(outs: Vec<Out>) -> String {
    let mut bytes = Vec::new();
    for out in outs {
        let Out::Write(chunk) = out else {
            panic!("unexpected {out:?}")
        };
        bytes.extend(chunk);
    }
    String::from_utf8(bytes).unwrap()
}

/// Answer `:host`'s six requests with the fixtures.
fn host<H>(repl: &mut Repl<H>, mut outs: Vec<Out>) -> String {
    for (path, text) in &HOST {
        let id = file_request(&outs, path);
        outs = test_file(repl, &id, path, Some(text)).unwrap();
    }
    written(outs)
}

/// All written text with the prompts taken out.
fn unprompted(outs: Vec<Out>) -> String {
    written(outs).replace("fipe> ", "").replace("....> ", "")
}

#[test]
fn a_fault_in_a_host_default_is_located_in_the_declaration_file() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b"a = 1\n\n:host\n");
    host(&mut repl, outs);
    let text = written(test_feed(&mut repl, b"ls\n\n"));
    // The line of `ls`'s declaration, whose `path` default Faults.
    let line = include_str!("../../../tests/fixtures/host/commands.fipe")
        .lines()
        .position(|line| line.starts_with("pub ls:"))
        .unwrap()
        + 1;
    let at = format!("fault at tests/fixtures/host/commands.fipe:{line}:");
    assert!(text.contains(&at), "{text}");
}

// These protocol checks deliberately bypass the legacy transcript normalizer.
fn start_gate(
    outs: &[Out],
) -> (fipe_repl_core::RunId, fipe_repl_core::ResumeId) {
    let [Out::Start { run, resume }] = outs else {
        panic!("expected Start: {outs:?}")
    };
    (run.clone(), resume.clone())
}
fn end_gate(
    outs: &[Out],
) -> (
    fipe_repl_core::RunId,
    fipe_repl_core::RunEnd,
    fipe_repl_core::ResumeId,
) {
    let [Out::End {
        run,
        result,
        resume,
    }] = outs
    else {
        panic!("expected End: {outs:?}")
    };
    (run.clone(), result.clone(), resume.clone())
}
fn hosted_ping() -> Hosted {
    let mut repl = hosted();
    written(
        test_host_sources(
            &mut repl,
            "host",
            &[("commands", "pub ping: Integer -> Integer")],
        )
        .unwrap(),
    );
    repl
}

fn reset_gate(
    outs: &[Out],
    expected: fipe_repl_core::ResetReason,
) -> fipe_repl_core::ResumeId {
    let [Out::Reset { reason, resume }] = outs else {
        panic!("expected Reset: {outs:?}")
    };
    assert_eq!(*reason, expected);
    resume.clone()
}
fn exit_gate<H>(repl: &mut Repl<H>, outs: &[Out]) {
    let reset = reset_gate(outs, fipe_repl_core::ResetReason::Exit);
    assert_eq!(repl.resume(&reset).unwrap(), [Out::Exit]);
}

#[test]
fn renderer_inspects_values_without_calling_the_host() {
    use fipe_host::{Host, Policy};
    use std::{fs, path::Path};

    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("repl-inspect-values");
    fs::create_dir_all(&dir).unwrap();
    let calls = dir.join("calls");
    fs::write(&calls, b"").unwrap();
    let mut repl = Repl::with_host(
        Host::new(Policy::new(&dir, &[]).unwrap()),
        Host::offers,
    );
    written(
        test_host_sources(&mut repl, "standard", fipe_host::sources()).unwrap(),
    );
    let outs = test_feed(&mut repl, b"use probe\n\n");
    let file = file_request(&outs, "probe.fipe");
    let probe = include_str!("../../../tests/fixtures/inspection/probe.fipe");
    written(test_file(&mut repl, &file, "probe.fipe", Some(probe)).unwrap());
    let controls =
        include_str!("../../../tests/fixtures/inspection/controls.fipe")
            .lines()
            .nth(1)
            .unwrap();
    let mut outs = test_feed(&mut repl, format!("{controls}\n\n").as_bytes());
    let mut count = 0;
    while let [Out::Call { id }] = outs.as_slice() {
        count += 1;
        let next = repl.answer(id).unwrap();
        outs = drain(&mut repl, next);
    }
    assert_eq!(count, 8);
    assert_eq!(written(outs), "(7, \"formatted\", 3, 42)\nfipe> ");
    assert_eq!(fs::read(&calls).unwrap(), b"gsdp");
    fs::write(&calls, b"").unwrap();
    // written rejects every non-write event, including an outstanding Host call.
    assert_eq!(
        written(test_feed(
            &mut repl,
            b"([probe.sample], probe.provider)\n\n"
        )),
        "([Reading 7], <function>)\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"\"raw\"\n\n")),
        "\"raw\"\nfipe> "
    );
    assert_eq!(fs::read(calls).unwrap(), b"");
}

#[path = "repl/boundaries.rs"]
mod boundaries;
#[path = "repl/checks.rs"]
mod checks;
#[path = "repl/commands.rs"]
mod commands;
#[path = "repl/diagnostics.rs"]
mod diagnostics;
#[path = "repl/documentation.rs"]
mod documentation;
#[path = "repl/evaluation.rs"]
mod evaluation;
#[path = "repl/files.rs"]
mod files;
/// `fipe repl --host-profile standard|none`: the session starts over the
/// profile's prepared library, which `:host` replaces.
#[path = "repl/host_profile.rs"]
mod host_profile;
#[path = "repl/host_requests.rs"]
mod host_requests;
#[path = "repl/input.rs"]
mod input;
#[path = "repl/interrupts.rs"]
mod interrupts;
#[path = "repl/line_editor.rs"]
mod line_editor;
#[path = "repl/main_name.rs"]
mod main_name;
/// `fipe repl`'s std host: every clock granted and each sleep parked on
/// the host's timer ([`Repl::with_parking`]).
#[path = "repl/parking.rs"]
mod parking;
#[path = "repl/replay.rs"]
mod replay;
#[path = "repl/resources.rs"]
mod resources;
#[path = "repl/undo.rs"]
mod undo;
#[path = "repl/views.rs"]
mod views;
#[path = "repl/withdrawal.rs"]
mod withdrawal;
