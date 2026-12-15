//! Command discovery, check exit codes and refusal before running effects.

use super::*;

#[test]
fn check_exits_by_the_worst_file() {
    let dir = scratch("check");
    fs::write(dir.join("ok.fipe"), "1 + 1\n").unwrap();
    fs::write(dir.join("bad.fipe"), "nope\n").unwrap();
    let ran = shown(&fipe(&dir, &["check", "ok.fipe"], b""));
    assert_eq!(ran, (String::new(), String::new(), 0));
    let ran = shown(&fipe(&dir, &["check", "ok.fipe", "bad.fipe"], b""));
    assert_eq!(
        ran,
        (
            String::new(),
            "bad.fipe:1:1: error[RES003] resolve.unknown-name: unknown name\n"
                .into(),
            1
        )
    );
    let both = fipe(&dir, &["check", "bad.fipe", "none.fipe"], b"");
    let (_, stderr, code) = shown(&both);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with(
            "bad.fipe:1:1: error[RES003] resolve.unknown-name: unknown name\nnone.fipe: cannot read: "
        ),
        "{stderr}"
    );
    let (_, stderr, code) = shown(&fipe(&dir, &["check"], b""));
    assert_eq!(code, 2);
    assert!(stderr.starts_with("usage: fipe run FILE"), "{stderr}");
    let (stdout, _, code) = shown(&fipe(&dir, &["help"], b""));
    assert_eq!(code, 0);
    assert!(stdout.starts_with("usage: fipe run FILE"), "{stdout}");
    let stray = fipe(&dir, &["run", "ok.fipe", "ERROR"], b"");
    let (_, stderr, code) = shown(&stray);
    assert_eq!(code, 2);
    assert_eq!(
        stderr,
        "fipe: unexpected operand ERROR; the script's arguments follow --\n"
    );
    let wrong = fipe(&dir, &["run", "ok.fipe", "--budget", "x"], b"");
    let (_, stderr, code) = shown(&wrong);
    assert_eq!(code, 2);
    assert!(stderr.starts_with("--budget takes a number\n"), "{stderr}");
}

#[test]
fn check_and_run_label_the_original_detail_at_its_source() {
    let dir = scratch("check-labels");
    for (source, expected) in [
        (
            "\"unterminated\n",
            "bad.fipe:1:1: error[LEX001] lex.unterminated-quote: unterminated quote\n",
        ),
        (
            "x = )\n",
            "bad.fipe:1:5: error[SYN002] syntax.expected: expected an expression\n",
        ),
        (
            "x: Integer = True\nx\n",
            "bad.fipe:1:14: error[TYP004] type.mismatch: expected Integer, found Bool\n",
        ),
        (
            "x: Integer = Compile (fault \"bad\")\n",
            "bad.fipe:1:14: error[CHK009] check.message: the value demanded at compile time Faults: bad\n",
        ),
    ] {
        fs::write(dir.join("bad.fipe"), source).unwrap();
        for (command, code) in [("check", 1), ("run", 2)] {
            assert_eq!(
                shown(&fipe(&dir, &[command, "bad.fipe"], b"")),
                (String::new(), expected.into(), code),
                "{command} on {source:?}"
            );
        }
    }
}

/// `run` proves the run first: one admission cannot prove is refused
/// with exit 2 before its earlier `put`, writing only a diagnostic with
/// the entry as run context, and never runs on the trusted path.
#[test]
fn run_refuses_an_unproved_script_before_any_effect() {
    let dir = scratch("refused");
    fs::write(
        dir.join("unproved.fipe"),
        "type B<T>: Show { v: T }\nimpl B<a>: Show { show = self => \"b\" }\nput ./touched \"x\"\nn = len (show (B 1))\ncount: String -> Integer = s => len s\ncount\n",
    )
    .unwrap();
    let ran = shown(&fipe(&dir, &["run", "unproved.fipe"], b"input"));
    assert_eq!(
        ran,
        (
            String::new(),
            "the run is not admitted for unproved.fipe: admission cannot \
             follow every host call this code may make\n"
                .into(),
            2
        )
    );
    assert!(!dir.join("touched").exists());
}

#[test]
fn command_discovery_reports_version_help_and_usage_without_running() {
    let dir = scratch("command-discovery");
    let version = fipe(&dir, &["--version"], b"");
    assert_eq!(version.status.code(), Some(0));
    assert_eq!(
        version.stdout,
        format!("fipe {}\n", env!("CARGO_PKG_VERSION")).as_bytes()
    );
    assert!(version.stderr.is_empty());
    for args in [
        &["--help"][..],
        &["-h"],
        &["help"],
        &["help", "ignored"],
        &["--help", "ignored"],
    ] {
        let output = fipe(&dir, args, b"");
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        assert!(output.stdout.starts_with(b"usage: fipe run FILE"));
    }
    for args in [
        &["--version", "extra"][..],
        &["--unknown"],
        &["run", "--version"],
    ] {
        let output = fipe(&dir, args, b"");
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}
