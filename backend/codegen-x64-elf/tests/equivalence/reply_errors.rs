//! Malformed, oversized and nonfinite replies and child termination.

use super::*;

const REPLY_WRITER: &str = r"
import os, struct, sys
mode = sys.argv[1]
def send(payload):
    os.write(1, struct.pack('<Q', len(payload)) + payload)
if mode == 'healthy':
    send(struct.pack('<QQq', 0, 1, 7))
    send(struct.pack('<QQq', 0, 1, 8))
elif mode == 'host-error':
    send(struct.pack('<QQ', 1, 6) + b'denied')
elif mode == 'host-lines':
    message = b'one\ntwo\tthree'
    send(struct.pack('<QQ', 1, len(message)) + message)
elif mode == 'short-text':
    send(struct.pack('<QQ', 1, 6) + b'first')
elif mode == 'second-tag':
    send(struct.pack('<QQq', 0, 1, 7))
    send(struct.pack('<Q', 77))
elif mode == 'wrong-type':
    send(struct.pack('<QQQ', 0, 5, 3) + b'bad')
elif mode == 'short-header':
    os.write(1, b'\0' * 4)
elif mode == 'short-body':
    os.write(1, struct.pack('<QQ', 24, 0))
elif mode == 'tag':
    send(struct.pack('<Q', 99))
elif mode == 'utf8':
    send(struct.pack('<QQ', 1, 1) + b'\xff')
else:
    length = (64 * 1024 * 1024 + 1) if mode == 'over' else (2**64 - 1)
    try:
        os.write(1, struct.pack('<Q', length))
        # Deliberately uncooperative peer: bounded actual writes, no huge object.
        for _ in range(1024):
            os.write(1, b'x' * 1024)
    except BrokenPipeError:
        sys.exit(0)
    sys.exit(3)  # No observed closure: never call this a passing shutdown.
";

fn wait_pipe_child(
    child: &mut PipeChild,
    context: &str,
) -> std::process::ExitStatus {
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert_eq!(child.wait().unwrap(), status);
            return status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{context}: process exceeded 10 seconds"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn reply_boundary_frames(bytes: Vec<u8>) -> Vec<Frame> {
    let mut input = std::io::Cursor::new(bytes);
    let mut frames = Vec::new();
    while input.position() < u64::try_from(input.get_ref().len()).unwrap() {
        let mut length = [0; 8];
        input.read_exact(&mut length).unwrap();
        let length = usize::try_from(u64::from_le_bytes(length)).unwrap();
        assert!(length <= 65536, "this scalar fixture emits small frames");
        let mut payload = vec![0; length];
        input.read_exact(&mut payload).unwrap();
        frames.push(Frame::decode(&payload).unwrap());
    }
    frames
}

fn reply_boundary_run(
    executable: &Path,
    mode: &str,
    writer_source: &str,
) -> (Vec<Frame>, i32) {
    let directory = common::scratch(&format!("reply-boundary-{mode}"));
    let writer_error = directory.join("writer.stderr");
    let runtime_error = directory.join("runtime.stderr");
    let mut writer = PipeChild::new(
        Command::new("python3")
            .args(["-c", writer_source, mode])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(&writer_error).unwrap())
            .spawn()
            .unwrap(),
    );
    let mut runtime = PipeChild::new(
        Command::new("sh")
            .args(["-c", "exec \"$0\" 3>&1 4<&0 1>&2 0</dev/null"])
            .arg(executable)
            .env_remove("FIPE_BUDGET")
            .stdin(Stdio::from(writer.stdout.take().unwrap()))
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(&runtime_error).unwrap())
            .spawn()
            .unwrap(),
    );
    let frames = runtime.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        frames.take(65537).read_to_end(&mut bytes).unwrap();
        bytes
    });
    let runtime_status = wait_pipe_child(&mut runtime, mode);
    let writer_status = wait_pipe_child(&mut writer, mode);
    let bytes = reader.join().unwrap();
    assert!(bytes.len() <= 65536);
    std::fs::write(directory.join("frames.bin"), &bytes).unwrap();
    assert!(std::fs::metadata(&writer_error).unwrap().len() <= 65536);
    assert!(std::fs::metadata(&runtime_error).unwrap().len() <= 65536);
    assert_eq!(std::fs::read(&writer_error).unwrap(), b"");
    assert_eq!(
        writer_status.code(),
        Some(0),
        "{mode}: writer must observe closure, not timeout"
    );
    let code = runtime_status
        .code()
        .expect("normal native exit, not abort");
    let error = std::fs::read_to_string(&runtime_error).unwrap();
    if code == 2 {
        let detail = match mode {
            "short-header" | "short-body" => {
                assert!(error.starts_with(
                    "fipe: error[NAT015] native.pipe-io: the host pipe failed: "
                ));
                assert_eq!(error.lines().count(), 1);
                None
            }
            "short-text" => Some(codec::Error::Short),
            "tag" => Some(codec::Error::Tag(99)),
            "second-tag" => Some(codec::Error::Tag(77)),
            "over" => Some(codec::Error::TooLong(codec::MAX_REPLY_BYTES + 1)),
            "maximum" => Some(codec::Error::TooLong(u64::MAX)),
            "utf8" => Some(codec::Error::Malformed),
            _ if mode.starts_with("F32:") || mode.starts_with("F64:") => {
                Some(codec::Error::Malformed)
            }
            _ => panic!("unexpected pipe error for {mode}: {error}"),
        };
        if let Some(cause) = detail {
            assert_eq!(error, format!("fipe: {}\n", cause.diagnostic()));
        }
    } else {
        assert!(error.is_empty(), "{mode}: {error}");
    }
    println!(
        "native reply {mode}: runtime={code} writer=0 bytes={}",
        bytes.len()
    );
    (reply_boundary_frames(bytes), code)
}

fn assert_reply_boundary_case(
    program: &Program,
    frames: &[Frame],
    mode: &str,
    code: i32,
) {
    let mut labels = Vec::new();
    let mut done = None;
    for frame in frames {
        match frame {
            Frame::Call {
                request:
                    Request::Call {
                        declaration,
                        arguments,
                        ..
                    },
                ..
            } => {
                let tables = program.tables.borrow();
                let declaration = &tables.declarations[*declaration];
                assert_eq!(tables.namespaces[declaration.namespace], "probe");
                labels.push(declaration.label.clone());
                assert_eq!(
                    arguments,
                    if declaration.label == "value" {
                        &[Value::Unit][..]
                    } else {
                        &[Value::Int(7)][..]
                    }
                );
            }
            Frame::Done { result, .. } => {
                assert!(done.is_none());
                done = Some(result);
            }
            other @ Frame::Call { .. } => {
                panic!("unexpected scalar protocol: {other:?}");
            }
        }
    }
    if mode == "healthy" {
        assert_eq!(labels, ["value", "after"]);
        assert_eq!(code, 0);
        assert_eq!(done, Some(&Ok(Value::Int(8))));
    } else if mode == "second-tag" {
        assert_eq!(labels, ["value", "after"]);
        assert_eq!(code, 2);
        assert!(done.is_none());
    } else {
        assert_eq!(labels, ["value"], "no later effect after refusal");
        if matches!(mode, "host-error" | "host-lines" | "wrong-type") {
            assert_eq!(code, 1);
            let Some(Err(fault)) = done else {
                panic!("ordinary source Fault must send Done");
            };
            let expected = match mode {
                "host-error" => "denied",
                "host-lines" => "one\ntwo\tthree",
                "wrong-type" => "the reply is not an Integer",
                _ => unreachable!(),
            };
            assert_eq!(fault.reason, Reason::Host(expected.into()));
            assert_eq!(fault.reason.entry().id, "RUN008");
            let source = "use probe\nx = probe.value ()\nprobe.after x";
            let start = source.find("probe.value ()").unwrap();
            assert_eq!(
                fault.span,
                token::Span {
                    start,
                    end: start + "probe.value ()".len()
                }
            );
            let tables = program.tables.borrow();
            let namespace =
                tables.nodes[program.bodies[program.main].node].namespace;
            assert_eq!(tables.namespaces[namespace], "main");
            assert_eq!(fault.namespace, namespace);
        } else {
            assert_eq!(code, 2);
            assert!(done.is_none(), "poisoned transport must not attempt Done");
        }
    }
}

#[test]
fn native_reply_failures_terminate_without_done_or_later_effects() {
    let (unit, program) = Unit::new(
        "use probe\nx = probe.value ()\nprobe.after x",
        vec![(
            "probe".into(),
            "pub value: () -> Integer\npub after: Integer -> Integer".into(),
        )],
        vec![],
    )
    .unwrap();
    let executable = common::executable("reply_boundaries", &unit, &program);
    for mode in [
        "healthy",
        "host-error",
        "host-lines",
        "wrong-type",
        "short-text",
        "second-tag",
        "short-header",
        "short-body",
        "tag",
        "utf8",
        "over",
        "maximum",
    ] {
        let (frames, code) =
            reply_boundary_run(&executable, mode, REPLY_WRITER);
        assert_reply_boundary_case(&program, &frames, mode, code);
    }
}

#[test]
fn reply_sender_refuses_oversize_before_header_and_reaps_waiting_child() {
    struct CountedWriter {
        pipe: std::process::ChildStdin,
        attempted: usize,
    }
    impl Write for CountedWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.attempted += bytes.len();
            self.pipe.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.pipe.flush()
        }
    }
    let mut child = PipeChild::new(
        Command::new("sh")
            .args(["-c", "cat >/dev/null"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut writer = CountedWriter {
        pipe: child.stdin.take().unwrap(),
        attempted: 0,
    };
    let value = Value::Text(std::rc::Rc::new(
        "x".repeat(usize::try_from(codec::MAX_REPLY_BYTES).unwrap() - 23),
    ));
    let error = pipe_reply(&mut writer, &Ok(value)).unwrap_err();
    assert_eq!(
        error,
        codec::Error::TooLong(codec::MAX_REPLY_BYTES + 1).to_string()
    );
    assert_eq!(writer.attempted, 0, "not even a reply header was written");
    drop(writer);
    assert_eq!(
        wait_pipe_child(&mut child, "pre-header sender refusal").code(),
        Some(0)
    );
}

const FLOAT_REPLY_WRITER: &str = r"
import os, struct, sys
width, case, bits = sys.argv[1].split(':')
tag = 3 if width == 'F32' else 4
def send(payload):
    os.write(1, struct.pack('<Q', len(payload)) + payload)
send(struct.pack('<QQQ', 0, tag, int(bits)))
if case in ('finite', 'subnormal'):
    send(struct.pack('<QQq', 0, 1, 8))
";

fn assert_float_reply_width(program: &Program, width: &str) {
    let tables = program.tables.borrow();
    let declaration = |label| {
        tables
            .declarations
            .iter()
            .find(|declaration| {
                declaration.label == label
                    && tables.namespaces[declaration.namespace] == "probe"
            })
            .unwrap()
    };
    let hir::Type::Function { parameter, result } = &declaration("value").ty
    else {
        panic!("the actual value declaration is a function");
    };
    assert_eq!(**parameter, hir::Type::Unit);
    let hir::Type::Meaning { index, arguments } = &**result else {
        panic!("the checked float result is nominal");
    };
    assert!(arguments.is_empty());
    assert_eq!(tables.meanings[*index].label, width);
    let hir::Type::Function { parameter, .. } = &declaration("after").ty else {
        panic!("the actual later declaration is a function");
    };
    assert_eq!(parameter, result);
}

fn assert_float_reply_case(
    program: &Program,
    frames: &[Frame],
    width: &str,
    bits: u64,
    healthy: bool,
    code: i32,
) {
    let mut labels = Vec::new();
    let mut done = None;
    for frame in frames {
        match frame {
            Frame::Call {
                request:
                    Request::Call {
                        declaration,
                        arguments,
                        ..
                    },
                ..
            } => {
                let tables = program.tables.borrow();
                let declaration = &tables.declarations[*declaration];
                assert_eq!(tables.namespaces[declaration.namespace], "probe");
                labels.push(declaration.label.clone());
                if declaration.label == "value" {
                    assert_eq!(arguments, &[Value::Unit]);
                } else {
                    assert_eq!(declaration.label, "after");
                    match (width, arguments.as_slice()) {
                        ("F32", [Value::F32(value)]) => {
                            assert_eq!(u64::from(value.to_bits()), bits);
                        }
                        ("F64", [Value::F64(value)]) => {
                            assert_eq!(value.to_bits(), bits);
                        }
                        _ => panic!("actual later argument keeps its width"),
                    }
                }
            }
            Frame::Done { result, .. } => {
                assert!(done.is_none());
                done = Some(result);
            }
            other @ Frame::Call { .. } => {
                panic!("unexpected scalar protocol: {other:?}");
            }
        }
    }
    if healthy {
        assert_eq!(labels, ["value", "after"]);
        assert_eq!(code, 0);
        assert_eq!(done, Some(&Ok(Value::Int(8))));
    } else {
        assert_eq!(labels, ["value"], "no effect after a malformed float");
        assert_eq!(code, 2);
        assert!(done.is_none(), "poisoned transport must not attempt Done");
    }
}

#[test]
fn nonfinite_float_replies_refuse_before_later_effects() {
    for (width, cases) in [
        (
            "F32",
            [
                ("nan", 0x7fc0_0000_u64, false),
                ("positive-infinity", 0x7f80_0000, false),
                ("negative-infinity", 0xff80_0000, false),
                ("finite", 0x40e0_0000, true),
                ("subnormal", 1, true),
            ],
        ),
        (
            "F64",
            [
                ("nan", 0x7ff8_0000_0000_0000, false),
                ("positive-infinity", 0x7ff0_0000_0000_0000, false),
                ("negative-infinity", 0xfff0_0000_0000_0000, false),
                ("finite", 0x401c_0000_0000_0000, true),
                ("subnormal", 1, true),
            ],
        ),
    ] {
        let header =
            format!("pub value: () -> {width}\npub after: {width} -> Integer");
        let (unit, program) = Unit::new(
            "use probe\nx = probe.value ()\nprobe.after x",
            vec![("probe".into(), header)],
            vec![],
        )
        .unwrap();
        assert_float_reply_width(&program, width);
        let executable = common::executable("float_reply", &unit, &program);
        for (case, bits, healthy) in cases {
            let mode = format!("{width}:{case}:{bits}");
            let (frames, code) =
                reply_boundary_run(&executable, &mode, FLOAT_REPLY_WRITER);
            assert_float_reply_case(
                &program, &frames, width, bits, healthy, code,
            );
        }
    }
}
