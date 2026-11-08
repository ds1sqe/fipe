use fipe::{
    check, compile,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    lex::lex,
    library::{prepare, Error, Limits, Source},
    parse::parse,
    value::Value,
    vm::Machine,
};

const LIMITS: Limits = Limits {
    modules: 16,
    source_bytes: 65_536,
};

const fn source<'a>(
    name: &'a str,
    text: &'a str,
    dependencies: &'a [&'a str],
) -> Source<'a> {
    Source {
        name,
        text,
        dependencies,
    }
}

#[test]
fn supplied_children_aliases_and_reexports_keep_nominal_identity() {
    let sources = [
        source("supplied", "pub use self.child as renamed\npub use renamed.Point", &["supplied.child"]),
        source("supplied.child", "pub type Point { pub x: Integer }\npub answer: Point -> Integer = p => p.x", &[]),
    ];
    let host = Declarations::new();
    let files = prepare(&sources, &["supplied"], &host, LIMITS).unwrap();
    assert_eq!(
        files
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["supplied.child", "supplied"]
    );
    let entry = parse(lex("use supplied as data\np: data.Point = data.renamed.Point { x: 7 }\ndata.renamed.answer p")).unwrap();
    let unit =
        check::check(&entry, &host, &files, check::Options::default()).unwrap();
    assert!(matches!(
        Machine::new(Some(10_000)).run(&compile::compile(&unit)),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}

#[test]
fn dotted_roots_keep_their_owning_file_namespace() {
    let sources = [
        source(
            "app.feature",
            "pub use self.child\npub answer = child.answer",
            &["app.feature.child"],
        ),
        source(
            "app.feature.child",
            "pub answer: Integer -> Integer = n => n",
            &[],
        ),
    ];
    let host = Declarations::new();
    let files = prepare(&sources, &["app.feature"], &host, LIMITS).unwrap();
    let entry = parse(lex("use self.feature\nfeature.answer 7")).unwrap();
    let unit = check::check_at(
        &entry,
        &host,
        &files,
        check::Options::default(),
        Some("app"),
    )
    .unwrap();
    assert!(matches!(
        Machine::new(Some(10_000)).run(&compile::compile(&unit)),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}

#[test]
fn checking_does_not_initialize_and_aliases_initialize_once_on_execution() {
    let sources = [
        source("foo", "pub use baz", &["baz"]),
        source("facade", "pub use baz.answer", &["baz"]),
        source("baz", "pub answer = counter.next 0", &[]),
    ];
    let mut host = Declarations::new();
    host.module("counter", "pub next: Integer -> Integer")
        .unwrap();
    let files = prepare(&sources, &["foo", "facade"], &host, LIMITS).unwrap();
    let entry =
        parse(lex("use foo\nuse facade\nfoo.baz.answer + facade.answer"))
            .unwrap();
    let unit =
        check::check(&entry, &host, &files, check::Options::default()).unwrap();
    let program = compile::compile(&unit);
    let mut machine = Machine::new(Some(10_000));
    assert!(
        matches!(machine.run(&program), Outcome::Request(Request::Call { ref arguments, .. }) if arguments == &[Value::Int(0)])
    );
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(14)))
    ));
}

#[test]
fn omitted_bodies_and_dependencies_are_not_loaded_or_checked() {
    let sources = [
        source("supplied", "pub answer = 7", &[]),
        source("codec", "(", &["absent"]),
    ];
    let files =
        prepare(&sources, &["supplied"], &Declarations::new(), LIMITS).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].0, "supplied");
}

#[test]
fn invalid_and_duplicate_identities_are_globally_rejected() {
    let host = Declarations::new();
    for name in [
        "",
        "Bad",
        "a.Bad",
        "a..b",
        " a",
        "a ",
        "a/b",
        "prelude",
        "commands.child",
        "self",
        "self.child",
    ] {
        assert_eq!(
            prepare(&[source(name, "", &[])], &[], &host, LIMITS).unwrap_err(),
            Error::InvalidName(name.into())
        );
    }
    assert_eq!(
        prepare(
            &[source("a", "", &[]), source("a", "", &[])],
            &[],
            &host,
            LIMITS
        )
        .unwrap_err(),
        Error::Duplicate("a".into())
    );
}

#[test]
fn missing_roots_and_descriptor_dependencies_are_distinct_from_omission() {
    let host = Declarations::new();
    assert_eq!(
        prepare(&[], &["absent"], &host, LIMITS).unwrap_err(),
        Error::Missing("absent".into())
    );
    let sources = [source("a", "pub x = 1", &["absent"])];
    assert_eq!(
        prepare(&sources, &["a"], &host, LIMITS).unwrap_err(),
        Error::Missing("absent".into())
    );
}

#[test]
fn cycles_refuse_without_recursive_graph_traversal() {
    let host = Declarations::new();
    for sources in [
        vec![source("a", "use a", &["a"])],
        vec![source("a", "use b", &["b"]), source("b", "use a", &["a"])],
    ] {
        assert!(matches!(
            prepare(&sources, &["a"], &host, LIMITS),
            Err(Error::Cycle(_))
        ));
    }
}

#[test]
fn exact_unique_module_and_utf8_byte_limits_are_inclusive() {
    let text = "pub answer = \"é\"";
    let sources = [source("a", text, &[])];
    let host = Declarations::new();
    let limits = Limits {
        modules: 1,
        source_bytes: text.len(),
    };
    assert_eq!(
        prepare(&sources, &["a", "a"], &host, limits).unwrap().len(),
        1
    );
    assert_eq!(
        prepare(
            &sources,
            &["a"],
            &host,
            Limits {
                modules: 0,
                ..limits
            }
        )
        .unwrap_err(),
        Error::ModuleLimit
    );
    assert_eq!(
        prepare(
            &sources,
            &["a"],
            &host,
            Limits {
                source_bytes: text.len() - 1,
                ..limits
            }
        )
        .unwrap_err(),
        Error::SourceByteLimit
    );
    assert!(prepare(
        &sources,
        &[],
        &host,
        Limits {
            modules: 0,
            source_bytes: 0
        }
    )
    .unwrap()
    .is_empty());
}

#[test]
fn source_import_and_descriptor_mismatch_refuses() {
    let host = Declarations::new();
    for (text, dependencies) in [
        ("use b\npub x = b.x", &[][..]),
        ("pub x = 1", &["b"][..]),
        ("use b\npub x = b.x", &["b", "b"][..]),
    ] {
        let sources = [
            source("a", text, dependencies),
            source("b", "pub x = 1", &[]),
        ];
        assert!(matches!(
            prepare(&sources, &["a"], &host, LIMITS),
            Err(Error::Dependencies { .. })
        ));
    }
    assert_eq!(
        prepare(
            &[source("a", "use missing\npub x = 1", &[])],
            &["a"],
            &host,
            LIMITS
        )
        .unwrap_err(),
        Error::Missing("missing".into())
    );
}

#[test]
fn host_imports_are_not_source_dependencies_or_replacement_targets() {
    let mut host = Declarations::new();
    host.module("counter", "pub next: Integer -> Integer")
        .unwrap();
    let before = host.clone();
    let sources = [source("a", "use counter\npub next = counter.next", &[])];
    assert_eq!(prepare(&sources, &["a"], &host, LIMITS).unwrap().len(), 1);
    assert_eq!(
        prepare(
            &[source("counter", "pub next = 1", &[])],
            &["counter"],
            &host,
            LIMITS
        )
        .unwrap_err(),
        Error::Collision("counter".into())
    );
    assert_eq!(
        prepare(
            &[source("a", "use counter", &["counter"])],
            &["a"],
            &host,
            LIMITS
        )
        .unwrap_err(),
        Error::Missing("counter".into())
    );
    let sources = [
        source("a", "use counter\npub next = counter.next", &[]),
        source("counter", "(", &[]),
    ];
    assert_eq!(prepare(&sources, &["a"], &host, LIMITS).unwrap().len(), 1);
    assert_eq!(host, before);
}

#[test]
fn malformed_type_invalid_duplicate_and_main_sources_refuse_before_execution() {
    let host = Declarations::new();
    let malformed =
        prepare(&[source("a", "(", &[])], &["a"], &host, LIMITS).unwrap_err();
    assert!(
        matches!(malformed, Error::Syntax { ref name, ref errors } if name == "a" && !errors.is_empty())
    );
    for text in [
        "pub answer: Integer = \"wrong\"",
        "pub answer = 7\nanswer",
        "pub type A {}\npub type A {}",
    ] {
        assert!(matches!(
            prepare(&[source("a", text, &[])], &["a"], &host, LIMITS),
            Err(Error::Check { .. })
        ));
    }
}

#[test]
fn source_import_shadowing_preserves_existing_language_semantics() {
    let host = Declarations::new();
    let sources = [
        source("a", "pub child = 1\npub use self.child", &["a.child"]),
        source("a.child", "pub x = 7", &[]),
    ];
    let files = prepare(&sources, &["a"], &host, LIMITS).unwrap();
    let entry = parse(lex("use a\na.child")).unwrap();
    let unit =
        check::check(&entry, &host, &files, check::Options::default()).unwrap();
    assert!(matches!(
        Machine::new(Some(10_000)).run(&compile::compile(&unit)),
        Outcome::Done(Ok(Value::Int(1)))
    ));
}

#[test]
fn diamond_dependencies_are_unique_and_alias_roots_use_original_identity() {
    let sources = [
        source(
            "a",
            "use b as renamed\nuse renamed.x\nuse c\npub answer = x + c.x",
            &["b", "c"],
        ),
        source("b", "pub use d.x", &["d"]),
        source("c", "pub use d.x", &["d"]),
        source("d", "pub x = 7", &[]),
    ];
    let files = prepare(
        &sources,
        &["a"],
        &Declarations::new(),
        Limits {
            modules: 4,
            ..LIMITS
        },
    )
    .unwrap();
    assert_eq!(files.len(), 4);
    assert_eq!(files.iter().filter(|(name, _)| name == "d").count(), 1);
}
