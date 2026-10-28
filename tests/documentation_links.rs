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

fn checked(source: &str, files: &[(String, Module)]) -> fipe::typed::Typed {
    let parsed = module(source);
    let declarations = Declarations::new();
    let resolved = resolve(&parsed, &declarations, files).unwrap();
    fipe::infer::infer(&parsed, &resolved, &declarations, files).unwrap()
}

#[test]
fn typed_tails_preserve_nominal_origins_aliases_and_each_segment() {
    let left = "pub type Box { pub value: I64 }\npub item = Box 1";
    let right = "pub type Box { pub value: String }\npub item = Box \"r\"";
    let source = "## Module.\n\nuse facade.item as chosen\nuse right\n## [`chosen.value`] [`right.item.value`]\nf = x => x";
    for files in [
        vec![
            ("left".into(), module(left)),
            ("right".into(), module(right)),
            ("facade".into(), module("pub use self.child.item")),
            ("facade.child".into(), module("pub use left.item")),
        ],
        vec![
            ("right".into(), module(right)),
            ("left".into(), module(left)),
            ("facade.child".into(), module("pub use left.item")),
            ("facade".into(), module("pub use self.child.item")),
        ],
    ] {
        let typed = checked(source, &files);
        assert_eq!(typed.documentation.len(), 2);
        for (link, (home, text)) in typed
            .documentation
            .iter()
            .zip([("left", left), ("right", right)])
        {
            assert!(link.issues.is_empty(), "{link:?}");
            let member = link.members.last().unwrap();
            assert_eq!(&source[member.span.start..member.span.end], "value");
            let (origin, site) = member.destination.as_ref().unwrap();
            assert_eq!(*origin, Origin::File(home.into()));
            assert_eq!(&text[site.start..site.end], "value");
        }
    }
}

#[test]
fn typed_generic_chains_shadowing_methods_and_private_tails() {
    let api = "pub type Leaf { pub value: I64, hidden: I64 }\npub type Box<T> { pub child: T }\npub item = Box (Leaf 1 2)\nimpl Box<T> { pub get = self => self.child }";
    let source = "## Module.\n\nuse api\ntype Other { value: String }\nx = api.item\nf = arg => {\n## [`x.child.value`] [`x.get.value`] [`x.child.hidden`]\nbefore = x\nx = Other \"local\"\n## [`x.value`]\nafter = x\nafter\n}\n## [`x.child.value`]\nend = x";
    let typed = checked(source, &[("api".into(), module(api))]);
    assert_eq!(typed.documentation.len(), 5);
    for index in [0, 1, 3, 4] {
        let link = &typed.documentation[index];
        assert!(link.issues.is_empty(), "{index}: {link:?}");
        assert!(link
            .members
            .iter()
            .all(|member| member.destination.is_some()));
    }
    let method = typed.documentation[1].members[0]
        .destination
        .as_ref()
        .unwrap();
    assert_eq!(method.0, Origin::File("api".into()));
    assert_eq!(&api[method.1.start..method.1.end], "get");
    let private = &typed.documentation[2];
    assert!(private.members[0].destination.is_some());
    assert!(private.members[1].destination.is_none());
    assert!(!private.issues.is_empty());
    assert_eq!(
        typed.documentation[3].members[0]
            .destination
            .as_ref()
            .unwrap()
            .0,
        Origin::This
    );
}

#[test]
fn rigid_and_derived_doc_members_have_separate_issues() {
    let source = "## Module.\n\nf: a -> a = arg => {\n## [`arg.unknown`]\nx = arg\nx\n}\ntype Box: Eq { value: I64 }\nvalue = Box 1\n## [`value.eq`]\nend = value";
    let typed = checked(source, &[]);
    assert_eq!(typed.documentation.len(), 2);
    assert!(
        typed
            .documentation
            .iter()
            .all(|link| !link.issues.is_empty()
                && link
                    .members
                    .iter()
                    .all(|member| member.destination.is_none())),
        "{:?}",
        typed.documentation
    );
}

#[test]
fn supplied_documentation_uses_its_actual_home_and_private_scope() {
    let source = "pub type Leaf { hidden: I64 }\npub item: Leaf\n## [`item.hidden`]\npub keep: Leaf -> Leaf";
    let mut declarations = Declarations::new();
    declarations.module("api", source).unwrap();
    let links = fipe::infer::infer_declared_documentation(
        &declarations,
        &Origin::Host("api".into()),
    );
    assert_eq!(links.len(), 1);
    assert!(links[0].issues.is_empty(), "{links:?}");
    let (origin, site) = links[0].members[0].destination.as_ref().unwrap();
    assert_eq!(*origin, Origin::Host("api".into()));
    assert_eq!(&source[site.start..site.end], "hidden");
    let main = "## Module.\n\nuse api\n## [`api.item.hidden`]\nx = 1";
    let parsed = module(main);
    let resolved = resolve(&parsed, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&parsed, &resolved, &declarations, &[]).unwrap();
    assert!(typed.documentation[0].members[0].destination.is_none());
    assert!(!typed.documentation[0].issues.is_empty());
    declarations.prelude = fipe::decl::Namespace::parse(
        "prelude",
        &format!("{}\n{}", fipe::decl::prelude_source(), source),
    )
    .unwrap();
    let prelude = fipe::infer::infer_declared_documentation(
        &declarations,
        &Origin::Prelude,
    );
    assert!(prelude[0].issues.is_empty(), "{prelude:?}");
    assert_eq!(
        prelude[0].members[0].destination.as_ref().unwrap().0,
        Origin::Prelude
    );
    declarations.commands(source).unwrap();
    assert!(fipe::infer::infer_declared_documentation(
        &declarations,
        &Origin::Commands
    )[0]
    .issues
    .is_empty());
}

#[test]
fn documentation_queries_leave_all_executable_typed_decisions_unchanged() {
    let source = "## Module.\n\ntype Box { value: I64 }\nimpl Box { get = self => self.value }\nx = Box 1\n## [`x.value`] [`x.get`] [`x.missing`]\nend = x";
    let mut with = checked(source, &[]);
    let without = checked(&source.replace("[`", "(`"), &[]);
    assert_eq!(with.documentation.len(), 3);
    with.documentation.clear();
    assert_eq!(with, without);
}

#[test]
fn docs_do_not_add_lazy_provider_defaults_constructor_dependencies_or_calls() {
    use fipe::{check, compile, embed::Outcome, value::Value, vm::Machine};
    let mut declarations = Declarations::new();
    declarations.module("probe", "pub echo: I64 -> I64\npub type B { pub n: I64 }\npub type A { pub seed: I64 }\nimpl A { pub step: (self: Self) -> (n: I64 = (echo 7)) -> B = self n => B n }\npub value: A = A 0").unwrap();
    let source = "## Module.\n\nuse probe\n## [`probe.value.step.n`] [`probe.value.step.missing`]\nf = x => x\n1";
    let plain = source.replace("[`", "(`");
    let units: Vec<_> = [source, &plain]
        .into_iter()
        .map(|text| {
            check::check(
                &module(text),
                &declarations,
                &[],
                check::Options::default(),
            )
            .unwrap()
        })
        .collect();
    assert_eq!(units[0], units[1]);
    for unit in units {
        let program = compile::compile(&unit);
        assert!(matches!(
            Machine::new(Some(10_000)).run(&program),
            Outcome::Done(Ok(Value::Int(1)))
        ));
    }
}

#[test]
fn imported_type_aliases_preserve_private_fields_and_member_visibility() {
    let api = "pub type Box { pub value: I64, hidden: I64 }\nimpl Box { private = self => self.hidden }\npub item = Box 1 2\n## [`item.hidden`] [`item.private`]\npub keep = x => x";
    let own = checked(api, &[]);
    assert!(
        own.documentation.iter().all(|link| link.issues.is_empty()),
        "{:?}",
        own.documentation
    );
    let source = "## Module.\n\nuse api.[Box as Alias,item]\nx: Alias = item\n## [`x.value`] [`x.hidden`] [`x.private`]\nf = y => y";
    let typed = checked(source, &[("api".into(), module(api))]);
    assert!(typed.documentation[0].issues.is_empty());
    for link in &typed.documentation[1..] {
        assert!(!link.issues.is_empty(), "{link:?}");
        assert!(link.members[0].destination.is_none());
    }
}

#[test]
fn doc_failures_leave_existing_program_errors_and_types_unchanged() {
    let source = "## Module.\n\ntype Box { value: I64 }\nx = Box 1\n## [`x.value`] [`x.missing`]\nbad: I64 = True";
    let declarations = Declarations::new();
    let infer = |text: &str| {
        let parsed = module(text);
        let resolved = resolve(&parsed, &declarations, &[]).unwrap();
        fipe::infer::infer_partial(&parsed, &resolved, &declarations, &[])
    };
    let (mut with, errors) = infer(source);
    let (without, plain_errors) = infer(&source.replace("[`", "(`"));
    assert!(!errors.is_empty());
    assert_eq!(errors, plain_errors);
    assert!(with.documentation[0].issues.is_empty());
    assert!(!with.documentation[1].issues.is_empty());
    with.documentation.clear();
    assert_eq!(with, without);
}

#[test]
fn chained_methods_do_not_invent_required_arguments() {
    let typed = checked("## Module.\n\ntype Box { value: I64 }\nimpl Box { need = self n => self }\nx = Box 1\n## [`x.need.value`]\nend = x", &[]);
    let link = &typed.documentation[0];
    assert!(link.members[0].destination.is_some());
    assert!(link.members[1].destination.is_none());
    assert!(!link.issues.is_empty());
}

#[test]
fn unknown_receivers_do_not_adopt_the_only_concrete_extension_provider() {
    let typed = checked("## Module.\n\ntype Only { value: I64 }\nimpl Only { only = self => self.value }\nf = arg => {\n## [`arg.only`]\nx = arg\nx\n}\ng: a -> a = arg => {\n## [`arg.only`]\nx = arg\nx\n}\nknown = Only 1\n## [`known.only`]\nend = known", &[]);
    assert_eq!(typed.documentation.len(), 3);
    for link in &typed.documentation[..2] {
        assert!(link.members[0].destination.is_none(), "{link:?}");
        assert!(!link.issues.is_empty());
    }
    assert!(typed.documentation[2].issues.is_empty());
    assert!(typed.documentation[2].members[0].destination.is_some());
}

#[test]
fn untyped_lazy_supplied_body_locals_do_not_supply_checked_evidence() {
    let source = "pub type Box { pub value: I64 }\npub item: Box\nprivate: Box -> Box = arg => {\n## [`arg.value`]\nx = arg\nx\n}\n## [`item.value`]\npub keep: Box -> Box";
    let mut declarations = Declarations::new();
    declarations.module("api", source).unwrap();
    let links = fipe::infer::infer_declared_documentation(
        &declarations,
        &Origin::Host("api".into()),
    );
    assert_eq!(links.len(), 2, "{links:?}");
    assert!(links[0].members[0].destination.is_none());
    assert!(!links[0].issues.is_empty());
    assert!(links[1].members[0].destination.is_some());
    assert!(links[1].issues.is_empty());
}

#[test]
fn supplied_home_written_methods_keep_generics_privacy_and_original_sites() {
    let source = "pub type Leaf { pub value: I64, hidden: I64 }\npub type Box<T> { pub child: T }\npub item: Box<Leaf>\nimpl Box<T> { pub get = self => self.child,\nsecret = self => self.child }\n## [`item.get.value`] [`item.secret.hidden`]\npub keep: Box<Leaf> -> Box<Leaf>";
    let mut declarations = Declarations::new();
    declarations.module("api", source).unwrap();
    declarations.prelude = fipe::decl::Namespace::parse(
        "prelude",
        &format!("{}\n{}", fipe::decl::prelude_source(), source),
    )
    .unwrap();
    declarations.commands(source).unwrap();
    for home in [
        Origin::Host("api".into()),
        Origin::Prelude,
        Origin::Commands,
    ] {
        let text = match &home {
            Origin::Prelude => {
                format!("{}\n{}", fipe::decl::prelude_source(), source)
            }
            _ => source.to_owned(),
        };
        let links =
            fipe::infer::infer_declared_documentation(&declarations, &home);
        assert_eq!(links.len(), 2, "{home:?}: {links:?}");
        for (link, names) in
            links.iter().zip([["get", "value"], ["secret", "hidden"]])
        {
            assert!(link.issues.is_empty(), "{home:?}: {link:?}");
            for (member, name) in link.members.iter().zip(names) {
                let (origin, site) = member.destination.as_ref().unwrap();
                assert_eq!(*origin, home);
                assert_eq!(&text[site.start..site.end], name);
                assert_eq!(
                    site.start,
                    text.len() - source.len()
                        + source.find(&format!("{name} ")).unwrap_or_else(
                            || source.find(&format!("{name}:")).unwrap()
                        )
                );
            }
        }
    }
    let mut declarations = Declarations::new();
    declarations.module("api", source).unwrap();
    let parsed = module("## Module.\n\nuse api\n## [`api.item.get.value`] [`api.item.secret.hidden`] [`api.item.get.hidden`]\nf = x => x");
    let resolved = resolve(&parsed, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&parsed, &resolved, &declarations, &[]).unwrap();
    assert!(
        typed.documentation[0].issues.is_empty(),
        "{:?}",
        typed.documentation
    );
    assert!(typed.documentation[1].members[0].destination.is_some());
    assert!(typed.documentation[1].members[1].destination.is_none());
    assert!(!typed.documentation[1].issues.is_empty());
    assert!(typed.documentation[2].members[0].destination.is_some());
    assert!(typed.documentation[2].members[1].destination.is_none());
}
