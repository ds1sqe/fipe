//! `fipe interface`: write the `.fipei` file of a profile's library and
//! check one against it. Each case gives the exit status and the first
//! printed line.

use super::*;
use fipe::artifact::{ArtifactLimits, InterfaceArtifact};

const EXPORTS: [&str; 4] =
    ["--export", "std.path.join", "--export", "std.path.parse"];

/// `fipe interface ARGS...` in `dir`: (first stderr line, stdout, status).
fn interface(dir: &Path, args: &[&str]) -> (String, String, i32) {
    let mut all = vec!["interface"];
    all.extend(args);
    let (out, err, code) = shown(&fipe(dir, &all, b""));
    (err.lines().next().unwrap_or("").to_owned(), out, code)
}

fn write_standard(dir: &Path, file: &str) {
    let mut args = vec!["--package", "std", "-o", file];
    args.extend(EXPORTS);
    assert_eq!(interface(dir, &args), (String::new(), String::new(), 0));
}

fn refused(dir: &Path, args: &[&str], line: &str, status: i32) {
    let (first, out, code) = interface(dir, args);
    assert_eq!((first.as_str(), out.as_str(), code), (line, "", status));
}

/// Names in `dir`, to see that no temporary file stays.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_written_file_parses_and_its_check_passes() {
    let dir = scratch("interface-write-check");
    write_standard(&dir, "std.fipei");
    assert_eq!(names(&dir), ["std.fipei"]);
    let bytes = fs::read(dir.join("std.fipei")).unwrap();
    let view =
        InterfaceArtifact::parse(&bytes, ArtifactLimits::default()).unwrap();
    assert_eq!((view.package(), view.revision()), ("std", 1));
    let mut paths: Vec<_> = view.exports().iter().map(|e| e.path).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["std.path.join", "std.path.parse"]);
    for profile in [&[][..], &["--host-profile", "standard"]] {
        let mut args = vec!["--check", "std.fipei", "--package", "std"];
        args.extend(["--revision", "1"]);
        args.extend(profile);
        assert_eq!(interface(&dir, &args), (String::new(), String::new(), 0));
    }
}

#[test]
fn a_check_refuses_another_revision_package_byte_or_file() {
    let dir = scratch("interface-check-refusals");
    write_standard(&dir, "std.fipei");
    let mut changed = fs::read(dir.join("std.fipei")).unwrap();
    changed[100] ^= 1;
    fs::write(dir.join("changed.fipei"), changed).unwrap();
    fs::write(dir.join("text.fipei"), "hello").unwrap();
    fs::write(dir.join("empty.fipei"), "").unwrap();
    let cases = [
        (
            "std.fipei",
            "std",
            "2",
            "std.fipei: error[ART019] artifact.pair-revision: interface revision differs from the one asked for",
        ),
        (
            "std.fipei",
            "other",
            "1",
            "std.fipei: error[ART018] artifact.pair-package: interface belongs to another package",
        ),
        (
            "changed.fipei",
            "std",
            "1",
            "changed.fipei: error[ART010] artifact.tail-mismatch: interface artifact digest mismatch",
        ),
        (
            "text.fipei",
            "std",
            "1",
            "text.fipei: error[ART005] artifact.length: interface artifact length at byte 0",
        ),
        (
            "empty.fipei",
            "std",
            "1",
            "empty.fipei: error[ART005] artifact.length: interface artifact length at byte 0",
        ),
    ];
    for (file, package, revision, line) in cases {
        let args = ["--check", file, "--package", package];
        refused(
            &dir,
            &[&args[..], &["--revision", revision]].concat(),
            line,
            1,
        );
    }
}

#[test]
fn a_file_of_one_profile_is_refused_under_the_other() {
    let dir = scratch("interface-other-profile");
    write_standard(&dir, "std.fipei");
    refused(
        &dir,
        &[
            "--check", "std.fipei", "--package", "std", "--revision", "1",
            "--host-profile", "none",
        ],
        "std.fipei: error[ART020] artifact.pair-source: interface source 1 differs from the owner's",
        1,
    );
    let none = ["--package", "std", "--host-profile", "none"];
    let write = [
        &none[..],
        &["--export", "std.path.parse", "-o", "none.fipei"],
    ];
    let (line, _, code) = interface(&dir, &write.concat());
    assert_eq!((line.as_str(), code), ("", 0));
    let check = ["--check", "none.fipei", "--revision", "1"];
    assert_eq!(
        interface(&dir, &[&check[..], &none].concat()),
        (String::new(), String::new(), 0)
    );
}

#[test]
fn an_oversized_file_is_refused_without_reading_it_whole() {
    let dir = scratch("interface-oversized");
    let limit = ArtifactLimits::default().bytes as u64;
    fs::File::create(dir.join("big.fipei"))
        .unwrap()
        .set_len(limit + 1)
        .unwrap();
    refused(
        &dir,
        &["--check", "big.fipei", "--package", "std", "--revision", "1"],
        "big.fipei: error[ART011] artifact.limit: interface artifact limit at byte 67108864",
        1,
    );
}

#[test]
fn writing_again_with_the_previous_file_keeps_or_advances_the_revision() {
    let dir = scratch("interface-previous");
    write_standard(&dir, "std.fipei");
    let first = fs::read(dir.join("std.fipei")).unwrap();
    let mut same = vec!["--package", "std", "--previous", "std.fipei"];
    same.extend(["-o", "std.fipei"]);
    same.extend(EXPORTS);
    assert_eq!(interface(&dir, &same), (String::new(), String::new(), 0));
    assert_eq!(fs::read(dir.join("std.fipei")).unwrap(), first);
    assert_eq!(names(&dir), ["std.fipei"]);
    // A new file beside the old one: the same bytes again.
    let mut beside = vec!["--package", "std", "--previous", "std.fipei"];
    beside.extend(["-o", "next.fipei"]);
    beside.extend(EXPORTS);
    assert_eq!(interface(&dir, &beside), (String::new(), String::new(), 0));
    assert_eq!(fs::read(dir.join("next.fipei")).unwrap(), first);
    // One more export is a new revision.
    let more = [
        "--package",
        "std",
        "--previous",
        "std.fipei",
        "-o",
        "std.fipei",
    ];
    let more = [&more[..], &EXPORTS, &["--export", "std.path.normalize"]];
    let (line, _, code) = interface(&dir, &more.concat());
    assert_eq!((line.as_str(), code), ("", 0));
    let bytes = fs::read(dir.join("std.fipei")).unwrap();
    let view =
        InterfaceArtifact::parse(&bytes, ArtifactLimits::default()).unwrap();
    assert_eq!(view.revision(), 2);
    assert_eq!(view.exports().len(), 3);
}

#[test]
fn a_refusal_of_the_producer_prints_its_entry_and_leaves_nothing() {
    let dir = scratch("interface-producer-refusals");
    write_standard(&dir, "std.fipei");
    fs::write(dir.join("text.fipei"), "hello").unwrap();
    let before = names(&dir);
    let base = ["--package", "std", "-o", "out.fipei"];
    let cases: [(&[&str], &str); 3] = [
        (
            &["--export", "std.path.missing"],
            "out.fipei: error[ART013] artifact.export: interface export 0 is repeated or names no public member",
        ),
        (
            &["--export", "std.path.join", "--export", "std.path.join"],
            "out.fipei: error[ART013] artifact.export: interface export 1 is repeated or names no public member",
        ),
        (
            &["--export", "std.path.join", "--previous", "text.fipei"],
            "text.fipei: error[ART005] artifact.length: interface artifact length at byte 0",
        ),
    ];
    for (more, line) in cases {
        refused(&dir, &[&base[..], more].concat(), line, 1);
        assert_eq!(names(&dir), before);
    }
    // Another package than the earlier file's.
    let args = ["--package", "other", "--export", "std.path.join"];
    let args = [&args[..], &["--previous", "std.fipei", "-o", "out.fipei"]];
    let line = "out.fipei: error[ART015] artifact.lineage: earlier interface belongs to another package";
    refused(&dir, &args.concat(), line, 1);
    assert_eq!(names(&dir), before);
}

#[test]
fn wrong_use_is_a_cli_error_with_exit_two() {
    let dir = scratch("interface-wrong-use");
    write_standard(&dir, "std.fipei");
    let join = ["--export", "std.path.join"];
    let cases: [(Vec<&str>, &str); 15] = [
        (
            [&["--package", "std"][..], &join].concat(),
            "error[CLI158] cli.interface-output: missing -o FILE",
        ),
        (
            [&join[..], &["-o", "x.fipei"]].concat(),
            "error[CLI159] cli.interface-package: missing --package NAME",
        ),
        (
            vec!["--package", "std", "-o", "x.fipei"],
            "error[CLI160] cli.interface-export: missing --export PATH",
        ),
        (
            vec!["--check", "std.fipei", "--package", "std", "--revision", "1", "-o", "x.fipei"],
            "error[CLI161] cli.interface-mode: --check takes no -o, --export, --previous or --force",
        ),
        (
            [&["--package", "std", "-o", "x.fipei", "--revision", "1"][..], &join].concat(),
            "error[CLI161] cli.interface-mode: --revision belongs to --check",
        ),
        (
            vec!["--check", "std.fipei", "--package", "std"],
            "error[CLI162] cli.interface-revision: --check needs --revision N, a whole number",
        ),
        (
            vec!["--check", "std.fipei", "--package", "std", "--revision", "one"],
            "error[CLI162] cli.interface-revision: --check needs --revision N, a whole number",
        ),
        (
            [&["--package", "std", "-o", "x.fipei", "--host-profile", "legacy"][..], &join].concat(),
            "error[CLI163] cli.interface-legacy: the legacy profile has no library",
        ),
        (
            vec!["--check", "std.fipei", "--package", "std", "--revision", "1", "--host-profile", "legacy"],
            "error[CLI163] cli.interface-legacy: the legacy profile has no library",
        ),
        (
            [&["--package", "std", "-o", "x.fipei", "std.fipei"][..], &join].concat(),
            "error[CLI164] cli.interface-operand: unexpected operand std.fipei",
        ),
        (
            vec!["--check", "nothing.fipei", "--package", "std", "--revision", "1"],
            "fipe interface: nothing.fipei: error[CLI167] cli.interface-read: No such file or directory (os error 2)",
        ),
        (
            vec!["--check", ".", "--package", "std", "--revision", "1"],
            "fipe interface: .: error[CLI167] cli.interface-read: Is a directory (os error 21)",
        ),
        (
            [&["--package", "std", "-o", "missing/x.fipei"][..], &join].concat(),
            "fipe interface: missing/x.fipei: error[CLI168] cli.interface-write: No such file or directory (os error 2)",
        ),
        (
            vec!["--bogus"],
            "error[CLI004] cli.option: unknown option --bogus",
        ),
        (
            vec!["--package", "std", "--package", "std"],
            "error[CLI007] cli.repeated-option: --package is accepted once",
        ),
    ];
    for (args, line) in cases {
        refused(&dir, &args, line, 2);
    }
    let output = fipe(&dir, &["interface", "-o"], b"");
    assert_eq!(shown(&output).2, 2);
    assert!(shown(&output).1.starts_with("error[CLI005] cli.missing-value: -o takes a value\nusage: fipe run FILE"));
    assert_eq!(names(&dir), ["std.fipei"]);
}

#[test]
fn an_existing_output_is_replaced_only_by_previous_or_force() {
    let dir = scratch("interface-existing");
    fs::write(dir.join("keep.fipei"), b"keep").unwrap();
    let exists = "fipe interface: keep.fipei: error[CLI166] cli.interface-exists: the file exists; give --previous keep.fipei or --force to replace it";
    let mut args = vec!["--package", "std", "-o", "keep.fipei"];
    args.extend(EXPORTS);
    refused(&dir, &args, exists, 2);
    assert_eq!(fs::read(dir.join("keep.fipei")).unwrap(), b"keep");
    assert_eq!(names(&dir), ["keep.fipei"]);
    // `--previous` of another file does not name the output.
    write_standard(&dir, "other.fipei");
    let mut other = args.clone();
    other.extend(["--previous", "other.fipei"]);
    refused(&dir, &other, exists, 2);
    assert_eq!(fs::read(dir.join("keep.fipei")).unwrap(), b"keep");
    args.push("--force");
    assert_eq!(interface(&dir, &args), (String::new(), String::new(), 0));
    let bytes = fs::read(dir.join("keep.fipei")).unwrap();
    assert_eq!(bytes, fs::read(dir.join("other.fipei")).unwrap());
    assert_eq!(names(&dir), ["keep.fipei", "other.fipei"]);
}

#[test]
fn a_name_with_space_tab_or_non_ascii_shows_escaped() {
    let dir = scratch("interface-shown-names");
    let args = [
        "--check",
        "a b\t\u{e9}.fipei",
        "--package",
        "std",
        "--revision",
        "1",
    ];
    refused(
        &dir,
        &args,
        "fipe interface: a b\\t\u{e9}.fipei: error[CLI167] cli.interface-read: No such file or directory (os error 2)",
        2,
    );
}

#[cfg(unix)]
#[test]
fn a_package_that_is_not_text_is_a_cli_error() {
    use std::os::unix::ffi::OsStrExt;
    let dir = scratch("interface-not-text");
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .current_dir(&dir)
        .args(["interface", "-o", "x.fipei", "--export", "std.path.join"])
        .arg("--package")
        .arg(OsStr::from_bytes(b"s\xffd"))
        .output()
        .unwrap();
    let (_, err, code) = shown(&output);
    assert_eq!(code, 2);
    assert_eq!(
        err.lines().next().unwrap(),
        "error[CLI165] cli.interface-text: s\\xffd is not UTF-8"
    );
    assert_eq!(names(&dir), Vec::<String>::new());
}

#[test]
fn each_new_entry_is_explained_by_id_and_by_code() {
    let dir = scratch("interface-help");
    let entries = [
        ("CLI158", "cli.interface-output"),
        ("CLI159", "cli.interface-package"),
        ("CLI160", "cli.interface-export"),
        ("CLI161", "cli.interface-mode"),
        ("CLI162", "cli.interface-revision"),
        ("CLI163", "cli.interface-legacy"),
        ("CLI164", "cli.interface-operand"),
        ("CLI165", "cli.interface-text"),
        ("CLI166", "cli.interface-exists"),
        ("CLI167", "cli.interface-read"),
        ("CLI168", "cli.interface-write"),
    ];
    for (id, code) in entries {
        let by_id = fipe(&dir, &["help", "error", id], b"");
        let by_code = fipe(&dir, &["help", "error", code], b"");
        assert_eq!(by_id.status.code(), Some(0), "{id}");
        assert_eq!(by_id.stdout, by_code.stdout, "{id}");
        let text = String::from_utf8(by_id.stdout).unwrap();
        assert!(text.starts_with(&format!("error[{id}] {code}\nKind: ")));
        assert!(text.is_ascii());
    }
}

#[test]
fn the_usage_lists_the_command_and_the_default_profile() {
    let dir = scratch("interface-usage");
    let (usage, _, code) = shown(&fipe(&dir, &["help"], b""));
    assert_eq!(code, 0);
    for line in [
        "       fipe interface --package NAME --export PATH... [--previous FILE] [--force] [--host-profile standard|none] -o FILE",
        "       fipe interface --check FILE --package NAME --revision N [--host-profile standard|none]",
        "           (this command defaults to standard, unlike run, check and doc,",
        "           which default to legacy: legacy has no library to describe)",
    ] {
        assert!(usage.lines().any(|shown| shown == line), "{line}");
    }
}

#[test]
fn an_empty_value_is_never_printed_as_an_empty_path() {
    let dir = scratch("interface-empty-values");
    let join = ["--export", "std.path.join"];
    let cases: [(Vec<&str>, &str); 4] = [
        (
            [&["--package", "std", "-o", ""][..], &join].concat(),
            "error[CLI158] cli.interface-output: -o takes a value, and the one given is empty",
        ),
        (
            [&["--package", "", "-o", "x.fipei"][..], &join].concat(),
            "error[CLI159] cli.interface-package: --package takes a value, and the one given is empty",
        ),
        (
            vec!["--check", "", "--package", "std", "--revision", "1"],
            "error[CLI005] cli.missing-value: --check takes a value, and the one given is empty",
        ),
        (
            [&["--package", "std", "-o", "x.fipei", "--previous", ""][..], &join].concat(),
            "error[CLI005] cli.missing-value: --previous takes a value, and the one given is empty",
        ),
    ];
    for (args, line) in cases {
        refused(&dir, &args, line, 2);
    }
}

#[test]
fn a_revision_takes_decimal_digits_only() {
    let dir = scratch("interface-revision-digits");
    write_standard(&dir, "std.fipei");
    for revision in ["+1", "-1", "1 ", "0x1", ""] {
        let args = ["--check", "std.fipei", "--package", "std"];
        refused(
            &dir,
            &[&args[..], &["--revision", revision]].concat(),
            "error[CLI162] cli.interface-revision: --check needs --revision N, a whole number",
            2,
        );
    }
    let args = [
        "--check",
        "std.fipei",
        "--package",
        "std",
        "--revision",
        "01",
    ];
    assert_eq!(interface(&dir, &args), (String::new(), String::new(), 0));
}

#[test]
fn a_directory_output_is_the_write_entry_with_or_without_force() {
    let dir = scratch("interface-directory-output");
    fs::create_dir(dir.join("sub")).unwrap();
    let line = "fipe interface: sub: error[CLI168] cli.interface-write: the path is a directory";
    let mut args = vec!["--package", "std", "-o", "sub"];
    args.extend(EXPORTS);
    refused(&dir, &args, line, 2);
    args.push("--force");
    refused(&dir, &args, line, 2);
    assert_eq!(names(&dir), ["sub"]);
}

#[test]
fn the_output_is_replaced_by_a_new_file_not_written_in_place() {
    let dir = scratch("interface-not-in-place");
    write_standard(&dir, "out.fipei");
    let old = fs::read(dir.join("out.fipei")).unwrap();
    fs::hard_link(dir.join("out.fipei"), dir.join("other.fipei")).unwrap();
    // One more export gives other bytes; --force replaces the output.
    let mut args = vec!["--package", "std", "-o", "out.fipei", "--force"];
    args.extend(EXPORTS);
    args.extend(["--export", "std.path.normalize"]);
    assert_eq!(interface(&dir, &args), (String::new(), String::new(), 0));
    assert_ne!(fs::read(dir.join("out.fipei")).unwrap(), old);
    // The second name still holds the old file.
    assert_eq!(fs::read(dir.join("other.fipei")).unwrap(), old);
    assert_eq!(names(&dir), ["other.fipei", "out.fipei"]);
}

#[test]
fn previous_names_the_output_by_file_not_by_spelling() {
    let dir = scratch("interface-previous-spelling");
    write_standard(&dir, "out.fipei");
    fs::create_dir(dir.join("sub")).unwrap();
    let mut spellings = vec!["./out.fipei", "sub/../out.fipei"];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("out.fipei", dir.join("link.fipei"))
            .unwrap();
        spellings.push("link.fipei");
    }
    for spelling in spellings {
        let mut args = vec!["--package", "std", "-o", "out.fipei"];
        args.extend(["--previous", spelling]);
        args.extend(EXPORTS);
        assert_eq!(
            interface(&dir, &args),
            (String::new(), String::new(), 0),
            "{spelling}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_output_is_replaced_by_a_regular_file() {
    let dir = scratch("interface-link-output");
    write_standard(&dir, "out.fipei");
    let old = fs::read(dir.join("out.fipei")).unwrap();
    std::os::unix::fs::symlink("out.fipei", dir.join("link.fipei")).unwrap();
    let mut args = vec!["--package", "std", "-o", "link.fipei", "--force"];
    args.extend(EXPORTS);
    args.extend(["--export", "std.path.normalize"]);
    assert_eq!(interface(&dir, &args), (String::new(), String::new(), 0));
    assert!(!fs::symlink_metadata(dir.join("link.fipei"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read(dir.join("out.fipei")).unwrap(), old);
}

#[test]
fn several_writers_of_one_new_path_leave_one_whole_file() {
    let dir = scratch("interface-concurrent");
    let mut children = Vec::new();
    for _ in 0..8 {
        let mut args = vec!["interface", "--package", "std", "-o"];
        args.push("shared.fipei");
        args.extend(EXPORTS);
        children.push(
            Command::new(env!("CARGO_BIN_EXE_fipe"))
                .args(args)
                .current_dir(&dir)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
    }
    let results: Vec<_> = children
        .into_iter()
        .map(|child| shown(&child.wait_with_output().unwrap()))
        .collect();
    let wrote = results.iter().filter(|r| r.2 == 0).count();
    assert_eq!(wrote, 1, "{results:?}");
    for (out, err, code) in results.iter().filter(|r| r.2 != 0) {
        assert_eq!(*code, 2, "{err}");
        assert!(out.is_empty());
        assert!(
            err.starts_with(
                "fipe interface: shared.fipei: error[CLI166] cli.interface-exists"
            ),
            "{err}"
        );
    }
    let bytes = fs::read(dir.join("shared.fipei")).unwrap();
    InterfaceArtifact::parse(&bytes, ArtifactLimits::default()).unwrap();
    assert_eq!(names(&dir), ["shared.fipei"]);
}
