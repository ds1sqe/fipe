//! The Standard and None source profiles on the checked path: the
//! prepared `std` resolves and runs, the handler table follows the
//! profile, and an adjacent `std.fipe` is refused at its import.
use fipe::admission::RunError;
use fipe_host::{
    load_checked, load_checked_in, Diagnostic, Host, LoadError, Policy,
    Refusal, SourceProfile, TimeGroups,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

const PATH: &str =
    "use std.path\npath.parse \"a/b\" | { Ok p => path.components p, Err _ => [] }\n";
const TIME: &str = "use std.time\ntime.wall_now ()\n";
const ENV: &str = "use std.env\nenv.args ()\n";

/// A fresh directory holding `files`; the path of the first.
fn script(files: &[(&str, &str)]) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "standard-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    for (name, text) in files {
        fs::write(dir.join(name), text).unwrap();
    }
    dir.join(files[0].0)
}

/// The success output, error output and exit of an admitted run.
fn run(
    path: &Path,
    profile: SourceProfile,
    grants: TimeGroups,
) -> (String, String, u8) {
    let script = load_checked_in(path, profile).unwrap();
    let mut host = Host::new(Policy::new(path.parent().unwrap(), &[]).unwrap())
        .with_time(grants);
    let (observation, exit) = host.run(&script, &mut &b""[..], None);
    let observation = observation.unwrap();
    (
        String::from_utf8(observation.success).unwrap(),
        String::from_utf8(observation.error).unwrap(),
        exit,
    )
}

fn check_error(path: &Path, profile: SourceProfile) -> Vec<Diagnostic> {
    match load_checked_in(path, profile) {
        Err(LoadError::Check(diagnostics)) => diagnostics,
        Err(other) => panic!("not a check error: {other}"),
        Ok(_) => panic!("{profile:?} checked"),
    }
}

#[test]
fn std_path_runs_on_standard_and_none_and_is_unknown_on_legacy() {
    let path = script(&[("main.fipe", PATH)]);
    let none = TimeGroups::default();
    for profile in [SourceProfile::Standard, SourceProfile::None] {
        let ran = run(&path, profile, none);
        assert_eq!(ran, ("[\"a\", \"b\"]\n".into(), String::new(), 0));
    }
    let legacy = check_error(&path, SourceProfile::Legacy);
    let first = &legacy[0];
    assert_eq!((first.line, first.column), (1, 5), "{legacy:?}");
    assert_eq!(first.message, "unknown module");
    // `load_checked` is the Legacy branch.
    assert!(matches!(load_checked(&path), Err(LoadError::Check(_))));
}

#[test]
fn std_time_reads_the_wall_clock_only_when_granted() {
    let path = script(&[("main.fipe", TIME)]);
    let wall = TimeGroups {
        wall: true,
        ..TimeGroups::default()
    };
    let (out, err, exit) = run(&path, SourceProfile::Standard, wall);
    assert_eq!((err.as_str(), exit), ("", 0));
    assert!(out.trim_end().parse::<i64>().unwrap() > 0, "{out}");
    let denied = run(&path, SourceProfile::Standard, TimeGroups::default());
    assert_eq!(denied, (String::new(), "Denied\n".into(), 1));
    assert!(!check_error(&path, SourceProfile::Legacy).is_empty());
}

#[test]
fn std_env_checks_on_standard_but_has_no_handler_yet() {
    let path = script(&[("main.fipe", ENV)]);
    let script = load_checked_in(&path, SourceProfile::Standard).unwrap();
    let mut host = Host::new(Policy::new(path.parent().unwrap(), &[]).unwrap());
    let (result, exit) = host.run(&script, &mut &b""[..], None);
    assert_eq!(exit, 2);
    let refused = result.unwrap_err();
    assert!(
        matches!(
            refused.refusal,
            Refusal::Admission(RunError::MissingMember { .. })
        ),
        "{refused:?}"
    );
    // None prepares only path and codec; Legacy has no `std`.
    for profile in [SourceProfile::None, SourceProfile::Legacy] {
        assert!(!check_error(&path, profile).is_empty());
    }
}

#[test]
fn an_adjacent_std_file_is_refused_at_its_import() {
    let path = script(&[
        ("main.fipe", &format!("x = 1\n{PATH}")),
        ("std.fipe", "pub path = 1\n"),
    ]);
    for profile in [SourceProfile::Standard, SourceProfile::None] {
        let diagnostics = check_error(&path, profile);
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.path, path);
        assert_eq!((diagnostic.line, diagnostic.column), (2, 5));
        assert!(diagnostic.message.contains("std.fipe"), "{diagnostic}");
    }
    // A file the script does not import is never read.
    let unused =
        script(&[("main.fipe", "1\n"), ("std.fipe", "pub path = 1\n")]);
    let ran = run(&unused, SourceProfile::Standard, TimeGroups::default());
    assert_eq!(ran, ("1\n".into(), String::new(), 0));
}

#[test]
fn a_host_runs_each_profile_with_its_own_table() {
    let path = script(&[("main.fipe", PATH)]);
    let legacy = script(&[("main.fipe", "1\n")]);
    let mut host = Host::new(Policy::new(path.parent().unwrap(), &[]).unwrap());
    for (path, profile) in [
        (&path, SourceProfile::Standard),
        (&legacy, SourceProfile::Legacy),
        (&path, SourceProfile::None),
        (&path, SourceProfile::Standard),
    ] {
        let script = load_checked_in(path, profile).unwrap();
        let (observation, exit) = host.run(&script, &mut &b""[..], None);
        assert_eq!(exit, 0, "{profile:?} {observation:?}");
    }
}
