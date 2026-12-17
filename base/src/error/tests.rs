use super::{families, find, Kind};
use alloc::{collections::BTreeSet, format, string::String};
use core::fmt::Write;

#[test]
fn diagnostic_fields_show_controls_and_line_separators() {
    for ch in ('\0'..='\u{1f}').chain('\u{7f}'..='\u{9f}') {
        assert!(super::needs_field_escape(ch));
    }
    for ch in ['\u{2028}', '\u{2029}'] {
        assert!(super::needs_field_escape(ch));
    }
    for ch in "Sam's \"π\"\\name".chars() {
        assert!(!super::needs_field_escape(ch));
    }
    let detail = "Sam's \"π\"\\name\r\n\t\u{b}\u{c}\u{85}\u{2028}é\u{2029}";
    assert_eq!(
        format!("{}", super::nat::visible(detail)),
        r#"Sam's "π"\name\r\n\t\u{b}\u{c}\u{85}\u{2028}é\u{2029}"#
    );
}

#[test]
fn kinds_have_stable_lowercase_names() {
    for (kind, name) in [
        (Kind::Usage, "usage"),
        (Kind::Io, "io"),
        (Kind::Syntax, "syntax"),
        (Kind::Name, "name"),
        (Kind::Type, "type"),
        (Kind::Check, "check"),
        (Kind::Limit, "limit"),
        (Kind::Refused, "refused"),
        (Kind::Fault, "fault"),
        (Kind::Corrupt, "corrupt"),
        (Kind::Defect, "defect"),
    ] {
        assert_eq!(format!("{kind}"), name);
    }
}

#[test]
fn call_style_label_is_a_warning() {
    assert_eq!(
        format!("{}", super::wrn::AMBIGUOUS_CALL.label()),
        "warning[WRN001] warning.ambiguous-call"
    );
}

#[test]
fn catalogue_matches_family_rules_and_golden_files() {
    const FORBIDDEN: [&str; 6] =
        ["internal", "failed", "failure", "unknown", "other", "error"];
    let expected = [
        ("LEX", "lex", include_str!("lex.ids")),
        ("SYN", "syntax", include_str!("syn.ids")),
        ("DOC", "doc", include_str!("doc.ids")),
        ("WRN", "warning", include_str!("wrn.ids")),
        ("CHK", "check", include_str!("chk.ids")),
        ("RES", "resolve", include_str!("res.ids")),
        ("TYP", "type", include_str!("typ.ids")),
        ("DCL", "decl", include_str!("dcl.ids")),
        ("ADM", "admission", include_str!("adm.ids")),
        ("RUN", "run", include_str!("run.ids")),
        ("LIB", "library", include_str!("lib.ids")),
        ("ART", "artifact", include_str!("art.ids")),
        ("HST", "host", include_str!("hst.ids")),
        ("ANA", "analysis", include_str!("ana.ids")),
        ("REP", "repl", include_str!("rep.ids")),
        ("NAT", "native", include_str!("nat.ids")),
        ("CLI", "cli", include_str!("cli.ids")),
    ];
    assert_eq!(families().len(), expected.len());

    let mut ids = BTreeSet::new();
    let mut codes = BTreeSet::new();
    for (family, (prefix, segment, golden)) in families().iter().zip(expected) {
        assert_eq!(prefix.len(), 3);
        assert!(prefix.bytes().all(|b| b.is_ascii_uppercase()));
        assert!((1..=999).contains(&family.len()));
        let mut actual = String::new();
        for (index, entry) in family.iter().copied().enumerate() {
            assert_eq!(entry.id, format!("{prefix}{:03}", index + 1));
            assert!(ids.insert(entry.id), "duplicate id {}", entry.id);
            assert!(codes.insert(entry.code), "duplicate code {}", entry.code);
            let (head, tail) = entry.code.split_once('.').unwrap();
            assert_eq!(head, segment);
            assert!(tail.split('.').all(|part| !part.is_empty()));
            let last = tail.rsplit('.').next().unwrap();
            assert!(!FORBIDDEN.contains(&last), "{}", entry.code);
            assert_eq!(find(entry.id), Some(entry));
            assert_eq!(find(entry.code), Some(entry));
            writeln!(actual, "{} {}", entry.id, entry.code).unwrap();
        }
        assert_eq!(actual, golden);
    }
}

#[test]
fn explanations_are_present_and_summaries_fit_one_line() {
    for family in families() {
        for entry in *family {
            for text in [entry.summary, entry.why, entry.fix] {
                assert!(!text.trim().is_empty(), "{}", entry.id);
                assert!(
                    text.bytes().all(|b| (b' '..=b'~').contains(&b)),
                    "{}",
                    entry.id
                );
            }
        }
    }
}
