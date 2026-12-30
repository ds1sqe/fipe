use super::*;
use fipe_base::{error::hst, token::Span};
use fipe_check::check;
use fipe_lex::lex::lex;
use fipe_parse::parse::parse;
use fipe_value::value::Reason;

#[cfg(unix)]
#[test]
fn displayed_paths_keep_bytes_and_literal_escapes_distinct() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    for (bytes, shown) in [
        (&b"a\xff"[..], r"a\xff"),
        (b"a\xfe", r"a\xfe"),
        ("a�".as_bytes(), "a�"),
        (br"a\xff", r"a\\xff"),
        (b"a\n", r"a\n"),
        (br"a\n", r"a\\n"),
        (b"a\xfe\t\\\r\xff", r"a\xfe\t\\\r\xff"),
        (b"\xe2\x82", r"\xe2\x82"),
        (
            "Sam's café\u{85}\u{2028}\u{2029}".as_bytes(),
            r"Sam's café\u{85}\u{2028}\u{2029}",
        ),
    ] {
        let path = Path::new(OsStr::from_bytes(bytes));
        assert_eq!(display_path(path), shown);
        assert_eq!(path.as_os_str().as_bytes(), bytes);
    }
}

#[test]
fn a_backslash_is_shown_once_only_where_it_separates_names() {
    let path = Path::new("D:\\a b\\new\n.fipe");
    assert_eq!(shown_path(path, true), r"D:\a b\new\n.fipe");
    assert_eq!(shown_path(path, false), r"D:\\a b\\new\n.fipe");
}

#[test]
fn the_std_host_source_can_be_omitted_beside_a_file_of_the_same_name() {
    let tables = Tables {
        namespaces: vec!["commands".into(), "commands".into()],
        modules: vec![fipe_hir::hir::Module {
            namespace: 1,
            label: "commands".into(),
            lines: vec![],
        }],
        ..Tables::default()
    };
    let (_, commands) = crate::sources()[0];
    let start = commands.find('\n').unwrap() + 1;
    let fault = Fault {
        namespace: 0,
        span: Span { start, end: start },
        reason: Reason::Budget,
    };
    // The first row is the entry, whatever its name.
    let entry: (String, String) = ("main".into(), "1".into());
    let sources = [entry.clone(), ("commands".into(), "pub n = 1".into())];
    assert!(located(&fault, &tables, &sources)
        .starts_with("fault in commands at 2:1:"));
    let supplied = [
        entry,
        ("commands".into(), "\n".repeat(start)),
        sources[1].clone(),
    ];
    let at = format!("fault in commands at {}:1:", start + 1);
    assert!(located(&fault, &tables, &supplied).starts_with(&at));
}

/// Tables of an entry (0), a host module (1) and a file (2), all labelled
/// `main`; `mark` is the entry's mark.
fn three_named_main(mark: Option<usize>) -> Tables {
    Tables {
        namespaces: vec!["main".into(), "main".into(), "main".into()],
        entry_namespace: mark,
        modules: vec![fipe_hir::hir::Module {
            namespace: 2,
            label: "main".into(),
            lines: vec![],
        }],
        ..Tables::default()
    }
}

/// Where a fault at the first word of the line `line` of `namespace` is
/// placed, given the rows.
fn placed(
    tables: &Tables,
    rows: &[(String, String)],
    namespace: usize,
    line: usize,
) -> String {
    let fault = Fault {
        namespace,
        span: Span {
            start: line - 1,
            end: line - 1,
        },
        reason: Reason::Budget,
    };
    let shown = located(&fault, tables, rows);
    shown.split(": error").next().unwrap().into()
}

#[test]
fn the_entry_a_host_and_a_file_named_main_each_show_their_own_text() {
    // The word of each text is on the line named by its leading newlines.
    let entry = ("app".to_string(), "entry".to_string());
    let host = ("main".to_string(), "\nhost".to_string());
    let file = ("main".to_string(), "\n\nfile".to_string());
    let tables = three_named_main(Some(0));
    // The embedder's order: the entry, the host's rows, then the files.
    let with_host = [entry.clone(), host, file.clone()];
    for (namespace, line) in [(0, 1), (1, 2), (2, 3)] {
        assert_eq!(
            placed(&tables, &with_host, namespace, line),
            format!("fault in main at {line}:1"),
            "namespace {namespace}"
        );
    }
    // The runner's and the envelope's order: the entry, the files, then
    // the library. The std host supplies a host module's text, so a host
    // module named `main` takes neither the entry's nor the file's.
    let without_host = [entry, file];
    assert_eq!(placed(&tables, &without_host, 0, 1), "fault in main at 1:1");
    assert_eq!(placed(&tables, &without_host, 2, 3), "fault in main at 3:1");
    assert_eq!(placed(&tables, &without_host, 1, 2), "fault in main at 1:1");
}

#[test]
fn a_mark_past_the_table_is_no_entry_and_stops_nothing() {
    let rows = [("main".to_string(), "entry".to_string())];
    for mark in [Some(3), Some(usize::MAX)] {
        let tables = three_named_main(mark);
        for namespace in 0..3 {
            let shown = placed(&tables, &rows, namespace, 1);
            assert_eq!(shown, "fault in main at 1:1", "{mark:?}");
        }
    }
}

#[test]
fn a_refusal_uses_the_checked_name_for_lookup_and_shows_it_on_one_line() {
    let stem = "one two\nthree\tfour\rfive";
    let name = format!("{stem}.child");
    let main = "use self.child\nchild.next\n";
    let file = "\n\npub next: Integer -> Integer = n => n + 1\n";
    let checked = check::check_at(
        &parse(lex(main)).unwrap(),
        &crate::declarations(),
        &[(name.clone(), parse(lex(file)).unwrap())],
        check::Options::default(),
        Some(stem),
    )
    .unwrap();
    let program = check::program(&checked);
    let tables = program.tables.borrow();
    let child = tables.modules.iter().find(|m| m.label == name).unwrap();
    let sources = [("main".into(), main.into()), (name, file.into())];
    let detail = "cannot read the input: first\nsecond\tthird\rlast";
    let fault = Fault {
        namespace: child.namespace,
        span: Span { start: 6, end: 10 },
        reason: Reason::Host(detail.into()),
    };
    let site = "fault in one two\\nthree\\tfour\\rfive.child at 3:5";
    assert_eq!(
        located_refusal(&fault, &tables, &sources, &hst::INPUT_READ),
        format!(
            "{site}: error[HST007] host.input-read: host: \
             cannot read the input: first\\nsecond\\tthird\\rlast"
        )
    );
    assert_eq!(
        located(&fault, &tables, &sources),
        format!(
            "{site}: error[RUN008] run.host: host: \
             cannot read the input: first\\nsecond\tthird\\rlast"
        )
    );
    assert_eq!(fault.reason, Reason::Host(detail.into()));
    assert_eq!(fault.reason.describe(&tables), format!("host: {detail}"));
}
