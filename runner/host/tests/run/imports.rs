//! Fragment import sites in retained source graphs.
use super::{lex, parse, Graph, LoadError, Temp};
use fipe_base::{error::hst, token::Span};
use fipe_host::SourceProfile;

#[test]
fn only_fragment_imports_use_the_callers_map() {
    let temp = Temp::new();
    let prefix = "# Original é.\r\n## ";
    let root = temp.file("root.fipe", "use child\nTrue\n");
    let child = temp.file(
        "child.fipe",
        &format!("{prefix}use paths.parse\nuse std.path as paths\npub n = 1\n"),
    );
    let graph = Graph::read_in(&root, SourceProfile::Standard).unwrap();
    let fragment = parse::parse(lex::lex("use paths.parse\nTrue")).unwrap();
    let map = |span: Span| {
        Some(Span {
            start: span.start + prefix.len(),
            end: span.end + prefix.len(),
        })
    };
    let overlay = graph
        .with_mapped_imports(Some("child"), &fragment, &map)
        .unwrap()
        .unwrap();
    assert_eq!(overlay.modules(), graph.modules());
    temp.file("std.path.fipe", "");
    let error = graph
        .with_mapped_imports(Some("child"), &fragment, &map)
        .unwrap_err();
    let LoadError::Check(errors) = error else {
        panic!("expected a shadowed import");
    };
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].entry, &hst::SHADOWED);
    assert_eq!(errors[0].path, child);
    assert_eq!((errors[0].line, errors[0].column), (2, 8));

    temp.file("std.fipe", "");
    let leaf =
        temp.file("leaf.fipe", "# Original.\n\nuse std.path\npub n = 3\n");
    let fragment = parse::parse(lex::lex("use leaf\nTrue")).unwrap();
    let error = graph
        .with_mapped_imports(Some("child"), &fragment, &map)
        .unwrap_err();
    let LoadError::Check(errors) = error else {
        panic!("expected the leaf import");
    };
    assert_eq!(errors[0].entry, &hst::SHADOWED);
    assert_eq!(errors[0].path, leaf);
    assert_eq!((errors[0].line, errors[0].column), (3, 5));
    assert!(graph.file("leaf").is_none());
}

#[test]
fn missing_or_out_of_range_mapping_does_not_guess_an_import_site() {
    let temp = Temp::new();
    let source = "# é\nTrue\n";
    let path = temp.file("owner.fipe", source);
    let graph = Graph::read_in(&path, SourceProfile::None).unwrap();
    temp.file("std.fipe", "");
    let fragment = parse::parse(lex::lex("use std.path\nTrue")).unwrap();
    for mapped in [
        None,
        Some(Span {
            start: 0,
            end: source.len() + 1,
        }),
        Some(Span { start: 3, end: 4 }),
        Some(Span { start: 2, end: 1 }),
    ] {
        assert!(graph
            .with_mapped_imports(None, &fragment, &|_| mapped)
            .unwrap()
            .is_none());
    }
    let error = graph
        .with_mapped_imports(Some("absent"), &fragment, &|_| None)
        .unwrap_err();
    assert_eq!(error.entry(), Some(&hst::MISSING_OWNER));
}

#[test]
fn the_original_owner_is_resolved_before_mapping_the_fragment() {
    let temp = Temp::new();
    let path = temp.file("owner.fipe", "\nx = missing\ny = absent\n");
    let graph = Graph::read(&path).unwrap();
    let fragment = parse::parse(lex::lex("use extra\nTrue")).unwrap();
    let error = graph
        .with_mapped_imports(None, &fragment, &|_| None)
        .unwrap_err();
    let LoadError::Check(errors) = error else {
        panic!("expected the owner's unknown names");
    };
    assert_eq!(errors.len(), 2);
    for (index, error) in errors.iter().enumerate() {
        assert_eq!(error.path, path);
        assert_eq!(error.entry.id, "RES003");
        assert_eq!((error.line, error.column), (index + 2, 5));
    }
}
