//! Module imports, ordering and resolution failures.

use super::*;

#[test]
fn selected_and_aliased_file_imports_do_not_bind_original_type_roots() {
    let files = [("library".into(), module("pub type Item { value: I64 }"))];
    for source in [
        "use library.Item\nf: library.Item -> Item = x => x",
        "use library.[Item]\nf: library.Item -> Item = x => x",
        "use library as alias\nf: library.Item -> alias.Item = x => x",
    ] {
        let (_, errors) =
            fipe::resolve::resolve_partial(&module(source), &host(), &files);
        assert!(
            errors
                .iter()
                .any(|error| error.reason == Reason::UnknownType),
            "{source}: {errors:?}"
        );
    }
    for source in [
        "use library\nf: library.Item -> library.Item = x => x",
        "use library as alias\nf: alias.Item -> alias.Item = x => x",
        "use library.[Item]\nf: Item -> Item = x => x",
    ] {
        resolve(&module(source), &host(), &files).unwrap();
    }
}

#[test]
fn use_forms_and_impl_placement_are_checked() {
    let geometry = ("geometry".to_string(), module("pub type Point { pub x: I64 }\nimpl Point { pub show = self => show self.x }\nhidden = 1\npub shown = 2"));
    let files = [geometry];
    let check =
        |text: &str| -> Result<Resolved, Vec<(Reason, Option<String>)>> {
            let parsed = module(text);
            resolve(&parsed, &host(), &files).map_err(|errors| {
                errors
                    .into_iter()
                    .map(|e| {
                        (
                            e.reason,
                            Source::new(text).slice(e.span).map(str::to_string),
                        )
                    })
                    .collect()
            })
        };
    assert!(check(
        "use geometry.Point geometry.shown\nPoint 1\nshown\nPoint.show"
    )
    .is_ok());
    assert!(
        check("use geometry\ngeometry.Point 1 | show geometry.shown").is_ok()
    );
    assert_eq!(
        check("use nowhere").unwrap_err(),
        [(Reason::UnknownModule, Some("nowhere".into()))]
    );
    assert_eq!(
        check("use geometry.Nope").unwrap_err(),
        [(Reason::NotExported, Some("geometry.Nope".into()))]
    );
    assert_eq!(
        check("use geometry.hidden").unwrap_err(),
        [(Reason::NotExported, Some("geometry.hidden".into()))]
    );
    assert_eq!(
        check("fs.nope 1").unwrap_err(),
        [(Reason::UnknownMember, Some("fs.nope".into()))]
    );
    assert_eq!(
        check("use geometry\ngeometry.display").unwrap_err(),
        [(Reason::UnknownMember, Some("geometry.display".into()))]
    );
    assert_eq!(
        check("use geometry.Point\nPoint.nope").unwrap_err(),
        [(Reason::UnknownMember, Some("Point.nope".into()))]
    );
    assert_eq!(
        check("x: cli.Nope = 1").unwrap_err(),
        [(Reason::UnknownType, Some("cli.Nope".into()))]
    );
    assert_eq!(
        check("impl Vec { len = self => 0 }").unwrap_err(),
        [(Reason::ImplOutsideModule, Some("Vec".into()))]
    );
    assert!(check("type P { x: I64 }\nimpl P { nope = self => 1 }").is_ok());
    assert!(check("type P { x: I64 }\nimpl P { try_from: String -> Result<Self, ParseError> = s => Ok (Self 0) }").is_ok());
    assert!(check("use text\nuse text.trim\ntrim \"x\"").is_ok());
}

#[test]
fn a_use_is_sequential_like_a_binding() {
    // A name a `use` brings is unknown above its line.
    assert_eq!(
        errors("y = lookup\nuse sys.lookup"),
        [(Reason::UnknownName, Some("lookup"))]
    );
    ok("use sys.lookup\ny = lookup");
    let geometry = (
        "geometry".to_string(),
        module("pub type Point { pub x: I64 }\npub shown = 2"),
    );
    let text = "x = geometry.shown\nuse geometry";
    let found = resolve(&module(text), &host(), &[geometry]).unwrap_err();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].reason, Reason::UnknownName);
    assert_eq!(
        Source::new(text).slice(found[0].span),
        Some("geometry.shown")
    );
}

#[test]
fn resolve_reports_an_import_cycle_without_a_session() {
    let a = "use b\npub x = 1\n";
    let b = "use a\npub y = 2\n";
    // `a`, which uses `b`, which uses `a`: at the `use` that reaches it.
    assert_eq!(
        unit_errors(a, &[("a", a), ("b", b)]),
        [(Reason::ImportCycle, Some("b".into()))]
    );
    // A module that uses itself, reported once for two `use` lines.
    assert_eq!(
        unit_errors("use s\nuse s.x", &[("s", "use s\npub x = 1\n")]),
        [(Reason::ImportCycle, Some("s".into()))]
    );
    assert_eq!(
        unit_errors("use b", &[("b", "use c\n"), ("c", "x = 1\n")]),
        []
    );
}

#[test]
fn resolve_reports_a_used_module_with_a_main_without_a_session() {
    let script = "pub x = 1\nls\ntype T {}\n";
    assert_eq!(
        unit_errors(
            "use via\nvia.y",
            &[("via", "use script\npub y = 1\n"), ("script", script)]
        ),
        [(Reason::NoMain, Some("via".into()))]
    );
}

#[test]
fn a_partial_module_resolves_its_readable_lines_and_a_malformed_one_binds_nothing(
) {
    use fipe::{ast::Node, parse::parse_partial, resolve::resolve_partial};
    let input = "a = 1\nq = )\nb = a\nc = q\n";
    let module = parse_partial(lex(input));
    assert_eq!(module.malformed.len(), 1);
    let (resolved, errors) = resolve_partial(&module, &host(), &[]);
    let source = Source::new(input);
    let named = |text: &str| {
        resolved
            .expressions()
            .find(|(id, _)| {
                source.slice(module.expr(*id).unwrap().span) == Some(text)
            })
            .map(|(_, target)| target.clone())
    };
    let a = named("a").expect("the use of `a` resolves");
    let site = resolved.site(&a).expect("its definition site");
    assert_eq!(source.slice(site), Some("a"));
    assert_eq!(site.start, 0);
    let uses: Vec<_> = resolved
        .uses(&a)
        .map(|node| match node {
            Node::Expr(id) => module.expr(id).unwrap().span.start,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(uses, [input.find("= a").unwrap() + 2]);
    assert!(named("q").is_none(), "a malformed line binds nothing");
    assert!(errors
        .iter()
        .any(|error| matches!(error.reason, Reason::UnknownName)));
}
