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
            "bad.fipe:1:1: error[RES003] resolve.unknown-name: unknown name\nnone.fipe: error[HST001] host.read: cannot read: "
        ),
        "{stderr}"
    );
    let (_, stderr, code) = shown(&fipe(&dir, &["check"], b""));
    assert_eq!(code, 2);
    assert!(stderr.starts_with("error[CLI009] cli.missing-source: missing source file\nusage: fipe run FILE"), "{stderr}");
    let (stdout, _, code) = shown(&fipe(&dir, &["help"], b""));
    assert_eq!(code, 0);
    assert!(stdout.starts_with("usage: fipe run FILE"), "{stdout}");
    let stray = fipe(&dir, &["run", "ok.fipe", "ERROR"], b"");
    let (_, stderr, code) = shown(&stray);
    assert_eq!(code, 2);
    assert_eq!(
        stderr,
        "fipe: error[CLI010] cli.script-operand: unexpected operand ERROR; the script's arguments follow --\n"
    );
    let wrong = fipe(&dir, &["run", "ok.fipe", "--budget", "x"], b"");
    let (_, stderr, code) = shown(&wrong);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with(
            "error[CLI006] cli.budget: --budget takes a number, got x\n"
        ),
        "{stderr}"
    );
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
            "the run is not admitted for unproved.fipe: error[ADM019] \
             admission.incomplete: admission cannot follow every call \
             this code may make\n"
                .into(),
            2
        )
    );
    assert!(!dir.join("touched").exists());
}

#[test]
fn multiple_input_spots_refuse_the_run_before_execution() {
    let dir = scratch("input-arity");
    fs::write(dir.join("arity.fipe"), "a b => a\n").unwrap();
    let ran = shown(&fipe(&dir, &["run", "arity.fipe"], b"input"));
    assert_eq!(
        ran,
        (
            String::new(),
            "the run is not admitted for arity.fipe: error[ADM010] \
             admission.input-arity: this function has 2 open spots but \
             input fills exactly one\n"
                .into(),
            2
        )
    );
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
        &["help", "error", "TYP004", "extra"],
        &["--help", "error", "TYP004"],
        &["-h", "error"],
    ] {
        let output = fipe(&dir, args, b"");
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        assert!(output.stdout.starts_with(b"usage: fipe run FILE"));
        assert!(shown(&output)
            .0
            .contains("       fipe help error [ID|CODE]\n"));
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

#[test]
fn help_explains_each_error_by_id_and_code() {
    let dir = scratch("help-error");
    for family in fipe::error::families() {
        for entry in *family {
            let lookup = |key| fipe(&dir, &["help", "error", key], b"");
            let by_id = lookup(entry.id);
            let by_code = lookup(entry.code);
            for output in [&by_id, &by_code] {
                assert!(output.status.success(), "{output:?}");
                assert!(output.stderr.is_empty(), "{output:?}");
            }
            assert_eq!(by_id.stdout, by_code.stdout, "{}", entry.id);
            let text = String::from_utf8(by_id.stdout).unwrap();
            assert!(text.lines().all(|line| line.len() <= 80), "{text}");
            let header = format!("{}\nKind: {}\n", entry.label(), entry.kind);
            let body = text.strip_prefix(&header).unwrap();
            let (summary, rest) = body.split_once("\n\nWhy\n").unwrap();
            let (why, fix) = rest.split_once("\n\nFix\n").unwrap();
            assert_eq!(summary.replace('\n', " "), entry.summary);
            assert_eq!(why.replace('\n', " "), entry.why);
            assert_eq!(fix.trim_end().replace('\n', " "), entry.fix);
        }
    }
}

#[test]
fn help_error_lists_families_and_counts() {
    let dir = scratch("help-families");
    let (text, stderr, code) = shown(&fipe(&dir, &["help", "error"], b""));
    assert_eq!(code, 0);
    assert!(stderr.is_empty());
    let mut lines = text.lines();
    let header = lines.next().unwrap();
    assert!(header
        .split_whitespace()
        .eq(["Prefix", "Segment", "Entries"]));
    for row in [
        "LEX lex 4",
        "SYN syntax 15",
        "DOC doc 5",
        "WRN warning 1",
        "CHK check 11",
        "RES resolve 23",
        "TYP type 48",
        "DCL decl 10",
        "ADM admission 36",
        "RUN run 19",
        "LIB library 13",
        "ART artifact 22",
        "HST host 24",
        "ANA analysis 4",
        "REP repl 22",
        "NAT native 72",
        "CLI cli 168",
    ] {
        let fields = lines.next().unwrap().split_whitespace();
        assert!(fields.eq(row.split_whitespace()), "{text}");
    }
    assert!(lines.next().unwrap().contains("fipe help error ID"));
    assert_eq!(lines.next(), None);
}

#[test]
fn help_error_counts_stand_in_one_column() {
    let dir = scratch("help-columns");
    let (text, _, _) = shown(&fipe(&dir, &["help", "error"], b""));
    let rows: Vec<&str> = text.lines().take(18).collect();
    // The segment column is as wide as the longest segment, `admission`.
    assert_eq!(rows[0], "Prefix  Segment    Entries");
    assert_eq!(rows[5], "CHK     check           11");
    assert_eq!(rows[9], "ADM     admission       36");
    assert!(rows.iter().all(|row| row.len() == rows[0].len()), "{text}");
}

#[test]
fn help_error_requires_an_exact_id_or_code() {
    let dir = scratch("help-unknown");
    for key in ["TYP000", "typ004", "Type.mismatch", "type.missing"] {
        let output = fipe(&dir, &["help", "error", key], b"");
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(
            shown(&output).1,
            format!(
                "error[CLI025] cli.error-key: unknown error key '{key}'\nRun 'fipe help error' to list the families.\n"
            )
        );
    }
}

#[test]
fn profile_usage_is_the_same_on_help_and_after_a_refusal() {
    let dir = scratch("profile-usage");
    let (usage, error, status) = shown(&fipe(&dir, &["help"], b""));
    assert_eq!((error.as_str(), status), ("", 0));
    for line in [
        "fipe run FILE --host-profile standard [--budget N] [-- [ARG...]]",
        "fipe run FILE --host-profile standard [--budget N] --no-args [--]",
        "fipe run FILE --host-profile none [--budget N] [--]",
        "fipe repl --host-profile standard [--no-args] [--strict] \
         [--budget N] [--compile-budget N]",
        "fipe repl --host-profile none [--strict] [--budget N] [--compile-budget N]",
    ] {
        assert!(usage.lines().any(|s| s.trim_start() == line), "{line}");
    }
    for (args, detail) in [
        (&[][..], "error[CLI001] cli.missing-command: expected a command"),
        (&["other"], "error[CLI002] cli.command: unknown command other"),
        (&["--version", "now"], "error[CLI003] cli.version-operand: unexpected argument after --version: now"),
        (&["run", "--x"], "error[CLI004] cli.option: unknown option --x"),
        (&["repl", "x"], "error[CLI012] cli.repl-operand: unexpected operand x"),
    ] {
        assert_eq!(
            shown(&fipe(&dir, args, b"")),
            (String::new(), format!("{detail}\n{usage}"), 2)
        );
    }
}

#[cfg(unix)]
#[test]
fn command_fields_quote_the_original_argument_bytes() {
    use std::os::unix::ffi::OsStrExt;

    let dir = scratch("command-fields");
    let raw = OsStr::from_bytes(b"Sam's caf\xc3\xa9\n\t\xe2\x80\xa8\\n\xff");
    let shown_arg = r"'Sam\'s café\n\t\u{2028}\\n\xff'";
    for (args, expected) in [
        (
            &["help", "error"][..],
            format!(
                "error[CLI025] cli.error-key: unknown error key {shown_arg}\n\
                     Run 'fipe help error' to list the families.\n"
            ),
        ),
        (
            &["run", "main.fipe"][..],
            format!(
                "fipe: error[CLI010] cli.script-operand: unexpected operand \
                     {shown_arg}; the script's arguments follow --\n"
            ),
        ),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_fipe"))
            .current_dir(&dir)
            .args(args)
            .arg(raw)
            .output()
            .unwrap();
        assert_eq!(shown(&result), (String::new(), expected, 2));
    }
}
