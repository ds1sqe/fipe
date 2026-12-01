//! The `fipe` command: one script gives equal bytes and exit code under
//! `run` and as a built executable, the REPL shows its values and
//! performs its effects, `check` exits by the worst file, and the write
//! roots hold in each runner.
use std::{
    ffi::OsStr,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::OnceLock,
};

/// A fresh directory `name` under the tests' target directory.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// `libfipe_native_rt.a`, built once per test binary in its own target
/// directory, in the test's own profile.
fn runtime() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("runtime");
        let release = !cfg!(debug_assertions);
        let status = Command::new(env!("CARGO"))
            .args(["build", "--locked", "--offline", "--manifest-path"])
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../native/runtime/Cargo.toml"),
            )
            .arg("--target-dir")
            .arg(&target)
            .args(release.then_some("--release"))
            .status()
            .unwrap();
        assert!(status.success(), "the runtime does not build");
        let profile = if release { "release" } else { "debug" };
        target.join(profile).join("libfipe_native_rt.a")
    })
}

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

/// The executable `fipe build` makes of `script` in `dir`.
fn built(dir: &Path, script: &str) -> PathBuf {
    built_with(dir, script, &[])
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

#[cfg(target_os = "linux")]
#[test]
fn shebang_script_runs_after_formatting_with_leading_module_docs() {
    use std::os::unix::fs::{symlink, PermissionsExt as _};

    let dir = scratch("shebang-docs");
    symlink(env!("CARGO_BIN_EXE_fipe"), dir.join("fipe")).unwrap();
    let script = dir.join("main.fipe");
    fs::write(
        &script,
        "#!/usr/bin/env -S fipe run\n# License.\n\n## Module.\n\n## Identity.\npub identity = x => x\nidentity 42\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let formatted = fipe(&dir, &["fmt", "--body=expanded", "main.fipe"], b"");
    assert!(formatted.status.success(), "{formatted:?}");
    assert!(fs::read_to_string(&script)
        .unwrap()
        .starts_with("#!/usr/bin/env -S fipe run\n"));
    let mut paths = vec![dir.clone()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let output = Command::new(&script)
        .current_dir(&dir)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .unwrap();
    assert_eq!(shown(&output), ("42\n".into(), String::new(), 0));
}

#[test]
fn run_and_the_built_executable_give_equal_bytes_and_exit_codes() {
    let dir = scratch("agree");
    let scripts: &[(&str, &str, &[&str], &[u8])] = &[
        (
            "ok.fipe",
            "\"hello\"\n\"written\\n\" | put ./out.txt\n[1, 2] | len\n",
            &[],
            b"",
        ),
        ("err.fipe", "Err \"bad\"\n", &[], b""),
        ("fault.fipe", "(1).div 0\n", &[], b""),
        ("input.fipe", "s => s | lines | len\n", &[], b"a\nb\n"),
        (
            "args.fipe",
            "use cli\ncli.args | join \" \"\n",
            &["a", "b"],
            b"",
        ),
        // The last line takes no String or Vec<U8>: refused before any
        // effect, so the file is not written.
        (
            "refused.fipe",
            "\"x\" | put ./effect.txt\nn => n + 1\n",
            &[],
            b"1\n",
        ),
    ];
    let expected = [
        ("hello\n2\n", "", 0),
        ("", "bad\n", 1),
        ("", "fault in main at 1:1: division by zero\n", 1),
        ("2\n", "", 0),
        ("a b\n", "", 0),
        (
            "",
            "fault in main at 2:1: host: host input enters only a String \
             or Vec<U8> spot\n",
            2,
        ),
    ];
    for ((script, text, args, input), expected) in scripts.iter().zip(expected)
    {
        fs::write(dir.join(script), text).unwrap();
        let expected = (expected.0.into(), expected.1.into(), expected.2);
        let _ = fs::remove_file(dir.join("out.txt"));
        let mut run_args = vec!["run", script, "--"];
        run_args.extend(args.iter());
        let ran = shown(&fipe(&dir, &run_args, input));
        assert_eq!(ran, expected, "{script} under run");
        if *script == "ok.fipe" {
            let written = fs::read_to_string(dir.join("out.txt")).unwrap();
            assert_eq!(written, "written\n");
        }
        for more in [&[][..], &["--llvm"]] {
            let _ = fs::remove_file(dir.join("out.txt"));
            let exe = built_with(&dir, script, more);
            let ran = shown(&run_exe(&dir, &exe, args, input, &[]));
            assert_eq!(ran, expected, "{script} as an executable {more:?}");
            if *script == "ok.fipe" {
                let written = fs::read_to_string(dir.join("out.txt")).unwrap();
                assert_eq!(written, "written\n");
            }
        }
    }
    assert!(!dir.join("effect.txt").exists());
    // A script that does not check: its diagnostics and exit 2 from
    // both `run` and `build`.
    fs::write(dir.join("bad.fipe"), "nope\n").unwrap();
    let ran = shown(&fipe(&dir, &["run", "bad.fipe"], b""));
    assert_eq!(
        ran,
        (String::new(), "bad.fipe:1:1: unknown name\n".into(), 2)
    );
    let built = fipe(&dir, &["build", "bad.fipe", "-o", "bad.exe"], b"");
    assert_eq!(shown(&built), ran);
}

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
        "host: tools/host/decl\nfipe> ....> \"hello\"\nfipe> ....> fipe> \
         ....> 2\nfipe> ....> fipe> ....> \"x\"\nfipe> "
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
    assert_eq!(ran.0, "host: tools/host/decl\nfipe> ....> Ok ()\nfipe> ");
    assert_eq!((ran.1.as_str(), ran.2), ("", 0));
}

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
        (String::new(), "bad.fipe:1:1: unknown name\n".into(), 1)
    );
    let both = fipe(&dir, &["check", "bad.fipe", "none.fipe"], b"");
    let (_, stderr, code) = shown(&both);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with(
            "bad.fipe:1:1: unknown name\nnone.fipe: cannot read: "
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
fn writes_outside_the_roots_are_refused_in_each_runner_unless_allowed() {
    let root = scratch("roots");
    let dir = root.join("work");
    let other = root.join("other");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&other).unwrap();
    let script = "\"x\" | put ../other/esc.txt\n";
    fs::write(dir.join("esc.fipe"), script).unwrap();
    let refused = (
        String::new(),
        String::from(
            "fault in main at 1:7: host: ../other/esc.txt is outside the \
             write roots\n",
        ),
        1,
    );
    assert_eq!(shown(&fipe(&dir, &["run", "esc.fipe"], b"")), refused);
    assert!(!other.join("esc.txt").exists());
    let allowed = ["run", "esc.fipe", "--allow-write", "../other"];
    let ran = fipe(&dir, &allowed, b"");
    assert_eq!(shown(&ran), (String::new(), String::new(), 0));
    assert_eq!(fs::read_to_string(other.join("esc.txt")).unwrap(), "x");
    fs::remove_file(other.join("esc.txt")).unwrap();
    let exe = built(&dir, "esc.fipe");
    assert_eq!(shown(&run_exe(&dir, &exe, &[], b"", &[])), refused);
    assert!(!other.join("esc.txt").exists());
    let allowed = [("FIPE_ALLOW_WRITE", "../other")];
    let ran = run_exe(&dir, &exe, &[], b"", &allowed);
    assert_eq!(shown(&ran), (String::new(), String::new(), 0));
    assert_eq!(fs::read_to_string(other.join("esc.txt")).unwrap(), "x");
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
    assert!(stdout.ends_with("cannot read standard input\n"), "{stdout}");
}

/// `fipe run` and native Std grant every time group; a program whose
/// values carry an `Instant` runs natively as it runs.
#[cfg(target_os = "linux")]
#[test]
fn time_is_granted_and_an_instant_runs_natively() {
    let dir = scratch("time-standard");
    let script = "start = time_effects.monotonic_now ()\n1\n";
    fs::write(dir.join("instant.fipe"), script).unwrap();
    let native = built(&dir, "instant.fipe");
    for out in [
        fipe(&dir, &["run", "instant.fipe"], b""),
        run_exe(&dir, &native, &[], b"", &[]),
    ] {
        assert_eq!(shown(&out), ("1\n".into(), String::new(), 0));
    }
    let script = "time_effects.sleep (time_types.Duration 1000000)\n\
                  time_effects.wall_now ()\n";
    fs::write(dir.join("wall.fipe"), script).unwrap();
    let native = built(&dir, "wall.fipe");
    for out in [
        fipe(&dir, &["run", "wall.fipe"], b""),
        run_exe(&dir, &native, &[], b"", &[]),
    ] {
        let (stdout, stderr, exit) = shown(&out);
        assert_eq!((stderr.as_str(), exit), ("", 0), "{stdout}");
        assert!(stdout.trim().parse::<i64>().unwrap() > 0, "{stdout}");
    }
}

/// A Carried program (an unused function over `Instant`) whose Prelude
/// word or walk reaches a written row pays one full price on the checked
/// `run`, the Standalone VM and natively: the checked machine's type of
/// the receiver selects the row without fuel.
#[cfg(target_os = "linux")]
#[test]
fn carried_written_rows_pay_one_price_on_every_machine() {
    const CARRIED: &str = "use time_types\n\
                           f: time_types.Instant -> Integer = _ => 1\n";
    const L: &str =
        "type L: Len { n: I64 }\nimpl L: Len { len = self => 99 }\n";
    let dispatch = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../native/tests/fixtures/drift/dispatch.fipe"),
    )
    .unwrap();
    let dir = scratch("carried-written-rows");
    let header: Vec<(String, String)> = fipe_host::sources()
        .iter()
        .map(|(name, text)| ((*name).to_string(), (*text).to_string()))
        .collect();
    for (name, body, price) in [
        ("len", format!("{L}len (L 1)\n"), 15),
        ("size", format!("{L}size = x => len x\nsize (L 1)\n"), 21),
        ("map-len", format!("{L}[L 1] | map len\n"), 28),
        (
            "concat",
            "type K: Concat { n: Integer }\n\
             impl K: Concat { concat = other self => K (self.n + other.n) }\n\
             (concat (K 1) (K 2)).n\n"
                .to_string(),
            35,
        ),
        ("dispatch", dispatch, 281),
    ] {
        let main = format!("{CARRIED}{body}");
        let (unit, _) = fipe_native::codec::Unit::new_checked(
            &main,
            header.clone(),
            vec![],
        )
        .unwrap();
        let code = unit.standalone().unwrap();
        assert_eq!(
            code.native_route(&[]),
            Ok(fipe::check::NativeRoute::Carried),
            "{name}"
        );
        let standalone = code.with_data_machine(None, |_, machine| {
            assert!(matches!(
                machine.start(None).unwrap(),
                fipe::embed::Outcome::Done(Ok(_))
            ));
            machine.charged()
        });
        assert_eq!(standalone, price, "{name}: Standalone");
        let file = format!("{name}.fipe");
        fs::write(dir.join(&file), &main).unwrap();
        let exe = built(&dir, &file);
        let full = shown(&fipe(&dir, &["run", &file], b""));
        assert_eq!(full.2, 0, "{name}: {full:?}");
        for budget in [price, price - 1] {
            let enough = budget == price;
            let budget = budget.to_string();
            let run =
                shown(&fipe(&dir, &["run", &file, "--budget", &budget], b""));
            let env = [("FIPE_BUDGET", budget.as_str())];
            let native = shown(&run_exe(&dir, &exe, &[], b"", &env));
            assert_eq!(run == full, enough, "{name} {budget}: run {run:?}");
            assert_eq!(native == full, enough, "{name} {budget}: {native:?}");
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn output_failure_stops_direct_native_and_llvm_before_the_next_effect() {
    let dir = scratch("output-failure");
    let script = "output.fipe";
    fs::write(dir.join(script), "\"before\"\nput ./after \"no\"\n").unwrap();
    let native = built(&dir, script);
    let llvm = built_with(&dir, script, &["--llvm"]);
    for (exe, args) in [
        (Path::new(env!("CARGO_BIN_EXE_fipe")), vec!["run", script]),
        (native.as_path(), vec![]),
        (llvm.as_path(), vec![]),
    ] {
        let failed = Command::new(exe)
            .args(&args)
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(
                fs::OpenOptions::new()
                    .write(true)
                    .open("/dev/full")
                    .unwrap(),
            ))
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(failed.status.code(), Some(1), "{failed:?}");
        assert!(!dir.join("after").exists());
        let healthy = run_exe(&dir, exe, &args, b"", &[]);
        assert_eq!(healthy.status.code(), Some(0), "{healthy:?}");
        assert_eq!(healthy.stdout, b"before\n");
        assert_eq!(fs::read(dir.join("after")).unwrap(), b"no");
        fs::remove_file(dir.join("after")).unwrap();
    }
    let terminal = "terminal.fipe";
    fs::write(dir.join(terminal), "42\n").unwrap();
    let native = built(&dir, terminal);
    let llvm = built_with(&dir, terminal, &["--llvm"]);
    for (exe, args) in [
        (Path::new(env!("CARGO_BIN_EXE_fipe")), vec!["run", terminal]),
        (native.as_path(), vec![]),
        (llvm.as_path(), vec![]),
    ] {
        let failed = Command::new(exe)
            .args(args)
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(
                fs::OpenOptions::new()
                    .write(true)
                    .open("/dev/full")
                    .unwrap(),
            ))
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    }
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

fn fmt_command(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fipe"))
        .arg("fmt")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn fmt_formats_checks_and_keeps_failed_inputs_unchanged() {
    let dir = scratch("fmt-files");
    let good = dir.join("good.fipe");
    let bad = dir.join("bad.fipe");
    fs::write(&good, "x  =   missing\n").unwrap();
    fs::write(&bad, "x = = 1\n").unwrap();
    let output = fmt_command(&["--check".as_ref(), good.as_os_str()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read_to_string(&good).unwrap(), "x  =   missing\n");
    assert_eq!(
        fmt_command(&[good.as_os_str(), bad.as_os_str()])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(fs::read_to_string(&good).unwrap(), "x = missing\n");
    assert_eq!(fs::read_to_string(&bad).unwrap(), "x = = 1\n");
    assert_eq!(
        fmt_command(&["--check".as_ref(), good.as_os_str()])
            .status
            .code(),
        Some(0)
    );
    fs::write(dir.join("bytes.fipe"), [255]).unwrap();
    assert_eq!(
        fmt_command(&[bad.as_os_str(), dir.join("bytes.fipe").as_os_str()])
            .status
            .code(),
        Some(2)
    );
    for args in [
        vec![],
        vec!["--unknown".as_ref()],
        vec!["-".as_ref()],
        vec!["--check".as_ref(), "--check".as_ref(), good.as_os_str()],
    ] {
        assert_eq!(fmt_command(&args).status.code(), Some(2));
    }
}

#[test]
fn fmt_readonly_clean_and_check_do_not_require_writing() {
    let dir = scratch("fmt-readonly");
    let path = dir.join("a.fipe");
    fs::write(&path, "x = 1\n").unwrap();
    let permissions = fs::metadata(&path).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    assert_eq!(fmt_command(&[path.as_os_str()]).status.code(), Some(0));
    assert_eq!(
        fmt_command(&["--check".as_ref(), path.as_os_str()])
            .status
            .code(),
        Some(0)
    );
    fs::set_permissions(&path, permissions.clone()).unwrap();
    fs::write(&path, "x  =  1\n").unwrap();
    let mut readonly = fs::metadata(&path).unwrap().permissions();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    assert_eq!(
        fmt_command(&["--check".as_ref(), path.as_os_str()])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(fmt_command(&[path.as_os_str()]).status.code(), Some(2));
    assert_eq!(fs::read_to_string(&path).unwrap(), "x  =  1\n");
    fs::set_permissions(&path, permissions).unwrap();
}

#[cfg(unix)]
#[test]
fn fmt_exact_os_paths_permissions_and_symlinks() {
    use std::os::unix::{
        ffi::OsStringExt,
        fs::{symlink, PermissionsExt},
    };
    let dir = scratch("fmt-os-paths");
    let name = std::ffi::OsString::from_vec(b"bad-\xff.fipe".to_vec());
    let path = dir.join(&name);
    let neighbor = dir.join(name.to_string_lossy().as_ref());
    fs::write(&path, "x  =  1\n").unwrap();
    fs::write(&neighbor, "neighbor bytes").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    assert_eq!(fmt_command(&[path.as_os_str()]).status.code(), Some(0));
    assert_eq!(fs::read_to_string(&path).unwrap(), "x = 1\n");
    assert_eq!(fs::read_to_string(&neighbor).unwrap(), "neighbor bytes");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
    let link = dir.join("link");
    symlink(&path, &link).unwrap();
    assert_eq!(fmt_command(&[link.as_os_str()]).status.code(), Some(2));
    assert_eq!(fmt_command(&[dir.as_os_str()]).status.code(), Some(2));
    let dash = dir.join("-dash.fipe");
    fs::write(&dash, "x  =  1\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .current_dir(&dir)
        .args(["fmt", "--", "-dash.fipe"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(fs::read_dir(&dir).unwrap().all(|entry| !entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".fipe-fmt-")));
}

#[test]
fn fmt_refuses_unsafe_mixed_literal_without_writing() {
    let path = scratch("fmt-mixed-literal").join("mixed.fipe");
    let original = "x = 1\r\ns = re'one\ntwo'\r\n";
    fs::write(&path, original).unwrap();
    assert_eq!(fmt_command(&[path.as_os_str()]).status.code(), Some(1));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn fmt_unsupported_option_keeps_quotes_and_escaped_control_characters() {
    let output = fmt_command(&[std::ffi::OsStr::new("--bad\n\"")]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        output.stderr,
        b"fipe fmt: unsupported option \"--bad\\n\\\"\"\n"
    );
}

#[test]
fn fmt_layout_option_errors_escape_control_characters() {
    let output = fmt_command(&[std::ffi::OsStr::new("--bad\n\t=value")]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        output.stderr,
        b"fipe fmt: bad\\n\\t: unknown formatting option or style\n"
    );
}

/// Export paths stay OS strings, as formatting paths do.
fn export_declarations(arguments: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fipe"))
        .arg("host-declarations")
        .args(arguments)
        .output()
        .unwrap()
}
fn assert_exported(directory: &Path) {
    let mut names: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "cli.fipe",
            "commands.fipe",
            "fs.fipe",
            "sys.fipe",
            "text.fipe",
            "time_effects.fipe",
            "time_types.fipe"
        ]
        .map(std::ffi::OsString::from)
    );
    for (namespace, source) in fipe_host::sources() {
        assert_eq!(
            fs::read(directory.join(format!("{namespace}.fipe"))).unwrap(),
            source.as_bytes()
        );
    }
}
#[test]
fn host_declarations_exports_exact_sources_and_preserves_existing_destination()
{
    let root = scratch("host-declarations-exact");
    let directory = root.join("standard");
    let output = export_declarations(&[directory.as_os_str()]);
    assert_eq!(shown(&output), (String::new(), String::new(), 0));
    assert_exported(&directory);
    fs::write(directory.join("sentinel"), b"keep").unwrap();
    let output = export_declarations(&[directory.as_os_str()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains(directory.display().to_string().as_str()));
    assert_eq!(fs::read(directory.join("sentinel")).unwrap(), b"keep");
    for (namespace, source) in fipe_host::sources() {
        assert_eq!(
            fs::read(directory.join(format!("{namespace}.fipe"))).unwrap(),
            source.as_bytes()
        );
    }
}
#[test]
fn host_declarations_refuses_bad_arity_and_invalid_parents_without_success() {
    let root = scratch("host-declarations-errors");
    for arguments in [vec![], vec![root.as_os_str(), root.as_os_str()]] {
        let output = export_declarations(&arguments);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"usage: fipe host-declarations DIR\n");
    }
    for option in ["--help", "--bad"] {
        let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
            .current_dir(&root)
            .args(["host-declarations", option])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stderr, b"usage: fipe host-declarations DIR\n");
        assert!(output.stdout.is_empty());
        assert!(!root.join(option).exists());
    }
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .current_dir(&root)
        .args(["host-declarations", "./-name"])
        .output()
        .unwrap();
    assert_eq!(shown(&output), (String::new(), String::new(), 0));
    assert_exported(&root.join("-name"));
    let file = root.join("file");
    fs::write(&file, b"unchanged").unwrap();
    for path in [file.clone(), file.join("child"), root.join("missing/child")] {
        let output = export_declarations(&[path.as_os_str()]);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("fipe host-declarations:"));
        assert!(error.contains(path.display().to_string().as_str()));
    }
    assert_eq!(fs::read(file).unwrap(), b"unchanged");
    assert!(!root.join("missing").exists());
}
#[cfg(unix)]
#[test]
fn host_declarations_preserves_non_utf8_paths_and_refuses_symlink_destination()
{
    use std::os::unix::{ffi::OsStringExt, fs::symlink};
    let root = scratch("host-declarations-os-path");
    let directory =
        root.join(std::ffi::OsString::from_vec(b"standard-\xff".to_vec()));
    let output = export_declarations(&[directory.as_os_str()]);
    assert_eq!(shown(&output), (String::new(), String::new(), 0));
    assert_exported(&directory);
    let link = root.join("link");
    symlink(&directory, &link).unwrap();
    let output = export_declarations(&[link.as_os_str()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_exported(&directory);
}

fn native_build_command(
    dir: &Path,
    arguments: &[&str],
    runtime: Option<&Path>,
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fipe"));
    command
        .arg("build")
        .args(arguments)
        .current_dir(dir)
        .env_remove("FIPE_NATIVE_RT")
        .env_remove("FIPE_CLANG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(runtime) = runtime {
        command.env("FIPE_NATIVE_RT", runtime);
    }
    command.output().unwrap()
}

fn assert_native_build_files(dir: &Path) {
    assert!(!dir.join("fresh.exe").exists());
    assert!(!dir.join("fresh.o").exists());
    assert!(!dir.join("existing.o").exists());
    assert_eq!(fs::read(dir.join("existing.exe")).unwrap(), b"keep output");
    assert_eq!(fs::read(dir.join("runtime.a")).unwrap(), b"keep runtime");
}

fn assert_unsupported_native_build(
    dir: &Path,
    arguments: &[&str],
    runtime: Option<&Path>,
) {
    assert_eq!(
        shown(&native_build_command(dir, arguments, runtime)),
        (
            String::new(),
            "fipe: native builds are supported only on x86-64 Linux\n".into(),
            1,
        )
    );
    assert_native_build_files(dir);
}

#[test]
fn native_build_rejects_unsupported_hosts_before_effects() {
    let dir = scratch("native-platform");
    fs::write(dir.join("ok.fipe"), "1\n").unwrap();
    fs::write(dir.join("bad.fipe"), "nope\n").unwrap();
    fs::write(dir.join("runtime.a"), b"keep runtime").unwrap();
    fs::write(dir.join("existing.exe"), b"keep output").unwrap();
    let (usage, error, status) = shown(&fipe(&dir, &["help"], b""));
    assert!(error.is_empty());
    assert_eq!(status, 0);
    for (arguments, expected) in [
        (&[][..], usage.clone()),
        (&["ok.fipe"][..], usage.clone()),
        (&["--bad"][..], format!("unknown option --bad\n{usage}")),
        (
            &["ok.fipe", "extra.fipe", "-o", "fresh.exe"][..],
            usage.clone(),
        ),
        (&["ok.fipe", "-o"][..], format!("-o takes a value\n{usage}")),
    ] {
        assert_eq!(
            shown(&native_build_command(&dir, arguments, None)),
            (String::new(), expected, 2)
        );
        assert_native_build_files(&dir);
    }
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        assert_eq!(
            shown(&native_build_command(
                &dir,
                &["ok.fipe", "-o", "fresh.exe"],
                None,
            )),
            (
                String::new(),
                "fipe: no runtime: pass --runtime or set FIPE_NATIVE_RT\n"
                    .into(),
                1,
            )
        );
        assert_native_build_files(&dir);
        return;
    }
    let runtime = dir.join("runtime.a");
    for llvm in [false, true] {
        let mut arguments = vec!["ok.fipe", "-o", "fresh.exe"];
        if llvm {
            arguments.push("--llvm");
        }
        assert_unsupported_native_build(&dir, &arguments, None);
        assert_unsupported_native_build(&dir, &arguments, Some(&runtime));
        arguments.extend(["--runtime", "runtime.a"]);
        assert_unsupported_native_build(&dir, &arguments, None);
        for script in ["missing.fipe", "bad.fipe"] {
            arguments[0] = script;
            assert_unsupported_native_build(&dir, &arguments, None);
        }
        arguments[0] = "ok.fipe";
        arguments[2] = "existing.exe";
        assert_unsupported_native_build(&dir, &arguments, None);
    }
}

#[test]
fn fmt_optional_layouts_share_core_options_and_validate_before_writing() {
    let path = scratch("fmt-layout-options").join("input.fipe");
    let source = "type C { short: I64, longer: String }\npub f: I64 -> I64 = x => if x == 0 { 1 } else { x }\nresult = xs | a |: b |! c || d && e\n";
    for width in [17, 80] {
        std::fs::write(&path, source).unwrap();
        let width_flag = format!("--width={width}");
        let mut args = vec![
            "--signature=aligned-arrow".as_ref(),
            "--fields=value-end".as_ref(),
            "--body=expanded".as_ref(),
            "--pipes=indented".as_ref(),
            width_flag.as_ref(),
            path.as_os_str(),
        ];
        let mut options = fipe::format::Options {
            width,
            ..fipe::format::Options::default()
        };
        for (key, value) in [
            ("signature", "aligned-arrow"),
            ("fields", "value-end"),
            ("body", "expanded"),
            ("pipes", "indented"),
        ] {
            options.set(key, value).unwrap();
        }
        let expected = fipe::format::format_with(source, options).unwrap();
        args.insert(0, "--check".as_ref());
        assert_eq!(fmt_command(&args).status.code(), Some(1));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
        args.remove(0);
        assert_eq!(fmt_command(&args).status.code(), Some(0));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        args.insert(0, "--check".as_ref());
        assert_eq!(fmt_command(&args).status.code(), Some(0));
        for invalid in [
            "--body=wide",
            "--fields=bad",
            "--width=0",
            "--unknown=value",
        ] {
            assert_eq!(
                fmt_command(&[invalid.as_ref(), path.as_os_str()])
                    .status
                    .code(),
                Some(2)
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        }
    }
}

#[test]
fn fmt_docs_layouts_share_core_keep_rich_crlf_and_do_not_execute_fences() {
    let directory = scratch("fmt-doc-layouts");
    let path = directory.join("input.fipe");
    let source = "## Arithmetic.\n\n## - x: Résumé [`f`] 😀  \n##   \\ \n##   \\ | Input | Meaning |\n##   \\ |---|---|\n##   \\ ```fipe test\n##   \\ false\n##   \\ ```\npub f: I64 -> I64 = x => x + 1\nf 2\n".replace('\n', "\r\n");
    for style in [
        "preserve",
        "entries",
        "staircase-named",
        "staircase",
        "beside",
    ] {
        fs::write(&path, &source).unwrap();
        let flag = format!("--docs={style}");
        let mut options = fipe::format::Options::default();
        options.set("docs", style).unwrap();
        options.set("signature", "aligned-arrow").unwrap();
        options.set("body", "expanded").unwrap();
        let expected = fipe::format::format_with(&source, options).unwrap();
        let args = [
            flag.as_ref(),
            "--signature=aligned-arrow".as_ref(),
            "--body=expanded".as_ref(),
            path.as_os_str(),
        ];
        let mut check = vec!["--check".as_ref()];
        check.extend(args);
        assert_eq!(fmt_command(&check).status.code(), Some(1));
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
        let output = fmt_command(&args);
        assert_eq!(shown(&output), (String::new(), String::new(), 0));
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        assert_eq!(fmt_command(&check).status.code(), Some(0));
        assert_eq!(
            shown(&fipe(&directory, &["run", "input.fipe"], &[])),
            ("3\n".into(), String::new(), 0)
        );
        for invalid in ["--docs=unknown", "--docs="] {
            assert_eq!(
                fmt_command(&[invalid.as_ref(), path.as_os_str()])
                    .status
                    .code(),
                Some(2)
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        }
        assert!(expected.replace("\r\n", "").find('\n').is_none());
    }
}

#[test]
fn fmt_declarations_role_is_explicit_and_preserves_public_spot_admission() {
    let directory = scratch("fmt-declaration-role");
    let path = directory.join("input.fipe");
    for source in [
        "pub f: I64 -> I64 =\n## - impl_arg: Input.\nimpl_arg => impl_arg\n",
        "pub f: (api: I64) -> I64 =\n## - impl_arg: Input.\nimpl_arg => impl_arg\n",
    ] {
        let mut options = fipe::format::Options::default();
        options.set("docs", "entries").unwrap();
        let expected = fipe::format::format_declarations_with(source, options).unwrap();
        fs::write(&path, source).unwrap();
        let output = fmt_command(&["--declarations".as_ref(), "--docs=entries".as_ref(), path.as_os_str()]);
        assert_eq!(shown(&output), (String::new(), String::new(), 0));
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        fipe::decl::Declarations::new().module("formatted", &expected).unwrap();
        for invalid in [
            vec!["--declarations".as_ref(), "--declarations".as_ref(), path.as_os_str()],
            vec!["--declarations=script".as_ref(), path.as_os_str()],
        ] {
            assert_eq!(fmt_command(&invalid).status.code(), Some(2));
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        }
    }
    let source =
        "pub f: I64 -> I64 =\n## - impl_arg: Input.\nimpl_arg => impl_arg\n";
    fs::write(directory.join("--declarations"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .current_dir(&directory)
        .args(["fmt", "--docs=entries", "--", "--declarations"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let mut options = fipe::format::Options::default();
    options.set("docs", "entries").unwrap();
    assert_eq!(
        fs::read_to_string(directory.join("--declarations")).unwrap(),
        fipe::format::format_with(source, options).unwrap()
    );
}

#[test]
fn fmt_generates_commented_defaults_without_overwriting() {
    let directory = scratch("fmt-generate-config");
    let path = directory.join("fipefmt.yaml");
    let generated = fipe(&directory, &["fmt", "--generate-config"], &[]);
    assert_eq!(shown(&generated), (String::new(), String::new(), 0));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        fipe_host::format::TEMPLATE
    );
    assert_eq!(
        fipe_host::format::options(&directory.join("example.fipe")).unwrap(),
        fipe::format::Options::default()
    );
    let checked_sample =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fipefmt.yaml");
    assert_eq!(
        fs::read_to_string(checked_sample).unwrap(),
        fipe_host::format::TEMPLATE
    );
    fs::write(&path, "width: broken\n").unwrap();
    assert_eq!(
        fipe(&directory, &["fmt", "--generate-config"], &[])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "width: broken\n");
    fs::remove_file(&path).unwrap();
    assert_eq!(
        fipe(&directory, &["fmt", "--generate-config", "--width=80"], &[])
            .status
            .code(),
        Some(2)
    );
    assert!(!path.exists());
    fs::create_dir(&path).unwrap();
    assert_eq!(
        fipe(&directory, &["fmt", "--generate-config"], &[])
            .status
            .code(),
        Some(2)
    );
    assert!(path.is_dir());
}

#[cfg(unix)]
#[test]
fn fmt_generation_refuses_symlinks_without_touching_targets() {
    let directory = scratch("fmt-generate-symlink");
    let target = directory.join("target");
    fs::write(&target, "sentinel").unwrap();
    std::os::unix::fs::symlink(&target, directory.join("fipefmt.yaml"))
        .unwrap();
    assert_eq!(
        fipe(&directory, &["fmt", "--generate-config"], &[])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "sentinel");
}

#[test]
fn fmt_config_nearest_file_overrides_and_preflights_every_input() {
    let directory = scratch("fmt-config-precedence");
    let child = directory.join("child");
    fs::create_dir(&child).unwrap();
    fs::write(
        directory.join("fipefmt.yaml"),
        "signature: compact\nbody: compact\nwidth: 72\n",
    )
    .unwrap();
    let source = "f: I64 -> I64 = x => if x == 0 { 1 } else { x }\n";
    fs::write(directory.join("first.fipe"), source).unwrap();
    fs::write(child.join("second.fipe"), source).unwrap();
    fs::write(child.join("fipefmt.yaml"), "width: 0\n").unwrap();
    assert_eq!(
        fipe(&directory, &["fmt", "first.fipe", "child/second.fipe"], &[])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        fs::read_to_string(directory.join("first.fipe")).unwrap(),
        source
    );
    fs::write(child.join("fipefmt.yaml"), "width: 60\n").unwrap();
    let formatted =
        fipe(&directory, &["fmt", "first.fipe", "child/second.fipe"], &[]);
    assert_eq!(shown(&formatted), (String::new(), String::new(), 0));
    let mut root_options = fipe::format::Options {
        width: 72,
        ..fipe::format::Options::default()
    };
    root_options.set("signature", "compact").unwrap();
    root_options.set("body", "compact").unwrap();
    assert_eq!(
        fs::read_to_string(directory.join("first.fipe")).unwrap(),
        fipe::format::format_with(source, root_options).unwrap()
    );
    let child_options = fipe::format::Options {
        width: 60,
        ..fipe::format::Options::default()
    };
    assert_eq!(
        fs::read_to_string(child.join("second.fipe")).unwrap(),
        fipe::format::format_with(source, child_options).unwrap()
    );
    fs::write(child.join("second.fipe"), source).unwrap();
    assert_eq!(
        fipe(
            &directory,
            &[
                "fmt",
                "--signature=compact",
                "--body=compact",
                "--width=72",
                "child/second.fipe"
            ],
            &[]
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        fs::read_to_string(child.join("second.fipe")).unwrap(),
        fipe::format::format_with(source, root_options).unwrap()
    );
}

#[test]
fn fmt_selected_default_keeps_imported_doctest_context() {
    let directory = scratch("fmt-default-doctest-context");
    fs::write(
        directory.join("main.fipe"),
        "use helper\nhelper.blend 1 2\n",
    )
    .unwrap();
    let source = "## Helper.\n\nanswer = 7\n## Add inputs.\n## - x: First [`blend`] input.\n## - y: Second input.\n##   \\ ```fipe test\n##   \\ answer == 7\n##   \\ ```\npub blend: I64 -> I64 -> I64 = x y => if x == 0 { y } else { x + y }\n";
    fs::write(directory.join("helper.fipe"), source).unwrap();
    let before =
        fipe(&directory, &["test", "main.fipe", "--host", "none"], &[]);
    assert_eq!(
        before.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&before.stderr)
    );
    assert_eq!(
        shown(&fipe(&directory, &["fmt", "helper.fipe"], &[])),
        (String::new(), String::new(), 0)
    );
    let formatted = fs::read_to_string(directory.join("helper.fipe")).unwrap();
    assert!(
        formatted.find("## answer == 7").unwrap()
            < formatted.find("pub blend:").unwrap()
    );
    let after = fipe(&directory, &["test", "main.fipe", "--host", "none"], &[]);
    assert_eq!(
        after.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&after.stderr)
    );
    assert!(String::from_utf8_lossy(&before.stdout).contains("1 passed"));
    assert!(String::from_utf8_lossy(&after.stdout).contains("1 passed"));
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
    let script = fipe_host::load_checked(&path).unwrap();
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
        "phase.fipe:2:11: timing requires compile; input `probe.provider` is not pure\n";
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

/// `fipe` once per argument list in `dir`, all at once: each Standard
/// run prepares the portable `std` itself, slowly in a debug build.
fn fipe_each(dir: &Path, runs: &[&[&OsStr]]) -> Vec<Output> {
    let mut children = Vec::new();
    for args in runs {
        let child = Command::new(env!("CARGO_BIN_EXE_fipe"))
            .args(*args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        children.push(child);
    }
    children
        .into_iter()
        .map(|child| child.wait_with_output().unwrap())
        .collect()
}

/// Command-line text as OS strings.
fn os<'a>(args: &[&'a str]) -> Vec<&'a OsStr> {
    args.iter().map(|arg| OsStr::new(*arg)).collect()
}

/// Under `--host-profile standard`, `env.args` answers exactly the
/// arguments after `--` (known-empty without them, unavailable with
/// `--no-args`); `get`, `vars` and `cwd` are not supplied, and every
/// clock is granted. Under `none` the pure library runs and std.env is
/// not there; `check` checks against the selected profile.
#[cfg(unix)]
#[test]
fn standard_run_answers_only_the_script_arguments() {
    use std::os::unix::ffi::OsStrExt;
    let dir = scratch("host-profile-standard");
    fs::write(dir.join("s.fipe"), "use std.env\nenv.args ()\n").unwrap();
    fs::write(
        dir.join("g.fipe"),
        "use std.env\n[env.get \"PATH\" | { Err env.Unavailable => \"u\", \
         _ => \"o\" }, env.vars () | { Err env.Unavailable => \"u\", _ => \
         \"o\" }, env.cwd () | { Err env.Unavailable => \"u\", _ => \"o\" }]\n",
    )
    .unwrap();
    fs::write(dir.join("t.fipe"), "use std.time\ntime.wall_now ()\n").unwrap();
    fs::write(
        dir.join("p.fipe"),
        "use std.path\npath.parse \"a/b\" | { Ok p => path.components p, \
         Err _ => [] }\n",
    )
    .unwrap();
    let standard = ["run", "--host-profile", "standard"];
    let runs = [
        os(&[&standard[..], &["s.fipe", "--", "input.csv"]].concat()),
        os(&[&standard[..], &["s.fipe"]].concat()),
        os(&[&standard[..], &["s.fipe", "--"]].concat()),
        os(&[&standard[..], &["s.fipe", "--no-args"]].concat()),
        os(&[&standard[..], &["g.fipe"]].concat()),
        os(&[&standard[..], &["t.fipe"]].concat()),
        os(&["run", "--host-profile", "none", "p.fipe"]),
        os(&["run", "--host-profile", "none", "s.fipe"]),
        os(&["check", "--host-profile", "standard", "s.fipe", "p.fipe"]),
        os(&["check", "--host-profile", "none", "s.fipe"]),
        os(&["run", "s.fipe"]),
    ];
    let runs: Vec<&[&OsStr]> = runs.iter().map(Vec::as_slice).collect();
    let ran: Vec<_> = fipe_each(&dir, &runs).iter().map(shown).collect();
    let ok = |out: &str| (String::from(out), String::new(), 0);
    assert_eq!(ran[0], ok("[\"input.csv\"]\n"));
    assert_eq!(ran[1], ok("[]\n"));
    assert_eq!(ran[2], ok("[]\n"));
    assert_eq!(ran[3], (String::new(), "Unavailable\n".into(), 1));
    assert_eq!(ran[4], ok("[\"u\", \"u\", \"u\"]\n"));
    let (wall, stderr, exit) = &ran[5];
    assert_eq!((stderr.as_str(), *exit), ("", 0), "{wall}");
    assert!(wall.trim_end().parse::<i64>().unwrap() > 0, "{wall}");
    assert_eq!(ran[6], ok("[\"a\", \"b\"]\n"));
    let not_none = "s.fipe:1:5: the module exports no such name\n\
                    s.fipe:2:1: unknown name\n";
    assert_eq!(ran[7], (String::new(), not_none.into(), 2));
    // `check` runs nothing: no output, only the exit code.
    assert_eq!(ran[8], ok(""));
    assert_eq!(ran[9], (String::new(), not_none.into(), 1));
    let legacy = "s.fipe:1:5: unknown module\ns.fipe:2:1: unknown name\n";
    assert_eq!(ran[10], (String::new(), legacy.into(), 2));
    // Invalid arguments exit 2 before the script is read: the file
    // does not exist.
    let invalid = OsStr::from_bytes(b"\xff");
    let long = "a".repeat(65_537);
    let many = vec!["a"; 4097];
    let refusals = [
        (
            [&os(&standard)[..], &os(&["none.fipe", "--"]), &[invalid]]
                .concat(),
            "fipe: argument \\xff is not UTF-8\n",
        ),
        (
            [&os(&standard)[..], &[invalid]].concat(),
            "fipe: argument \\xff is not UTF-8\n",
        ),
        (
            os(&[&standard[..], &["none.fipe", "--", long.as_str()]].concat()),
            "fipe: the script's arguments: argument 0 exceeds 65536 bytes\n",
        ),
        (
            os(&[&standard[..], &["none.fipe", "--"], &many].concat()),
            "fipe: the script's arguments: more than 4096 arguments\n",
        ),
    ];
    for (args, expected) in refusals {
        let ran = shown(&fipe_each(&dir, &[&args])[0]);
        assert_eq!(ran, (String::new(), expected.into(), 2));
    }
    // Legacy, the default or explicit, keeps its lossy arguments.
    fs::write(dir.join("c.fipe"), "use cli\ncli.args\n").unwrap();
    let lossy = [&os(&["run", "c.fipe", "--"])[..], &[invalid]].concat();
    let explicit =
        os(&["run", "--host-profile", "legacy", "c.fipe", "--", "x"]);
    let ran = fipe_each(&dir, &[&lossy, &explicit]);
    assert_eq!(shown(&ran[0]), ok("[\"\u{fffd}\"]\n"));
    assert_eq!(shown(&ran[1]), ok("[\"x\"]\n"));
}

/// The selector is accepted once; a guarded profile refuses legacy
/// options, a repeated budget, FILE `-` and arguments it cannot take,
/// all with exit 2 before loading.
#[test]
fn host_profile_refusals_exit_two_before_loading() {
    let dir = scratch("host-profile-refusals");
    let with = |profile: &str, rest: &[&str]| {
        shown(&fipe(
            &dir,
            &[&["run", "--host-profile", profile][..], rest].concat(),
            b"",
        ))
    };
    let refused =
        |message: &str| (String::new(), format!("fipe: {message}\n"), 2);
    let cases = [
        (
            with("standard", &["s.fipe", "--allow-write", "."]),
            refused(
                "--allow-write is not accepted with --host-profile standard",
            ),
        ),
        (
            with("none", &["s.fipe", "--allow-write", "."]),
            refused("--allow-write is not accepted with --host-profile none"),
        ),
        (
            with("standard", &["s.fipe", "--budget", "9", "--budget", "9"]),
            refused("--budget is accepted once with --host-profile standard"),
        ),
        (
            with("standard", &["-"]),
            refused("FILE - is not accepted with --host-profile standard"),
        ),
        (
            with("none", &["s.fipe", "--", "a"]),
            refused(
                "script arguments are not accepted with --host-profile none",
            ),
        ),
        (
            with("none", &["s.fipe", "--no-args"]),
            refused(
                "script arguments are not accepted with --host-profile none",
            ),
        ),
        (
            with("standard", &["s.fipe", "--no-args", "--", "a"]),
            refused("--no-args conflicts with script arguments"),
        ),
        (
            with("legacy", &["s.fipe", "--no-args"]),
            refused("--no-args needs --host-profile standard"),
        ),
        (
            shown(&fipe(&dir, &["run", "s.fipe", "--no-args"], b"")),
            refused("--no-args needs --host-profile standard"),
        ),
    ];
    for (ran, expected) in cases {
        assert_eq!(ran, expected);
    }
}

/// `build --host-profile standard|none` carries the profile's library,
/// so the executable prints what `run` prints, a program holding an
/// `Instant` too; Legacy is unchanged.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn library_profile_builds_run_natively_and_legacy_is_unchanged() {
    let dir = scratch("native-envelope");
    let write =
        |name: &str, text: &str| fs::write(dir.join(name), text).unwrap();
    write(
        "p.fipe",
        "use std.path\npath.parse \"a/b\" | { Ok p => path.components p, Err _ => [] }\n",
    );
    write("m.fipe", "use std.time\ntime.monotonic_now ()\n");
    write(
        "f.fipe",
        "use std.time\nf: time.Instant -> Integer = _ => 1\n1\n",
    );
    write("e.fipe", "use std.env\nenv.args ()\n");
    write("g.fipe", "use std.env\nenv.get \"HOME\"\n");
    write("hello.fipe", "42\n");
    let ok = |out: &str| (String::from(out), String::new(), 0);
    for profile in ["standard", "none"] {
        let exe = built_with(&dir, "p.fipe", &["--host-profile", profile]);
        let ran = run_exe(&dir, &exe, &[], b"", &[]);
        assert_eq!(shown(&ran), ok("[\"a\", \"b\"]\n"), "{profile}");
    }
    let runtime = runtime().to_str().unwrap();
    // An issued `Instant` and a carried program: what `run` prints.
    for (file, expected) in [("m.fipe", "<resource>\n"), ("f.fipe", "1\n")] {
        let exe = built_with(&dir, file, &["--host-profile", "standard"]);
        let native = shown(&run_exe(&dir, &exe, &[], b"", &[]));
        assert_eq!(native, ok(expected), "{file}");
        let run = ["run", "--host-profile", "standard", file];
        assert_eq!(shown(&fipe(&dir, &run, b"")), native, "{file}");
    }
    // The native std host answers the `environment` members through the
    // Standard profile, as `run` does: the arguments are granted, the
    // variables unavailable.
    for (file, expected) in [
        ("e.fipe", ("[\"x\"]\n".into(), String::new(), 0)),
        ("g.fipe", (String::new(), "Unavailable\n".into(), 1)),
    ] {
        let exe = built_with(&dir, file, &["--host-profile", "standard"]);
        let native = shown(&run_exe(&dir, &exe, &["x"], b"", &[]));
        assert_eq!(native, expected, "{file}");
        let run = ["run", "--host-profile", "standard", file, "--", "x"];
        assert_eq!(shown(&fipe(&dir, &run, b"")), native, "{file}");
    }
    // One output path, since the linker records the object's name.
    let [default, legacy] = ["", "legacy"].map(|profile| {
        let mut args = vec!["build", "hello.fipe", "-o", "hello.exe"];
        args.extend(["--runtime", runtime]);
        if !profile.is_empty() {
            args.extend(["--host-profile", profile]);
        }
        let out = fipe(&dir, &args, b"");
        assert!(out.status.success(), "{out:?}");
        fs::read(dir.join("hello.exe")).unwrap()
    });
    assert!(default == legacy, "legacy executables differ");
}

/// A selector repeated or misspelt, in the REPL too, is a usage error;
/// legacy scalar flags keep their last-wins meaning.
#[test]
fn host_profile_is_one_known_selector_and_legacy_budgets_are_unchanged() {
    let dir = scratch("host-profile-selector");
    let with = |profile: &str, rest: &[&str]| {
        shown(&fipe(
            &dir,
            &[&["run", "--host-profile", profile][..], rest].concat(),
            b"",
        ))
    };
    for (ran, prefix) in [
        (
            with("standard", &["s.fipe", "--host-profile", "standard"]),
            "--host-profile is accepted once\n",
        ),
        (
            with("standard", &["s.fipe", "--no-args", "--no-args"]),
            "--no-args is accepted once\n",
        ),
        (
            with("native", &["s.fipe"]),
            "--host-profile takes legacy, standard or none, not native\n",
        ),
        (
            shown(&fipe(
                &dir,
                &[
                    "repl",
                    "--host-profile",
                    "standard",
                    "--host-profile",
                    "none",
                ],
                b"",
            )),
            "--host-profile is accepted once\n",
        ),
    ] {
        let (stdout, stderr, exit) = ran;
        assert_eq!((stdout.as_str(), exit), ("", 2), "{stderr}");
        assert!(stderr.starts_with(prefix), "{stderr}");
        assert!(stderr.contains("usage: fipe run FILE"), "{stderr}");
    }
    fs::write(dir.join("ok.fipe"), "[1, 2, 3] | len\n").unwrap();
    let run = |budgets: &[&str]| {
        shown(&fipe(
            &dir,
            &[&["run", "ok.fipe"][..], budgets].concat(),
            b"",
        ))
    };
    assert_eq!(
        run(&["--budget", "1", "--budget", "100000"]),
        ("3\n".into(), String::new(), 0)
    );
    assert_eq!(run(&["--budget", "100000", "--budget", "1"]).2, 1);
}

/// `fipe ARGS...` in `dir` with this environment: `FIPE_CACHE_DIR` as
/// given (unset for `None`), `HOME` at `home` and no `XDG_CACHE_HOME`.
fn cached(
    dir: &Path,
    args: &[&str],
    cache: Option<&Path>,
    home: &Path,
) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fipe"));
    command
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env_remove("XDG_CACHE_HOME")
        .env_remove("FIPE_CACHE_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cache) = cache {
        command.env("FIPE_CACHE_DIR", cache);
    }
    command
}

/// Every file under `dir`: relative path, bytes and modification time.
fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut kept = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(at) = pending.pop() {
        for entry in fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                let bytes = fs::read(&path).unwrap();
                kept.push((
                    path.strip_prefix(dir).unwrap().into(),
                    bytes,
                    modified,
                ));
            }
        }
    }
    kept.sort();
    kept
}

/// The cache's entries: kind (`script`, ...) and path, sorted by kind.
fn entries(store: &Path) -> Vec<(String, PathBuf)> {
    let mut kinds: Vec<_> = tree(store)
        .into_iter()
        .filter_map(|(path, _, _)| {
            let file = path.file_name()?.to_str()?.to_owned();
            let (kind, _) = file.split_once('-')?;
            (path.starts_with("v1") && !file.starts_with('.'))
                .then(|| (kind.to_owned(), path.clone()))
        })
        .collect();
    kinds.sort();
    kinds
}

fn kinds(store: &Path) -> Vec<String> {
    entries(store).into_iter().map(|(kind, _)| kind).collect()
}

/// A legacy `fipe run` stores its producer, context, script and
/// interface entries and reuses them unchanged; a flipped byte, an
/// empty `FIPE_CACHE_DIR`, an unusable root and a Standard run all run
/// cold with the same output and exit, writing nothing they should not.
#[cfg(unix)]
#[test]
fn run_reuses_its_check_from_the_cache_and_falls_back_cold() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = scratch("cache-run");
    let home = dir.join("home");
    fs::create_dir(&home).unwrap();
    fs::write(dir.join("hello.fipe"), "1 + 2\n").unwrap();
    let store = dir.join("store");
    let three = ("3\n".to_owned(), String::new(), 0);
    let run = |cache: Option<&Path>, more: &[&str]| {
        let args = [&["run", "hello.fipe"][..], more].concat();
        shown(&cached(&dir, &args, cache, &home).output().unwrap())
    };
    assert_eq!(run(Some(&store), &[]), three);
    assert_eq!(
        kinds(&store),
        ["context", "interface", "producer", "script"]
    );
    let filled = tree(&store);
    // Warm: nothing is written, not even the same bytes again.
    assert_eq!(run(Some(&store), &[]), three);
    assert_eq!(tree(&store), filled);
    // A flipped byte misses; the cold check rewrites the entry whole.
    let (_, script) = entries(&store).pop().unwrap();
    let script = store.join(script);
    let good = fs::read(&script).unwrap();
    let mut flipped = good.clone();
    *flipped.last_mut().unwrap() ^= 1;
    fs::write(&script, &flipped).unwrap();
    assert_eq!(run(Some(&store), &[]), three);
    assert_eq!(fs::read(&script).unwrap(), good);
    // Disabled: nothing is written anywhere, the home included.
    assert_eq!(run(Some(Path::new("")), &[]), three);
    assert!(fs::read_dir(&home).unwrap().next().is_none());
    // A root another user could write into, or one that cannot be
    // written, is left untouched.
    for (name, mode) in [("open", 0o777), ("readonly", 0o500)] {
        let root = dir.join(name);
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(run(Some(&root), &[]), three, "{name}");
        assert!(fs::read_dir(&root).unwrap().next().is_none(), "{name}");
        let kept = fs::metadata(&root).unwrap().permissions().mode();
        assert_eq!(kept & 0o777, mode, "{name}");
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    // Unset, it is the home's `.cache/fipe`.
    assert_eq!(run(None, &[]), three);
    assert_eq!(
        kinds(&home.join(".cache/fipe")),
        ["context", "interface", "producer", "script"]
    );
    // Standard checks cold; only its interface is stored.
    let standard = dir.join("standard");
    assert_eq!(run(Some(&standard), &["--host-profile", "standard"]), three);
    assert_eq!(kinds(&standard), ["interface"]);
}

/// Two runs racing on an empty cache both run correctly and leave one
/// intact entry of each kind, which a third run then reuses.
#[cfg(unix)]
#[test]
fn concurrent_runs_on_an_empty_cache_leave_valid_entries() {
    let dir = scratch("cache-concurrent");
    fs::write(dir.join("hello.fipe"), "1 + 2\n").unwrap();
    let store = dir.join("store");
    let start = || {
        cached(&dir, &["run", "hello.fipe"], Some(&store), &dir)
            .spawn()
            .unwrap()
    };
    let children = [start(), start()];
    for child in children {
        let ran = shown(&child.wait_with_output().unwrap());
        assert_eq!(ran, ("3\n".into(), String::new(), 0));
    }
    assert_eq!(
        kinds(&store),
        ["context", "interface", "producer", "script"]
    );
    let cache = fipe_host::cache::Cache::at(&store).unwrap();
    for (_, path) in entries(&store) {
        let name = path.strip_prefix("v1").unwrap().to_str().unwrap();
        assert!(cache.read(name).is_ok(), "{name}");
    }
    // No temporary file is left beside them.
    let files = tree(&store);
    assert_eq!(files.len(), 5, "four entries and the prune stamp");
    let ran = cached(&dir, &["run", "hello.fipe"], Some(&store), &dir)
        .output()
        .unwrap();
    assert_eq!(shown(&ran), ("3\n".into(), String::new(), 0));
    assert_eq!(tree(&store), files);
}

/// A script may not write into the cache, even inside a write root and
/// through a linked parent; with the cache disabled the same write lands.
#[cfg(unix)]
#[test]
fn a_run_cannot_write_into_the_cache() {
    let root = scratch("cache-deny");
    let (work, store) = (root.join("work"), root.join("store"));
    fs::create_dir(&work).unwrap();
    std::os::unix::fs::symlink("../store/v1", work.join("via")).unwrap();
    for (name, target) in [("direct", "../store/v1/x"), ("linked", "via/x")] {
        fs::write(
            work.join(format!("{name}.fipe")),
            format!("\"x\" | put {target}\n"),
        )
        .unwrap();
        let args =
            ["run", &format!("{name}.fipe"), "--allow-write", "../store"];
        let ran = cached(&work, &args, Some(&store), &root).output().unwrap();
        assert_eq!(
            shown(&ran),
            (
                String::new(),
                format!(
                    "fault in main at 1:7: host: {target} is outside the \
                     write roots\n"
                ),
                1
            ),
            "{name}"
        );
        assert!(!store.join("v1/x").exists(), "{name}");
        let disabled = Path::new("");
        let ran = cached(&work, &args, Some(disabled), &root)
            .output()
            .unwrap();
        assert_eq!(shown(&ran), (String::new(), String::new(), 0), "{name}");
        assert_eq!(fs::read(store.join("v1/x")).unwrap(), b"x", "{name}");
        fs::remove_file(store.join("v1/x")).unwrap();
    }
}

/// `exe`'s output in `dir`, and the CPU seconds it took, as `sh`'s
/// `times` reports them on its last line.
fn timed(dir: &Path, exe: &Path) -> ((String, String, i32), f64) {
    let script = "\"$0\"; status=$?; times >&2; exit $status";
    let ran = Command::new("sh")
        .args(["-c", script])
        .arg(exe)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let (stdout, stderr, code) = shown(&ran);
    let (stderr, times) = stderr.trim_end().rsplit_once('\n').unwrap();
    let (stderr, _) = stderr.rsplit_once('\n').unwrap_or(("", stderr));
    let seconds = times
        .split_whitespace()
        .map(|time| {
            let (minutes, seconds) = time.split_once('m').unwrap();
            let seconds = seconds.trim_end_matches('s').parse::<f64>();
            minutes
                .parse::<f64>()
                .unwrap()
                .mul_add(60.0, seconds.unwrap())
        })
        .sum();
    let stderr = if stderr.is_empty() {
        String::new()
    } else {
        format!("{stderr}\n")
    };
    ((stdout, stderr, code), seconds)
}

/// An executable's startup reuses the check `fipe build` recorded in
/// it, so the CLI and the runtime archive share a build: an intact
/// executable takes a fraction of the CPU time of one whose producer
/// entry has a flipped byte, which checks cold, with the same output.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn a_native_start_reuses_the_entries_its_build_embedded() {
    let dir = scratch("native-embedded");
    fs::write(dir.join("hello.fipe"), "42\n").unwrap();
    fs::write(
        dir.join("p.fipe"),
        "use std.path\npath.parse \"a/b\" | { Ok p => path.components p, Err _ => [] }\n",
    )
    .unwrap();
    for (script, more, expected) in [
        ("hello.fipe", &[][..], "42\n"),
        (
            "p.fipe",
            &["--host-profile", "standard"][..],
            "[\"a\", \"b\"]\n",
        ),
    ] {
        let exe = built_with(&dir, script, more);
        let mut bytes = fs::read(&exe).unwrap();
        let label = b"/producer-";
        let at = bytes
            .windows(label.len())
            .position(|window| window == label)
            .unwrap();
        // Past the name's 64 hex digits, the entry's length and its header.
        bytes[at + label.len() + 64 + 8 + 10_000] ^= 0x40;
        let flipped = dir.join(format!("{script}.flipped"));
        fs::write(&flipped, &bytes).unwrap();
        fs::set_permissions(
            &flipped,
            fs::metadata(&exe).unwrap().permissions(),
        )
        .unwrap();
        let ok = (String::from(expected), String::new(), 0);
        let (intact, hit) = timed(&dir, &exe);
        let (cold, miss) = timed(&dir, &flipped);
        assert_eq!(intact, ok, "{script}");
        assert_eq!(cold, ok, "{script}");
        assert!(hit * 3.0 < miss, "{script}: hit {hit} s, miss {miss} s");
    }
}

/// A native Standard executable gives `env.args` the arguments after
/// its own name, and reads no variable or working directory from the
/// process: `get`, `vars` and `cwd` are not supplied, so they answer
/// `Unavailable` though the process has all three. `run` prints the
/// same bytes.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn native_standard_supplies_only_its_arguments() {
    let dir = scratch("native-standard-env");
    fs::write(
        dir.join("p.fipe"),
        "use std.env\n[show (env.args ()), show (env.get \"HOME\"), \
         show (env.vars ()), show (env.cwd ())]\n",
    )
    .unwrap();
    let exe = dir.join("p");
    fs::rename(
        built_with(&dir, "p.fipe", &["--host-profile", "standard"]),
        &exe,
    )
    .unwrap();
    let env = [("HOME", "/home/q"), ("FIPE_Q1", "x")];
    let shown_for = |args: &str| {
        format!(
            "[\"Ok [{args}]\", \"Err Unavailable\", \"Err Unavailable\", \
             \"Err Unavailable\"]\n"
        )
    };
    for (args, expected) in [
        (&["input.csv"][..], shown_for("\\\"input.csv\\\"")),
        (&[][..], shown_for("")),
    ] {
        let native = shown(&run_exe(&dir, &exe, args, b"", &env));
        assert_eq!(native, (expected, String::new(), 0), "{args:?}");
        let mut run = vec!["run", "--host-profile", "standard", "p.fipe"];
        if !args.is_empty() {
            run.push("--");
            run.extend(args);
        }
        let fipe = Path::new(env!("CARGO_BIN_EXE_fipe"));
        let cli = shown(&run_exe(&dir, fipe, &run, b"", &env));
        assert_eq!(cli, native, "{args:?}");
    }
}
