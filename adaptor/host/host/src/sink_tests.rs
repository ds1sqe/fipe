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
    let sources = [("commands".into(), "pub n = 1".into())];
    assert!(located(&fault, &tables, &sources)
        .starts_with("fault in commands at 2:1:"));
    let supplied =
        [("commands".into(), "\n".repeat(start)), sources[0].clone()];
    let at = format!("fault in commands at {}:1:", start + 1);
    assert!(located(&fault, &tables, &supplied).starts_with(&at));
}

#[test]
fn an_entry_a_host_module_and_a_file_all_named_main_find_their_own_text() {
    let tables = Tables {
        namespaces: vec!["main".into(), "main".into(), "main".into()],
        entry_namespace: Some(0),
        modules: vec![fipe_hir::hir::Module {
            namespace: 2,
            label: "main".into(),
            lines: vec![],
        }],
        ..Tables::default()
    };
    // The entry comes first, then the host declaration, then the file.
    let sources: [(String, String); 3] = [
        ("main".into(), "entry".into()),
        ("main".into(), "\nhost".into()),
        ("main".into(), "\n\nfile".into()),
    ];
    for (namespace, line) in [(0, 1), (1, 2), (2, 3)] {
        let at = sources[namespace].1.find(char::is_alphabetic).unwrap();
        let fault = Fault {
            namespace,
            span: Span { start: at, end: at },
            reason: Reason::Budget,
        };
        let shown = located(&fault, &tables, &sources);
        assert!(
            shown.starts_with(&format!("fault in main at {line}:1:")),
            "{namespace}: {shown}"
        );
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
