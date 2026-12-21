//! A host module named `main` builds and runs as a module of any other
//! name does, and a fault shows the text of the source it happened in.
mod common;

use std::{fs, path::Path, process::Command};

/// One program under a host directory holding `<module>.fipe`, built
/// natively and run: its stdout, stderr and exit status.
fn built_and_run(
    module: &str,
    entry: &str,
    with: &str,
) -> (String, String, i32) {
    let dir = common::scratch(&format!("host-{module}"));
    let host = dir.join("host");
    fs::create_dir(&host).unwrap();
    fs::write(host.join(format!("{module}.fipe")), with).unwrap();
    let source = dir.join("entry.fipe");
    fs::write(&source, entry.replace("MODULE", module)).unwrap();
    let executable = dir.join("entry");
    let built = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("build")
        .arg(&source)
        .arg("--host")
        .arg(&host)
        .arg("-o")
        .arg(&executable)
        .arg("--runtime")
        .arg(common::runtime())
        .output()
        .unwrap();
    assert_eq!(built.status.code(), Some(0), "{built:?}");
    assert!(built.stderr.is_empty(), "{built:?}");
    run(&executable)
}

fn run(executable: &Path) -> (String, String, i32) {
    let ran = Command::new(executable).output().unwrap();
    (
        String::from_utf8_lossy(&ran.stdout).into_owned(),
        String::from_utf8_lossy(&ran.stderr).into_owned(),
        ran.status.code().unwrap(),
    )
}

const HOST: &str =
    "pub n = 8\npub boom: Integer -> Integer = n => fault \"in host\"\n";

/// The same program with the module named `main` and `other`: the two
/// results are equal apart from the module's name.
fn pair(entry: &str) -> ((String, String, i32), (String, String, i32)) {
    let main = built_and_run("main", entry, HOST);
    let other = built_and_run("other", entry, HOST);
    let same = |(out, error, status): &(String, String, i32)| {
        (
            out.replace("other", "main"),
            error.replace("other", "main"),
            *status,
        )
    };
    assert_eq!(same(&other), main);
    (main, other)
}

#[test]
fn a_host_module_named_main_runs_and_prints_its_value() {
    let (main, other) = pair("use MODULE\nMODULE.n\n");
    assert_eq!(main, ("8\n".into(), String::new(), 0));
    assert_eq!(other, main);
}

#[test]
fn a_fault_in_a_host_module_named_main_shows_the_module_text() {
    let (main, other) = pair("use MODULE\nMODULE.boom 3\n");
    assert_eq!(
        main,
        (
            String::new(),
            "fault in main at 2:37: error[RUN009] run.message: in host\n"
                .into(),
            1
        )
    );
    assert!(other.1.starts_with("fault in other at 2:37:"), "{other:?}");
}

#[test]
fn the_entrys_own_fault_shows_the_entry_text_beside_a_host_module_main() {
    let (main, _) = pair("use MODULE\nfault \"in entry\"\n");
    assert_eq!(
        main,
        (
            String::new(),
            "fault in main at 2:1: error[RUN009] run.message: in entry\n"
                .into(),
            1
        )
    );
}
