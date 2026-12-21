//! The `fipe` command: one script gives equal bytes and exit code under
//! `run` and as a built executable, the REPL shows its values and
//! performs its effects, `check` exits by the worst file, and the write
//! roots hold in each runner.

mod common;

#[path = "../../../backend/codegen-x64-elf/tests/common/runtime.rs"]
mod runtime;
use common::scratch;
use fipe_format::format;
use fipe_host_runner::{cache, load_checked, HostRun};
use fipe_semantic::decl;
use runtime::runtime;
use std::{
    ffi::OsStr,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

/// `fipe ARGS...` in `dir`, with `input` on stdin.
fn fipe(dir: &Path, args: &[&str], input: &[u8]) -> Output {
    run_exe(dir, Path::new(env!("CARGO_BIN_EXE_fipe")), args, input, &[])
}

/// Run `exe` in `dir` with arguments, input and environment.
fn run_exe(
    dir: &Path,
    exe: &Path,
    args: &[&str],
    input: &[u8],
    env: &[(&str, &str)],
) -> Output {
    let mut child = Command::new(exe)
        .args(args)
        .current_dir(dir)
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

/// As `built`, with further build options and a name of their own.
fn built_with(dir: &Path, script: &str, more: &[&str]) -> PathBuf {
    let exe = dir.join(format!("{script}{}.exe", more.concat()));
    let runtime = runtime().to_str().unwrap();
    let mut args = vec![
        "build",
        script,
        "-o",
        exe.to_str().unwrap(),
        "--runtime",
        runtime,
    ];
    args.extend(more);
    let out = fipe(dir, &args, b"");
    assert!(out.status.success(), "{out:?}");
    exe
}

/// (stdout, stderr, exit code).
fn shown(output: &Output) -> (String, String, i32) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap(),
    )
}

#[path = "../../../tests/fixtures/inspection/standard.rs"]
mod inspection;

#[test]
fn standard_sink_inspects_values_without_calling_the_host() {
    let dir = scratch("inspect-values");
    let mut host = inspection::controls(&dir);
    let path = dir.join("preview.fipe");
    fs::write(
        &path,
        include_str!("../../../tests/fixtures/inspection/preview.fipe"),
    )
    .unwrap();
    let script = load_checked(&path).unwrap();
    let (result, exit) = host.run(&script, &mut &[][..], None);
    let result = result.unwrap();
    assert!(result.trace.is_empty(), "{:?}", result.trace);
    assert_eq!(exit, 1); // The final Err writes to stderr.
    let expected = "([Reading 7], <function>)\nraw\nunwrapped\nok\n";
    assert_eq!(result.success, expected.as_bytes());
    assert_eq!(result.error, b"bad\n");
    assert_eq!(
        shown(&fipe(&dir, &["run", "preview.fipe"], b"")),
        (expected.into(), "bad\n".into(), 1)
    );
    let path = dir.join("phase.fipe");
    fs::write(&path, "use probe\nCompile ((probe.provider ()) + 2)").unwrap();
    let diagnostic =
        "phase.fipe:2:11: error[TYP042] type.limit: timing requires compile; input `probe.provider` is not pure\n";
    assert_eq!(
        shown(&fipe(&dir, &["run", "phase.fipe"], b"")),
        (String::new(), diagnostic.into(), 2)
    );
    fs::write(path, "pure = u => 1\nCompile ((pure ()) + 2)").unwrap();
    assert_eq!(
        shown(&fipe(&dir, &["run", "phase.fipe"], b"")),
        ("3\n".into(), String::new(), 0)
    );
    assert_eq!(fs::read(dir.join("calls")).unwrap(), b"");
}

#[path = "cli/cache_store.rs"]
mod cache_store;
#[path = "cli/commands.rs"]
mod commands;
#[path = "cli/declarations.rs"]
mod declarations;
#[path = "cli/entry_names.rs"]
mod entry_names;
#[path = "cli/formatting.rs"]
mod formatting;
#[path = "cli/hosts.rs"]
mod hosts;
#[path = "cli/interface.rs"]
mod interface;
#[path = "cli/interface_show.rs"]
mod interface_show;
#[path = "cli/native.rs"]
mod native;
#[cfg(unix)]
#[path = "cli/paths.rs"]
mod paths;
#[path = "cli/repl.rs"]
mod repl;
#[path = "cli/runners.rs"]
mod runners;
#[cfg(unix)]
#[path = "cli/streams.rs"]
mod streams;
