//! Native builds with supported and unsupported hosts and argument delivery.

use super::*;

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
        .env_remove("FIPE_NATIVE_RUNTIME")
        .env_remove("FIPE_CLANG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(runtime) = runtime {
        command.env("FIPE_NATIVE_RUNTIME", runtime);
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
            "fipe: error[NAT037] native.platform: native builds are supported only on x86-64 Linux\n".into(),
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
        (&[][..], format!("error[CLI009] cli.missing-source: missing source file\n{usage}")),
        (&["ok.fipe"][..], format!("error[CLI013] cli.build-output: missing -o output\n{usage}")),
        (&["--bad"][..], format!("error[CLI004] cli.option: unknown option --bad\n{usage}")),
        (
            &["ok.fipe", "extra.fipe", "-o", "fresh.exe"][..],
            format!("error[CLI011] cli.extra-source: extra source extra.fipe\n{usage}"),
        ),
        (&["ok.fipe", "-o"][..], format!("error[CLI005] cli.missing-value: -o takes a value\n{usage}")),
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
                "fipe: error[NAT035] native.runtime: no runtime: pass --runtime or set FIPE_NATIVE_RUNTIME\n"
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

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn missing_output_parent_keeps_each_name_on_both_build_routes() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let dir = scratch("native-missing-output");
    fs::write(dir.join("main.fipe"), "42").unwrap();
    for (raw, spelling) in [
        (&b"absent/\xfe"[..], r"absent/\xfe"),
        (&b"absent/\xff"[..], r"absent/\xff"),
        (&br"absent/\xfe"[..], r"absent/\\xfe"),
    ] {
        let output = OsStr::from_bytes(raw);
        let detail = fs::write(dir.join(output), b"").unwrap_err();
        for flags in [&[][..], &["--llvm"][..]] {
            let build = |profile: &str| {
                Command::new(env!("CARGO_BIN_EXE_fipe"))
                    .current_dir(&dir)
                    .args(["build", "main.fipe", "--host-profile", profile])
                    .args(flags)
                    .args(["--runtime", "unused.a", "-o"])
                    .arg(output)
                    .output()
                    .unwrap()
            };
            let reason = "error[NAT036] native.object-path";
            assert_eq!(
                shown(&build("legacy")),
                (
                    String::new(),
                    format!("fipe: {spelling}: {reason}: {detail}\n"),
                    1
                )
            );
            if output.to_str().is_none() {
                let expected = format!(
                    "fipe: error[HST018] host.argument-utf8: argument {spelling} is not UTF-8\n"
                );
                for profile in ["standard", "none"] {
                    assert_eq!(
                        shown(&build(profile)),
                        (String::new(), expected.clone(), 2)
                    );
                }
            }
        }
    }
    assert!(!dir.join("absent").exists());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn native_build_resolves_an_entry_child_under_every_profile() {
    let dir = scratch("native-child");
    fs::write(dir.join("sibling.fipe"), "use self.child\nchild.n\n").unwrap();
    fs::create_dir(dir.join("sibling")).unwrap();
    fs::write(dir.join("sibling/child.fipe"), "pub n = 8\n").unwrap();
    for profile in ["legacy", "standard", "none"] {
        let exe =
            built_with(&dir, "sibling.fipe", &["--host-profile", profile]);
        let ran = run_exe(&dir, &exe, &[], b"", &[]);
        assert_eq!(shown(&ran), ("8\n".into(), String::new(), 0), "{profile}");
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

/// A native Standard executable gives `env.args` the arguments after
/// its own name, and reads no variable or working directory from the
/// process: `get`, `vars` and `cwd` are not supplied, so they answer
/// `Unavailable` though the process has all three. `run` prints the
/// same bytes.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn native_standard_supplies_only_its_arguments() {
    use std::os::unix::ffi::OsStrExt;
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
    let long = "x".repeat(65_537);
    for (argument, detail) in [
        (
            OsStr::new(&long),
            "the program's arguments: error[HST015] host.argument-length: \
             argument 0 exceeds 65536 bytes",
        ),
        (
            OsStr::from_bytes(b"\xff"),
            r"error[HST018] host.argument-utf8: argument \xff is not UTF-8",
        ),
    ] {
        let output = Command::new(&exe)
            .current_dir(&dir)
            .arg(argument)
            .output()
            .unwrap();
        assert_eq!(
            shown(&output),
            (String::new(), format!("fipe: {detail}\n"), 2)
        );
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn two_builds_share_a_stem_without_writing_the_source_or_its_neighbour() {
    let dir = scratch("native neighbours");
    fs::write(dir.join("main.ll"), "42\n").unwrap();
    fs::write(dir.join("main.o"), b"keep object").unwrap();
    let build = |output: &str, more: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_fipe"))
            .current_dir(&dir)
            .args(["build", "main.ll", "-o", output, "--runtime"])
            .arg(runtime())
            .args(more)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let x64 = build("main.first", &[]);
    let llvm = build("main.second", &["--llvm"]);
    for (name, command) in [("main.first", x64), ("main.second", llvm)] {
        let result = command.wait_with_output().unwrap();
        assert_eq!(shown(&result), (String::new(), String::new(), 0));
        let ran = run_exe(&dir, &dir.join(name), &[], b"", &[]);
        assert_eq!(shown(&ran), ("42\n".into(), String::new(), 0));
    }
    assert_eq!(fs::read(dir.join("main.ll")).unwrap(), b"42\n");
    assert_eq!(fs::read(dir.join("main.o")).unwrap(), b"keep object");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 4);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn a_compile_or_link_error_leaves_the_neighbouring_files_in_place() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("native refusals");
    fs::write(dir.join("main.o"), "42\n").unwrap();
    fs::write(dir.join("main.ll"), b"keep IR").unwrap();
    let compiler = dir.join("compiler");
    fs::write(
        &compiler,
        "#!/bin/sh\nfor output in \"$@\"; do :; done\nprintf partial > \"$output\"\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&compiler, fs::Permissions::from_mode(0o700)).unwrap();
    let fipe = Path::new(env!("CARGO_BIN_EXE_fipe"));
    for (more, env, reason) in [
        (&[][..], &[][..], "missing.a"),
        (&["--llvm"], &[], "missing.a"),
        (&[], &[("PATH", "absent")], "cannot run cc"),
        (
            &["--llvm"],
            &[("FIPE_CLANG", "./absent")],
            "cannot run clang",
        ),
        (&["--llvm"], &[("FIPE_CLANG", "./compiler")], "clang failed"),
    ] {
        let mut args =
            vec!["build", "main.o", "-o", "main", "--runtime", "missing.a"];
        args.extend(more);
        let result = run_exe(&dir, fipe, &args, b"", env);
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(reason),
            "{result:?}"
        );
        assert_eq!(fs::read(dir.join("main.o")).unwrap(), b"42\n");
        assert_eq!(fs::read(dir.join("main.ll")).unwrap(), b"keep IR");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn build_keeps_output_and_runtime_paths_as_given() {
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    let root = scratch("build names");
    let dir = root.join(OsStr::from_bytes(b"build \xff"));
    let other = root.join("build \u{fffd}");
    fs::create_dir(&dir).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(root.join("main.fipe"), "42\n").unwrap();
    fs::write(dir.join("main.ll"), b"keep IR").unwrap();
    fs::write(other.join("main.o"), b"keep object").unwrap();
    fs::write(other.join("runtime.a"), b"keep archive").unwrap();
    symlink(runtime(), dir.join("runtime.a")).unwrap();
    let output = dir.join("main.o");
    let build = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_fipe"))
            .current_dir(&root)
            .args(["build", "main.fipe", "-o"])
            .arg(&output)
            .arg("--runtime")
            .arg(dir.join("runtime.a"))
            .args(args)
            .output()
            .unwrap()
    };
    let guarded = build(&["--host-profile", "standard"]);
    assert_eq!(guarded.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&guarded.stderr).contains("not UTF-8"));
    assert!(!output.exists());
    for more in [&[][..], &["--llvm"]] {
        let result = build(more);
        assert_eq!(shown(&result), (String::new(), String::new(), 0));
        let ran = run_exe(&dir, &output, &[], b"", &[]);
        assert_eq!(shown(&ran), ("42\n".into(), String::new(), 0));
        assert_eq!(fs::read(dir.join("main.ll")).unwrap(), b"keep IR");
        assert_eq!(fs::read(other.join("main.o")).unwrap(), b"keep object");
        assert_eq!(fs::read(other.join("runtime.a")).unwrap(), b"keep archive");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        assert_eq!(fs::read_dir(&other).unwrap().count(), 2);
        fs::remove_file(&output).unwrap();
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn a_read_only_output_mask_still_allows_linking_dot_names() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("native output modes");
    fs::write(dir.join("answer.fipe"), "42\n").unwrap();
    fs::write(dir.join("..o"), b"keep").unwrap();
    fs::write(dir.join("...ll"), b"keep IR").unwrap();
    for (name, flags) in [
        ("..answer", &[][..]),
        ("..answer", &["--llvm"]),
        ("...answer", &["--llvm"]),
    ] {
        let built = Command::new("sh")
            .current_dir(&dir)
            .args(["-c", "umask 0222; exec \"$@\"", "build"])
            .arg(env!("CARGO_BIN_EXE_fipe"))
            .args(["build", "answer.fipe", "-o", name, "--runtime"])
            .arg(runtime())
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(shown(&built), (String::new(), String::new(), 0));
        let output = dir.join(name);
        let mode = output.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o555);
        let ran = run_exe(&dir, &output, &[], b"", &[]);
        assert_eq!(shown(&ran), ("42\n".into(), String::new(), 0));
        assert_eq!(fs::read(dir.join("..o")).unwrap(), b"keep");
        assert_eq!(fs::read(dir.join("...ll")).unwrap(), b"keep IR");
        fs::remove_file(output).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn llvm_builds_when_only_the_ir_needs_a_shorter_directory() {
    let root = scratch("long LLVM paths");
    let mut dir = root.clone();
    while dir.as_os_str().len() + 240 < 4055 {
        dir.push("a".repeat(200));
    }
    // The object fits under one new directory. A second directory
    // and a longer IR name can take the path past the Linux limit.
    dir.push("b".repeat(4055 - dir.as_os_str().len() - 1));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("main.fipe"), "42\n").unwrap();
    let name = "answer to a query";
    let output = dir.join(name);
    for path in [name, output.to_str().unwrap()] {
        let built = native_build_command(
            &dir,
            &["main.fipe", "--llvm", "-o", path],
            Some(runtime()),
        );
        assert_eq!(shown(&built), (String::new(), String::new(), 0));
        let ran = run_exe(&dir, &output, &[], b"", &[]);
        assert_eq!(shown(&ran), ("42\n".into(), String::new(), 0));
        fs::remove_file(&output).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn check_run_and_build_quote_each_path_and_detail_separately() {
    let dir = scratch("native-check-names");
    let file = "source é\n\trow.fipe";
    let path = "source é\\n\\trow.fipe";
    for (source, expected) in [
        (
            "a\nb\n",
            format!(
                "{path}:1:1: error[RES003] resolve.unknown-name: unknown name\n\
                 {path}:2:1: error[RES003] resolve.unknown-name: unknown name\n"
            ),
        ),
        (
            "x: Integer = Compile (fault \"one\\ntwo\")\nx\n",
            format!(
                "{path}:1:14: error[CHK009] check.message: the value demanded at compile time Faults: one\\ntwo\n"
            ),
        ),
    ] {
        fs::write(dir.join(file), source).unwrap();
        for (args, status) in [
            (&["check", file][..], 1),
            (&["run", file][..], 2),
            (&["build", file, "-o", "result"][..], 2),
        ] {
            let result = fipe(&dir, args, b"");
            assert_eq!(result.status.code(), Some(status));
            assert!(result.stdout.is_empty());
            assert_eq!(String::from_utf8_lossy(&result.stderr), expected);
        }
    }
    assert!(!dir.join("result").exists());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn each_external_command_can_return_several_lines_or_none() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("native-tool-details");
    fs::write(dir.join("main.fipe"), "42").unwrap();
    for (tool, args, options, code) in [
        (
            "cc",
            &[][..],
            ("PATH", "."),
            "error[NAT020] native.cc-status",
        ),
        (
            "clang",
            &["--llvm"][..],
            ("FIPE_CLANG", "./clang"),
            "error[NAT025] native.clang-status",
        ),
    ] {
        let driver = dir.join(tool);
        let mut more =
            vec!["build", "main.fipe", "-o", "main", "--runtime", "runtime.a"];
        more.extend(args);
        for (script, expected) in [
            ("printf 'a é\\tb\\nc\\r\\n' >&2", ": a é\\tb\\nc\\r\\n"),
            ("", " without a message on standard error"),
        ] {
            fs::write(&driver, format!("#!/bin/sh\n{script}\nexit 1\n"))
                .unwrap();
            fs::set_permissions(&driver, fs::Permissions::from_mode(0o700))
                .unwrap();
            let result = run_exe(
                &dir,
                Path::new(env!("CARGO_BIN_EXE_fipe")),
                &more,
                b"",
                &[options],
            );
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            assert_eq!(
                String::from_utf8_lossy(&result.stderr),
                format!("fipe: {code}: {tool} failed{expected}\n")
            );
        }
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 3);
}
