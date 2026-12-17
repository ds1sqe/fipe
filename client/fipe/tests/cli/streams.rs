//! Close the read end before starting the command so the first write
//! always sees the same result.

use super::*;

// The test harness itself unwinds in both workspace profiles. The
// command uses the release profile's abort setting.
const PRINT_STATUS: i32 = if cfg!(debug_assertions) { 101 } else { 134 };

fn closed() -> Stdio {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    writer.into()
}

fn command(dir: &Path, args: &[&str], out: Stdio, err: Stdio) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fipe"))
        .current_dir(dir)
        .args(args)
        .stdout(out)
        .stderr(err)
        .output()
        .unwrap()
}

#[test]
fn a_closed_output_reports_one_command_error_if_stderr_is_open() {
    let dir = scratch("closed-output");
    fs::write(dir.join("one.fipe"), "1\n").unwrap();
    for args in [
        &["--version"][..],
        &["help"],
        &["help", "error"],
        &["help", "error", "TYP004"],
        &["test", "one.fipe"],
    ] {
        let result = command(&dir, args, closed(), Stdio::piped());
        let (stdout, stderr, status) = shown(&result);
        assert_eq!(status, PRINT_STATUS, "{args:?}");
        assert!(stdout.is_empty());
        assert!(stderr.starts_with(
            "fipe: error[CLI026] cli.stdout: cannot write standard output: "
        ), "{stderr}");
        assert_eq!(stderr.lines().count(), 1);
        assert!(stderr.ends_with('\n'));
    }
    assert_eq!(
        shown(&command(&dir, &["help"], closed(), closed())),
        (String::new(), String::new(), PRINT_STATUS)
    );
}

#[test]
fn a_closed_diagnostic_stream_stops_the_command_at_that_write() {
    let dir = scratch("closed-diagnostics");
    fs::write(dir.join("type.fipe"), "x: Integer = True\nx\n").unwrap();
    fs::write(dir.join("first.fipe"), "x  =   1\n").unwrap();
    fs::write(dir.join("last.fipe"), "y  =   2\n").unwrap();
    for args in [
        &["help", "error", "TYP000"][..],
        &["check", "type.fipe"],
        &["run", "type.fipe"],
        &["doc"],
        &["test"],
        &["fmt", "first.fipe", "missing.fipe", "last.fipe"],
    ] {
        assert_eq!(
            shown(&command(&dir, args, Stdio::piped(), closed())),
            (String::new(), String::new(), PRINT_STATUS),
            "{args:?}"
        );
    }
    assert_eq!(fs::read(dir.join("first.fipe")).unwrap(), b"x = 1\n");
    assert_eq!(fs::read(dir.join("last.fipe")).unwrap(), b"y  =   2\n");
}

#[test]
fn a_test_diagnostic_precedes_an_error_writing_the_summary() {
    let dir = scratch("closed-summary");
    fs::write(
        dir.join("example.fipe"),
        "## ```fipe test\n## False\n## ```\npub owner = 1\n",
    )
    .unwrap();
    let args = ["test", "example.fipe"];
    let original = fipe(&dir, &args, b"");
    assert_eq!(original.status.code(), Some(1));
    assert!(original.stderr.starts_with(b"FAIL example.fipe:1:4\n"));
    let result = command(&dir, &args, closed(), Stdio::piped());
    assert_eq!(result.status.code(), Some(PRINT_STATUS));
    assert!(result
        .stderr
        .strip_prefix(original.stderr.as_slice())
        .unwrap()
        .starts_with(b"fipe: error[CLI026] cli.stdout: "));
}

#[test]
fn a_closed_script_stream_keeps_the_host_status() {
    let dir = scratch("closed-script");
    fs::write(dir.join("value.fipe"), "42\n").unwrap();
    fs::write(dir.join("fault.fipe"), "(1).div 0\n").unwrap();
    fs::write(dir.join("two.fipe"), "a b => a\n").unwrap();
    for (file, out, err, status) in [
        ("value.fipe", closed(), Stdio::piped(), 1),
        ("fault.fipe", Stdio::piped(), closed(), 1),
        ("two.fipe", Stdio::piped(), closed(), 2),
    ] {
        assert_eq!(
            shown(&command(&dir, &["run", file], out, err)),
            (String::new(), String::new(), status),
            "{file}"
        );
    }
}

#[test]
fn test_output_keeps_the_first_write_of_a_split_line() {
    use std::os::{fd::OwnedFd, unix::net::UnixDatagram};

    let dir = scratch("test-lines");
    let source = "## ```fipe test\n## True\n## ```\npub owner = 1\n";
    fs::write(dir.join("a\nb.fipe"), source).unwrap();
    fs::write(dir.join("test.fipe"), source).unwrap();

    // A datagram shows exactly what a pipe with room for one write
    // could deliver before the next write failed.
    let long = format!("{}test.fipe", "./".repeat(506));
    for (name, first) in [("a\nb.fipe", "ok a\n"), (long.as_str(), "ok ")] {
        let (reader, writer) = UnixDatagram::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        writer.set_nonblocking(true).unwrap();
        let result = command(
            &dir,
            &["test", name],
            OwnedFd::from(writer).into(),
            Stdio::piped(),
        );
        assert!(result.status.success(), "{result:?}");
        assert!(result.stderr.is_empty());
        let mut bytes = [0; 2048];
        let n = reader.recv(&mut bytes).unwrap();
        assert_eq!(&bytes[..n], first.as_bytes());
    }
}

#[test]
fn read_only_stdout_keeps_the_command_result() {
    let dir = scratch("read-only-output");
    let path = dir.join("input");
    fs::write(&path, "keep").unwrap();
    let out = fs::File::open(&path).unwrap();
    let result = command(
        &dir,
        &["help", "error", "TYP004"],
        out.into(),
        Stdio::piped(),
    );
    assert_eq!(shown(&result), (String::new(), String::new(), 0));
    assert_eq!(fs::read(path).unwrap(), b"keep");
}
