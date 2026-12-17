//! File operands and write directories retain their OS spelling.

use super::*;
use std::{fmt::Write as _, os::unix::ffi::OsStrExt};

fn command(dir: &Path, verb: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fipe"));
    command
        .current_dir(dir)
        .env("FIPE_CACHE_DIR", "")
        .stdin(Stdio::null())
        .arg(verb);
    command
}

fn expect(command: &mut Command, code: i32, stdout: &str, stderr: &str) {
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{command:?}: {output:?}");
    assert_eq!(output.stdout, stdout.as_bytes(), "{command:?}: {output:?}");
    assert_eq!(output.stderr, stderr.as_bytes(), "{command:?}: {output:?}");
}

#[test]
fn legacy_loads_the_requested_file_and_gives_the_script_text() {
    let dir = scratch("source-names");
    let byte = OsStr::from_bytes(b"story\xff.fipe");
    let text = OsStr::new("story�.fipe");
    fs::write(dir.join(byte), "7\n").unwrap();
    expect(command(&dir, "run").arg(byte), 0, "7\n", "");
    fs::write(dir.join(text), "8\n").unwrap();
    expect(command(&dir, "run").arg(byte), 0, "7\n", "");
    expect(command(&dir, "run").arg(text), 0, "8\n", "");
    fs::write(dir.join(byte), "use cli\ncli.args\n").unwrap();
    expect(
        command(&dir, "run")
            .arg(byte)
            .args(["--host-profile", "legacy", "--"])
            .arg(byte),
        0,
        "[\"story�.fipe\"]\n",
        "",
    );
    fs::remove_file(dir.join(byte)).unwrap();
    let detail = fs::read(dir.join(byte)).unwrap_err();
    let missing = format!(
        "story\\xff.fipe: error[HST001] host.read: cannot read: {detail}\n"
    );
    for verb in ["run", "check"] {
        expect(command(&dir, verb).arg(byte), 2, "", &missing);
        for profile in ["standard", "none"] {
            expect(
                command(&dir, verb).arg(byte).args(["--host-profile", profile]),
                2,
                "",
                "fipe: error[HST018] host.argument-utf8: argument story\\xff.fipe is not UTF-8\n",
            );
        }
    }
    assert!(!dir.join(byte).exists());
    assert_eq!(fs::read(dir.join(text)).unwrap(), b"8\n");
}

#[test]
fn check_names_each_source_in_order_at_its_own_position() {
    let dir = scratch("source-positions");
    let mut check = command(&dir, "check");
    let mut expected = String::new();
    for (bytes, shown, line) in [
        (&b"file\xff"[..], r"file\xff", 1),
        (b"file\xfe", r"file\xfe", 2),
        ("file�".as_bytes(), "file�", 3),
        (br"file\xff", r"file\\xff", 4),
        (b"file\n", r"file\n", 5),
        (br"file\n", r"file\\n", 6),
    ] {
        let name = OsStr::from_bytes(bytes);
        let source = "# café\n".repeat(line - 1);
        let (text, reason) = if line % 2 == 0 {
            (
                "x = )\n",
                "5: error[SYN002] syntax.expected: expected an expression",
            )
        } else {
            (
                "x: Integer = True\nx\n",
                "14: error[TYP004] type.mismatch: expected Integer, found Bool",
            )
        };
        fs::write(dir.join(name), source + text).unwrap();
        check.arg(name);
        writeln!(expected, "{shown}:{line}:{reason}").unwrap();
    }
    expect(&mut check, 1, "", &expected);
}

#[test]
fn admission_shows_the_requested_entry_on_one_line() {
    let dir = scratch("admission-names");
    let path = OsStr::from_bytes(b"book\xff\n\\n.fipe");
    fs::write(
        dir.join(path),
        "type B<T>: Show { v: T }\nimpl B<a>: Show { show = self => \"b\" }\n\
         n = len (show (B 1))\ncount: String -> Integer = s => len s\ncount\n",
    )
    .unwrap();
    fs::write(dir.join("book�\n\\n.fipe"), "8\n").unwrap();
    expect(
        command(&dir, "run").arg(path),
        2,
        "",
        "the run is not admitted for book\\xff\\n\\\\n.fipe: error[ADM019] \
         admission.incomplete: admission cannot follow every call this code may make\n",
    );
}

#[test]
fn run_and_repl_check_both_write_directories_as_given() {
    let dir = scratch("write-directories");
    fs::write(dir.join("one.fipe"), "1\n").unwrap();
    let byte = OsStr::from_bytes(b"room\xff");
    let text = OsStr::new("room�");
    let here = OsStr::new(".");
    for (present, absent) in [(byte, text), (text, byte)] {
        fs::create_dir(dir.join(present)).unwrap();
        let detail = fs::canonicalize(dir.join(absent)).unwrap_err();
        let message = format!(
            "fipe: the write roots: error[CLI018] cli.write-roots: {detail}\n"
        );
        for verb in ["run", "repl"] {
            let call = |left: &OsStr, right: &OsStr| {
                let mut cmd = command(&dir, verb);
                if verb == "run" {
                    cmd.arg("one.fipe");
                }
                cmd.arg("--allow-write").arg(left);
                cmd.arg("--allow-write").arg(right);
                cmd
            };
            let out = if verb == "run" {
                "1\n"
            } else {
                "host: adaptor/host/host/decl\nfipe> \n"
            };
            expect(&mut call(present, here), 0, out, "");
            expect(&mut call(here, present), 0, out, "");
            expect(&mut call(absent, present), 2, "", &message);
            expect(&mut call(present, absent), 2, "", &message);
        }
        assert!(!dir.join(absent).exists());
        fs::remove_dir(dir.join(present)).unwrap();
    }
}

#[test]
fn run_and_repl_write_only_under_the_selected_name() {
    use std::os::unix::fs::symlink;
    let root = scratch("write-names");
    let work = root.join("work");
    let chosen = root.join(OsStr::from_bytes(b"room\xff"));
    let other = root.join("room�");
    fs::create_dir(&work).unwrap();
    for (name, path) in [("chosen", &chosen), ("other", &other)] {
        fs::create_dir(path).unwrap();
        symlink(path, work.join(name)).unwrap();
    }
    let write = |text: &str| {
        fs::write(work.join("script.fipe"), text).unwrap();
        let mut run = command(&work, "run");
        run.args(["script.fipe", "--allow-write"]).arg(&chosen);
        run
    };
    expect(&mut write("put ./chosen/value \"one\"\n"), 0, "", "");
    expect(
        &mut write("put ./other/value \"two\"\n"),
        1,
        "",
        "fault in main at 1:1: error[RUN008] run.host: host: ./other/value is outside the write roots\n",
    );
    assert_eq!(fs::read(chosen.join("value")).unwrap(), b"one");
    assert!(!other.join("value").exists());

    let mut repl = command(&work, "repl")
        .arg("--allow-write")
        .arg(&chosen)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    repl.stdin.take().unwrap().write_all(
        b"put ./other/value \"two\"\n\nput ./chosen/value \"three\"\n\n:q\n",
    ).unwrap();
    let (out, err, status) = shown(&repl.wait_with_output().unwrap());
    assert_eq!((status, err.as_str()), (0, ""));
    assert_eq!(out.matches("error[RUN008]").count(), 1);
    assert!(out.contains("./other/value is outside the write roots"));
    assert_eq!(fs::read(chosen.join("value")).unwrap(), b"three");
    assert!(!other.join("value").exists());
}

#[test]
fn each_entry_uses_its_own_child_with_and_without_the_cache() {
    let dir = scratch("child-names");
    let cache = dir.join("cache");
    let mut entries = Vec::new();
    for (bytes, value) in [
        (&b"box\xff"[..], 7),
        ("box�".as_bytes(), 8),
        (br"box\xff", 9),
        (b"box\xfe", 10),
    ] {
        let folder = dir.join(OsStr::from_bytes(bytes));
        for base in [folder.clone(), folder.join("book")] {
            let entry = base.with_extension("fipe");
            fs::create_dir_all(&base).unwrap();
            fs::write(&entry, "use self.child\nchild.n\n").unwrap();
            fs::write(base.join("child.fipe"), format!("pub n = {value}\n"))
                .unwrap();
            entries.push((entry, format!("{value}\n")));
        }
    }
    for location in [Path::new(""), &cache, &cache] {
        for (entry, value) in &entries {
            expect(
                command(&dir, "run")
                    .arg(entry)
                    .env("FIPE_CACHE_DIR", location),
                0,
                value,
                "",
            );
        }
    }
    assert!(cache.join("v1").is_dir());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn both_native_builds_use_the_requested_entry_and_its_child() {
    let dir = scratch("native-entry-names");
    let folder = dir.join(OsStr::from_bytes(b"box\xff"));
    let entry = folder.with_extension("fipe");
    let output = dir.join("answer");
    let import = "use self.child\nchild.n\n";
    fs::write(dir.join("box�.fipe"), import).unwrap();
    for (base, value) in [(&folder, 7), (&dir.join("box�"), 8)] {
        fs::create_dir(base).unwrap();
        fs::write(base.join("child.fipe"), format!("pub n = {value}\n"))
            .unwrap();
    }
    for (source, code, stdout, stderr) in
        [(import, 0, "7\n", ""), ("Err \"stop\"\n", 1, "", "stop\n")]
    {
        fs::write(&entry, source).unwrap();
        for flags in [&[][..], &["--llvm"]] {
            expect(
                command(&dir, "build")
                    .arg(&entry)
                    .args(["-o", "answer", "--runtime"])
                    .arg(runtime())
                    .args(flags),
                0,
                "",
                "",
            );
            expect(
                Command::new(&output).current_dir(&dir),
                code,
                stdout,
                stderr,
            );
            fs::remove_file(&output).unwrap();
        }
        assert_eq!(fs::read(&entry).unwrap(), source.as_bytes());
        assert_eq!(
            fs::read(dir.join("box�/child.fipe")).unwrap(),
            b"pub n = 8\n"
        );
    }
}
