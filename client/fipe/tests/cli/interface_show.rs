//! `fipe interface --show FILE`: the plain text view of a `.fipei`
//! file. Each case gives the whole stdout, or the first line printed to
//! standard error, and the exit status.

use super::*;
use fipe::{
    artifact::{ArtifactLimits, InterfaceArtifact, SourceOrigin},
    decl::Declarations,
    library::{self, Limits, Source},
};
use fipe_base::codec::sha256::Sha256;
use std::fmt::Write as _;

/// `fipe interface ARGS...` in `dir`: (stdout, stderr, status).
fn interface(dir: &Path, args: &[&str]) -> (String, String, i32) {
    let mut all = vec!["interface"];
    all.extend(args);
    shown(&fipe(dir, &all, b""))
}

fn show(dir: &Path, file: &str) -> (String, String, i32) {
    interface(dir, &["--show", file])
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::new();
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn hex_digest(text: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(text.as_bytes());
    hex(&digest.finish())
}

const LIB: &str = "## The module.\n\n## Doubles.\npub twice: Integer -> Integer = x => x + x\n\
    ## A counter.\npub type R { pub n: Integer = 1 }\n\
    impl R {\n    ## Reads it.\n    pub made: R -> Integer = r => r.n\n}\n\
    pub inferred = twice 3\n";
/// The prelude's source line, read from the file, since the prelude is
/// not the test's own text.
fn prelude_line(dir: &Path, file: &str) -> String {
    let bytes = fs::read(dir.join(file)).unwrap();
    let artifact =
        InterfaceArtifact::parse(&bytes, ArtifactLimits::default()).unwrap();
    let source = &artifact.sources()[0];
    assert_eq!(
        (source.origin, source.name),
        (SourceOrigin::Prelude, "prelude")
    );
    let digest = hex(&source.digest);
    format!("source prelude prelude revision 1 digest {digest}\n")
}

const FACADE: &str = "pub use lib.twice\npub use lib";

/// The `.fipei` of a package of two files, written by the library
/// function the command `fipe interface` calls. The standard profile
/// has no type with a method, no value without a written type and no
/// alias to export, so this package stands for them.
fn written_file(dir: &Path, file: &str, exports: &[&str]) {
    let sources = [
        Source {
            name: "lib",
            text: LIB,
            dependencies: &[],
        },
        Source {
            name: "facade",
            text: FACADE,
            dependencies: &["lib"],
        },
    ];
    let prepared = library::prepare_bound(
        &sources,
        &["lib", "facade"],
        &Declarations::new(),
        Limits {
            modules: 16,
            source_bytes: 65_536,
        },
        &[],
    )
    .unwrap();
    let bytes = prepared
        .write_interface(
            "pkg",
            exports,
            None,
            ArtifactLimits::default(),
            fipe::admit::Limits::default(),
        )
        .unwrap();
    fs::write(dir.join(file), bytes).unwrap();
}

/// The view's first lines for a file written by `written_file`.
fn head(dir: &Path, file: &str) -> String {
    format!(
        "package pkg revision 1\n{}\
         source file facade revision 1 digest {}\n\
         source file lib revision 1 digest {}\n",
        prelude_line(dir, file),
        hex_digest(FACADE),
        hex_digest(LIB)
    )
}

#[test]
fn a_file_of_two_exports_is_shown_whole() {
    let dir = scratch("show-two");
    written_file(&dir, "two.fipei", &["lib.twice", "lib.R"]);
    let expected = format!(
        "{}\n\
         export lib.R\n\
         kind type\n\
         docs\n    ## A counter.\n\
         declaration\n    pub type R {{ pub n: Integer = 1 }}\n\
         \n\
         export lib.twice\n\
         kind value\n\
         docs\n    ## Doubles.\n\
         declaration\n    pub twice: Integer -> Integer\n",
        head(&dir, "two.fipei")
    );
    assert_eq!(show(&dir, "two.fipei"), (expected, String::new(), 0));
}

#[test]
fn an_alias_a_method_and_a_value_with_no_written_type_are_shown_whole() {
    let dir = scratch("show-kinds");
    let exports = [
        "lib.twice",
        "lib.R",
        "lib.R.made",
        "lib.inferred",
        "facade.twice",
    ];
    written_file(&dir, "kinds.fipei", &exports);
    let expected = format!(
        "{}\n\
         export facade.twice\n\
         kind value\n\
         original lib.twice\n\
         docs\n    ## Doubles.\n\
         declaration\n    pub twice: Integer -> Integer\n\
         \n\
         export lib.R\n\
         kind type\n\
         docs\n    ## A counter.\n\
         declaration\n    pub type R {{ pub n: Integer = 1 }}\n\
         \n\
         export lib.R.made\n\
         kind method\n\
         docs\n        ## Reads it.\n\
         declaration\n    impl R {{ pub made: R -> Integer }}\n\
         \n\
         export lib.inferred\n\
         kind value\n\
         declaration\n    pub inferred = twice 3\n\
         \n\
         export lib.twice\n\
         kind value\n\
         docs\n    ## Doubles.\n\
         declaration\n    pub twice: Integer -> Integer\n",
        head(&dir, "kinds.fipei")
    );
    assert_eq!(show(&dir, "kinds.fipei"), (expected, String::new(), 0));
}

/// The standard profile's file for `std.path.join` and `std.path.parse`,
/// written by the command.
fn written_by_the_tool(dir: &Path, file: &str) {
    let args = [
        "--package",
        "std",
        "--export",
        "std.path.join",
        "--export",
        "std.path.parse",
        "-o",
        file,
    ];
    assert_eq!(interface(dir, &args), (String::new(), String::new(), 0));
}

const JOIN_AND_PARSE: &str = "\n\
export std.path.join\n\
kind value\n\
docs\n    ## Append a relative right path, refusing absolute input or oversized output.\n\
declaration\n    pub join:\n        Path ->                              Path ->                              Result<Path, Error>\n\
\n\
export std.path.parse\n\
kind value\n\
docs\n    ## Validate text without changing separators, dot components or spelling.\n\
declaration\n    pub parse:\n        String ->                                                                  Result<Path, Error>\n";

/// Each source line names its origin, name, revision and a 64-digit
/// lowercase digest.
fn assert_source_lines(out: &str, dir: &Path, file: &str) {
    let bytes = fs::read(dir.join(file)).unwrap();
    let artifact =
        InterfaceArtifact::parse(&bytes, ArtifactLimits::default()).unwrap();
    let lines: Vec<_> = out
        .lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .collect();
    assert_eq!(lines.len(), artifact.sources().len());
    for (line, source) in lines.iter().zip(artifact.sources()) {
        let fields: Vec<_> = line.split(' ').collect();
        assert_eq!(fields.len(), 7, "{line}");
        assert_eq!(&fields[..1], ["source"]);
        assert_eq!(fields[2], source.name);
        assert_eq!(&fields[3..5], ["revision", "1"]);
        assert_eq!(fields[5], "digest");
        assert_eq!(fields[6].len(), 64);
        assert!(fields[6]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    }
}

#[test]
fn a_file_the_command_wrote_is_shown_with_its_sources_and_exports() {
    let dir = scratch("show-tool-file");
    written_by_the_tool(&dir, "std.fipei");
    let (out, err, code) = show(&dir, "std.fipei");
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with(
        "package std revision 1\nsource prelude prelude revision 1 digest "
    ));
    assert!(out.ends_with(JOIN_AND_PARSE), "{out}");
    assert_source_lines(&out, &dir, "std.fipei");
}

/// The same bytes give the same text from a directory of their own,
/// with the cache directory and the home directory pointing at a path
/// that does not exist, and nothing is created. This does not show that
/// the tool reads no library: a run that prepared the standard library
/// first would give the same text, only later. That the view calls
/// nothing but the reader is in the code of `interface_show.rs`.
#[test]
fn the_same_bytes_give_the_same_view_from_another_directory_and_home() {
    let dir = scratch("show-no-library");
    written_by_the_tool(&dir, "std.fipei");
    let (expected, _, _) = show(&dir, "std.fipei");
    let alone = scratch("show-no-library-alone");
    fs::copy(dir.join("std.fipei"), alone.join("copy.fipei")).unwrap();
    let missing = alone.join("no-cache");
    let output = run_exe(
        &alone,
        Path::new(env!("CARGO_BIN_EXE_fipe")),
        &["interface", "--show", "copy.fipei"],
        b"",
        &[
            ("FIPE_CACHE_DIR", missing.to_str().unwrap()),
            ("HOME", missing.to_str().unwrap()),
        ],
    );
    assert_eq!(shown(&output), (expected, String::new(), 0));
    assert_eq!(names(&alone), ["copy.fipei"]);
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Print `file`'s refusal: its entry's line on standard error, nothing
/// on standard output.
fn refused(dir: &Path, args: &[&str], line: &str, status: i32) {
    let (out, err, code) = interface(dir, args);
    assert_eq!(
        (out.as_str(), err.lines().next().unwrap_or(""), code),
        ("", line, status),
        "{args:?}"
    );
}

#[test]
fn bytes_that_do_not_parse_print_their_entry_and_exit_one() {
    let dir = scratch("show-refusals");
    written_by_the_tool(&dir, "std.fipei");
    let mut changed = fs::read(dir.join("std.fipei")).unwrap();
    changed[100] ^= 1;
    fs::write(dir.join("changed.fipei"), &changed).unwrap();
    let mut cut = fs::read(dir.join("std.fipei")).unwrap();
    cut.truncate(cut.len() - 1);
    fs::write(dir.join("cut.fipei"), cut).unwrap();
    fs::write(dir.join("text.fipei"), "hello").unwrap();
    fs::write(dir.join("empty.fipei"), "").unwrap();
    fs::File::create(dir.join("big.fipei"))
        .unwrap()
        .set_len(ArtifactLimits::default().bytes as u64 + 1)
        .unwrap();
    let cases = [
        (
            "changed.fipei",
            "changed.fipei: error[ART010] artifact.tail-mismatch: interface artifact digest mismatch",
        ),
        (
            "cut.fipei",
            "cut.fipei: error[ART005] artifact.length: interface artifact length at byte 16",
        ),
        (
            "text.fipei",
            "text.fipei: error[ART005] artifact.length: interface artifact length at byte 0",
        ),
        (
            "empty.fipei",
            "empty.fipei: error[ART005] artifact.length: interface artifact length at byte 0",
        ),
        (
            "big.fipei",
            "big.fipei: error[ART011] artifact.limit: interface artifact limit at byte 67108864",
        ),
    ];
    for (file, line) in cases {
        refused(&dir, &["--show", file], line, 1);
    }
}

#[test]
fn a_file_that_cannot_be_read_is_a_command_error_with_exit_two() {
    let dir = scratch("show-unreadable");
    for (file, line) in [
        (
            "missing.fipei",
            "fipe interface: missing.fipei: error[CLI167] cli.interface-read: No such file or directory (os error 2)",
        ),
        (
            ".",
            "fipe interface: .: error[CLI167] cli.interface-read: Is a directory (os error 21)",
        ),
    ] {
        refused(&dir, &["--show", file], line, 2);
    }
}

#[test]
fn wrong_use_is_a_command_error_with_exit_two() {
    let dir = scratch("show-wrong-use");
    written_by_the_tool(&dir, "std.fipei");
    let mode = "error[CLI161] cli.interface-mode: --show takes no other option";
    let others: [&[&str]; 9] = [
        &["--check", "std.fipei"],
        &["--package", "std"],
        &["--export", "std.path.join"],
        &["-o", "x.fipei"],
        &["--previous", "std.fipei"],
        &["--force"],
        &["--revision", "1"],
        &["--host-profile", "standard"],
        &["--host-profile", "legacy"],
    ];
    for other in others {
        let args = [&["--show", "std.fipei"][..], other].concat();
        refused(&dir, &args, mode, 2);
        let args = [other, &["--show", "std.fipei"]].concat();
        refused(&dir, &args, mode, 2);
    }
    refused(
        &dir,
        &["--show", "std.fipei", "extra.fipei"],
        "error[CLI164] cli.interface-operand: unexpected operand extra.fipei",
        2,
    );
    refused(
        &dir,
        &["--show", "std.fipei", "--show", "std.fipei"],
        "error[CLI007] cli.repeated-option: --show is accepted once",
        2,
    );
    refused(
        &dir,
        &["--show", ""],
        "error[CLI005] cli.missing-value: --show takes a value, and the one given is empty",
        2,
    );
    let (out, err, code) = interface(&dir, &["--show"]);
    assert_eq!((out.as_str(), code), ("", 2));
    let first = "error[CLI005] cli.missing-value: --show takes a value\n";
    assert!(
        err.starts_with(&format!("{first}usage: fipe run FILE")),
        "{err}"
    );
    assert_eq!(names(&dir), ["std.fipei"]);
}

/// Replace `from` by `to`, of equal length, in the file's bytes and seal
/// the file again with the digest of the new bytes.
fn edited(dir: &Path, from: &str, to: &[u8], file: &str) {
    edited_nth(dir, from, to, 0, file);
}

/// As `edited`, for the `nth` place (from 0) where `from` occurs.
fn edited_nth(dir: &Path, from: &str, to: &[u8], nth: usize, file: &str) {
    let mut bytes = fs::read(dir.join("std.fipei")).unwrap();
    assert_eq!(from.len(), to.len());
    let at = bytes
        .windows(from.len())
        .enumerate()
        .filter(|(_, window)| *window == from.as_bytes())
        .nth(nth)
        .unwrap()
        .0;
    bytes[at..at + to.len()].copy_from_slice(to);
    let end = bytes.len() - 32;
    let mut digest = Sha256::new();
    digest.update(&bytes[..end]);
    bytes[end..].copy_from_slice(&digest.finish());
    fs::write(dir.join(file), bytes).unwrap();
}

#[test]
fn a_control_character_in_the_file_is_shown_escaped() {
    let dir = scratch("show-controls");
    written_by_the_tool(&dir, "std.fipei");
    let docs = "Append a relative right path, refusing absolute input";
    let mut changed = docs.as_bytes().to_vec();
    // escape, tab, carriage return and a line separator
    changed[..6].copy_from_slice(b"A\x1b[2Jp");
    changed[8] = b'\t';
    changed[17] = b'\r';
    changed[docs.len() - 5..].copy_from_slice("in\u{2028}".as_bytes());
    edited(&dir, docs, &changed, "docs.fipei");
    let (out, err, code) = show(&dir, "docs.fipei");
    assert_eq!((err.as_str(), code), ("", 0));
    let line = "    ## A\\u{1b}[2Jp a\\trelative\\rright path, refusing \
                absolute in\\u{2028} or oversized output.\n";
    assert!(out.contains(&format!("docs\n{line}")), "{out}");
    assert!(out.chars().all(|ch| ch == '\n' || !ch.is_control()));
    assert!(!out.contains('\u{2028}'));
}

/// A line of text from the file that looks like one of the view's labels
/// stays inside its indented block.
#[test]
fn text_that_looks_like_a_label_stays_indented() {
    let dir = scratch("show-labels");
    written_by_the_tool(&dir, "std.fipei");
    let spaces = " ".repeat(30);
    let mut lookalike = b"\nexport other\nkind type\n\n".to_vec();
    lookalike.resize(spaces.len(), b' ');
    edited(&dir, &spaces, &lookalike, "labels.fipei");
    let (out, err, code) = show(&dir, "labels.fipei");
    assert_eq!((err.as_str(), code), ("", 0));
    let exports: Vec<_> = out
        .lines()
        .filter(|line| line.starts_with("export "))
        .collect();
    assert_eq!(exports, ["export std.path.join", "export std.path.parse"]);
    assert!(
        out.contains("\n    export other\n    kind type\n    \n"),
        "{out}"
    );
    // Every line is a label, a blank line between exports, or indented.
    for line in out.lines().skip_while(|line| !line.is_empty()) {
        let label = ["export ", "kind ", "original ", "docs", "declaration"];
        assert!(
            line.is_empty()
                || line.starts_with("    ")
                || label.iter().any(|l| line.starts_with(l)),
            "{line:?}"
        );
    }
}

/// No byte string makes the command stop with anything but an entry:
/// every shorter prefix and a changed byte at many places.
#[test]
fn cut_or_changed_bytes_end_with_an_entry_never_an_internal_error() {
    let dir = scratch("show-cut-changed");
    written_by_the_tool(&dir, "std.fipei");
    let bytes = fs::read(dir.join("std.fipei")).unwrap();
    let step = bytes.len() / 40;
    for at in (0..bytes.len()).step_by(step) {
        fs::write(dir.join("cut.fipei"), &bytes[..at]).unwrap();
        let mut changed = bytes.clone();
        changed[at] ^= 0x80;
        fs::write(dir.join("flip.fipei"), changed).unwrap();
        for file in ["cut.fipei", "flip.fipei"] {
            let (out, err, code) = show(&dir, file);
            assert_eq!((out.as_str(), code), ("", 1), "{file} at {at}");
            assert!(err.starts_with(&format!("{file}: error[ART")), "{err}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_closed_output_is_the_command_error_every_printing_command_gives() {
    let dir = scratch("show-closed");
    written_by_the_tool(&dir, "std.fipei");
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let result = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .current_dir(&dir)
        .args(["interface", "--show", "std.fipei"])
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let (out, err, code) = shown(&result);
    let status = if cfg!(debug_assertions) { 101 } else { 134 };
    assert_eq!((out.as_str(), code), ("", status));
    assert!(
        err.starts_with(
            "fipe: error[CLI026] cli.stdout: cannot write standard output: "
        ),
        "{err}"
    );
    assert_eq!(err.lines().count(), 1);
}

#[test]
fn the_usage_lists_the_mode_and_its_one_sentence_about_the_layout() {
    let dir = scratch("show-usage");
    let (usage, _, code) = shown(&fipe(&dir, &["help"], b""));
    assert_eq!(code, 0);
    for line in [
        "       fipe interface --show FILE",
        "           (a plain text view; its layout is this release's, not a",
        "           promised format)",
    ] {
        assert!(usage.lines().any(|shown| shown == line), "{line}");
    }
    assert!(usage.is_ascii());
}

/// A line feed in a name is shown as `\n` on its label line, so the
/// name cannot start a line of its own. `name` is changed at its `nth`
/// place in the standard file: its last byte, or its second byte for
/// the package, becomes a line feed; the file is sealed again.
fn assert_name_shown_escaped(name: &str, nth: usize, fragment: &str) {
    let dir = scratch(&format!("show-name-{}-{nth}", name.replace('.', "-")));
    written_by_the_tool(&dir, "std.fipei");
    let mut changed = name.as_bytes().to_vec();
    let at = if nth == 0 && name == "std" {
        1
    } else {
        name.len() - 1
    };
    changed[at] = b'\n';
    edited_nth(&dir, name, &changed, nth, "name.fipei");
    let (out, err, code) = show(&dir, "name.fipei");
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.contains(fragment), "{out}");
    assert!(out.chars().all(|ch| ch == '\n' || !ch.is_control()));
    assert_eq!(out.lines().filter(|l| l.starts_with("export ")).count(), 2);
}

#[test]
fn a_line_feed_in_the_package_name_is_shown_escaped() {
    assert_name_shown_escaped("std", 0, "package s\\nd revision 1\n");
}

#[test]
fn a_line_feed_in_a_source_name_is_shown_escaped() {
    let line = "source file std.en\\n revision 1 digest ";
    assert_name_shown_escaped("std.env", 0, line);
}

#[test]
fn a_line_feed_in_an_export_path_is_shown_escaped() {
    let block =
        "\nexport std.path.pars\\n\nkind value\noriginal std.path.parse\n";
    assert_name_shown_escaped("std.path.parse", 1, block);
}

#[test]
fn a_line_feed_in_an_original_name_is_shown_escaped() {
    let block =
        "export std.path.parse\nkind value\noriginal std.path.pars\\n\n";
    assert_name_shown_escaped("std.path.parse", 0, block);
}
