//! Standalone arguments and file replies.

#![cfg(feature = "std")]

use std::process::Command;

fn run(args: &[&str], status: i32) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_fipe-repl"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(status));
    assert!(result.stderr.is_empty());
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn option_errors_keep_the_argument_and_usage() {
    for option in ["--cwd", "--host", "--budget", "--compile-budget"] {
        let text = run(&[option], 2);
        assert!(text.starts_with(&format!(
            "error[REP019] repl.missing-value: missing value for {option}\nusage: fipe-repl "
        )));
        assert_eq!(text.lines().count(), 2);
    }
    for (args, detail) in [
        (
            ["--strict", "what é\nnow"],
            "error[REP018] repl.option: unrecognized argument `what é\\nnow`",
        ),
        (
            ["--budget", "18446744073709551616"],
            "error[REP020] repl.budget: --budget needs an unsigned 64-bit integer, got `18446744073709551616`",
        ),
        (
            ["--compile-budget", "one\ttwo"],
            "error[REP020] repl.budget: --compile-budget needs an unsigned 64-bit integer, got `one\\ttwo`",
        ),
    ] {
        let text = run(&args, 2);
        assert!(text.starts_with(detail), "{text}");
        let mut lines = text.lines().skip(1);
        assert!(lines.next().unwrap().starts_with("usage: fipe-repl "));
        assert!(lines.next().is_none());
    }
    assert_eq!(
        run(&["--cwd", "missing é\ndir"], 2),
        "missing é\\ndir: error[REP021] repl.directory: cannot change working directory for --cwd\n"
    );
    assert_eq!(
        run(&["--cwd", ""], 2),
        "\"\": error[REP021] repl.directory: cannot change working directory for --cwd\n"
    );
}

#[test]
fn a_missing_host_file_has_a_read_error_then_a_host_error() {
    assert_eq!(
        run(&["--host", "missing é\nhost"], 0),
        "missing é\\nhost/commands.fipe: error[REP016] repl.file-read: cannot read file as UTF-8 text\n\
         missing é\\nhost/commands.fipe: error[REP015] repl.host-file: host file not found or unreadable\n\
         fipe> \n"
    );
}
