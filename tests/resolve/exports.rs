//! Exported bindings, aliases and the source sites of their uses.

use super::*;

#[test]
fn exports_are_final_bindings_and_fields_are_declared_once() {
    let (_, resolved) = ok("pub x = 1\npub x = 2");
    let exported: Vec<_> = resolved
        .exports
        .iter()
        .map(|e| (e.name.as_str(), e.span))
        .collect();
    assert_eq!(exported, [("x", Span { start: 14, end: 15 })]);
    // A later private binding un-exports the name.
    let (_, resolved) = ok("pub x = 1\nx = 2\npub y = 3");
    let exported: Vec<_> =
        resolved.exports.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(exported, ["y"]);
    let duplicate = Reason::Duplicate {
        first: Span { start: 9, end: 10 },
    };
    assert_eq!(
        errors("type A { x: I64, x: I64 }"),
        [(duplicate, Some("x"))]
    );
    assert_eq!(
        errors("type S { C(a: I64, a: I64) }")[0].0,
        Reason::Duplicate {
            first: Span { start: 11, end: 12 }
        }
    );
    // A field name may repeat across a sum's constructors.
    ok("type S { C(a: I64), D(a: I64) }");
}

#[test]
fn an_item_target_has_its_declaration_site_and_its_uses() {
    use fipe::ast::Node;
    let input = "type P { n: I64 }\np = P 1\nq: P = P 2\n";
    let module = parse(lex(input)).unwrap();
    let resolved = resolve(&module, &host(), &[]).unwrap();
    let ty = Target::Type {
        origin: Origin::This,
        name: "P".into(),
    };
    let source = Source::new(input);
    assert_eq!(resolved.site(&ty).and_then(|s| source.slice(s)), Some("P"));
    let types = resolved
        .uses(&ty)
        .filter(|node| matches!(node, Node::Type(_)))
        .count();
    assert_eq!(types, 1, "the annotation `P`");
}

#[test]
fn each_use_segment_names_its_module_and_what_it_imports() {
    let geometry = "pub type Point { x: I64 }\npub area = n => n\nhidden = 1\n";
    let files = vec![(String::from("geometry"), parse(lex(geometry)).unwrap())];
    let input = "use fs\nuse geometry\nuse geometry.Point geometry.area\n";
    let module = parse(lex(input)).unwrap();
    let resolved = resolve(&module, &host(), &files).unwrap();
    let source = Source::new(input);
    let text = |span: Span| source.slice(span).unwrap();
    let shown: Vec<_> = resolved
        .imports
        .iter()
        .map(|import| {
            (
                import.module.clone(),
                text(import.module_span),
                import.name_span.map(text),
                import.targets.clone(),
            )
        })
        .collect();
    let file = || Origin::File("geometry".into());
    assert_eq!(
        shown,
        [
            (Origin::Host("fs".into()), "fs", None, vec![]),
            (file(), "geometry", None, vec![]),
            (
                file(),
                "geometry",
                Some("Point"),
                vec![
                    Target::Type {
                        origin: file(),
                        name: "Point".into(),
                    },
                    Target::Constructor {
                        origin: file(),
                        ty: "Point".into(),
                        name: "Point".into(),
                    },
                ],
            ),
            (
                file(),
                "geometry",
                Some("area"),
                vec![Target::Value {
                    origin: file(),
                    name: "area".into(),
                }],
            ),
        ]
    );
}

#[test]
fn a_use_of_an_unexported_name_imports_nothing() {
    let files = vec![(String::from("g"), parse(lex("hidden = 1\n")).unwrap())];
    let module = parse(lex("use g.hidden\n")).unwrap();
    let (resolved, errors) =
        fipe::resolve::resolve_partial(&module, &host(), &files);
    assert!(errors
        .iter()
        .any(|error| matches!(error.reason, Reason::NotExported)));
    assert_eq!(resolved.imports.len(), 1);
    assert_eq!(resolved.imports[0].targets, []);
}

#[test]
fn selected_members_and_aliases_keep_original_source_spans() {
    let text = "use text.[trim as clean, wrap]\nclean \" x \"";
    let (_, resolved) = ok(text);
    let imports = &resolved.imports;
    assert_eq!(imports.len(), 2);
    assert_eq!(
        Source::new(text).slice(imports[0].module_span),
        Some("text")
    );
    assert_eq!(
        Source::new(text).slice(imports[0].name_span.unwrap()),
        Some("trim")
    );
    assert_eq!(
        Source::new(text).slice(imports[0].alias_span.unwrap()),
        Some("clean")
    );
    assert_eq!(
        Source::new(text).slice(imports[1].name_span.unwrap()),
        Some("wrap")
    );
}

#[test]
fn alias_reference_sites_are_distinct_even_when_the_spelling_is_unchanged() {
    let text = "use lib.x as x\nx\nf = x => x\nx = 9\nx";
    let files = vec![("lib".into(), module("pub x = 7"))];
    let parsed = module(text);
    let resolved = resolve(&parsed, &Declarations::new(), &files).unwrap();
    let sites: Vec<_> = resolved
        .references
        .iter()
        .filter(|r| r.alias.is_some())
        .map(|r| (r.span.start, r.span.end))
        .collect();
    assert_eq!(sites, [(13, 14), (15, 16)]);
    assert!(resolved
        .references
        .iter()
        .any(|r| r.span == Span { start: 8, end: 9 } && r.alias.is_none()));
    assert!(resolved
        .references
        .iter()
        .filter(|r| r.span.start > 16)
        .all(|r| r.alias.is_none()));
}

#[test]
fn exported_alias_provenance_survives_public_chains_and_new_local_aliases() {
    let files = vec![
        ("lib".into(), module("pub x = 7")),
        ("facade".into(), module("pub use lib.x as x")),
        ("bridge".into(), module("pub use facade.x")),
    ];
    let text = "use bridge.x\nx\nuse bridge.x as local\nlocal";
    let parsed = module(text);
    let resolved = resolve(&parsed, &Declarations::new(), &files).unwrap();
    let imported = resolved
        .references
        .iter()
        .find(|r| r.span.start == 13)
        .unwrap();
    assert_eq!(
        imported.alias.as_ref().unwrap().origin,
        Origin::File("facade".into())
    );
    assert_eq!(
        imported.alias.as_ref().unwrap().site,
        Span { start: 17, end: 18 }
    );
    let local = resolved.references.last().unwrap().alias.as_ref().unwrap();
    assert_eq!(local.origin, Origin::This);
    assert_eq!(local.site, Span { start: 31, end: 36 });
    let target = Target::Value {
        origin: Origin::File("lib".into()),
        name: "x".into(),
    };
    assert!(resolved
        .imports
        .iter()
        .all(|import| import.targets == [target.clone()]));
}

#[test]
fn file_pattern_exports_are_only_lexical_binders_with_exact_sites() {
    let text = "type Pair { pub x: I64 * I64, pub y: I64 }\npub (Just (a, _), [:b], Pair { x: (c, _), y }, Nothing) = (Just (1, 2), Just 3, Pair (4, 5) 6, Nothing)\npub f = (inside = 1) => { nested = inside\n nested }";
    let (_, resolved) = ok(text);
    assert_eq!(
        resolved
            .exports
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        ["a", "b", "c", "y", "f"]
    );
    for export in &resolved.exports {
        assert_eq!(&text[export.span.start..export.span.end], export.name);
    }
}
