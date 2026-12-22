//! Script and native runner parity for output, permissions, time and charges.

use super::*;

/// The executable `fipe build` makes of `script` in `dir`.
fn built(dir: &Path, script: &str) -> PathBuf {
    built_with(dir, script, &[])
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
        (
            "text.fipe",
            "put ./effect.txt \"x\"\nsize: String -> Integer = s => len s\nsize\n",
            &[],
            b"\xff",
        ),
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
        ("", "fault in main at 3:1: error[HST008] host.input-utf8: host: the input is not UTF-8 text\n", 2),
        ("", "fault in main at 1:1: error[RUN002] run.divide-by-zero: division by zero\n", 1),
        ("2\n", "", 0),
        ("a b\n", "", 0),
        (
            "",
            "fault in main at 2:1: error[HST006] host.input-spot: host: host input enters only a String \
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
        (
            String::new(),
            "bad.fipe:1:1: error[RES003] resolve.unknown-name: unknown name\n"
                .into(),
            2
        )
    );
    let built = fipe(&dir, &["build", "bad.fipe", "-o", "bad.exe"], b"");
    assert_eq!(shown(&built), ran);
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
            "fault in main at 1:7: error[RUN008] run.host: host: ../other/esc.txt is outside the \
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
    use fipe_check::check;
    use fipe_embed::embed;
    const CARRIED: &str = "use time_types\n\
                           f: time_types.Instant -> Integer = _ => 1\n";
    const L: &str =
        "type L: Len { n: I64 }\nimpl L: Len { len = self => 99 }\n";
    let dispatch = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("backend/codegen-x64-elf/tests/fixtures/drift/dispatch.fipe"),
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
            Ok(check::NativeRoute::Carried),
            "{name}"
        );
        let standalone = code.with_data_machine(None, |_, machine| {
            assert!(matches!(
                machine.start(None).unwrap(),
                embed::Outcome::Done(Ok(_))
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

/// A written row that asks the host runs where the value is packed, before
/// and after another effect and for a generic type; rows that ask nothing
/// need nothing.
#[test]
fn a_written_row_of_a_packed_value_reaches_the_host() {
    let dir = scratch("packed-rows");
    let show = "type T: Show { n: Integer }\nimpl T: Show { show = self => cat ./in.txt }\n";
    let eq = "type E: Eq { n: Integer }\nimpl E: Eq { eq = other self => (cat ./in.txt) == \"in\" }\n";
    let len = "type L: Len { n: Integer }\nsize: Integer -> Natural = n => len (cat ./in.txt)\nimpl L: Len { len = self => size self.n }\n";
    let generic = "type G<A>: Show { v: A }\nimpl G<a>: Show { show = self => ";
    // A generic function gives the row the function that asks the host.
    let moved = "type G<A> { x: A }\nunwrap: G<a> -> a = g => g.x\ntype S: Show { g: G<Integer -> String> }\nimpl S: Show { show = self => (unwrap self.g) 1 }\ntype D: Read { s: String }\nimpl D: Read { read = t => Ok (D (cat ./in.txt)) }\nreads: Integer -> String = n => { r: Result<D, ParseError> = read \"1\"\nr | { Ok d => d.s, Err e => \"e\" } }\n";
    let scripts = [
        ("show.fipe", format!("{show}s: Show = T 1\nshow s\n"), "in\n"),
        (
            "after.fipe",
            format!("{show}\"out\" | put ./out.txt\nxs: Vec<Show> = [T 1, 5]\nxs | map show | join \" \"\n"),
            "in 5\n",
        ),
        ("eq.fipe", format!("{eq}xs: Vec<Eq> = [E 1]\nxs == xs\n"), "True\n"),
        ("len.fipe", format!("{len}x: Len = L 1\nlen x\n"), "2\n"),
        (
            "generic.fipe",
            format!("{generic}cat ./in.txt }}\nxs: Vec<Show> = [G 1, G \"x\"]\nxs | map show | join \" \"\n"),
            "in in\n",
        ),
        (
            "pure.fipe",
            format!("{generic}\"G\" }}\nxs: Vec<Show> = [G 1, G \"x\"]\nxs | map show | join \" \"\n"),
            "G G\n",
        ),
        (
            "moved.fipe",
            format!("{moved}\"out\" | put ./out.txt\nx: Show = S (G reads)\nshow x\n"),
            "in\n",
        ),
    ];
    fs::write(dir.join("in.txt"), "in").unwrap();
    for (script, text, stdout) in scripts {
        fs::write(dir.join(script), text).unwrap();
        let expected = (stdout.into(), String::new(), 0);
        let ran = shown(&fipe(&dir, &["run", script], b""));
        assert_eq!(ran, expected, "{script} under run");
        let exe = built(&dir, script);
        let ran = shown(&run_exe(&dir, &exe, &[], b"", &[]));
        assert_eq!(ran, expected, "{script} as an executable");
    }
    assert_eq!(fs::read_to_string(dir.join("out.txt")).unwrap(), "out");
}

/// A script reads values two helper files store, one of which reads the
/// other's, in either order of `use`.
#[test]
fn values_other_modules_store_are_read_under_run_and_build() {
    let dir = scratch("module-values");
    fs::write(
        dir.join("one.fipe"),
        "use two\npub n: Integer = 3\npub a = two.b + 1\nplus = a b => a + b\npub k: Integer -> Integer = plus two.b\n",
    )
    .unwrap();
    fs::write(
        dir.join("two.fipe"),
        "k = 4\npub f: Integer -> Integer = x => x + k\npub b = len \"abc\"\npub xs: Vec<Integer> = [1, 2]\npub go: () -> Integer = () => xs | map (x => x + 1) | sum\npub s: Show = 4\n",
    )
    .unwrap();
    let line = "(one.n + 1, two.f 3, one.a, one.k 1, two.xs | map (x => x + 1), two.xs | sum, len two.xs, two.go (), two.s.show)\n";
    let expected = "(4, 7, 4, 4, [2, 3], 3, 2, 5, \"4\")\n";
    for (script, uses) in [
        ("first.fipe", "use one\nuse two\n"),
        ("second.fipe", "use two\nuse one\n"),
    ] {
        fs::write(dir.join(script), format!("{uses}{line}")).unwrap();
        for profile in ["legacy", "standard"] {
            let more = ["--host-profile", profile];
            let expected = (expected.into(), String::new(), 0);
            let args = ["run", more[0], more[1], script];
            let ran = shown(&fipe(&dir, &args, b""));
            assert_eq!(ran, expected, "{script} under run {profile}");
            let exe = built_with(&dir, script, &more);
            let ran = shown(&run_exe(&dir, &exe, &[], b"", &[]));
            assert_eq!(ran, expected, "{script} as an executable {profile}");
        }
    }
}
