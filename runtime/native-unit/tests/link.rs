use fipe_codegen_x64_elf::{elf, lower};
use fipe_native::codec::{NativeInput, Unit};
use std::{fs, path::Path, process::Command};

mod common;

#[test]
fn the_cli_builds_an_object_and_an_executable_of_a_file() {
    let dir = common::scratch("cli");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let host = fixtures.join("../../../tests/fixtures/host");
    let source = fixtures.join("fixtures/first.fipe");
    let cli = |output: &Path, more: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .arg("build")
            .arg(&source)
            .arg("-o")
            .arg(output)
            .arg("--host")
            .arg(&host)
            .args(more)
            .output()
            .unwrap()
    };
    // `--object` writes the object the library makes of the same unit.
    let object = dir.join("first.o");
    fs::write(&object, b"previous object").unwrap();
    assert!(cli(&object, &["--object"]).status.success());
    let main = std::fs::read_to_string(&source).unwrap();
    let declarations = fipe_codegen_x64_elf::host_declarations(&host).unwrap();
    let (_, program) = Unit::new(&main, declarations.clone(), vec![]).unwrap();
    let carried = common::carried(&main, declarations, vec![]);
    let expected = program
        .with_native_transport(|p| lower::object(p, &carried))
        .unwrap();
    let first = elf::write(&expected).unwrap();
    assert_eq!(fs::read(&object).unwrap(), first);
    // `--module` carries a file module the source may `use`.
    let examples = fixtures.join("../../../Documentation/examples");
    let geometry = examples.join("geometry.fipe");
    let modules = dir.join("modules.o");
    let built = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("build")
        .arg(examples.join("05-modules.fipe"))
        .args(["-o", modules.to_str().unwrap(), "--object", "--host"])
        .arg(&host)
        .arg("--module")
        .arg(&geometry)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let main =
        std::fs::read_to_string(examples.join("05-modules.fipe")).unwrap();
    let declarations = fipe_codegen_x64_elf::host_declarations(&host).unwrap();
    let files = vec![(
        String::from("geometry"),
        std::fs::read_to_string(&geometry).unwrap(),
    )];
    let (_, program) =
        Unit::new(&main, declarations.clone(), files.clone()).unwrap();
    let carried = common::carried(&main, declarations, files);
    let expected = program
        .with_native_transport(|p| lower::object(p, &carried))
        .unwrap();
    assert_eq!(
        std::fs::read(&modules).unwrap(),
        elf::write(&expected).unwrap()
    );
    // Linked and run with no host pipe, the std host admits the run
    // first, as `fipe run` does: the conformance host's constant is no
    // member it implements, so the run is refused before any output.
    let executable = dir.join("first");
    let runtime = common::runtime().to_str().unwrap();
    let built = cli(&executable, &["--runtime", runtime]);
    assert!(built.status.success(), "{built:?}");
    assert_eq!(fs::read(&object).unwrap(), first);
    let run = Command::new(&executable).output().unwrap();
    assert_eq!(run.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "");
    assert_eq!(
        String::from_utf8_lossy(&run.stderr),
        format!(
            "the run is not admitted for {}: error[ADM014] \
             admission.missing-member: the host does not implement \
             required member 134\n",
            executable.display()
        )
    );
    // A request it cannot read is refused with the usage.
    let refused = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("run")
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("usage"));
}

#[test]
fn linking_keeps_a_source_or_archive_named_like_an_object() {
    let dir = common::scratch("link neighbours");
    let input = dir.join("answer.o");
    let other = dir.join("answer.ll");
    fs::write(&input, "42\n").unwrap();
    fs::write(&other, "17\n").unwrap();
    let build = |source: &Path, runtime: &Path| {
        Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .arg("build")
            .arg(source)
            .arg("--runtime")
            .arg(runtime)
            .arg("-o")
            .arg(dir.join("answer"))
            .output()
            .unwrap()
    };
    let refused = build(&other, &input);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("answer.o"));
    assert_eq!(fs::read(&input).unwrap(), b"42\n");
    assert_eq!(fs::read(&other).unwrap(), b"17\n");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    let linked = build(&input, common::runtime());
    assert!(linked.status.success(), "{linked:?}");
    let ran = Command::new(dir.join("answer")).output().unwrap();
    assert!(ran.status.success(), "{ran:?}");
    assert_eq!(ran.stdout, b"42\n");
    assert_eq!(fs::read(&input).unwrap(), b"42\n");
    assert_eq!(fs::read(&other).unwrap(), b"17\n");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
}

#[cfg(unix)]
#[test]
fn an_executable_named_with_dot_o_keeps_the_original_path_bytes() {
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    let root = common::scratch("native paths");
    let dir = root.join(std::ffi::OsStr::from_bytes(b"build \xff"));
    let other = root.join("build \u{fffd}");
    fs::create_dir(&dir).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(root.join("input.fipe"), "31\n").unwrap();
    fs::write(other.join("program.o"), b"keep program").unwrap();
    fs::write(other.join("library.a"), b"keep archive").unwrap();
    symlink(common::runtime(), dir.join("library.a")).unwrap();
    let output = dir.join("program.o");
    let built = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("build")
        .arg(root.join("input.fipe"))
        .arg("-o")
        .arg(&output)
        .arg("--runtime")
        .arg(dir.join("library.a"))
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let ran = Command::new(output).output().unwrap();
    assert!(ran.status.success(), "{ran:?}");
    assert_eq!(ran.stdout, b"31\n");
    assert_eq!(fs::read(other.join("program.o")).unwrap(), b"keep program");
    assert_eq!(fs::read(other.join("library.a")).unwrap(), b"keep archive");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    assert_eq!(fs::read_dir(other).unwrap().count(), 2);
}

#[test]
fn resource_cli_refuses_before_overwriting_an_object() {
    let dir = common::scratch("resource_refusal");
    let source = dir.join("main.fipe");
    let host = dir.join("host");
    let output = dir.join("sentinel.o");
    std::fs::create_dir(&host).unwrap();
    // A resource behind a callable is an open position; a closed one
    // (`get: () -> Table`) is carried and builds.
    std::fs::write(&source, "use private\nprivate.later ()").unwrap();
    std::fs::write(
        host.join("private.fipe"),
        "pub type resource Table\npub later: () -> ((() -> Table) * Integer)",
    )
    .unwrap();
    std::fs::write(&output, b"preserved").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("build")
        .arg(&source)
        .arg("--object")
        .arg("--host")
        .arg(&host)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains(
        "error[NAT010] native.transport: native execution cannot carry this program's values at main bytes"
    ));
    assert_eq!(std::fs::read(&output).unwrap(), b"preserved");
}

#[test]
fn the_cli_resolves_an_explicit_child_by_its_qualified_stem() {
    let dir = common::scratch("child");
    let main = dir.join("sibling.fipe");
    let child = dir.join("sibling.child.fipe");
    let exe = dir.join("out");
    std::fs::write(&main, "use self.child\nchild.n\n").unwrap();
    std::fs::write(&child, "pub n = 8\n").unwrap();
    let build = |modules: &[&Path]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fipe-native"));
        command.arg("build").arg(&main).arg("-o").arg(&exe);
        for module in modules {
            command.arg("--module").arg(module);
        }
        command
            .arg("--runtime")
            .arg(common::runtime())
            .output()
            .unwrap()
    };
    let missing = build(&[]);
    assert!(!missing.status.success());
    assert_eq!(
        String::from_utf8_lossy(&missing.stderr),
        "fipe-native: main:1:5: error[RES012] resolve.unknown-module: unknown module\n\
         main:2:1: error[RES003] resolve.unknown-name: unknown name\n"
    );
    let decoy = dir.join(".child.fipe");
    std::fs::write(&decoy, "pub n = 99\n").unwrap();
    assert_eq!(build(&[&decoy]).stderr, missing.stderr);
    let linked = build(&[&decoy, &child]);
    assert!(linked.status.success(), "{linked:?}");
    let ran = Command::new(exe).output().unwrap();
    assert!(ran.status.success(), "{ran:?}");
    assert_eq!(ran.stdout, b"8\n");
    assert!(ran.stderr.is_empty());
}

#[test]
fn a_compile_fault_is_located_in_its_module_or_host_source() {
    let dir = common::scratch("foreign-fault");
    let host = dir.join("host");
    std::fs::create_dir(&host).unwrap();
    let helper = host.join("helper.fipe");
    std::fs::write(
        &helper,
        "# a\n# b\n# c\n\npub boom: Integer -> Integer = n => fault \"bad\"\n",
    )
    .unwrap();
    let main = dir.join("fault.fipe");
    std::fs::write(
        &main,
        "use helper\nx: Integer = Compile (helper.boom 3)\nx\n",
    )
    .unwrap();
    for (flag, path) in [("--module", &helper), ("--host", &host)] {
        let out = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .arg("build")
            .arg(&main)
            .arg(flag)
            .arg(path)
            .args(["--object", "-o"])
            .arg(dir.join("test.o"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            "fipe-native: helper:5:37: error[CHK009] check.message: the value demanded at compile time Faults: bad\n",
            "{flag}"
        );
    }
}

#[test]
fn a_host_declaration_index_follows_the_sorted_modules() {
    let dir = common::scratch("host-order");
    let host = dir.join("modules");
    fs::create_dir(&host).unwrap();
    fs::write(dir.join("entry.fipe"), "42\n").unwrap();
    for name in ["commands", "fs", "sys", "cli", "text", "config"] {
        let source = if name == "fs" {
            "pub foo: Absent\n"
        } else {
            ""
        };
        fs::write(host.join(format!("{name}.fipe")), source).unwrap();
    }
    let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .current_dir(&dir)
        .args([
            "build",
            "entry.fipe",
            "--host",
            "modules",
            "--object",
            "-o",
            "entry.o",
        ])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&result.stderr),
        "fipe-native: main: error[ADM028] admission.invalid-declaration: \
         invalid declaration contract reported at module index 4, bytes 9..15\n");
    assert!(!dir.join("entry.o").exists());
}

#[test]
fn a_host_named_main_cannot_replace_the_entry_or_overwrite_the_output() {
    let dir = common::scratch("host-main");
    let host = dir.join("host");
    std::fs::create_dir(&host).unwrap();
    std::fs::write(host.join("main.fipe"), "pub n = 8\n").unwrap();
    let entry = dir.join("entry.fipe");
    std::fs::write(&entry, "91\n").unwrap();
    let output = dir.join("object.o");
    std::fs::write(&output, b"preserved").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("build")
        .arg(&entry)
        .arg("--host")
        .arg(&host)
        .args(["--object", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&result.stderr),
        "fipe-native: error[HST004] host.main: host file main.fipe conflicts with the program entry\n"
    );
    assert_eq!(std::fs::read(&output).unwrap(), b"preserved");
}

#[test]
fn repeated_module_stems_name_both_files_before_writing_output() {
    let dir = common::scratch("repeated-modules");
    for side in ["left", "right"] {
        std::fs::create_dir(dir.join(side)).unwrap();
    }
    std::fs::write(dir.join("entry.fipe"), "use helper\nhelper.n\n").unwrap();
    std::fs::write(dir.join("left/helper.fipe"), "pub n = 7").unwrap();
    let output = dir.join("out.o");
    std::fs::write(&output, b"preserved").unwrap();
    for right in ["# a\n# b\n# c\n\npub n = )\n", "pub n = 9"] {
        std::fs::write(dir.join("right/helper.fipe"), right).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .current_dir(&dir)
            .args([
                "build",
                "entry.fipe",
                "--module",
                "left/helper.fipe",
                "--module",
                "right/helper.fipe",
                "--object",
                "-o",
                "out.o",
            ])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&result.stderr),
            "fipe-native: error[NAT033] native.module-stem: module helper supplied by both left/helper.fipe and right/helper.fipe\n"
        );
        assert_eq!(std::fs::read(&output).unwrap(), b"preserved");
    }
}

#[test]
fn a_repeated_module_shows_separators_in_the_stem_and_both_paths() {
    let dir = common::scratch("module-separators");
    fs::write(dir.join("main.fipe"), "42").unwrap();
    let file = "π\u{2028}x\u{2029}é.fipe";
    let stem = r"π\u{2028}x\u{2029}é";
    let build = || {
        Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .current_dir(&dir)
            .args(["build", "main.fipe", "--object", "-o", "out.o"])
            .arg("--module")
            .arg(format!("left/{file}"))
            .arg("--module")
            .arg(format!("right/{file}"))
            .output()
            .unwrap()
    };
    let missing = build();
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8(missing.stderr)
        .unwrap()
        .starts_with(&format!(
            "fipe-native: left/{stem}.fipe: error[HST001] host.read: "
        )));
    for side in ["left", "right"] {
        fs::create_dir(dir.join(side)).unwrap();
        fs::write(dir.join(side).join(file), "pub n = 7").unwrap();
    }
    let both = build();
    assert_eq!(both.status.code(), Some(1));
    assert!(both.stdout.is_empty());
    assert_eq!(
        String::from_utf8(both.stderr).unwrap(),
        format!(
            "fipe-native: error[NAT033] native.module-stem: module {stem} \
             supplied by both left/{stem}.fipe and right/{stem}.fipe\n"
        )
    );
    assert!(!dir.join("out.o").exists());
}

fn fault_position(main: &str, name: &str, host: bool, expected: &str) {
    let dir = common::scratch("fault-position");
    let module =
        "\n\n\n\n\npub boom: Integer -> Integer = n => fault \"bad\"\n";
    let declarations = if host {
        vec![(
            name.to_owned(),
            "\n\npub boom: Integer -> Integer = n => 7\n".into(),
        )]
    } else {
        vec![]
    };
    let (bytes, code) = Unit::build(
        &dir.join("owner.fipe"),
        main,
        declarations,
        vec![(name.to_owned(), module.into())],
    )
    .unwrap();
    let unit = fipe_native::codec::rebuild(&bytes).unwrap();
    let mut vm = fipe_vm::vm::Machine::new(None);
    let fipe_embed::embed::Outcome::Done(Err(fault)) = vm.run(&unit.program)
    else {
        panic!("expected a fault in {name}");
    };
    let mut sink = fipe_host::Sink::new();
    sink.fault(&fault, &unit.program.tables.borrow(), &unit.sources);
    assert_eq!(String::from_utf8(sink.error).unwrap(), expected);

    let object = code
        .with_native_transport(|program| lower::object(program, &bytes))
        .unwrap();
    let path = dir.join("owner.o");
    std::fs::write(&path, elf::write(&object).unwrap()).unwrap();
    let exe = dir.join("owner");
    fipe_codegen_x64_elf::link::link(&path, common::runtime(), &exe).unwrap();
    let ran = Command::new(exe).output().unwrap();
    assert_eq!(ran.status.code(), Some(1));
    assert_eq!(String::from_utf8(ran.stderr).unwrap(), expected);
}

#[test]
fn a_child_and_a_host_module_share_a_name() {
    fault_position(
        "use self.child\nchild.boom 1",
        "owner.child",
        true,
        "fault in owner.child at 6:37: error[RUN009] run.message: bad\n",
    );
}

#[test]
fn a_file_and_the_host_commands_share_a_name() {
    fault_position(
        "use commands\ncommands.boom 1",
        "commands",
        true,
        "fault in commands at 6:37: error[RUN009] run.message: bad\n",
    );
}

#[test]
fn a_file_named_commands_without_host_declarations() {
    fault_position(
        "use commands\ncommands.boom 1",
        "commands",
        false,
        "fault in commands at 6:37: error[RUN009] run.message: bad\n",
    );
}

#[test]
fn a_file_named_main_and_the_entry_have_their_own_positions() {
    fault_position(
        "use main\nmain.boom 3",
        "main",
        false,
        "fault in main at 6:37: error[RUN009] run.message: bad\n",
    );
    fault_position(
        "use main\nfault \"bad\"",
        "main",
        false,
        "fault in main at 2:1: error[RUN009] run.message: bad\n",
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_long_executable_name_stays_intact_when_the_object_needs_a_short_name() {
    let dir = common::scratch("long name");
    let name = "n".repeat(255);
    fs::write(dir.join("main.fipe"), "42\n").unwrap();
    fs::write(dir.join("x.o"), b"keep").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .current_dir(&dir)
        .args(["build", "main.fipe", "-o", &name, "--runtime"])
        .arg(common::runtime())
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(0), "{result:?}");
    assert!(result.stdout.is_empty() && result.stderr.is_empty());
    let program = Command::new(dir.join(name)).output().unwrap();
    assert_eq!(program.status.code(), Some(0));
    assert_eq!(program.stdout, b"42\n");
    assert!(program.stderr.is_empty());
    assert_eq!(fs::read(dir.join("x.o")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_options_report_the_reason_before_the_usage() {
    let usage = "usage: fipe-native build <file.fipe> -o <output> \
                 [--host DIR] [--module FILE]... [--runtime LIB] [--object]";
    for (args, expected) in [
        (&[][..], "error[NAT026] native.command: expected build"),
        (
            &["read"][..],
            "error[NAT026] native.command: expected build, got read",
        ),
        (
            &["build", "--host"][..],
            "error[NAT027] native.option-value: --host takes a path",
        ),
        (
            &["build", "--a é\nb"][..],
            "error[NAT028] native.option: unknown option '--a é\\nb'",
        ),
        (
            &["build", "one", "a é\tb"][..],
            "error[NAT029] native.extra-source: extra source 'a é\\tb'",
        ),
        (
            &["build", "-o", "out"][..],
            "error[NAT030] native.source: missing main source",
        ),
        (
            &["build", "one"][..],
            "error[NAT031] native.output: missing -o output",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!("fipe-native: {expected}\n{usage}\n")
        );
    }
}

#[test]
fn native_input_diagnostics_keep_the_path_and_the_first_read_error() {
    let dir = common::scratch("native-read");
    fs::write(dir.join("main.fipe"), "1").unwrap();
    let host = "host é\nnotes";
    fs::create_dir(dir.join(host)).unwrap();
    fs::write(dir.join(host).join("commands.fipe"), [255]).unwrap();
    let file = "file é\tname";
    for (main, args, expected) in [
        ("main.fipe", &["--host", host, "--module", file][..],
            "'host é\\nnotes': error[NAT032] native.host-read: cannot read host declarations: "),
        (file, &["--host", host][..],
            "'file é\\tname': error[HST001] host.read: cannot read: "),
        ("main.fipe", &["--module", file][..],
            "'file é\\tname': error[HST001] host.read: cannot read: "),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .args(["build", main, "-o", "out"])
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let text = String::from_utf8(output.stderr).unwrap();
        assert!(text.starts_with(&format!("fipe-native: {expected}")), "{text}");
        assert_eq!(text.lines().count(), 1);
    }
    assert!(!dir.join("out").exists());
}

#[test]
fn startup_reports_the_first_repeated_row_by_origin_and_name() {
    use fipe_native::codec::{Envelope, SourceProfile};
    let dir = common::scratch("startup-names");
    let (unit, program) = Unit::new("42", vec![], vec![]).unwrap();
    let startup = |input: &[u8], expected: &str| {
        let obj = lower::object(&program, input);
        let path = dir.join("entry.o");
        fs::write(&path, elf::write(&obj).unwrap()).unwrap();
        let executable = dir.join("entry");
        fipe_codegen_x64_elf::link::link(&path, common::runtime(), &executable)
            .unwrap();
        let result = Command::new(executable).output().unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&result.stderr),
            format!("fipe: {expected}\n")
        );
    };
    let mut envelope = Envelope {
        profile: SourceProfile::None,
        declarations: vec![],
        prepared: vec![("math".into(), String::new(), vec![]); 2],
        roots: vec![],
        bindings: vec![],
        main: "42".into(),
        files: vec![],
        fingerprint: 0,
    };
    startup(
        &envelope.encode(),
        "error[LIB002] library.duplicate: repeated library source 'math'",
    );
    let mut legacy = unit;
    legacy.files = vec![("é a\nb".into(), String::new()); 2];
    envelope.files.clone_from(&legacy.files);
    let file =
        "error[NAT007] native.repeated-file: repeated file module 'é a\\nb'";
    startup(&legacy.encode(), file);
    startup(&envelope.encode(), file);
    for name in ["commands", "api"] {
        let rows = vec![(name.to_string(), String::new()); 2];
        legacy.sources.truncate(1);
        legacy.sources.extend(rows.clone());
        envelope.declarations = rows;
        let expected = format!(
            "error[NAT006] native.repeated-host: repeated host source '{name}'"
        );
        startup(&legacy.encode(), &expected);
        startup(&envelope.encode(), &expected);
    }
}

#[cfg(unix)]
#[test]
fn distinct_module_paths_can_give_the_same_name() {
    use std::os::unix::ffi::OsStrExt;
    let dir = common::scratch("module-paths");
    fs::write(dir.join("main.fipe"), "1").unwrap();
    let paths = [
        std::ffi::OsStr::from_bytes(b"ab\xfe.fipe"),
        std::ffi::OsStr::from_bytes(b"ab\xff.fipe"),
    ];
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fipe-native"));
        command
            .current_dir(&dir)
            .args(["build", "--object", "-o", "out"]);
        command
    };
    for path in paths {
        let main = command().arg(path).output().unwrap();
        let module = command()
            .args(["main.fipe", "--module"])
            .arg(path)
            .output()
            .unwrap();
        assert_eq!(main.status.code(), Some(1));
        assert_eq!(module.status.code(), Some(1));
        assert_eq!(main.stderr, module.stderr);
        assert!(String::from_utf8_lossy(&main.stderr).starts_with(&format!(
            "fipe-native: {}: error[HST001] host.read: ",
            path.as_bytes().escape_ascii()
        )));
        fs::write(dir.join(path), "pub n = 1").unwrap();
        assert!(command()
            .args(["main.fipe", "--module"])
            .arg(path)
            .output()
            .unwrap()
            .status
            .success());
    }
    let both = command()
        .args(["main.fipe", "--module"])
        .arg(paths[0])
        .arg("--module")
        .arg(paths[1])
        .output()
        .unwrap();
    assert_eq!(both.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&both.stderr),
        "fipe-native: error[NAT033] native.module-stem: module ab\u{fffd} supplied by both ab\\xfe.fipe and ab\\xff.fipe\n"
    );
}

#[cfg(unix)]
#[test]
fn module_paths_distinguish_bytes_from_their_spellings_in_both_orders() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let dir = common::scratch("module-spellings");
    fs::write(dir.join("main.fipe"), "42").unwrap();
    for [left, right] in [
        [
            (&b"a\n/math.fipe"[..], r"a\n/math.fipe"),
            (&br"a\n/math.fipe"[..], r"a\\n/math.fipe"),
        ],
        [
            (&b"ab\xfe/math.fipe"[..], r"ab\xfe/math.fipe"),
            (&br"ab\xfe/math.fipe"[..], r"ab\\xfe/math.fipe"),
        ],
        [
            (
                &b"Sam's \xc3\xa9\xff/math.fipe"[..],
                r"'Sam\'s é\xff/math.fipe'",
            ),
            (
                &b"Sam's \xc3\xa9\\xff/math.fipe"[..],
                r"'Sam\'s é\\xff/math.fipe'",
            ),
        ],
    ] {
        for (raw, _) in [left, right] {
            let path = dir.join(OsStr::from_bytes(raw));
            fs::create_dir(path.parent().unwrap()).unwrap();
            fs::write(path, "pub n = 1").unwrap();
        }
        for [(a, first), (b, second)] in [[left, right], [right, left]] {
            let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
                .current_dir(&dir)
                .args([
                    "build",
                    "main.fipe",
                    "--object",
                    "-o",
                    "out",
                    "--module",
                ])
                .arg(OsStr::from_bytes(a))
                .arg("--module")
                .arg(OsStr::from_bytes(b))
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            assert_eq!(
                String::from_utf8(result.stderr).unwrap(),
                format!(
                    "fipe-native: error[NAT033] native.module-stem: \
                         module math supplied by both {first} and {second}\n"
                )
            );
            assert!(!dir.join("out").exists());
        }
    }
}

#[cfg(unix)]
#[test]
fn argument_errors_keep_the_text_around_each_byte_outside_utf8() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let dir = common::scratch("argument-spellings");
    fs::write(dir.join("main.fipe"), "42").unwrap();
    let argument = OsStr::from_bytes(b"caf\xc3\xa9 \"book\"\xff\xc3\xa9\\n\n");
    let expected = r#"'café "book"\xffé\\n\n'"#;
    let read = "error[HST001] host.read: cannot read";
    let host = "error[NAT032] native.host-read: cannot read host declarations";
    let detail = fs::read(dir.join(argument)).unwrap_err();
    for (args, reason) in [
        (&[][..], read),
        (&["main.fipe", "--module"][..], read),
        (&["main.fipe", "--host"][..], host),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .current_dir(&dir)
            .args(["build", "--object", "-o", "out"])
            .args(args)
            .arg(argument)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        assert_eq!(
            String::from_utf8(result.stderr).unwrap(),
            format!("fipe-native: {expected}: {reason}: {detail}\n")
        );
    }
    let option = OsStr::from_bytes(b"--\xfe\\xfe\t");
    for (args, value, reason) in [
        (
            &[][..],
            argument,
            format!(
                "error[NAT026] native.command: expected build, got {expected}"
            ),
        ),
        (
            &["build"][..],
            option,
            String::from(
                r"error[NAT028] native.option: unknown option --\xfe\\xfe\t",
            ),
        ),
        (
            &["build", "main.fipe"][..],
            argument,
            format!(
                "error[NAT029] native.extra-source: extra source {expected}"
            ),
        ),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .current_dir(&dir)
            .args(args)
            .arg(value)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        let text = String::from_utf8(result.stderr).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(
            text.starts_with(&format!("fipe-native: {reason}\nusage: ")),
            "{text}"
        );
    }
    assert!(!dir.join("out").exists());
}
