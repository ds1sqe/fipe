//! Interactive values, host effects and input termination.

use super::*;

#[test]
fn the_repl_shows_values_and_performs_effects_through_the_std_host() {
    let dir = scratch("repl");
    let input = b"\"hello\"\n\n\"written\\n\" | put ./out.txt\n\n\
        [1, 2] | len\n\nuse text\n\ntext.trim \"  x \"\n\n:q\n";
    let (stdout, stderr, code) = shown(&fipe(&dir, &["repl"], input));
    assert_eq!(code, 0);
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "host: adaptor/host/host/decl\nfipe> ....> \"hello\"\n\
         fipe> ....> fipe> ....> 2\nfipe> ....> fipe> ....> \"x\"\nfipe> "
    );
    assert_eq!(
        fs::read_to_string(dir.join("out.txt")).unwrap(),
        "written\n"
    );
}

#[test]
fn the_repl_starts_over_the_selected_profile_library() {
    let dir = scratch("repl-profile");
    let input = b"use std.env\n\nenv.args ()\n\n:q\n";
    let ran =
        shown(&fipe(&dir, &["repl", "--host-profile", "standard"], input));
    assert_eq!(
        ran,
        (
            "fipe> ....> fipe> ....> Ok []\nfipe> ".into(),
            String::new(),
            0
        )
    );
    let args = ["repl", "--host-profile", "standard", "--no-args"];
    let ran = shown(&fipe(&dir, &args, input));
    assert_eq!(
        ran,
        (
            "fipe> ....> fipe> ....> Err Unavailable\nfipe> ".into(),
            String::new(),
            0,
        )
    );
}

/// `fipe repl` grants time under legacy and standard, as `fipe run`
/// does (none declares no clock); a sleep parks its line until its due.
#[test]
fn the_repl_grants_time_by_profile_and_sleeps_a_line() {
    let dir = scratch("repl-time");
    let input = b"time_effects.sleep (time_types.Duration 20000000)\n\n:q\n";
    let ran =
        shown(&fipe(&dir, &["repl", "--host-profile", "standard"], input));
    let expected = ("fipe> ....> Ok ()\nfipe> ".into(), String::new(), 0);
    assert_eq!(ran, expected);
    let ran = shown(&fipe(&dir, &["repl"], input));
    let host = format!("host: adaptor/host/host/decl\n{}", expected.0);
    assert_eq!((ran.0, ran.1.as_str(), ran.2), (host, "", 0));
}

#[test]
fn repl_eof_drains_trailing_input_and_effects_without_quit() {
    let dir = scratch("repl-eof");
    let input = b"\"written\" | put ./out.txt\n\n40 + 2";
    let (stdout, stderr, code) = shown(&fipe(&dir, &["repl"], input));
    assert_eq!(code, 0);
    assert_eq!(stderr, "");
    assert!(stdout.ends_with("42\n"), "{stdout}");
    assert_eq!(fs::read_to_string(dir.join("out.txt")).unwrap(), "written");
}

#[cfg(unix)]
#[test]
fn repl_read_error_closes_before_retaining_exit_two() {
    let dir = scratch("repl-read-error");
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .arg("repl")
        .current_dir(&dir)
        .stdin(Stdio::from(fs::File::open(&dir).unwrap()))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let (stdout, stderr, code) = shown(&output);
    assert_eq!(code, 2);
    assert_eq!(stderr, "");
    assert!(
        stdout.ends_with(
            "error[REP017] repl.input-read: cannot read standard input\n"
        ),
        "{stdout}"
    );
}

#[test]
fn repl_command_refusals_keep_the_next_evaluation() {
    let dir = scratch("repl-commands");
    let input = b":bad\n:q later\n:help absent\n40 + 2";
    let output = fipe(&dir, &["repl"], input);
    assert_eq!(
        shown(&output),
        (
            "host: adaptor/host/host/decl\n\
             fipe> error[REP005] repl.unknown-command: unknown command :bad\n\
             fipe> error[REP006] repl.extra-argument: :q takes no argument, got `later`\n\
             fipe> no name `absent` in scope\nfipe> \n42\n".into(),
            String::new(), 0
        )
    );
}

fn file_fault(name: &str) {
    let dir = scratch(name);
    let file = dir.join(format!("{name}.fipe"));
    let row = "pub boom: Integer -> Integer = n => fault \"bad\"";
    fs::write(&file, format!("\n\n\n\n\n{row}\n")).unwrap();
    let input = format!("use {name} as m\nm.boom 3\n\n:q\n");
    let (stdout, stderr, code) =
        shown(&fipe(&dir, &["repl"], input.as_bytes()));
    assert_eq!(code, 0);
    assert_eq!(stderr, "");
    let expected = format!(
        "fault at {name}.fipe:6:37: error[RUN009] run.message: bad\n{row}\n{:36}^^^^^^^^^^^\n",
        ""
    );
    assert!(stdout.contains(&expected), "{stdout}");
}

#[test]
fn file_fault_in_main() {
    file_fault("main");
}

#[test]
fn file_fault_in_commands() {
    file_fault("commands");
}

#[test]
fn file_fault_in_prelude() {
    file_fault("prelude");
}
