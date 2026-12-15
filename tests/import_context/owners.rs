//! Binding rows available to a source owner and its facades.

use super::*;

#[test]
fn home_string_and_unimported_spelling_do_not_grant_rows() {
    let input = fixture();
    for source in ["use path", "path.value", "p: path.Path = 0"] {
        let module = parse(lex(source)).unwrap();
        assert!(
            check::check_prepared_at(
                &module,
                &input,
                check::Options::default(),
                Some("std.env")
            )
            .is_err(),
            "{source}"
        );
    }
    let fragment =
        parse(lex("use path.value as selected\npath.value")).unwrap();
    assert!(check::check_context_prepared(
        Context::File {
            stem: "std.env",
            fragment: &fragment
        },
        &input,
        &[],
        check::Options::default()
    )
    .is_ok());
    let mut sources = SMALL.to_vec();
    sources[2].text = "pub value = path.value";
    sources[2].dependencies = &[];
    assert!(matches!(
        prepared(&sources, &[ROW]),
        Err(Error::Check { .. })
    ));
}

#[test]
fn row_cannot_leak_to_other_owner() {
    let sources = [
        Source {
            name: "owner",
            text: "use leaf\npub value = leaf.value",
            dependencies: &["target"],
        },
        Source {
            name: "outsider",
            text: "use leaf\npub value = leaf.value",
            dependencies: &["target"],
        },
        Source {
            name: "target",
            text: "pub value = 7",
            dependencies: &[],
        },
    ];
    let row = Binding {
        owner: "owner",
        local: "leaf",
        target: "target",
    };
    assert!(library::prepare_bound(
        &sources,
        &["owner", "outsider"],
        &Declarations::new(),
        LIMITS,
        &[row]
    )
    .is_err());
    let input = library::prepare_bound(
        &sources,
        &["owner"],
        &Declarations::new(),
        LIMITS,
        &[row],
    )
    .unwrap();
    assert_eq!(run(&input, "use owner\nowner.value"), Value::Int(7));
}

#[test]
fn nonowner_facade_carries_context_to_bound_owner() {
    let sources = [
        Source {
            name: "std",
            text: "pub use self.env",
            dependencies: &["std.env"],
        },
        Source {
            name: "std.env",
            text: "use path\npub value = path.value + 1",
            dependencies: &["target"],
        },
        Source {
            name: "target",
            text: "pub value = counter.next 7",
            dependencies: &[],
        },
    ];
    let mut declarations = Declarations::new();
    declarations
        .module("counter", "pub next: Integer -> Integer")
        .unwrap();
    let bound = library::prepare_bound(
        &sources,
        &["std"],
        &declarations,
        LIMITS,
        &[Binding {
            owner: "std.env",
            local: "path",
            target: "target",
        }],
    )
    .unwrap();
    let mut raw_sources = sources;
    raw_sources[1].text = "use target as path\npub value = path.value + 1";
    let raw = library::prepare_bound(
        &raw_sources,
        &["std"],
        &declarations,
        LIMITS,
        &[],
    )
    .unwrap();
    assert_eq!(
        bound.dependencies("std").unwrap().collect::<Vec<_>>(),
        raw.dependencies("std").unwrap().collect::<Vec<_>>()
    );
    for input in [&bound, &raw] {
        let module = parse(lex("use std\nstd.env.value")).unwrap();
        let unit = check::check_prepared_at(
            &module,
            input,
            check::Options::default(),
            None,
        )
        .unwrap();
        let program = check::program(&unit);
        let mut machine = Machine::new(Some(1_000_000));
        assert!(
            matches!(machine.run(&program), Outcome::Request(fipe::embed::Request::Call { arguments, .. }) if arguments == [Value::Int(7)])
        );
        assert_eq!(
            machine
                .reply(&program, fipe::embed::Reply::Value(Ok(Value::Int(7)))),
            Outcome::Done(Ok(Value::Int(8)))
        );
    }
    let fragment = parse(lex("use self.env\nenv.not_exported")).unwrap();
    let diagnostics = |input: &Prepared| match check::check_context_prepared(
        Context::File {
            stem: "std",
            fragment: &fragment,
        },
        input,
        &[],
        check::Options::default(),
    ) {
        Err(error) => format!("{error:?}"),
        Ok(_) => panic!("missing member must be refused"),
    };
    assert_eq!(diagnostics(&bound), diagnostics(&raw));
}

#[test]
fn owner_prefixes_never_grant_another_modules_row() {
    let sources = [
        Source {
            name: "owner",
            text: "pub value = 1",
            dependencies: &[],
        },
        Source {
            name: "owner.child",
            text: "pub value = 2",
            dependencies: &[],
        },
        Source {
            name: "ownership",
            text: "pub value = 3",
            dependencies: &[],
        },
        Source {
            name: "own",
            text: "pub value = 4",
            dependencies: &[],
        },
        Source {
            name: "target",
            text: "pub value = 7",
            dependencies: &[],
        },
    ];
    let roots = ["owner", "owner.child", "ownership", "own", "target"];
    let declarations = Declarations::new();
    let raw =
        library::prepare_bound(&sources, &roots, &declarations, LIMITS, &[])
            .unwrap();
    let bound = library::prepare_bound(
        &sources,
        &roots,
        &declarations,
        LIMITS,
        &[Binding {
            owner: "owner",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap();
    let fragment = parse(lex("use leaf\nleaf.value")).unwrap();
    let check = |input: &Prepared, stem| {
        check::check_context_prepared(
            Context::File {
                stem,
                fragment: &fragment,
            },
            input,
            &[],
            check::Options::default(),
        )
    };
    assert!(check(&bound, "owner").is_ok());
    for stem in ["owner.child", "ownership", "own"] {
        let raw_error =
            check(&raw, stem).expect_err("raw fragment has no leaf");
        let bound_error =
            check(&bound, stem).expect_err("another owner cannot grant leaf");
        assert_eq!(bound_error, raw_error, "{stem}");
        let mut attempted = sources;
        attempted[roots.iter().position(|name| *name == stem).unwrap()].text =
            "use leaf\npub value = leaf.value";
        assert_eq!(
            library::prepare_bound(
                &attempted,
                &roots,
                &declarations,
                LIMITS,
                &[]
            )
            .map(|_| ()),
            library::prepare_bound(
                &attempted,
                &roots,
                &declarations,
                LIMITS,
                &[Binding {
                    owner: "owner",
                    local: "leaf",
                    target: "target"
                }]
            )
            .map(|_| ())
        );
    }
}

#[test]
fn unselected_owner_rows_are_not_retained() {
    let input = library::prepare_bound(
        &[
            Source {
                name: "o",
                text: "pub value = 1",
                dependencies: &[],
            },
            Source {
                name: "ghost",
                text: "not valid source !!!",
                dependencies: &[],
            },
            Source {
                name: "t",
                text: "pub value = 2",
                dependencies: &[],
            },
        ],
        &["o"],
        &Declarations::new(),
        LIMITS,
        &[Binding {
            owner: "ghost",
            local: "leaf",
            target: "t",
        }],
    )
    .unwrap();
    assert_eq!(input.bindings().count(), 0);
    assert_eq!(
        input.sources().map(|(name, _)| name).collect::<Vec<_>>(),
        ["o"]
    );
}
