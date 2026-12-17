//! Adapter startup, discovery, framing limits and closed output over stdio.

use super::*;

#[test]
fn the_binary_speaks_the_protocol_over_stdio() {
    let script = script("02-outcomes");
    let spawn = SPAWN.lock().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(spawn);
    let mut stdin = child.stdin.take().unwrap();
    for request in script["requests"].as_array().unwrap() {
        protocol::write(&mut stdin, request).unwrap();
    }
    stdin.flush().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut sent = Vec::new();
    while let Some(incoming) = protocol::read(&mut output).unwrap() {
        let Incoming::Message(message) = incoming else {
            panic!("the adapter sent a malformed frame: {incoming:?}")
        };
        sent.push(message);
    }
    assert!(child.wait().unwrap().success());
    // The binary reads requests while a program runs, so a request may
    // be answered between two of the run's events: compare the messages
    // without their order and sequence numbers.
    let unordered = |messages: Vec<Value>| {
        let mut texts: Vec<String> = messages
            .into_iter()
            .map(|mut message| {
                message.as_object_mut().unwrap().remove("seq");
                message.to_string()
            })
            .collect();
        texts.sort();
        texts
    };
    assert_eq!(
        unordered(sent),
        unordered(drive(script["requests"].as_array().unwrap()))
    );
}

#[test]
fn command_discovery_finishes_before_reading_protocol_input() {
    for (args, code, version) in [
        (vec!["--version"], 0, true),
        (vec!["--help"], 0, false),
        (vec!["-h"], 0, false),
        (vec!["--version", "extra"], 1, false),
        (vec!["--help", "extra"], 1, false),
        (vec!["--unknown"], 1, false),
        (vec!["file.fipe"], 1, false),
    ] {
        let output = discovery(&args, true);
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        if version {
            assert_eq!(
                output.stdout,
                format!("fipe-dap {}\n", env!("CARGO_PKG_VERSION")).as_bytes()
            );
            assert!(output.stderr.is_empty());
        } else if code == 0 {
            assert!(output.stdout.starts_with(b"usage: fipe-dap"));
            assert!(output.stderr.is_empty());
        } else {
            assert!(output.stdout.is_empty());
            assert!(output.stderr.starts_with(b"usage: fipe-dap"));
        }
    }
}

fn discovery(args: &[&str], keep_open: bool) -> std::process::Output {
    let spawn = SPAWN.lock().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(spawn);
    let _input = if keep_open {
        child.stdin.take()
    } else {
        drop(child.stdin.take());
        None
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() >= until {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("discovery waited for protocol input: {args:?}");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn no_arguments_and_eof_still_exit_cleanly() {
    let output = discovery(&[], false);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

// File-backed output cannot block the child while its input is being rejected.
struct HeaderChild(std::process::Child);
impl Drop for HeaderChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn header_process(
    input: Vec<u8>,
    case: usize,
    closed_output: bool,
) -> (std::process::ExitStatus, Vec<u8>, String) {
    use std::{
        fs,
        io::Write as _,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("dap-headers-{}-{case}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let stdout = directory.join("stdout");
    let stderr = directory.join("stderr");
    let output_file = fs::File::create(&stdout).unwrap();
    let spawn = SPAWN.lock().unwrap();
    let output = if closed_output {
        Stdio::piped()
    } else {
        Stdio::from(output_file)
    };
    let mut child = HeaderChild(
        Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
            .stdin(Stdio::piped())
            .stdout(output)
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap(),
    );
    drop(child.0.stdout.take());
    drop(spawn);
    let mut stdin = child.0.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.0.kill().unwrap();
            child.0.wait().unwrap();
            let _ = writer.join().unwrap();
            panic!(
                "header child exceeded 10 seconds; output at {}",
                directory.display()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // Reap explicitly even though try_wait has already collected termination.
    assert_eq!(child.0.wait().unwrap(), status);
    if let Err(error) = writer.join().unwrap() {
        assert!(matches!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
        ));
    }
    assert!(fs::metadata(&stdout).unwrap().len() <= 65536);
    assert!(fs::metadata(&stderr).unwrap().len() <= 65536);
    (
        status,
        fs::read(stdout).unwrap(),
        fs::read_to_string(stderr).unwrap(),
    )
}

#[test]
fn header_limits_end_the_real_adapter_before_later_requests() {
    let initialize = r#"{"seq":1,"type":"request","command":"initialize"}"#;
    let disconnect = r#"{"seq":2,"type":"request","command":"disconnect"}"#;
    let mut healthy = framed(initialize);
    healthy.extend(framed(disconnect));
    let (status, output, error) = header_process(healthy, 0, false);
    assert_eq!(status.code(), Some(0));
    assert!(error.is_empty());
    let mut read = std::io::Cursor::new(output);
    let mut commands = Vec::new();
    while let Some(Incoming::Message(message)) =
        protocol::read(&mut read).unwrap()
    {
        if message["type"] == "response" {
            commands.push(message["command"].as_str().unwrap().to_owned());
        }
    }
    assert_eq!(commands, ["initialize", "disconnect"]);
    let mut line = vec![b'x'; protocol::MAX_HEADER_LINE];
    line.push(b'\n');
    let many = b"X: x\n".repeat(protocol::MAX_HEADER_BYTES / 5 + 1);
    for (case, mut input) in [line, many].into_iter().enumerate() {
        input.extend(framed(initialize));
        let (status, output, error) = header_process(input, case + 1, false);
        assert_eq!(status.code(), Some(1));
        assert_eq!(
            error,
            if case == 0 {
                "fipe-dap: error[CLI081] cli.dap.header-line: header line exceeds 8192 bytes\n"
            } else {
                "fipe-dap: error[CLI082] cli.dap.headers: headers exceed 32768 bytes\n"
            }
        );
        assert!(output.is_empty(), "later initialize must not execute");
    }
}

#[test]
fn a_closed_output_pipe_is_a_failed_adapter() {
    let input = framed(r#"{"seq":1,"type":"request","command":"initialize"}"#);
    let (status, output, error) = header_process(input, 3, true);
    assert_eq!(status.code(), Some(1));
    assert!(output.is_empty());
    assert!(error.starts_with("fipe-dap: "), "{error}");
}

#[cfg(unix)]
#[test]
fn unexpected_arguments_keep_distinct_os_spellings() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let help = discovery(&["--help"], false).stdout;
    for (bytes, shown) in [
        (&b"a\nb"[..], r"a\nb"),
        (br"a\nb", r"a\\nb"),
        (b"a\xffb", r"a\xffb"),
        (br"a\xffb", r"a\\xffb"),
        ("café π".as_bytes(), "café π"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
            .arg("--help")
            .arg(OsStr::from_bytes(bytes))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let message = format!("fipe-dap: error[CLI078] cli.dap.argument: unexpected argument '{shown}'\n");
        assert_eq!(
            output.stderr,
            [help.as_slice(), message.as_bytes()].concat()
        );
    }
}

#[cfg(unix)]
#[test]
fn a_closed_command_reader_keeps_the_print_status_and_reports_stdout() {
    for option in ["-h", "--help", "--version"] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let output = Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
            .arg(option)
            .stdout(writer)
            .output()
            .unwrap();
        assert!(
            matches!(output.status.code(), Some(101 | 134)),
            "{output:?}"
        );
        let line = String::from_utf8(output.stderr).unwrap();
        assert_eq!(line.lines().count(), 1);
        assert!(line.starts_with("fipe-dap: error[CLI026] cli.stdout: cannot write standard output: "));
    }
}
