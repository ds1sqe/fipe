//! Host selection, script arguments and legacy budgets.

use super::*;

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
    let not_none = "s.fipe:1:5: error[RES013] resolve.not-exported: the module exports no such name\n\
                    s.fipe:2:1: error[RES003] resolve.unknown-name: unknown name\n";
    assert_eq!(ran[7], (String::new(), not_none.into(), 2));
    // `check` runs nothing: no output, only the exit code.
    assert_eq!(ran[8], ok(""));
    assert_eq!(ran[9], (String::new(), not_none.into(), 1));
    let legacy = "s.fipe:1:5: error[RES012] resolve.unknown-module: unknown module\ns.fipe:2:1: error[RES003] resolve.unknown-name: unknown name\n";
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
            "fipe: error[HST018] host.argument-utf8: argument \\xff is not UTF-8\n",
        ),
        (
            [&os(&standard)[..], &[invalid]].concat(),
            "fipe: error[HST018] host.argument-utf8: argument \\xff is not UTF-8\n",
        ),
        (
            os(&[&standard[..], &["none.fipe", "--", long.as_str()]].concat()),
            "fipe: the script's arguments: error[HST015] host.argument-length: argument 0 exceeds 65536 bytes\n",
        ),
        (
            os(&[&standard[..], &["none.fipe", "--"], &many].concat()),
            "fipe: the script's arguments: error[HST014] host.argument-count: more than 4096 arguments\n",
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
                "error[CLI019] cli.allow-write: --allow-write is not accepted with --host-profile standard",
            ),
        ),
        (
            with("none", &["s.fipe", "--allow-write", "."]),
            refused("error[CLI019] cli.allow-write: --allow-write is not accepted with --host-profile none"),
        ),
        (
            with("standard", &["s.fipe", "--budget", "9", "--budget", "9"]),
            refused("error[CLI020] cli.repeated-budget: --budget is accepted once with --host-profile standard"),
        ),
        (
            with("standard", &["-"]),
            refused("error[CLI021] cli.run-dash: FILE - is not accepted with --host-profile standard"),
        ),
        (
            with("none", &["s.fipe", "--", "a"]),
            refused(
                "error[CLI022] cli.no-script-arguments: script arguments are not accepted with --host-profile none",
            ),
        ),
        (
            with("none", &["s.fipe", "--no-args"]),
            refused(
                "error[CLI022] cli.no-script-arguments: --no-args is not accepted with --host-profile none",
            ),
        ),
        (
            with("standard", &["s.fipe", "--no-args", "--", "a"]),
            refused("error[CLI024] cli.script-arguments: --no-args conflicts with script arguments"),
        ),
        (
            with("legacy", &["s.fipe", "--no-args"]),
            refused("error[CLI023] cli.no-args-sources: --no-args needs --host-profile standard"),
        ),
        (
            shown(&fipe(&dir, &["run", "s.fipe", "--no-args"], b"")),
            refused("error[CLI023] cli.no-args-sources: --no-args needs --host-profile standard"),
        ),
    ];
    for (ran, expected) in cases {
        assert_eq!(ran, expected);
    }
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
            "error[CLI007] cli.repeated-option: --host-profile is accepted once\n",
        ),
        (
            with("standard", &["s.fipe", "--no-args", "--no-args"]),
            "error[CLI007] cli.repeated-option: --no-args is accepted once\n",
        ),
        (
            with("native", &["s.fipe"]),
            "error[CLI008] cli.sources: --host-profile takes legacy, standard or none, got native\n",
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
            "error[CLI007] cli.repeated-option: --host-profile is accepted once\n",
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

#[test]
fn a_trailing_separator_keeps_an_empty_argument_list() {
    let dir = scratch("profile-empty-list");
    fs::write(dir.join("one.fipe"), "1\n").unwrap();
    for options in [&["standard"][..], &["standard", "--no-args"], &["none"]] {
        let args =
            [&["run", "one.fipe", "--host-profile"][..], options, &["--"]]
                .concat();
        assert_eq!(
            shown(&fipe(&dir, &args, b"")),
            ("1\n".into(), String::new(), 0)
        );
    }
}

#[test]
fn a_missing_write_directory_keeps_the_load_order() {
    let dir = scratch("command-write-roots");
    fs::write(dir.join("one.fipe"), "1\n").unwrap();
    for args in [
        &["run", "one.fipe", "--allow-write", "missing"][..],
        &["repl", "--allow-write", "missing"],
    ] {
        let (stdout, stderr, status) = shown(&fipe(&dir, args, b""));
        assert_eq!(status, 2);
        assert!(stdout.is_empty());
        assert!(stderr.starts_with(
            "fipe: the write roots: error[CLI018] cli.write-roots: "
        ));
    }
    let missing = ["run", "absent.fipe", "--allow-write", "missing"];
    let (stdout, stderr, status) = shown(&fipe(&dir, &missing, b""));
    assert_eq!(status, 2);
    assert!(stdout.is_empty());
    assert!(stderr.starts_with("absent.fipe: error[HST001] host.read: "));
}
