use fipe::{
    ast::Module,
    decl::Declarations,
    lex::lex,
    parse::parse,
    resolve::{
        resolve, resolve_partial, DocumentationLink, Origin, Reason, Resolved,
        Target,
    },
};

fn module(source: &str) -> Module {
    parse(lex(source)).unwrap()
}

fn link<'a>(
    source: &str,
    resolved: &'a Resolved,
    name: &str,
    occurrence: usize,
) -> &'a DocumentationLink {
    resolved
        .documentation_links
        .iter()
        .filter(|link| {
            &source[link.name_span.start..link.name_span.end] == name
        })
        .nth(occurrence)
        .unwrap()
}

#[test]
fn links_follow_aliases_public_chains_types_and_field_privacy() {
    let source = "## Module [`later`].\n\nuse facade.[work as act, Item as Alias]\n\n## [`act`] [`Alias`] [`Alias.value`] [`Alias.hidden`] [`facade`] [`facade.Item`]\nf = x => act x\nlater = 42";
    let files = vec![
        ("facade".into(), module("pub use base.[work, Item]")),
        ("base".into(), module("pub type Item { pub value: I64, hidden: I64 }\npub work = x => x")),
    ];
    let resolved =
        resolve(&module(source), &Declarations::new(), &files).unwrap();
    assert_eq!(
        link(source, &resolved, "act", 0).target,
        Some(Target::Value {
            origin: Origin::File("base".into()),
            name: "work".into()
        })
    );
    let ty = Target::Type {
        origin: Origin::File("base".into()),
        name: "Item".into(),
    };
    assert_eq!(link(source, &resolved, "Alias", 0).target, Some(ty.clone()));
    assert_eq!(
        link(source, &resolved, "Alias.value", 0).target,
        Some(Target::TypeMember {
            ty: Box::new(ty),
            member: "value".into()
        })
    );
    let hidden = link(source, &resolved, "Alias.hidden", 0);
    assert!(hidden.target.is_none());
    assert!(
        matches!(&hidden.errors[0].reason, Reason::PrivateField { field } if field == "hidden")
    );
    assert!(link(source, &resolved, "later", 0).target.is_some());
    assert!(
        link(source, &resolved, "facade", 0).target.is_none(),
        "selected imports do not bind their module"
    );
    assert!(link(source, &resolved, "facade.Item", 0).target.is_none());
    let reference = resolved
        .references
        .iter()
        .find(|reference| {
            reference.span == link(source, &resolved, "act", 0).name_span
        })
        .unwrap();
    let alias = reference.alias.as_ref().unwrap();
    assert_eq!(&source[alias.site.start..alias.site.end], "act");
    assert!(resolved
        .documentation_links
        .windows(2)
        .all(|pair| pair[0].span.start < pair[1].span.start));
}

#[test]
fn unresolved_links_do_not_change_program_error_state() {
    let source = "## Module.\n\n## [`missing`] [`MissingType`]\nx = unknown\ny = another\n";
    let (resolved, errors) =
        resolve_partial(&module(source), &Declarations::new(), &[]);
    assert_eq!(errors.len(), 2);
    assert_eq!(&source[errors[0].span.start..errors[0].span.end], "unknown");
    assert_eq!(&source[errors[1].span.start..errors[1].span.end], "another");
    assert_eq!(resolved.documentation_links.len(), 2);
    assert!(resolved
        .documentation_links
        .iter()
        .all(|link| link.target.is_none() && link.errors.len() == 1));
    resolve(
        &module("## Module.\n\n## [`missing`]\nx = 1"),
        &Declarations::new(),
        &[],
    )
    .unwrap();
}

#[test]
fn local_documentation_uses_its_lexical_scope_and_shadowing() {
    let source = "## Module.\n\nx = 1\nf = arg => {\n## [`arg`] [`x`]\nlocal = arg\nx = 2\n## [`x`] [`local`]\ntail = x\ntail\n}\n## [`x`] [`f`]\nend = x\n";
    let resolved = resolve(&module(source), &Declarations::new(), &[]).unwrap();
    let outer = source.find("x = 1").unwrap();
    let inner = source.find("x = 2").unwrap();
    for (occurrence, expected) in [(0, outer), (1, inner), (2, outer)] {
        let Some(Target::Local { site }) =
            &link(source, &resolved, "x", occurrence).target
        else {
            panic!()
        };
        assert_eq!(site.start, expected);
    }
    assert!(link(source, &resolved, "arg", 0).target.is_some());
    assert!(link(source, &resolved, "local", 0).target.is_some());
}

#[test]
fn self_links_and_private_fields_resolve_in_their_own_type() {
    let source = "## Module.\n\n## [`Self`] [`Self.x`]\ntype T {\n## [`Self.x`]\nx: I64\n}\n## [`Self`]\nimpl T {\n## [`Self.x`] [`Self.get`]\nget = self => self.x\n}\n## [`T.x`] [`Just`] [`I64`]\nf = x => x\n";
    let resolved = resolve(&module(source), &Declarations::new(), &[]).unwrap();
    let ty = Target::Type {
        origin: Origin::This,
        name: "T".into(),
    };
    assert_eq!(link(source, &resolved, "Self", 0).target, Some(ty.clone()));
    for occurrence in 0..3 {
        assert_eq!(
            link(source, &resolved, "Self.x", occurrence).target,
            Some(Target::TypeMember {
                ty: Box::new(ty.clone()),
                member: "x".into()
            })
        );
    }
    assert!(link(source, &resolved, "Self.get", 0).target.is_some());
    assert!(link(source, &resolved, "T.x", 0).target.is_some());
    assert!(matches!(
        link(source, &resolved, "Just", 0).target,
        Some(Target::Constructor { .. })
    ));
    assert!(matches!(
        link(source, &resolved, "I64", 0).target,
        Some(Target::Type { .. })
    ));
}

#[test]
fn self_links_do_not_invent_members_or_ignore_qualified_type_segments() {
    let source = "## Module.\n\n## [`Self.missing`] [`Self.Missing`] [`Self.Missing.x`]\ntype T { x: I64 }";
    let resolved = resolve(&module(source), &Declarations::new(), &[]).unwrap();
    assert_eq!(resolved.documentation_links.len(), 3);
    assert!(
        resolved
            .documentation_links
            .iter()
            .all(|link| link.target.is_none() && !link.errors.is_empty()),
        "{:?}",
        resolved.documentation_links
    );
    let invalid =
        "type T { x: I64 }\nimpl T { f: Self.Missing -> Self = self => self }";
    let (_, errors) =
        resolve_partial(&module(invalid), &Declarations::new(), &[]);
    assert!(errors
        .iter()
        .any(|error| error.reason == Reason::UnknownType));
}

#[test]
fn code_examples_and_plain_inline_code_do_not_create_references() {
    let source = "## Module.\n\n## `missing` and `` [`missing`] ``.\n## ```fipe test\n## [`missing`]\n## ```\n## Real [`x`].\nx = 1";
    let resolved = resolve(&module(source), &Declarations::new(), &[]).unwrap();
    assert_eq!(resolved.documentation_links.len(), 1);
    assert!(link(source, &resolved, "x", 0).target.is_some());
}

#[test]
fn inline_brackets_in_ordinary_links_never_become_symbol_references() {
    for marker in ["]", "["] {
        let source = format!("## Module.\n\n## [Guide `{marker}` then [`x`]](https://example.com)\nx = 1");
        let module = fipe::parse::parse(fipe::lex::lex(&source)).unwrap();
        let (resolved, errors) = fipe::resolve::resolve_partial(
            &module,
            &fipe::decl::Declarations::new(),
            &[],
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert!(resolved.documentation_links.is_empty());
        assert!(resolved.references.is_empty(), "{:?}", resolved.references);
    }
}

#[test]
fn parentheses_in_ordinary_link_labels_never_expose_rename_references() {
    for newline in ["\n", "\r\n"] {
        for marker in ["(", ")", "\\(", "\\)"] {
            let source = format!("## Module.\n\n## Résumé [Guide {marker} then [`x`]](https://example.com/a(b)c) then [`x`].\nx = 1").replace('\n', newline);
            let resolved =
                resolve(&module(&source), &Declarations::new(), &[]).unwrap();
            let start = source.rfind("[`x`]").unwrap() + 2;
            assert_eq!(resolved.documentation_links.len(), 1, "{source}");
            assert_eq!(resolved.references.len(), 1, "{source}");
            assert_eq!(resolved.references[0].span.start, start);
            assert_eq!(resolved.references[0].span.end, start + 1);
            assert_eq!(
                resolved.documentation_links[0].name_span,
                resolved.references[0].span
            );
            assert!(matches!(
                resolved.documentation_links[0].target,
                Some(Target::Local { .. })
            ));
        }
    }
}
