//! Nested host modules preserve their identity through imports, types and calls.
use fipe::{
    check, compile,
    decl::{Declarations, Reason},
    embed::{Outcome, Reply, Request},
    lex::lex,
    parse::parse,
    session::Session,
    value::Value,
    vm::Machine,
};

fn host() -> Declarations {
    let mut host = Declarations::new();
    host.module("text.open", "##\n\n## A buffer.\npub type Buffer { pub id: Integer }\n## Open text.\npub new: Integer -> Integer\n## Hidden.\nhidden: Integer").unwrap();
    host.module(
        "client.open",
        "##\n\n## Show a region.\npub new: Integer -> Integer",
    )
    .unwrap();
    host.module(
        "text.history.edits",
        "##\n\n## Number of edits.\npub count: Integer",
    )
    .unwrap();
    host
}

fn program(source: &str, host: &Declarations) -> fipe::mir::Program {
    let module = parse(lex(source)).unwrap();
    let unit = check::check(&module, host, &[], check::Options::default())
        .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    compile::compile(&unit)
}

#[test]
fn every_import_form_calls_the_same_host_module() {
    let host = host();
    for source in [
        "use text.open\ntext.open.new 7",
        "use text.open\nopen.new 7",
        "use text\ntext.open.new 7",
        "use text.open.new\nnew 7",
        "text.open.new 7",
    ] {
        let program = program(source, &host);
        let mut machine = Machine::new(Some(10_000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("{source}: expected a host call");
        };
        let tables = program.tables.borrow();
        let declaration = &tables.declarations[declaration];
        assert_eq!(tables.namespaces[declaration.namespace], "text.open");
        assert_eq!(declaration.label, "new");
        assert_eq!(arguments, [Value::Int(7)]);
        drop(tables);
        assert!(matches!(
            machine.reply(&program, Reply::Value(Ok(Value::Int(9)))),
            Outcome::Done(Ok(Value::Int(9)))
        ));
    }
}

#[test]
fn same_leaf_names_and_deeper_modules_remain_distinct() {
    let program = program("use text\nuse client\ntext.open.new (client.open.new text.history.edits.count)", &host());
    let mut machine = Machine::new(Some(10_000));
    let mut outcome = machine.run(&program);
    for expected in ["text.history.edits", "client.open", "text.open"] {
        let Outcome::Request(Request::Call { declaration, .. }) = outcome
        else {
            panic!("expected {expected}");
        };
        let tables = program.tables.borrow();
        assert_eq!(
            tables.namespaces[tables.declarations[declaration].namespace],
            expected
        );
        drop(tables);
        outcome = machine.reply(&program, Reply::Value(Ok(Value::Int(3))));
    }
    assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(3)))));
}

#[test]
fn qualified_and_imported_types_agree_in_scripts_and_host_signatures() {
    let mut host = host();
    host.module("client.inspect", "use text.open\n## Read a buffer.\npub id: open.Buffer -> Integer\n## Read a qualified buffer.\npub full: text.open.Buffer -> Integer").unwrap();
    for source in [
        "use text\nb: text.open.Buffer = text.open.Buffer { id: 4 }\nclient.inspect.id b",
        "use text.open\nb: open.Buffer = open.Buffer { id: 4 }\nclient.inspect.full b",
        "use text.open.Buffer\nb: Buffer = Buffer { id: 4 }\nclient.inspect.id b",
    ] {
        program(source, &host);
    }
    host.module(
        "client.read",
        "use text.open.Buffer\n## Read a buffer.\npub id: Buffer -> Integer",
    )
    .unwrap();
    program("client.read.id (text.open.Buffer { id: 4 })", &host);
}

#[test]
fn sessions_keep_imported_submodules_without_requesting_files() {
    let mut session = Session::new(host());
    for source in [
        "use text.open",
        "open.new 1",
        "use text.history.edits",
        "edits.count",
    ] {
        let Outcome::Done(report) = session.line(source) else {
            panic!("host namespaces must not request files: {source}");
        };
        assert!(
            report.diagnostics.is_empty(),
            "{source}: {:?}",
            report.diagnostics
        );
    }
}

#[test]
fn missing_private_and_shadowed_members_do_not_resolve_as_submodules() {
    let host = host();
    for source in [
        "use text.missing",
        "use text.open.missing",
        "use text.open.hidden",
        "text.open.hidden",
        "use text.open.new.extra",
        "text = 1\ntext.open.new 1",
    ] {
        let module = parse(lex(source)).unwrap();
        assert!(
            check::check(&module, &host, &[], check::Options::default())
                .is_err(),
            "{source}"
        );
    }
}

#[test]
fn parents_can_be_registered_before_or_after_children() {
    for child_first in [false, true] {
        let mut host = Declarations::new();
        let declarations = [
            ("text", "##\n\n## Version.\npub version = 1"),
            ("text.open", "##\n\n## Open.\npub new: Integer -> Integer"),
        ];
        for index in if child_first { [1, 0] } else { [0, 1] } {
            let (name, source) = declarations[index];
            host.module(name, source).unwrap();
        }
        assert_eq!(host.submodules("text").count(), 1);
        program("text.open.new text.version", &host);
    }
}

#[test]
fn invalid_names_and_member_collisions_are_rejected_without_mutation() {
    let mut host = host();
    let before = host.clone();
    for name in [
        "",
        "text..open",
        ".text",
        "text.",
        "Text.open",
        "text.Open",
        "text/open",
        "text open",
        " text",
        "text\n",
        "use",
        "commands",
        "prelude.child",
    ] {
        let errors = host.module(name, "").unwrap_err();
        assert!(
            matches!(errors[0].reason, Reason::ModuleName { .. }),
            "{name}"
        );
        assert_eq!(host, before);
    }
    let errors = host
        .module("text", "##\n\n## Collision.\npub open = 1")
        .unwrap_err();
    assert!(matches!(errors[0].reason, Reason::ModuleConflict { .. }));
    assert_eq!(host, before);
    host.module("other", "##\n\n## Collision.\npub open = 1")
        .unwrap();
    let before = host.clone();
    assert!(host.module("other.open.deep", "").is_err());
    assert_eq!(host, before);
}

#[test]
fn nested_type_members_and_api_markers_keep_their_module_identity() {
    let mut host = Declarations::new();
    host.module("caps", "##\n\n## A capability.\npub type Handle<Api>")
        .unwrap();
    host.module("text.open", "##\n\n## A buffer.\npub type Buffer { pub id: Integer }\nimpl Buffer { pub zero: Buffer }\n## Keep a handle.\npub keep: caps.Handle<text.open> -> caps.Handle<text.open>")
        .unwrap();
    for source in [
        "text.open.Buffer.zero",
        "use text.open\nopen.Buffer.zero",
        "use text.open\nf: caps.Handle<open> -> caps.Handle<text.open> = h => open.keep h",
    ] {
        program(source, &host);
    }
    host.module(
        "client.open",
        "##\n\n## A different buffer.\npub type Buffer { pub id: Integer }",
    )
    .unwrap();
    let module =
        parse(lex("b: client.open.Buffer = text.open.Buffer.zero")).unwrap();
    assert!(
        check::check(&module, &host, &[], check::Options::default()).is_err()
    );
}

#[test]
fn invalid_middle_import_does_not_bind_its_final_segment() {
    let mut host = Declarations::new();
    host.module("a", "pub n: Integer\npub type B {}").unwrap();
    for (import, tail) in [("a.n.c", "c"), ("a.B.x", "x"), ("a.nope", "nope")] {
        let source = format!("use {import}\n{tail}");
        let parsed = parse(lex(&source)).unwrap();
        let errors =
            check::check(&parsed, &host, &[], check::Options::default())
                .unwrap_err();
        assert!(
            errors.iter().any(|error| matches!(
                error,
                check::Error::Resolve(error)
                    if error.reason == fipe::resolve::Reason::NotExported
                        && &source[error.span.start..error.span.end] == import
            )),
            "{source}: {errors:?}"
        );
        assert!(
            errors.iter().any(|error| matches!(
                error,
                check::Error::Resolve(error)
                    if error.reason == fipe::resolve::Reason::UnknownName
                        && error.span.start == source.len() - tail.len()
                        && error.span.end == source.len()
            )),
            "final segment leaked: {source}: {errors:?}"
        );
    }
}

#[test]
fn public_imports_preserve_the_original_file_value_and_type() {
    let files: Vec<_> = [
        ("foo", "pub use bar"),
        ("bar", "pub use baz"),
        (
            "baz",
            "pub type Point { pub x: Integer }\npub answer = 7\nprivate = 9",
        ),
        ("facade", "pub use baz.Point baz.answer"),
        ("deep", "pub use foo.bar.baz.Point"),
    ]
    .into_iter()
    .map(|(name, source)| (name.into(), parse(lex(source)).unwrap()))
    .collect();
    for source in [
        "use foo\nfoo.bar.baz.answer",
        "use facade\nuse baz\np: facade.Point = baz.Point { x: 7 }\np.x",
        "use facade.answer\nanswer",
        "use deep\nuse facade\np: deep.Point = facade.Point { x: 7 }\np.x",
    ] {
        let module = parse(lex(source)).unwrap();
        let unit = check::check(
            &module,
            &Declarations::new(),
            &files,
            check::Options::default(),
        )
        .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
        let program = compile::compile(&unit);
        assert!(
            matches!(
                Machine::new(Some(10_000)).run(&program),
                Outcome::Done(Ok(Value::Int(7)))
            ),
            "{source}"
        );
    }
    for source in [
        "use foo\nfoo.bar.baz.private",
        "use facade\nfacade.baz.answer",
    ] {
        let module = parse(lex(source)).unwrap();
        assert!(
            check::check(
                &module,
                &Declarations::new(),
                &files,
                check::Options::default()
            )
            .is_err(),
            "{source}"
        );
    }
}

#[test]
fn public_import_cycles_are_diagnostics() {
    let files = [
        ("a".into(), parse(lex("pub use b")).unwrap()),
        ("b".into(), parse(lex("pub use a")).unwrap()),
    ];
    let module = parse(lex("use a\na.b.a.missing")).unwrap();
    assert!(check::check(
        &module,
        &Declarations::new(),
        &files,
        check::Options::default()
    )
    .is_err());
}

#[test]
fn public_imports_initialize_an_original_module_once() {
    let mut host = Declarations::new();
    host.module("counter", "pub next: Integer -> Integer")
        .unwrap();
    let files: Vec<_> = [
        ("foo", "pub use baz"),
        ("facade", "pub use baz.answer"),
        ("baz", "pub answer = counter.next 0"),
    ]
    .into_iter()
    .map(|(name, source)| (name.into(), parse(lex(source)).unwrap()))
    .collect();
    let module =
        parse(lex("use foo\nuse facade\nfoo.baz.answer + facade.answer"))
            .unwrap();
    let unit = check::check(&module, &host, &files, check::Options::default())
        .unwrap();
    let program = compile::compile(&unit);
    let mut machine = Machine::new(Some(10_000));
    assert!(matches!(
        machine.run(&program),
        Outcome::Request(Request::Call { .. })
    ));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(14)))
    ));
}

#[test]
fn grouped_imports_and_aliases_select_only_the_introduced_bindings() {
    let files: Vec<_> = [
        ("abc", "pub a = 3\npub b = 4\npub c = 9\nsecret = 10\npub type P { pub x: Integer }"),
        ("facade", "use abc as local\npub use local.[a as first, b, P as Q]"),
        ("wrapped", "pub use abc as renamed"),
    ].into_iter().map(|(stem, source)| (stem.into(), parse(lex(source)).unwrap())).collect();
    let host = Declarations::new();
    for source in [
        "use abc.[a,b]\na + b",
        "use abc.[a]\na = 7\na",
        "use abc as data\ndata.a + data.b",
        "use abc as data\nuse data.[a,b]\na + b",
        "use facade.[first as a,b]\na + b",
        "use facade.[Q as Point]\nuse abc\np: Point = abc.P { x: 7 }\np.x",
        "use wrapped\nwrapped.renamed.a + wrapped.renamed.b",
    ] {
        let module = parse(lex(source)).unwrap();
        let unit =
            check::check(&module, &host, &files, check::Options::default())
                .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
        assert!(
            matches!(
                Machine::new(Some(10_000)).run(&compile::compile(&unit)),
                Outcome::Done(Ok(Value::Int(7)))
            ),
            "{source}"
        );
    }
    for source in [
        "use abc.[a,b]\nc",
        "use facade.[Q as Point]\np: Point = abc.P { x: 7 }\np.x",
        "use abc as data\np: data.P = abc.P { x: 7 }\np.x",
        "use facade\nfacade.abc.a",
        "use facade\nfacade.a",
        "use abc.[secret]",
        "use abc.[a,a]",
        "use abc.[P as p]",
        "use abc as Data",
        "use abc.[a as x,b as x]",
    ] {
        let module = parse(lex(source)).unwrap();
        assert!(
            check::check(&module, &host, &files, check::Options::default())
                .is_err(),
            "{source}"
        );
    }
}

#[test]
fn declared_types_expand_grouped_type_aliases_to_the_original_host() {
    let mut host = host();
    host.module("client", "use text.open.[Buffer as TextBuffer]\npub inspect: TextBuffer -> Integer").unwrap();
    program("client.inspect (text.open.Buffer { id: 1 })", &host);
    program("use text.open.[Buffer as TextBuffer,new as create]\nb: TextBuffer = TextBuffer { id: 1 }\ncreate b.id", &host);
}

#[test]
fn host_reexports_preserve_the_original_declaration_and_type() {
    let mut host = host();
    host.module(
        "facade",
        "use text.open as local\npub use local.[new as create,Buffer as View]",
    )
    .unwrap();
    let program = program("use facade.[create,View]\nb: View = text.open.Buffer { id: 7 }\ncreate b.id", &host);
    let Outcome::Request(Request::Call { declaration, .. }) =
        Machine::new(Some(10_000)).run(&program)
    else {
        panic!("expected original host operation")
    };
    let tables = program.tables.borrow();
    assert_eq!(
        tables.namespaces[tables.declarations[declaration].namespace],
        "text.open"
    );
    assert_eq!(tables.declarations[declaration].label, "new");
}

#[test]
fn declared_type_aliases_follow_earlier_import_aliases() {
    let mut host = host();
    host.module("client", "use text.open as local\nuse local.[Buffer as View]\npub inspect: View -> Integer").unwrap();
    program("client.inspect (text.open.Buffer { id: 1 })", &host);
}

#[test]
fn a_private_final_binding_cannot_leak_an_earlier_public_import() {
    let host = Declarations::new();
    let files = [
        ("abc".into(), parse(lex("pub a = 7")).unwrap()),
        ("facade".into(), parse(lex("pub use abc.a\na = 9")).unwrap()),
    ];
    let resolved = fipe::resolve::resolve(&files[1].1, &host, &files).unwrap();
    assert!(!resolved.exports.iter().any(|export| export.name == "a"));
    let constructors = parse(lex("pub type Choice { A, B }\nA = A")).unwrap();
    let resolved = fipe::resolve::resolve(&constructors, &host, &[]).unwrap();
    assert!(resolved.exports.iter().any(|export| export.name == "A"));
    let module = parse(lex("use facade\nfacade.a")).unwrap();
    assert!(
        check::check(&module, &host, &files, check::Options::default())
            .is_err()
    );
    let mut host = Declarations::new();
    host.module("abc", "pub a: Integer").unwrap();
    host.module("facade", "pub use abc.a\na = 9").unwrap();
    assert!(
        check::check(&module, &host, &[], check::Options::default()).is_err()
    );
}

#[test]
fn alias_roots_do_not_load_or_initialize_an_unrelated_module() {
    let files: Vec<_> =
        [("original", "pub n = 7"), ("alias", "counter.bump 0")]
            .into_iter()
            .map(|(name, text)| (name.into(), parse(lex(text)).unwrap()))
            .collect();
    let mut host = Declarations::new();
    host.module("counter", "pub bump: Integer -> Integer")
        .unwrap();
    let module = parse(lex("use original as alias\nuse alias.n\nn")).unwrap();
    let roots = fipe::resolve::imported_modules(&module);
    assert_eq!(
        roots
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["original", "original"]
    );
    let unit = check::check(&module, &host, &files, check::Options::default())
        .unwrap();
    let program = compile::compile(&unit);
    assert!(matches!(
        Machine::new(Some(10_000)).run(&program),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}

#[test]
fn companion_children_reexports_and_declared_types_keep_their_owning_identity()
{
    let files: Vec<_> = [
        (
            "main.feature",
            "pub use self.helper\npub keep: helper.Point -> helper.Point = p => p",
        ),
        (
            "main.feature.helper",
            "pub use self.detail\npub type Point { pub x: Integer }",
        ),
        ("main.feature.helper.detail", "pub x = 7"),
    ]
    .into_iter()
    .map(|(key, text)| (key.into(), fipe::parse::parse_partial(lex(text))))
    .collect();
    let module = parse(lex("use self.feature\np: feature.helper.Point = feature.helper.Point { x: feature.helper.detail.x }\n(feature.keep p).x")).unwrap();
    let unit = check::check_at(
        &module,
        &Declarations::new(),
        &files,
        check::Options::default(),
        Some("main"),
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    let program = compile::compile(&unit);
    assert!(matches!(
        Machine::new(Some(10_000)).run(&program),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}

#[test]
fn explicit_child_and_root_imports_share_one_original_module() {
    let files: Vec<_> = [
        ("main.feature", "pub use shared"),
        ("shared", "pub n = counter.next 0"),
    ]
    .into_iter()
    .map(|(key, text)| (key.into(), parse(lex(text)).unwrap()))
    .collect();
    let mut host = Declarations::new();
    host.module("counter", "pub next: Integer -> Integer")
        .unwrap();
    let module = parse(lex(
        "use self.feature\nuse shared\nfeature.shared.n + shared.n",
    ))
    .unwrap();
    let unit = check::check_at(
        &module,
        &host,
        &files,
        check::Options::default(),
        Some("main"),
    )
    .unwrap();
    let program = compile::compile(&unit);
    let mut machine = Machine::new(Some(10_000));
    assert!(matches!(
        machine.run(&program),
        Outcome::Request(Request::Call { .. })
    ));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(14)))
    ));
}

#[test]
fn explicit_child_lookup_never_retargets_a_bare_root_or_host() {
    let mut host = Declarations::new();
    host.module("helper", "pub n = 3").unwrap();
    host.module("self.helper", "pub n = 100").unwrap();
    let files = vec![
        ("main.helper".into(), parse(lex("pub n = 7")).unwrap()),
        ("other".into(), parse(lex("pub n = 9")).unwrap()),
    ];
    let module = parse(lex(
        "use helper as root\nuse self.helper as child\nroot.n + child.n",
    ))
    .unwrap();
    let unit = check::check_at(
        &module,
        &host,
        &files,
        check::Options::default(),
        Some("main"),
    )
    .unwrap();
    assert!(matches!(
        Machine::new(Some(10_000)).run(&compile::compile(&unit)),
        Outcome::Done(Ok(Value::Int(10)))
    ));
    let missing = parse(lex("use self.other")).unwrap();
    assert!(check::check_at(
        &missing,
        &host,
        &files,
        check::Options::default(),
        Some("main")
    )
    .is_err());
    let no_home = parse(lex("use self.helper")).unwrap();
    assert!(
        check::check(&no_home, &host, &files, check::Options::default())
            .is_err()
    );
}

#[test]
fn import_discovery_uses_actual_pattern_bindings_and_final_private_owner_scope()
{
    let declarations = Declarations::new();
    let files = [("original".into(), parse(lex("pub n = 7")).unwrap())];
    let prior =
        parse(lex("use original as alias\n(private, other) = (1, 2)\n"))
            .unwrap();
    let (resolved, errors) = fipe::resolve::resolve_partial_at(
        &prior,
        &declarations,
        &files,
        Some("owner"),
    );
    assert!(errors.is_empty(), "{errors:?}");
    let fragment = parse(lex("use alias.n\nuse private.n\n")).unwrap();
    let roots = fipe::resolve::imported_modules_after(&fragment, &resolved);
    assert_eq!(
        roots
            .iter()
            .map(|(root, _)| root.as_str())
            .collect::<Vec<_>>(),
        ["original"]
    );
    for pattern in [
        "(alias)",
        "(alias, other)",
        "[alias]",
        "Box { alias }",
        "Box { field: alias }",
        "Some alias",
        "Ok alias",
    ] {
        let source =
            format!("use original as alias\n{pattern} = value\nuse alias.n\n");
        let module = parse(lex(&source))
            .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
        let roots = fipe::resolve::imported_modules(&module);
        assert_eq!(
            roots
                .iter()
                .map(|(root, _)| root.as_str())
                .collect::<Vec<_>>(),
            ["original"],
            "{source}"
        );
    }
}

#[test]
fn patterned_file_exports_keep_leaf_sites_and_original_values() {
    let host = Declarations::new();
    for (source, names, expression, expected) in [
        ("pub (a) = 7", vec!["a"], "a", 7),
        ("pub Just a = Just 7", vec!["a"], "a", 7),
        ("pub Just (a, b) = Just (3, 4)", vec!["a", "b"], "a + b", 7),
        ("pub [:a]: Maybe<I64> = Just 7", vec!["a"], "a", 7),
        ("type Single { pub value: I64 }\npub Single a = Single 7", vec!["a"], "a", 7),
        ("pub (a, (b, _)) = (3, (4, 99))", vec!["a", "b"], "a + b", 7),
        ("pub [a, b] = [3, 4]", vec!["a", "b"], "a + b", 7),
        ("type Box { pub value: I64 }\npub (a, _) = (Box 7, 0)", vec!["a"], "a.value", 7),
        ("pub (a, _) = ((x => x + 1), 0)", vec!["a"], "a 6", 7),
        ("(seed, _) = (7, 0)\npub f = n (x = seed) => n + x", vec!["f"], "f 0", 7),
        ("type Pair { pub x: I64, pub y: I64 }\npub Pair { x: a, y: b } = Pair 3 4", vec!["a", "b"], "a + b", 7),
        ("type Pair { pub a: I64, pub b: I64 }\npub Pair { a, b } = Pair 3 4", vec!["a", "b"], "a + b", 7),
    ] {
        let files = vec![
            ("data".into(), parse(lex(source)).unwrap()),
            ("facade".into(), parse(lex(&format!("pub use data.[{}]", names.join(",")))).unwrap()),
        ];
        let resolved = fipe::resolve::resolve(&files[0].1, &host, &files).unwrap();
        assert_eq!(resolved.exports.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), names, "{source}");
        for export in &resolved.exports {
            assert_eq!(&source[export.span.start..export.span.end], export.name);
        }
        for entry in [format!("use data.[{}]\n{expression}", names.join(",")), format!("use facade.[{}]\n{expression}", names.join(","))] {
            let module = parse(lex(&entry)).unwrap();
            let unit = check::check(&module, &host, &files, check::Options::default()).unwrap_or_else(|errors| panic!("{source}: {entry}: {errors:?}"));
            assert!(matches!(Machine::new(Some(10_000)).run(&compile::compile(&unit)), Outcome::Done(Ok(Value::Int(value))) if value == expected), "{source}: {entry}");
        }
    }
}

#[test]
fn patterned_final_bindings_replace_visibility_in_source_order() {
    let host = Declarations::new();
    for binding in [
        "(a) = 9",
        "Just a = Just 9",
        "[:a]: Maybe<I64> = Just 9",
        "(a, _) = (9, 0)",
        "[a] = [9]",
        "Pair { value: a } = Pair 9",
        "Named { a } = Named 9",
    ] {
        for introduction in ["pub use base.a", "pub a = 7"] {
            let source = format!("type Pair {{ pub value: I64 }}\ntype Named {{ pub a: I64 }}\n{introduction}\n{binding}");
            let files = [
                ("base".into(), parse(lex("pub a = 7")).unwrap()),
                ("facade".into(), parse(lex(&source)).unwrap()),
            ];
            let resolved =
                fipe::resolve::resolve(&files[1].1, &host, &files).unwrap();
            assert!(
                !resolved.exports.iter().any(|e| e.name == "a"),
                "{source}"
            );
            let module = parse(lex("use facade.[a]\na")).unwrap();
            assert!(
                check::check(&module, &host, &files, check::Options::default())
                    .is_err(),
                "{source}"
            );
        }
    }
    let files = [(
        "data".into(),
        parse(lex("pub a = 1\n(a, _) = (2, 0)\npub (a) = 7")).unwrap(),
    )];
    let module = parse(lex("use data.[a]\na")).unwrap();
    let unit = check::check(&module, &host, &files, check::Options::default())
        .unwrap();
    assert!(matches!(
        Machine::new(Some(10_000)).run(&compile::compile(&unit)),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}

#[test]
fn patterned_reexports_initialize_the_original_module_once() {
    let mut host = Declarations::new();
    host.module("counter", "pub next: Integer -> Integer")
        .unwrap();
    let files: Vec<_> = [
        ("data", "pub (answer, _) = (counter.next 0, 99)"),
        ("facade", "pub use data.answer"),
    ]
    .into_iter()
    .map(|(name, source)| (name.into(), parse(lex(source)).unwrap()))
    .collect();
    let module =
        parse(lex("use data\nuse facade\ndata.answer + facade.answer"))
            .unwrap();
    let unit = check::check(&module, &host, &files, check::Options::default())
        .unwrap();
    let program = compile::compile(&unit);
    let mut machine = Machine::new(Some(10_000));
    assert!(matches!(
        machine.run(&program),
        Outcome::Request(Request::Call { .. })
    ));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(14)))
    ));
}
