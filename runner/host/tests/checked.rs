//! The checked path against the real std host: `load_checked` +
//! `Host::run` admits a run before any effect or input read, and an
//! admitted run writes and exits as the trusted `load` +
//! `Host::run_trusted` does.
mod common;

use common::{Shared, Temp};
use fipe_admit::admit::{
    CheckedDeclarations, CheckedMachine, Executable, InputDescriptor, Limits,
    ProducerLimits, RunError, RunLimits,
};
use fipe_check::check;
use fipe_host::{Host, Policy};
use fipe_host_runner::{
    load, load_checked, read_for_run, read_input, HostRun, Refusal, Refused,
};
use fipe_value::value::{self, Reason};
use fipe_vm::vm::Fault;
use std::{
    cell::Cell,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

impl Temp {
    /// A fresh directory under the test target's scratch directory.
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "checked-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(fs::canonicalize(dir).unwrap())
    }

    fn file(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.path(relative);
        fs::write(&path, text).unwrap();
        path
    }

    fn host(&self) -> Host {
        Host::new(Policy::new(&self.0, &[]).unwrap())
    }
}

/// What a run wrote and how it exited.
type Ran = (Vec<u8>, Vec<u8>, u8);

/// Input that counts its reads and fails a read after its end.
struct Spy {
    bytes: Vec<u8>,
    reads: Rc<Cell<usize>>,
    ended: bool,
}

impl Spy {
    fn new(bytes: &[u8]) -> (Self, Rc<Cell<usize>>) {
        let reads = Rc::new(Cell::new(0));
        let spy = Self {
            bytes: bytes.to_vec(),
            reads: Rc::clone(&reads),
            ended: false,
        };
        (spy, reads)
    }
}

impl Read for Spy {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        assert!(!self.ended, "the input is read again after its end");
        self.reads.set(self.reads.get() + 1);
        let count = buffer.len().min(self.bytes.len());
        buffer[..count].copy_from_slice(&self.bytes[..count]);
        self.bytes.drain(..count);
        self.ended = count == 0;
        Ok(count)
    }
}

/// `script` run on both paths in fresh directories: the legacy run, and
/// the checked run or its refusal, the input reads it made and whether
/// it left a file `touched`.
fn both(
    script: &str,
    input: &[u8],
) -> (Ran, Result<Ran, Refused>, usize, bool) {
    let temp = Temp::new();
    let path = temp.file("script.fipe", script);
    let legacy = load(&path).unwrap_or_else(|error| panic!("{error}"));
    let (observation, exit) =
        temp.host().run_trusted(&legacy, &mut &input[..], None);
    let legacy = (observation.success, observation.error, exit);
    let temp = Temp::new();
    let path = temp.file("script.fipe", script);
    let checked = load_checked(&path).unwrap_or_else(|error| panic!("{error}"));
    let (mut spy, reads) = Spy::new(input);
    let (ran, exit) = temp.host().run(&checked, &mut spy, None);
    let checked =
        ran.map(|observation| (observation.success, observation.error, exit));
    if checked.is_err() {
        assert_eq!(exit, 2);
    }
    (legacy, checked, reads.get(), temp.path("touched").exists())
}

/// `script` admitted on the checked path and written alike.
fn same(script: &str, input: &[u8]) -> Ran {
    let (legacy, checked, ..) = both(script, input);
    let checked =
        checked.unwrap_or_else(|refused| panic!("{script}: {refused:?}"));
    assert_eq!(checked, legacy, "{script}");
    checked
}

#[test]
fn exit_codes_and_output_equal_the_legacy_run() {
    let ran = same("x: Result<Integer, String> = Ok 1\nx\n", b"");
    assert_eq!((ran.0.as_slice(), ran.2), (&b"1\n"[..], 0));
    let ran = same("x: Result<Integer, String> = Err \"bad\"\nx\n", b"");
    assert_eq!((ran.1.as_slice(), ran.2), (&b"bad\n"[..], 1));
    let ran = same("a = 1\nfault \"stop\"\n", b"");
    assert_eq!(
        (ran.1.as_slice(), ran.2),
        (
            &b"fault in main at 2:1: error[RUN009] run.message: stop\n"[..],
            1
        )
    );
    let ran = same(
        "[1, 2, 3] | map (n => n * 2) | fold 0 (a b => a + b)\n",
        b"",
    );
    assert_eq!(ran.0, b"12\n");
    let ran = same("count: String -> Integer = s => len s\ncount\n", b"abc");
    assert_eq!((ran.0.as_slice(), ran.2), (&b"3\n"[..], 0));
    same("size: Vec<U8> -> Integer = b => len b\nsize\n", b"\xff\x00");
    same("text.trim \"  x  \"\n", b"");
}

#[test]
fn input_is_read_once_and_only_after_the_gate() {
    let script = "count: String -> Integer = s => len s\ncount\n";
    let (_, checked, reads, _) = both(script, b"four");
    assert_eq!(checked.unwrap().0, b"4\n");
    // One read hands the bytes, one more finds the end; the spy fails
    // any read after that.
    assert_eq!(reads, 2);
    // No input spot: nothing is read.
    let (_, checked, reads, _) = both("1 + 1\n", b"unread");
    assert_eq!(checked.unwrap().0, b"2\n");
    assert_eq!(reads, 0);
}

#[test]
fn both_readers_use_the_same_bytes_and_details() {
    use fipe_base::error::{hst, Kind};
    use value::Value;

    for (descriptor, data, value, count) in [
        (
            InputDescriptor::Text,
            &b"abc"[..],
            Ok(Value::text("abc")),
            2,
        ),
        (
            InputDescriptor::Bytes,
            &b"\xff"[..],
            Ok(Value::bytes(b"\xff")),
            2,
        ),
        (
            InputDescriptor::Text,
            &b"\xff"[..],
            Err(Refusal::InputUtf8),
            2,
        ),
        (
            InputDescriptor::Other,
            &b"abc"[..],
            Err(Refusal::InputSpot),
            0,
        ),
    ] {
        let (mut input, reads) = Spy::new(data);
        assert_eq!(read_for_run(descriptor, &mut input), value);
        assert_eq!(reads.get(), count);
        let (mut input, reads) = Spy::new(data);
        assert_eq!(
            read_input(descriptor, &mut input),
            value.map_err(|r| r.to_string())
        );
        assert_eq!(reads.get(), count);
    }
    let reads = Rc::new(Cell::new(0));
    let mut input = Broken(Rc::clone(&reads));
    let reason = read_for_run(InputDescriptor::Bytes, &mut input).unwrap_err();
    assert_eq!(reason.entry(), &hst::INPUT_READ);
    assert_eq!(reason.kind(), Kind::Io);
    assert_eq!(reads.get(), 1);
    assert_eq!(
        read_input(InputDescriptor::Bytes, &mut input),
        Err(reason.to_string())
    );
    assert_eq!(reads.get(), 2);
}

#[test]
fn reader_and_output_errors_keep_their_entries_before_a_run() {
    use fipe_base::error::{adm, hst};
    let admission = RunError::InputArity { spots: 2 };
    for (reason, entry) in [
        (
            Refusal::Output("cannot write output: busy".into()),
            &hst::OUTPUT,
        ),
        (Refusal::Admission(admission), &adm::INPUT_ARITY),
        (Refusal::InputSpot, &hst::INPUT_SPOT),
        (
            Refusal::InputRead("the input is not UTF-8 text".into()),
            &hst::INPUT_READ,
        ),
        (Refusal::InputUtf8, &hst::INPUT_UTF8),
    ] {
        assert_eq!(reason.entry(), entry);
        assert_eq!(reason.kind(), entry.kind);
    }
}

#[test]
fn a_read_error_after_one_byte_preserves_the_reason_and_prints_one_line() {
    struct Input(usize);
    impl Read for Input {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            if self.0 == 1 {
                buffer[0] = 0xff;
                return Ok(1);
            }
            Err(io::Error::other("first\nsecond\tthird"))
        }
    }
    let temp = Temp::new();
    let path = temp.file(
        "input.fipe",
        "put ./after \"no\"\nsize: String -> Integer = s => len s\nsize\n",
    );
    let detail = "cannot read the input: first\nsecond\tthird";
    let expected = b"fault in main at 3:1: error[HST007] host.input-read: host: cannot read the input: first\\nsecond\\tthird\n";
    let mut input = Input(0);
    let mut host = temp.host();
    host.sink.success.extend(b"pending");
    let (result, status) =
        host.run(&load_checked(&path).unwrap(), &mut input, None);
    let refused = result.unwrap_err();
    assert_eq!((status, input.0), (2, 2));
    assert_eq!(
        refused.refusal,
        Refusal::InputRead("first\nsecond\tthird".into())
    );
    assert_eq!(refused.error, expected);
    assert_eq!(host.sink.success, b"pending");
    let mut input = Input(0);
    let (result, status) =
        temp.host()
            .run_trusted(&load(&path).unwrap(), &mut input, None);
    assert_eq!((status, input.0), (2, 2));
    assert_eq!(result.error, expected);
    assert!(result.trace.is_empty());
    assert_eq!(host_fault(&result.result), detail);
    assert_eq!(
        read_input(InputDescriptor::Text, &mut Input(0)).unwrap_err(),
        detail
    );
    assert!(!temp.path("after").exists());
}

#[test]
fn input_refusals_equal_the_legacy_ones_and_make_no_effect() {
    let script =
        "put ./touched \"x\"\ncount: String -> Integer = s => len s\ncount\n";
    let (legacy, checked, reads, touched) = both(script, b"\xff");
    let refused = checked.unwrap_err();
    assert_eq!(refused.refusal, Refusal::InputUtf8);
    assert_eq!(refused.refusal.to_string(), "the input is not UTF-8 text");
    assert_eq!((refused.error, 2), (legacy.1, legacy.2));
    assert_eq!(reads, 2);
    assert!(!touched);
    // A spot of another type is refused unread.
    let (legacy, checked, reads, _) =
        both("twice: Integer -> Integer = n => n * 2\ntwice\n", b"4");
    let refused = checked.unwrap_err();
    assert_eq!(refused.refusal, Refusal::InputSpot);
    assert_eq!((refused.error, 2), (legacy.1, legacy.2));
    assert_eq!(reads, 0);
}

/// A run the gate cannot prove is refused before its effects and its
/// input: no file, no output, nothing read. `show` over a generic instance
/// with a written `Show` is a walk the graph does not model.
#[test]
fn an_unproved_run_is_refused_before_any_effect_or_read() {
    let temp = Temp::new();
    let path = temp.file(
        "script.fipe",
        "type B<T>: Show { v: T }\nimpl B<a>: Show { show = self => \"b\" }\nput ./touched \"x\"\nn = len (show (B 1))\ncount: String -> Integer = s => len s\ncount\n",
    );
    let script = load_checked(&path).unwrap();
    let (out, err) = (Shared::default(), Shared::default());
    let mut host = temp
        .host()
        .with_args(vec![String::from("a")])
        .streaming(out.clone(), err.clone());
    let (mut spy, reads) = Spy::new(b"input");
    let (ran, exit) = host.run(&script, &mut spy, None);
    let refused = ran.unwrap_err();
    assert_eq!(exit, 2);
    assert!(
        matches!(
            refused.refusal,
            Refusal::Admission(RunError::Incomplete { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(reads.get(), 0);
    assert!(!temp.path("touched").exists());
    assert!(out.0.borrow().is_empty());
    // The entry path supplies run context without claiming source ownership.
    assert_eq!(
        String::from_utf8(err.0.take()).unwrap(),
        format!(
            "the run is not admitted for {}: error[ADM019] \
             admission.incomplete: admission cannot follow every call \
             this code may make\n",
            path.display()
        )
    );
}

/// Module-local spans must never be used to print a site in the entry.
#[test]
fn module_refusals_give_run_context_without_a_source_site() {
    for entry in [
        "use m\nput ./touched \"x\"\ngreeting = \"hello from the entry file, a line long enough to cover the span\"\nm.n 1\n",
        "use m\nput ./touched \"x\"\ngreeting = \"hello from the entry file\"\n# The entry does nothing the gate refuses; the unproved call is in m.fipe.\nfarewell = \"goodbye from the entry file, on a line of its own\"\ntotal = 1 + 2 + 3 + 4 + 5 + 6 + 7 + 8 + 9\nm.n 1\n",
    ] {
        let temp = Temp::new();
        temp.file("m.fipe", "# A module whose function the gate cannot prove.\npub type B<T>: Show { pub v: T }\nimpl B<a>: Show { show = self => \"b\" }\npub n: Integer -> Integer = k => (len (show (B 1))) + k\n");
        let path = temp.file("entry.fipe", entry);
        let script = load_checked(&path).unwrap();
        let (mut spy, reads) = Spy::new(b"unread");
        let (ran, exit) = temp.host().run(&script, &mut spy, None);
        let refused = ran.unwrap_err();
        assert!(matches!(refused.refusal, Refusal::Admission(RunError::Incomplete { .. })));
        assert_eq!(exit, 2);
        assert_eq!(reads.get(), 0);
        assert!(!temp.path("touched").exists());
        assert_eq!(String::from_utf8(refused.error).unwrap(), format!(
            "the run is not admitted for {}: error[ADM019] \
             admission.incomplete: admission cannot follow every call \
             this code may make\n",
            path.display()
        ));
    }
}

/// Refusals preserve the whole pending sink, including when writers fail;
/// only the refusal's diagnostic may reach the stream.
#[test]
fn refusals_preserve_pending_output() {
    let temp = Temp::new();
    let path = temp.file(
        "script.fipe",
        "type B<T>: Show { v: T }\nimpl B<a>: Show { show = self => \"b\" }\nput ./touched \"x\"\nlen (show (B 1))\n",
    );
    let script = load_checked(&path).unwrap();
    for streaming in [false, true] {
        for failing in [false, true] {
            let (out, err) = (Shared::default(), Shared::default());
            let mut host = temp.host();
            if streaming {
                host = if failing {
                    host.streaming(out.clone(), Failing::Write)
                } else {
                    host.streaming(out.clone(), err.clone())
                };
            }
            host.sink.success.extend(b"pending success");
            host.sink.error.extend(b"pending error");
            let pending = host.sink.clone();
            let (ran, exit) = host.run(&script, &mut io::empty(), None);
            let refused = ran.unwrap_err();
            assert_eq!(exit, 2);
            assert_eq!(host.sink, pending);
            assert!(!temp.path("touched").exists());
            assert!(out.0.borrow().is_empty());
            if streaming {
                assert!(refused.error.is_empty());
                if failing {
                    assert!(host.flush().is_err());
                } else {
                    let diagnostic = err.0.borrow();
                    assert!(!diagnostic.is_empty());
                    assert!(!diagnostic.windows(7).any(|s| s == b"pending"));
                }
            } else {
                assert!(!refused.error.is_empty());
                assert!(err.0.borrow().is_empty());
            }
        }
    }
}

/// The trusted path stays as it was: no admission, so the run the gate
/// refuses above runs and makes its effect.
#[test]
fn the_trusted_path_runs_what_the_gate_refuses() {
    let temp = Temp::new();
    let path = temp.file(
        "script.fipe",
        "type B<T>: Show { v: T }\nimpl B<a>: Show { show = self => \"b\" }\nput ./touched \"x\"\nlen (show (B 1))\n",
    );
    let (observation, exit) =
        temp.host()
            .run_trusted(&load(&path).unwrap(), &mut &b""[..], None);
    assert_eq!((observation.success.as_slice(), exit), (&b"1\n"[..], 0));
    assert_eq!(fs::read(temp.path("touched")).unwrap(), b"x");
    let (ran, exit) =
        temp.host()
            .run(&load_checked(&path).unwrap(), &mut &b""[..], None);
    assert!(ran.is_err());
    assert_eq!(exit, 2);
}

/// Each offer dispatches to the correct handler. On the checked path
/// `put` replaces an existing file and `append` extends one.
#[test]
fn each_entry_dispatches_its_own_member() {
    let temp = Temp::new();
    temp.file("put.txt", "old");
    temp.file("append.txt", "old");
    let path = temp.file(
        "script.fipe",
        "put ./put.txt \"new\"\nappend ./append.txt \"new\"\n",
    );
    let (ran, exit) =
        temp.host()
            .run(&load_checked(&path).unwrap(), &mut &b""[..], None);
    assert_eq!(exit, 0, "{:?}", ran.err());
    assert_eq!(fs::read(temp.path("put.txt")).unwrap(), b"new");
    assert_eq!(fs::read(temp.path("append.txt")).unwrap(), b"oldnew");
}

/// Input whose every read fails.
struct Broken(Rc<Cell<usize>>);

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        self.0.set(self.0.get() + 1);
        Err(io::Error::other("injected read failure"))
    }
}

/// A stream that cannot be read is refused after the gate, with one
/// read, no effect, no output, and the trusted path's words.
#[test]
fn an_unreadable_input_is_refused_without_effect() {
    let script =
        "put ./touched \"x\"\ncount: String -> Integer = s => len s\ncount\n";
    let run = |checked: bool| {
        let temp = Temp::new();
        let path = temp.file("script.fipe", script);
        let (out, err) = (Shared::default(), Shared::default());
        let mut host = temp.host().streaming(out.clone(), err.clone());
        let reads = Rc::new(Cell::new(0));
        let mut input = Broken(Rc::clone(&reads));
        let (refusal, exit) = if checked {
            let (ran, exit) =
                host.run(&load_checked(&path).unwrap(), &mut input, None);
            (Some(ran.unwrap_err().refusal), exit)
        } else {
            let (_, exit) =
                host.run_trusted(&load(&path).unwrap(), &mut input, None);
            (None, exit)
        };
        assert_eq!(exit, 2);
        assert_eq!(reads.get(), 1);
        assert!(!temp.path("touched").exists());
        assert!(out.0.borrow().is_empty());
        let err = err.0.borrow().clone();
        (refusal, err)
    };
    let (refusal, checked) = run(true);
    assert_eq!(
        refusal,
        Some(Refusal::InputRead(String::from("injected read failure")))
    );
    assert_eq!(
        refusal.unwrap().to_string(),
        "cannot read the input: injected read failure"
    );
    let (_, trusted) = run(false);
    assert_eq!(checked, trusted);
    assert_eq!(
        checked,
        b"fault in main at 3:1: error[HST007] host.input-read: host: cannot read the input: injected read failure\n"
    );
}

/// Include an external declaration the std host does not implement.
/// A run that reaches it must fail with `MissingMember` before the
/// host can perform an earlier effect.
#[test]
fn a_member_the_std_host_lacks_is_refused_before_any_effect() {
    let temp = Temp::new();
    let declarations = || {
        let mut declarations = fipe_host::declarations();
        declarations.module("extra", "pub ping: () -> ()").unwrap();
        declarations
    };
    let checked_declarations =
        CheckedDeclarations::check(&declarations(), &[], Limits::default())
            .unwrap();
    let offers = Rc::new(Host::offers(checked_declarations).unwrap());
    let report = Executable::check_script(
        "use extra\nput ./touched \"x\"\nextra.ping ()\n",
        "script",
        Vec::new(),
        &declarations(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.into_executable().unwrap();
    let mut host = temp.host();
    let mut machine = CheckedMachine::new(offers, None);
    let refused = machine.run(&code, RunLimits::default());
    assert!(
        matches!(refused, Err(RunError::MissingMember { .. })),
        "{:?}",
        refused.err()
    );
    // Nothing was dispatched to the real host.
    assert!(machine.dispatch(&mut host, RunLimits::default()).is_err());
    assert!(!temp.path("touched").exists());
}

/// A writer that fails every write or every flush.
#[derive(Clone, Copy)]
enum Failing {
    Write,
    Flush,
}

impl Write for Failing {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Write => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "injected output write failure",
            )),
            Self::Flush => Ok(bytes.len()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Write => Ok(()),
            Self::Flush => {
                Err(io::Error::other("injected output flush failure"))
            }
        }
    }
}

fn host_fault(result: &Result<value::Value, Fault>) -> &str {
    match result {
        Err(Fault {
            reason: Reason::Host(message),
            ..
        }) => message,
        other => panic!("expected a Host fault, got {other:?}"),
    }
}

/// Output failures before a call, after a call and at the end: the same
/// effects, faults and exit codes on both paths.
#[test]
fn output_failure_precedence_equals_the_legacy_run() {
    for failing in [Failing::Write, Failing::Flush] {
        for script in [
            "put ./before \"yes\"\n\"payload\"\nput ./after \"no\"\n",
            "put ./before \"yes\"\nput out \"payload\"\nput ./after \"no\"\n",
            "42\n",
        ] {
            let mut ends = Vec::new();
            for checked in [false, true] {
                let temp = Temp::new();
                let path = temp.file("script.fipe", script);
                let mut host =
                    temp.host().streaming(failing, Shared::default());
                let observation = if checked {
                    let script = load_checked(&path).unwrap();
                    let (ran, exit) = host.run(&script, &mut &b""[..], None);
                    (ran.unwrap(), exit)
                } else {
                    host.run_trusted(&load(&path).unwrap(), &mut &b""[..], None)
                };
                let (observation, exit) = observation;
                assert_eq!(exit, 1, "{script}");
                assert!(host_fault(&observation.result)
                    .contains("cannot write output"));
                assert!(host.flush().is_err());
                ends.push((
                    host_fault(&observation.result).to_owned(),
                    observation.trace.len(),
                    fs::read(temp.path("before")).ok(),
                    temp.path("after").exists(),
                ));
            }
            assert_eq!(ends[0], ends[1], "{script}");
        }
    }
    // A primary Fault survives a failed error stream, on both paths.
    let temp = Temp::new();
    let path = temp.file("fault.fipe", "cat ./absent\n");
    let mut host = temp.host().streaming(Shared::default(), Failing::Write);
    let (ran, exit) =
        host.run(&load_checked(&path).unwrap(), &mut &b""[..], None);
    assert_eq!(exit, 1);
    assert!(host_fault(&ran.unwrap().result).contains("no entry ./absent"));
}

/// A known failed stream refuses the checked run before the gate and
/// the input, as the legacy run does, until new writers replace it.
#[test]
fn a_poisoned_stream_refuses_before_input_until_replaced() {
    let temp = Temp::new();
    let path = temp.file(
        "input.fipe",
        "put ./after \"no\"\ncount: String -> Integer = s => len s\ncount\n",
    );
    let script = load_checked(&path).unwrap();
    let mut host = temp.host().streaming(Failing::Write, Shared::default());
    host.sink.success.extend(b"poison");
    assert!(host.flush().is_err());
    let (mut spy, reads) = Spy::new(b"ok");
    let (ran, exit) = host.run(&script, &mut spy, None);
    assert_eq!(exit, 2);
    assert_eq!(reads.get(), 0);
    let refused = ran.unwrap_err();
    assert!(matches!(refused.refusal, Refusal::Output(_)));
    assert_eq!(refused.refusal.entry().id, "HST005");
    assert!(refused.error.is_empty());
    assert!(!temp.path("after").exists());
    let out = Shared::default();
    let mut host = host.streaming(out.clone(), Shared::default());
    let (ran, exit) = host.run(&script, &mut &b"ok"[..], None);
    assert_eq!(exit, 0, "{:?}", ran.err());
    assert_eq!(fs::read(temp.path("after")).unwrap(), b"no");
    assert_eq!(out.0.borrow().as_slice(), b"2\n");
}

/// The checked load returns every diagnostic located as `load` does.
#[test]
fn a_script_that_does_not_check_is_located_alike() {
    let temp = Temp::new();
    let path = temp.file("bad.fipe", "x: Integer = \"a\"\ny: String = 1\n");
    let legacy = load(&path).unwrap_err().to_string();
    let checked = load_checked(&path).err().expect("refused").to_string();
    assert_eq!(checked, legacy);
}

/// A policy denying the cache root refuses every write, append and
/// removal under it, though a write root holds it, directly, through a
/// linked parent or through a followed link; nothing else is denied.
#[cfg(unix)]
#[test]
fn writes_into_a_denied_cache_are_refused() {
    use fipe_host_runner::cache::Cache;
    let temp = Temp::new();
    fs::create_dir(temp.path("work")).unwrap();
    let allowed = temp.path("allowed");
    let cache = Cache::at(&allowed.join("cache")).unwrap();
    let name = format!("0123456789abcdef/script-{}", "a".repeat(64));
    cache.put(&name, b"payload");
    let entry = cache.root().join("v1").join(&name);
    let before = fs::read(&entry).unwrap();
    std::os::unix::fs::symlink(cache.root(), temp.path("work/linked")).unwrap();
    std::os::unix::fs::symlink(&entry, temp.path("work/entry")).unwrap();
    let policy =
        Policy::new(&temp.path("work"), std::slice::from_ref(&allowed))
            .unwrap()
            .deny(cache.root())
            .unwrap();
    let root = cache.root().display().to_string();
    let run = |script: &str| {
        let path = temp.file("work/script.fipe", script);
        let (observation, exit) = Host::new(policy.clone()).run_trusted(
            &load(&path).unwrap(),
            &mut &b""[..],
            None,
        );
        (String::from_utf8(observation.error).unwrap(), exit)
    };
    for script in [
        format!("put {root}/v1/{name} \"x\""),
        format!("append {root}/v1/{name} \"x\""),
        format!("put {root}/v1/new \"x\""),
        format!("put {root}/new \"x\""),
        format!("rm {root}/v1/{name}"),
        format!("rm {root}/v1/0123456789abcdef"),
        format!("rm {root}"),
        format!("put ./linked/v1/{name} \"x\""),
        String::from("put ./linked/new \"x\""),
        format!("rm ./linked/v1/{name}"),
        String::from("put ./entry \"x\""),
        String::from("append ./entry \"x\""),
    ] {
        let (error, exit) = run(&script);
        assert_eq!(exit, 1, "{script}: {error}");
        assert!(
            error.contains("outside the write roots"),
            "{script}: {error}"
        );
    }
    assert_eq!(fs::read(&entry).unwrap(), before);
    assert_eq!(cache.get(&name).unwrap(), b"payload");
    assert!(!cache.root().join("new").exists());
    assert!(!cache.root().join("v1/new").exists());
    // The rest of the write root, and removing a link to the cache,
    // stay allowed.
    let (error, exit) = run(&format!(
        "put {} \"x\"\nrm ./entry\nrm ./linked\n",
        allowed.join("beside").display()
    ));
    assert_eq!(exit, 0, "{error}");
    assert_eq!(fs::read(allowed.join("beside")).unwrap(), b"x");
    assert!(!temp.path("work/entry").exists());
    assert_eq!(cache.get(&name).unwrap(), b"payload");
}
