//! Fault positions in file modules beside the standalone REPL.
#![cfg(feature = "std")]

use std::{
    fs,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

fn file_fault(name: &str) {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("repl-{name}"));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.fipe"));
    let row = "pub boom: Integer -> Integer = n => fault \"bad\"";
    fs::write(&file, format!("\n\n\n\n\n{row}\n")).unwrap();
    let input = format!("use {name} as m\nm.boom 3\n\n:q\n");
    let mut repl = Command::new(env!("CARGO_BIN_EXE_fipe-repl"));
    if name == "commands" {
        let host = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/host");
        repl.arg("--host").arg(host);
    }
    let mut child = repl
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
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
