//! Legacy byte completion through Standard's streams and file commands.
use fipe_admit::admit::{
    CheckedMachine, CheckedSession, Limits, ProducerLimits, RunLimits,
};
use fipe_check::check;
use fipe_embed::embed::{Outcome, Reply};
use fipe_host::{checked_declarations, declarations, Host, Policy};
use fipe_host_runner::{load, load_checked, HostRun};
use fipe_session::session::Session;
use fipe_vm::vm::Machine;
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

fn scratch() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "io-compat-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    fs::canonicalize(path).unwrap()
}

#[derive(Clone, Copy)]
enum Step {
    Accept(usize),
    Error(io::ErrorKind),
    Zero,
    Long,
}

#[derive(Default)]
struct State {
    steps: VecDeque<Step>,
    offers: Vec<Vec<u8>>,
    bytes: Vec<u8>,
    flushes: usize,
    flush_error: Option<io::ErrorKind>,
}

#[derive(Clone, Default)]
struct Writer(Rc<RefCell<State>>);
impl Writer {
    fn new(steps: &[Step]) -> Self {
        let result = Self::default();
        result.0.borrow_mut().steps.extend(steps);
        result
    }
}

#[derive(Debug)]
struct Payload(String);
impl std::fmt::Display for Payload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Payload {}

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.0.borrow_mut();
        state.offers.push(bytes.to_vec());
        let count = match state.steps.pop_front() {
            Some(Step::Accept(count)) => count.min(bytes.len()),
            Some(Step::Zero) => return Ok(0),
            Some(Step::Error(kind)) => {
                return Err(io::Error::new(kind, "original failure"))
            }
            Some(Step::Long) => {
                return Err(io::Error::other(Payload("é".repeat(300))))
            }
            None => bytes.len(),
        };
        state.bytes.extend_from_slice(&bytes[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        let mut state = self.0.borrow_mut();
        state.flushes += 1;
        state
            .flush_error
            .map_or(Ok(()), |kind| Err(io::Error::new(kind, "flush failure")))
    }
}

fn streaming(out: &Writer, err: &Writer) -> Host {
    Host::new(Policy::new(&scratch(), &[]).unwrap())
        .streaming(out.clone(), err.clone())
}

#[test]
fn standard_retries_interrupted_at_the_suffix_and_does_not_flush_empty() {
    let out = Writer::new(&[
        Step::Accept(2),
        Step::Error(io::ErrorKind::Interrupted),
    ]);
    let err = Writer::default();
    let mut host = streaming(&out, &err);
    host.flush().unwrap();
    assert_eq!(out.0.borrow().flushes, 0);
    assert_eq!(err.0.borrow().flushes, 0);
    host.sink.success.extend(b"ABCD");
    host.sink.error.extend(b"error");
    host.flush().unwrap();
    assert_eq!(
        out.0.borrow().offers,
        [b"ABCD".to_vec(), b"CD".to_vec(), b"CD".to_vec()]
    );
    assert_eq!(out.0.borrow().bytes, b"ABCD");
    assert_eq!(out.0.borrow().flushes, 1);
    assert_eq!(err.0.borrow().bytes, b"error");
}

#[test]
fn standard_uses_supplied_write_all_for_both_sinks() {
    struct Completion(Rc<RefCell<State>>);
    impl Write for Completion {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::WouldBlock))
        }
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            let mut state = self.0.borrow_mut();
            state.offers.push(bytes.to_vec());
            state.bytes.extend_from_slice(bytes);
            Ok(())
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.borrow_mut().flushes += 1;
            Ok(())
        }
    }
    let out = Writer::default();
    let err = Writer::default();
    let mut host = Host::new(Policy::new(&scratch(), &[]).unwrap())
        .streaming(Completion(out.0.clone()), Completion(err.0.clone()));
    for bytes in [b"ABCD".as_slice(), b"next"] {
        host.sink.success.extend(bytes);
        host.sink.error.extend(bytes);
        host.flush().unwrap();
    }
    for writer in [out, err] {
        let state = writer.0.borrow();
        assert_eq!(state.bytes, b"ABCDnext");
        assert_eq!(state.offers, [b"ABCD".to_vec(), b"next".to_vec()]);
        assert_eq!(state.flushes, 2);
    }
}

#[test]
fn standard_zero_write_error_has_no_inner_payload() {
    for prefix in [0, 2] {
        for error_sink in [false, true] {
            let mut steps = Vec::new();
            if prefix != 0 {
                steps.push(Step::Accept(prefix));
            }
            steps.push(Step::Zero);
            let writer = Writer::new(&steps);
            let other = Writer::default();
            let mut host = if error_sink {
                streaming(&other, &writer)
            } else {
                streaming(&writer, &other)
            };
            let sink = if error_sink {
                &mut host.sink.error
            } else {
                &mut host.sink.success
            };
            sink.extend(b"ABCD");
            let error = host.flush().unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::WriteZero);
            assert_eq!(error.to_string(), "failed to write whole buffer");
            assert!(error.get_ref().is_none());
            assert_eq!(writer.0.borrow().bytes, &b"ABCD"[..prefix]);
        }
    }
}

#[test]
fn standard_zero_matches_std_before_and_after_a_prefix_and_poison_discards_both_tails(
) {
    for prefix in [0, 2] {
        let mut steps = Vec::new();
        if prefix != 0 {
            steps.push(Step::Accept(prefix));
        }
        steps.push(Step::Zero);
        let mut oracle = Writer::new(&steps);
        let expected = oracle.write_all(b"ABCD").unwrap_err();
        let out = Writer::new(&steps);
        let err = Writer::default();
        let mut host = streaming(&out, &err);
        host.sink.success.extend(b"ABCD");
        host.sink.error.extend(b"unattempted");
        let failure = host.flush().unwrap_err();
        assert_eq!(
            (failure.kind(), failure.to_string()),
            (expected.kind(), expected.to_string())
        );
        assert_eq!(out.0.borrow().bytes, &b"ABCD"[..prefix]);
        let calls = out.0.borrow().offers.len();
        host.sink.success.extend(b"discard");
        host.sink.error.extend(b"discard");
        let replay = host.flush().unwrap_err();
        assert_eq!(replay.to_string(), failure.to_string());
        assert_eq!(out.0.borrow().offers.len(), calls);
        assert!(err.0.borrow().offers.is_empty());
        assert!(host.sink.success.is_empty() && host.sink.error.is_empty());
        assert_eq!(out.0.borrow().flushes, 0);
        let repaired = Writer::default();
        let mut host = host.streaming(repaired.clone(), Writer::default());
        host.sink.success.extend(b"new");
        host.flush().unwrap();
        assert_eq!(repaired.0.borrow().bytes, b"new");
    }
}

#[test]
fn standard_returns_original_long_payload_and_replays_its_full_message() {
    let out = Writer::new(&[Step::Long]);
    let mut host = streaming(&out, &Writer::default());
    host.sink.success.extend(b"x");
    let first = host.flush().unwrap_err();
    assert_eq!(
        first
            .get_ref()
            .unwrap()
            .downcast_ref::<Payload>()
            .unwrap()
            .0,
        "é".repeat(300)
    );
    assert_eq!(host.flush().unwrap_err().to_string(), first.to_string());
}

#[test]
fn standard_flush_interrupted_is_direct_and_prevents_error_sink_use() {
    let out = Writer::default();
    out.0.borrow_mut().flush_error = Some(io::ErrorKind::Interrupted);
    let err = Writer::default();
    let mut host = streaming(&out, &err);
    host.sink.success.extend(b"success");
    host.sink.error.extend(b"error");
    assert_eq!(host.flush().unwrap_err().kind(), io::ErrorKind::Interrupted);
    assert_eq!(out.0.borrow().bytes, b"success");
    assert_eq!(out.0.borrow().flushes, 1);
    assert!(err.0.borrow().offers.is_empty());
    assert!(host.flush().is_err());
    assert_eq!(out.0.borrow().flushes, 1);
}

fn script(
    route: usize,
    dir: &Path,
    entries: &[&str],
    host: &mut Host,
) -> Result<(), String> {
    let path = dir.join("main.fipe");
    fs::write(&path, entries.join("\n")).unwrap();
    if route == 0 {
        let (observation, _) =
            host.run_trusted(&load(&path).unwrap(), &mut &b""[..], None);
        return observation.result.map(|_| ()).map_err(|e| format!("{e:?}"));
    }
    let (observation, _) =
        host.run(&load_checked(&path).unwrap(), &mut &b""[..], None);
    observation
        .unwrap()
        .result
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
}

/// The same host commands through complete scripts and both session drivers.
fn run(
    route: usize,
    dir: &Path,
    entries: &[&str],
    host: &mut Host,
) -> Result<(), String> {
    let limits = RunLimits::default();
    if route < 2 {
        return script(route, dir, entries, host);
    }
    if route == 2 {
        let mut session = Session::new(declarations());
        let mut machine = Machine::new(Some(10_000_000));
        for entry in entries {
            let Outcome::Done(report) = session.line(entry) else {
                panic!("no file module")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            let program = check::program(report.unit.as_ref().unwrap());
            let mut outcome = machine.run(&program);
            while let Outcome::Request(request) = outcome {
                let reply = if let Err(error) = host.flush() {
                    Reply::Value(Err(format!("cannot write output: {error}")))
                } else {
                    let reply = host.answer(&request, &program.tables.borrow());
                    match (reply, host.flush()) {
                        (reply @ Reply::Value(Err(_)), _) | (reply, Ok(())) => {
                            reply
                        }
                        (_, Err(error)) => Reply::Value(Err(format!(
                            "cannot write output: {error}"
                        ))),
                    }
                };
                outcome = machine.reply(&program, reply);
            }
            let Outcome::Done(result) = outcome else {
                unreachable!()
            };
            result.map_err(|e| format!("{e:?}"))?;
        }
    } else {
        let mut session = CheckedSession::new(
            declarations(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut machine = CheckedMachine::new(
            Rc::new(Host::profile(checked_declarations()).unwrap()),
            Some(10_000_000),
        );
        for entry in entries {
            let Outcome::Done(report) = session.line(entry) else {
                panic!("no file module")
            };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            let mut outcome = machine
                .run(&report.into_executable().unwrap(), limits)
                .unwrap();
            while let Outcome::Request(_) = outcome {
                let pre = host.flush();
                let (call, reply) =
                    machine.dispatch(host, limits).unwrap().into_parts();
                let reply = match (pre, reply) {
                    (Err(_), reply)
                    | (Ok(()), reply @ Reply::Value(Err(_))) => reply,
                    (Ok(()), reply) => match host.flush() {
                        Ok(()) => reply,
                        Err(error) => Reply::Value(Err(format!(
                            "cannot write output: {error}"
                        ))),
                    },
                };
                outcome = machine.reply(&call, reply, limits).unwrap();
            }
            let Outcome::Done(result) = outcome else {
                unreachable!()
            };
            result.map_err(|e| format!("{e:?}"))?;
        }
    }
    Ok(())
}

#[test]
fn put_append_empty_binary_and_denied_paths_match_on_all_four_routes() {
    for route in 0..4 {
        let root = scratch();
        let dir = root.join("work");
        fs::create_dir(&dir).unwrap();
        fs::write(root.join("sentinel"), b"untouched").unwrap();
        let mut host = Host::new(Policy::new(&dir, &[]).unwrap());
        run(
            route,
            &dir,
            &[
                "put ./data \"old\"",
                "put ./data \"AB\"",
                "append ./data \"CD\"",
                "append ./empty \"\"",
                "put ./truncated \"old\"",
                "put ./truncated \"\"",
                "binary: Vec<U8> = [0, 255]",
                "put ./binary binary",
            ],
            &mut host,
        )
        .unwrap();
        assert_eq!(fs::read(dir.join("data")).unwrap(), b"ABCD");
        assert_eq!(fs::read(dir.join("empty")).unwrap(), b"");
        assert_eq!(fs::read(dir.join("truncated")).unwrap(), b"");
        assert_eq!(fs::read(dir.join("binary")).unwrap(), [0, 255]);
        let error = run(route, &dir, &["put ../sentinel \"bad\""], &mut host)
            .unwrap_err();
        assert!(
            error.contains("../sentinel is outside the write roots"),
            "{error}"
        );
        assert_eq!(fs::read(root.join("sentinel")).unwrap(), b"untouched");
        let error =
            run(route, &dir, &["put ./missing/file \"bad\""], &mut host)
                .unwrap_err();
        assert!(error.contains("cannot resolve ./missing/file:"), "{error}");
        fs::create_dir(dir.join("blocked")).unwrap();
        let error = run(route, &dir, &["put ./blocked \"bad\""], &mut host)
            .unwrap_err();
        assert!(error.contains("cannot write ./blocked:"), "{error}");
    }
}

#[test]
fn failed_output_prevents_the_next_file_effect_on_all_four_routes() {
    for route in 0..4 {
        let dir = scratch();
        let out = Writer::new(&[
            Step::Accept(2),
            Step::Error(io::ErrorKind::BrokenPipe),
        ]);
        let mut host = Host::new(Policy::new(&dir, &[]).unwrap())
            .streaming(out.clone(), Writer::default());
        let failure = run(
            route,
            &dir,
            &[
                "put ./before \"yes\"",
                "put out \"ABCD\"",
                "put ./after \"no\"",
            ],
            &mut host,
        )
        .unwrap_err();
        assert!(failure.contains("cannot write output"), "{failure}");
        assert_eq!(fs::read(dir.join("before")).unwrap(), b"yes");
        assert!(!dir.join("after").exists());
        assert_eq!(out.0.borrow().bytes, b"AB");
        assert_eq!(out.0.borrow().offers, [b"ABCD".to_vec(), b"CD".to_vec()]);
    }
}
