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
                "fipe: no runtime: pass --runtime or set FIPE_NATIVE_RUNTIME\n"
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
