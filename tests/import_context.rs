//! Prepared source routing through the original legacy checker and Session.
use fipe::{
    check::{self, Context},
    compile,
    decl::Declarations,
    embed::Outcome,
    lex::lex,
    library::{self, Binding, BindingError, Error, Limits, Prepared, Source},
    parse::parse,
    resolve::{self, Origin, Reason, Target},
    session::Session,
    value::Value,
    vm::{Fault, Machine},
};

const LIMITS: Limits = Limits {
    modules: 16,
    source_bytes: 200_000,
};
const ROW: Binding<'_> = Binding {
    owner: "std.env",
    local: "path",
    target: "std.path",
};
const SMALL: &[Source<'_>] = &[
    Source { name: "std", text: "pub use self.path\npub use self.env", dependencies: &["std.path", "std.env"] },
    Source { name: "std.path", text: "pub type Path { pub text: String }\npub value = 9", dependencies: &[] },
    Source { name: "std.env", text: "use path\npub cwd: () -> path.Path = _ => path.Path \"workspace/data\"", dependencies: &["std.path"] },
];

fn prepared(
    sources: &[Source<'_>],
    rows: &[Binding<'_>],
) -> Result<Prepared, Error> {
    library::prepare_bound(
        sources,
        &["std"],
        &Declarations::new(),
        LIMITS,
        rows,
    )
}
fn fixture() -> Prepared {
    prepared(SMALL, &[ROW]).unwrap()
}
fn run(input: &Prepared, source: &str) -> Value {
    let module = parse(lex(source)).unwrap();
    let unit = check::check_prepared_at(
        &module,
        input,
        check::Options::default(),
        None,
    )
    .unwrap();
    match Machine::new(Some(1_000_000)).run(&compile::compile(&unit)) {
        Outcome::Done(Ok(value)) => value,
        other => panic!("{other:?}"),
    }
}
fn line(session: &mut Session, source: &str) -> fipe::session::Report {
    match session.line(source) {
        Outcome::Done(report) => {
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            report
        }
        Outcome::Request(request) => {
            panic!("unexpected source request {request:?}")
        }
    }
}

#[test]
fn repeated_row_imports_keep_the_following_raw_import_aligned() {
    let sources = [
        Source {
            name: "o",
            text: "use leaf.value as a\nuse leaf.T as C\nuse raw.zero\npub get = (C a).n + zero",
            dependencies: &["t", "raw"],
        },
        Source {
            name: "t",
            text: "pub value = 76\npub type T { pub n: Integer }",
            dependencies: &[],
        },
        Source {
            name: "raw",
            text: "pub zero = 0",
            dependencies: &[],
        },
    ];
    let input = library::prepare_bound(
        &sources,
        &["o"],
        &Declarations::new(),
        LIMITS,
        &[Binding {
            owner: "o",
            local: "leaf",
            target: "t",
        }],
    )
    .unwrap();
    assert_eq!(run(&input, "use o.get\nget"), Value::Int(76));
}

#[test]
fn original_path_identity_in_script_session_alias_and_private_fragment() {
    let mut sources = SMALL.to_vec();
    sources[1] = library::path::PATH;
    let input = prepared(&sources, &[ROW]).unwrap();
    let main = "use std.[env, path]\np: path.Path = env.cwd ()\npath.text p";
    assert_eq!(run(&input, main), Value::text("workspace/data"));
    let mut session = Session::with_prepared(input.clone());
    let mut machine = Machine::new(Some(1_000_000));
    for source in [
        "use std.[env, path]",
        "p: path.Path = env.cwd ()",
        "path.text p",
    ] {
        let report = line(&mut session, source);
        if let Some(unit) = report.unit {
            let result = machine.run(&compile::compile(&unit));
            if source == "path.text p" {
                assert_eq!(
                    result,
                    Outcome::Done(Ok(Value::text("workspace/data")))
                );
            }
        }
    }
    let fragment = parse(lex("use path as p\np.text (cwd ())")).unwrap();
    let checked = check::check_context_prepared(
        Context::File {
            stem: "std.env",
            fragment: &fragment,
        },
        &input,
        &[],
        check::Options::default(),
    )
    .unwrap();
    assert_eq!(
        Machine::new(Some(1_000_000)).run(&compile::compile(&checked.unit)),
        Outcome::Done(Ok(Value::text("workspace/data")))
    );
    let (resolved, errors) =
        resolve::resolve_prepared_file(&input, "std.env").unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(resolved.imports[0].root, Origin::File("std.path".into()));
    assert!(resolved
        .references
        .iter()
        .any(|reference| reference.span.start == 4
            && reference.target
                == Target::Module(Origin::File("std.path".into()))));
    assert_eq!(
        input
            .sources()
            .find(|(name, _)| *name == "std.path")
            .unwrap()
            .1,
        library::path::PATH.text
    );
    assert_eq!(
        input.dependencies("std.env").unwrap().collect::<Vec<_>>(),
        ["std.path"]
    );
}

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
fn removed_row_false_edges_cycles_and_missing_targets_refuse() {
    assert_eq!(
        prepared(SMALL, &[]).unwrap_err(),
        Error::Missing("path".into())
    );
    let mut sources = SMALL.to_vec();
    sources[2].dependencies = &[];
    assert!(
        matches!(prepared(&sources, &[ROW]), Err(Error::Dependencies { name, actual, .. }) if name == "std.env" && actual == ["std.path"])
    );
    let mut sources = SMALL.to_vec();
    sources[2].dependencies = &["std"];
    assert_eq!(
        prepared(&sources, &[ROW]).unwrap_err(),
        Error::Cycle("std".into())
    );
    for row in [
        Binding {
            target: "std.path.extra",
            ..ROW
        },
        Binding {
            owner: "missing",
            ..ROW
        },
    ] {
        assert!(matches!(
            prepared(SMALL, &[row]),
            Err(Error::Binding {
                reason: BindingError::MissingTarget
                    | BindingError::MissingOwner,
                ..
            })
        ));
    }
    assert!(matches!(
        prepared(SMALL, &[ROW, ROW]),
        Err(Error::Binding {
            reason: BindingError::Duplicate,
            ..
        })
    ));
}

#[test]
fn validation_precedence_collision_and_inclusive_row_byte_limit() {
    let bytes: usize = SMALL.iter().map(|s| s.text.len()).sum::<usize>()
        + ROW.owner.len()
        + ROW.local.len()
        + ROW.target.len();
    for (limit, success) in
        [(bytes - 1, false), (bytes, true), (bytes + 1, true)]
    {
        let result = library::prepare_bound(
            SMALL,
            &["std"],
            &Declarations::new(),
            Limits {
                source_bytes: limit,
                ..LIMITS
            },
            &[ROW],
        );
        assert_eq!(result.is_ok(), success, "{result:?}");
        if !success {
            assert_eq!(result.unwrap_err(), Error::SourceByteLimit);
        }
    }
    let mut declarations = Declarations::new();
    declarations.module("path", "pub value: Integer").unwrap();
    assert!(matches!(
        library::prepare_bound(
            SMALL,
            &["std.env"],
            &declarations,
            Limits {
                modules: 0,
                source_bytes: 0
            },
            &[ROW]
        ),
        Err(Error::Binding {
            reason: BindingError::Collision,
            ..
        })
    ));
    for local in ["self", "prelude", "commands", "p.q", "Path", "", "path "] {
        assert!(
            matches!(
                prepared(SMALL, &[Binding { local, ..ROW }]),
                Err(Error::Binding {
                    reason: BindingError::InvalidName,
                    ..
                })
            ),
            "{local}"
        );
    }
    let mut sources = SMALL.to_vec();
    sources.push(Source {
        name: "std",
        ..SMALL[0]
    });
    assert_eq!(
        prepared(&sources, &[ROW, ROW]).unwrap_err(),
        Error::Duplicate("std".into())
    );
}

#[test]
fn aliases_and_nonmodules_shadow_rows_and_self_keeps_its_owner() {
    let mut sources = SMALL.to_vec();
    sources.push(Source {
        name: "other",
        text: "pub value = 42",
        dependencies: &[],
    });
    sources[2] = Source {
        text: "use other as path\npub value = path.value",
        dependencies: &["other"],
        ..SMALL[2]
    };
    assert_eq!(
        run(
            &prepared(&sources, &[ROW]).unwrap(),
            "use std.env\nenv.value"
        ),
        Value::Int(42)
    );
    sources[2] = Source {
        text: "path = 0\nuse path.value\npub value = 42",
        dependencies: &[],
        ..SMALL[2]
    };
    assert!(
        matches!(prepared(&sources, &[ROW]), Err(Error::Check { errors, .. }) if errors.iter().any(|error| matches!(error, check::Error::FileResolve { error, .. } if error.reason == Reason::UnknownModule)))
    );
    sources[2] = Source {
        text: "use self.path\npub value = path.value",
        dependencies: &["std.env.path"],
        ..SMALL[2]
    };
    sources.push(Source {
        name: "std.env.path",
        text: "pub value = 63",
        dependencies: &[],
    });
    assert_eq!(
        run(
            &prepared(&sources, &[ROW]).unwrap(),
            "use std.env\nenv.value"
        ),
        Value::Int(63)
    );
}

#[test]
fn raw_private_and_aliased_facades_do_not_gain_the_binding() {
    let mut sources = SMALL.to_vec();
    sources[0].text = "use self.path\npub use self.env";
    let input = prepared(&sources, &[ROW]).unwrap();
    assert_eq!(
        run(&input, "use std.env\n(env.cwd ()).text"),
        Value::text("workspace/data")
    );
    let main = parse(lex("use std.path")).unwrap();
    assert!(check::check_prepared_at(
        &main,
        &input,
        check::Options::default(),
        None
    )
    .is_err());
    sources.push(Source {
        name: "other",
        text: "pub value = 84",
        dependencies: &[],
    });
    sources[0] = Source {
        text: "pub use other as path\npub use self.env",
        dependencies: &["other", "std.env"],
        ..SMALL[0]
    };
    let input = prepared(&sources, &[ROW]).unwrap();
    assert_eq!(run(&input, "use std.path\npath.value"), Value::Int(84));
}

#[test]
fn withdrawn_failed_query_and_replaced_sessions_keep_coherent_contexts() {
    let first = fixture();
    let mut session = Session::with_prepared(first);
    line(&mut session, "use std.env");
    let Outcome::Done(failed) = session.line("bad = missing") else {
        panic!("unexpected request");
    };
    assert!(!failed.diagnostics.is_empty());
    let accepted = line(&mut session, "gone = env.cwd ()").accepted.unwrap();
    assert!(session.withdraw(accepted).is_some());
    line(&mut session, "kept = env.cwd ()");
    let mut clone = session.clone();
    match clone.query("env.cwd ()") {
        Outcome::Done(report) => {
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        }
        Outcome::Request(_) => panic!("unexpected request"),
    }
    let mut sources = SMALL.to_vec();
    sources[2].text = "use path\npub cwd: () -> Integer = _ => 18";
    let mut replacement =
        Session::with_prepared(prepared(&sources, &[ROW]).unwrap());
    line(&mut replacement, "use std.env\nx: Integer = env.cwd ()");
    line(&mut session, "use std.path\nold: path.Path = kept");
}

#[test]
fn withdrawing_a_faulted_shadow_restores_the_shared_owner_value() {
    use fipe::{
        ast::Entry,
        embed::{Reply, Request},
    };

    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub fail: Integer -> Integer")
        .unwrap();
    let prepared = library::prepare_bound(
        &[Source {
            name: "owner",
            text: "## Owner module\n\n## Owner value\npub value = 7",
            dependencies: &[],
        }],
        &["owner"],
        &declarations,
        LIMITS,
        &[],
    )
    .unwrap();
    let reference = Session::with_prepared(prepared.clone());
    let mut session = Session::with_prepared(prepared);
    let mut machine = Machine::new(Some(100_000));
    let imports = "use owner\nuse owner.value as x";
    let initial = line(&mut session, imports);
    assert_eq!(
        machine.run(&compile::compile(initial.unit.as_ref().unwrap())),
        Outcome::Done(Ok(Value::Unit))
    );
    let globals: Vec<_> =
        machine.globals().map(|(i, v)| (i, v.clone())).collect();
    let shadow = line(&mut session, "x = owner.value\nhost.fail x");
    let program = compile::compile(shadow.unit.as_ref().unwrap());
    let Outcome::Request(Request::Call { arguments, .. }) =
        machine.run(&program)
    else {
        panic!("expected host.fail to receive the shadowing value");
    };
    assert_eq!(arguments, [Value::Int(7)]);
    let Outcome::Done(Err(fault)) =
        machine.reply(&program, Reply::Value(Err("shadow fault".into())))
    else {
        panic!("expected host.fail to fault the accepted line");
    };
    assert_eq!(
        fault.reason,
        fipe::value::Reason::Host("shadow fault".into())
    );
    machine.withdraw(&session.withdraw(shadow.accepted.unwrap()).unwrap());
    assert!(session.lines().eq([imports]));
    assert!(machine.globals().eq(globals.iter().map(|(i, v)| (*i, v))));

    let Outcome::Done(query) = session.query("x") else {
        panic!("unexpected source request");
    };
    assert_eq!(query.diagnostics, []);
    let [Entry::Line(id)] = query.entries() else {
        panic!("expected the queried name");
    };
    // Documentation borrows its string from the resolved owner's module.
    let original = reference.documentation(&query, *id).unwrap();
    assert_eq!(original, "Owner value");
    let mut cloned = session.clone();
    for restored in [&session, &cloned] {
        assert!(std::ptr::eq(
            original,
            restored.documentation(&query, *id).unwrap()
        ));
    }
    let later = line(&mut cloned, "x");
    assert_eq!(
        machine.run(&compile::compile(later.unit.as_ref().unwrap())),
        Outcome::Done(Ok(Value::Int(7)))
    );
}

#[test]
fn preparation_does_not_initialize_and_diamond_routes_initialize_once() {
    let sources = [
        Source {
            name: "std",
            text: "pub use self.path\npub use self.env\npub use self.bridge",
            dependencies: &["std.path", "std.env", "std.bridge"],
        },
        Source {
            name: "std.path",
            text: "pub value = counter.next 0",
            dependencies: &[],
        },
        Source {
            name: "std.env",
            text: "use path as p\npub use p.value",
            dependencies: &["std.path"],
        },
        Source {
            name: "std.bridge",
            text: "pub use leaf.value",
            dependencies: &["std.path"],
        },
        Source {
            name: "unused",
            text: "(",
            dependencies: &[],
        },
    ];
    let mut declarations = Declarations::new();
    declarations
        .module("counter", "pub next: Integer -> Integer")
        .unwrap();
    let rows = [
        ROW,
        Binding {
            owner: "std.bridge",
            local: "leaf",
            target: "std.path",
        },
        Binding {
            owner: "unused",
            local: "leaf",
            target: "std.path",
        },
    ];
    let input = library::prepare_bound(
        &sources,
        &["std"],
        &declarations,
        LIMITS,
        &rows,
    )
    .unwrap();
    assert!(input.sources().all(|(name, _)| name != "unused"));
    let entry = parse(lex(
        "use std.[path, env, bridge]\npath.value + env.value + bridge.value",
    ))
    .unwrap();
    let unit = check::check_prepared_at(
        &entry,
        &input,
        check::Options::default(),
        None,
    )
    .unwrap();
    let program = compile::compile(&unit);
    let mut machine = Machine::new(Some(100_000));
    assert!(
        matches!(machine.run(&program), Outcome::Request(fipe::embed::Request::Call { ref arguments, .. }) if arguments == &[Value::Int(0)])
    );
    assert_eq!(
        machine.reply(&program, fipe::embed::Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(21)))
    );
}

#[test]
fn unused_rows_and_unselected_malformed_sources_do_not_add_edges() {
    let sources = [
        Source {
            name: "std",
            text: "pub value = 7",
            dependencies: &[],
        },
        Source {
            name: "std.path",
            text: "(",
            dependencies: &[],
        },
    ];
    let row = Binding {
        owner: "std",
        ..ROW
    };
    let input = prepared(&sources, &[row]).unwrap();
    assert_eq!(input.sources().count(), 1);
    assert_eq!(run(&input, "use std\nstd.value"), Value::Int(7));
    let mut false_edges = sources;
    false_edges[0].dependencies = &["std.path"];
    assert!(
        matches!(prepared(&false_edges, &[row]), Err(Error::Syntax { name, .. }) if name == "std.path")
    );
}

#[test]
fn source_owned_defaults_annotations_and_written_constructors_recheck() {
    let mut sources = SMALL.to_vec();
    sources[2].text = r#"use path
pub type Defaulted { pub p: path.Path = (path.Path "field") }
pub type Written { pub p: path.Path }
impl Written { s => Self { p: path.Path s } }
pub read: path.Path -> String = p => p.text"#;
    let input = prepared(&sources, &[ROW]).unwrap();
    assert_eq!(
        run(&input, "use std.env\nenv.read (env.Defaulted {}).p"),
        Value::text("field")
    );
    assert_eq!(
        run(&input, "use std.env\nenv.read (env.Written \"written\").p"),
        Value::text("written")
    );
    let mut session = Session::with_prepared(input);
    line(&mut session, "use std.env");
    line(&mut session, "first = env.Defaulted {}");
    line(&mut session, "second = env.Written \"written\"");
    line(&mut session, "env.read second.p");
}

#[test]
fn prefixes_and_reexport_shadows_never_substitute_another_file() {
    let mut sources = SMALL.to_vec();
    sources.push(Source {
        name: "std.path.extra",
        text: "pub value = 80",
        dependencies: &[],
    });
    sources[2].text = "pub use path.extra";
    assert!(matches!(
        prepared(&sources, &[ROW]),
        Err(Error::Check { .. })
    ));
    sources[2].text = "use path.value as blocked\npub use blocked.value";
    assert!(matches!(
        prepared(&sources, &[ROW]),
        Err(Error::Check { .. })
    ));
    sources[2].text = "pub use path.Path as Original";
    let input = prepared(&sources, &[ROW]).unwrap();
    assert_eq!(run(&input, "use std.[env, path]\np: env.Original = path.Path \"original\"\np.text"), Value::text("original"));
}

#[test]
fn prepared_session_missing_alias_requests_only_original_root() {
    let mut session = Session::with_prepared(fixture());
    assert!(
        matches!(session.line("use missing as alias\nuse alias.Child"),
        Outcome::Request(fipe::embed::Request::File { stem }) if stem == "missing")
    );
    let Outcome::Done(report) = session.reply(fipe::embed::Reply::File(None))
    else {
        panic!("an absent original root must not request its alias spelling");
    };
    assert!(!report.diagnostics.is_empty());
    line(&mut session, "use std.env");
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
fn bound_edge_initializer_precedes_owner() {
    use fipe::embed::{Reply, Request};
    let sources = [
        Source {
            name: "owner",
            text: "use leaf\npub value = leaf.value + 1",
            dependencies: &["target"],
        },
        Source {
            name: "target",
            text: "pub value = counter.next 0",
            dependencies: &[],
        },
    ];
    let mut declarations = Declarations::new();
    declarations
        .module("counter", "pub next: Integer -> Integer")
        .unwrap();
    let input = library::prepare_bound(
        &sources,
        &["owner"],
        &declarations,
        LIMITS,
        &[Binding {
            owner: "owner",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap();
    let module = parse(lex("use owner\nowner.value")).unwrap();
    let unit = check::check_prepared_at(
        &module,
        &input,
        check::Options::default(),
        None,
    )
    .unwrap();
    let program = compile::compile(&unit);
    let mut machine = Machine::new(Some(1_000_000));
    assert!(matches!(machine.run(&program),
        Outcome::Request(Request::Call { arguments, .. }) if arguments == [Value::Int(0)]));
    assert_eq!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(8)))
    );
}

#[test]
fn unrelated_rows_preserve_raw_dependencies_and_diagnostics() {
    let declarations = Declarations::new();
    let row = Binding {
        owner: "authority",
        local: "leaf",
        target: "target",
    };
    let suffix = [
        Source {
            name: "authority",
            text: "pub value = 2",
            dependencies: &[],
        },
        Source {
            name: "target",
            text: "pub value = 3",
            dependencies: &[],
        },
    ];
    let cases = [
        (
            vec![
                Source {
                    name: "real",
                    text: "pub value = 1",
                    dependencies: &[],
                },
                Source {
                    name: "l0",
                    text: "pub use real as hop",
                    dependencies: &["real"],
                },
                Source {
                    name: "l1",
                    text: "use l0.hop as h\nuse h.value as v\npub x = v",
                    dependencies: &["l0"],
                },
            ],
            "l1",
            "use l1.x\nx",
        ),
        (
            vec![
                Source {
                    name: "a",
                    text: "pub use map.value",
                    dependencies: &["map"],
                },
                Source {
                    name: "map",
                    text: "pub value = 99",
                    dependencies: &[],
                },
            ],
            "a",
            "use a.value\nvalue",
        ),
        (
            vec![
                Source {
                    name: "a",
                    text: "use b.value as c\npub use c.value",
                    dependencies: &["b"],
                },
                Source {
                    name: "b",
                    text: "pub value = 2",
                    dependencies: &[],
                },
                Source {
                    name: "c",
                    text: "pub value = 99",
                    dependencies: &[],
                },
            ],
            "a",
            "use a.value\nvalue",
        ),
    ];
    for (mut sources, root, main) in cases {
        sources.extend(suffix);
        for roots in [vec![root, "authority"], vec![root]] {
            let raw = library::prepare(&sources, &roots, &declarations, LIMITS);
            let bound = library::prepare_bound(
                &sources,
                &roots,
                &declarations,
                LIMITS,
                &[row],
            );
            if root == "l1" {
                assert!(raw.is_ok());
                assert_eq!(run(&bound.unwrap(), main), Value::Int(1));
            } else {
                assert!(matches!(&raw, Err(Error::Check { .. })));
                assert_eq!(bound.map(|_| ()), raw.map(|_| ()));
            }
        }
    }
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
        let program = compile::compile(&unit);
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
fn unused_owner_rows_preserve_alias_dependencies_and_their_inverse() {
    let declarations = Declarations::new();
    let row = Binding {
        owner: "l1",
        local: "zq",
        target: "target",
    };
    for dependencies in [&["l0"][..], &["l0", "real"][..]] {
        let sources = [
            Source {
                name: "real",
                text: "pub value = 1",
                dependencies: &[],
            },
            Source {
                name: "l0",
                text: "pub use real as hop",
                dependencies: &["real"],
            },
            Source {
                name: "l1",
                text: "use l0.hop as h\nuse h.value as v\npub x = v",
                dependencies,
            },
            Source {
                name: "target",
                text: "pub value = 3",
                dependencies: &[],
            },
        ];
        let raw = library::prepare(
            &sources,
            &["l1", "target"],
            &declarations,
            LIMITS,
        );
        let bound = library::prepare_bound(
            &sources,
            &["l1", "target"],
            &declarations,
            LIMITS,
            &[row],
        );
        if dependencies.len() == 1 {
            assert!(raw.is_ok());
            assert_eq!(run(&bound.unwrap(), "use l1.x\nx"), Value::Int(1));
        } else {
            assert_eq!(
                format!("{:?}", raw.unwrap_err()),
                format!("{:?}", bound.unwrap_err())
            );
        }
    }
}

#[test]
fn used_owner_row_keeps_neighbouring_alias_dependencies_raw() {
    let declarations = Declarations::new();
    let mut sources = [
        Source { name: "real", text: "pub value = 1", dependencies: &[] },
        Source { name: "l0", text: "pub use real as hop", dependencies: &["real"] },
        Source { name: "o", text: "use target as leaf\nuse l0.hop as h\nuse h.value as v\npub x = leaf.value + v", dependencies: &["l0", "target"] },
        Source { name: "target", text: "pub value = 3", dependencies: &[] },
    ];
    let raw =
        library::prepare(&sources, &["o"], &declarations, LIMITS).unwrap();
    let entry = parse(lex("use o.x\nx")).unwrap();
    let raw =
        check::check(&entry, &declarations, &raw, check::Options::default())
            .unwrap();
    sources[2].text = "use leaf          \nuse l0.hop as h\nuse h.value as v\npub x = leaf.value + v";
    let input = library::prepare_bound(
        &sources,
        &["o"],
        &declarations,
        LIMITS,
        &[Binding {
            owner: "o",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap();
    let expected = Machine::new(Some(1_000_000)).run(&compile::compile(&raw));
    assert_eq!(expected, Outcome::Done(Ok(run(&input, "use o.x\nx"))));
}

fn assert_row_collision(local: &str, declarations: &Declarations) {
    let result = library::prepare_bound(
        &[
            Source {
                name: "o",
                text: "pub value = 1",
                dependencies: &[],
            },
            Source {
                name: "t",
                text: "pub value = 2",
                dependencies: &[],
            },
        ],
        &["o"],
        declarations,
        LIMITS,
        &[Binding {
            owner: "o",
            local,
            target: "t",
        }],
    );
    assert_eq!(
        result.unwrap_err(),
        Error::Binding {
            owner: "o".into(),
            local: local.into(),
            target: "t".into(),
            reason: BindingError::Collision,
        }
    );
}

#[test]
fn row_colliding_with_a_different_source_refuses() {
    let result = library::prepare_bound(
        &[
            Source {
                name: "o",
                text: "use leaf\npub get = leaf.value",
                dependencies: &["t"],
            },
            Source {
                name: "t",
                text: "pub value = 2",
                dependencies: &[],
            },
            Source {
                name: "leaf",
                text: "pub value = 3",
                dependencies: &[],
            },
        ],
        &["o"],
        &Declarations::new(),
        LIMITS,
        &[Binding {
            owner: "o",
            local: "leaf",
            target: "t",
        }],
    );
    assert_eq!(
        result.unwrap_err(),
        Error::Binding {
            owner: "o".into(),
            local: "leaf".into(),
            target: "t".into(),
            reason: BindingError::Collision,
        }
    );
}

#[test]
fn row_colliding_with_prelude_value_refuses() {
    assert_row_collision("map", &Declarations::new());
}

#[test]
fn row_colliding_with_commands_value_refuses() {
    let mut declarations = Declarations::new();
    declarations.commands("pub leaf: Integer").unwrap();
    assert_row_collision("leaf", &declarations);
}

#[test]
fn row_colliding_with_host_module_refuses() {
    let mut declarations = Declarations::new();
    declarations.module("leaf", "pub value: Integer").unwrap();
    assert_row_collision("leaf", &declarations);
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

const FIELD_DEFAULT: (&str, &str) = (
    "use o.value\npub type R { pub n: Integer = value }",
    "use h.R\n(R {}).n",
);
const WRITTEN_VALUE: (&str, &str) =
    ("use o.value\npub seed: Integer = value", "use h.seed\nseed");
const WRITTEN_CONSTRUCTOR: (&str, &str) = (
    "use o.value\npub type W { pub n: Integer }\nimpl W { s => Self { n: value } }",
    "use h.W\n(W 1).n",
);
const TYPE_DEFAULT: (&str, &str) = (
    "use o.T\npub type R { pub t: T = T {} }",
    "use h.R\n(R {}).t.n",
);
const GROUP_DEFAULT: (&str, &str) = (
    "use o.value\npub type A { pub n: Integer }\nimpl A { f: () -> Integer = _ => entry 7 }\npub entry: (seed: Integer) -> (n: Integer = value) -> Integer",
    "use h\nh.A.f ()",
);

fn declared_recheck(
    (host, main): (&str, &str),
    defines: bool,
) -> [Outcome<Result<Value, Fault>>; 2] {
    let mut declarations = Declarations::new();
    declarations.module("h", host).unwrap();
    let mut results = Vec::new();
    for bound in [false, true] {
        let owner = match (defines, bound) {
            (false, false) => "pub use t.value\npub use t.T",
            (false, true) => "pub use leaf.value\npub use leaf.T",
            (true, false) => "use t.value as v\npub value = v\npub type T { pub n: Integer = v }",
            (true, true) => "use leaf.value as v\npub value = v\npub type T { pub n: Integer = v }",
        };
        let sources = [
            Source {
                name: "o",
                text: owner,
                dependencies: &["t"],
            },
            Source {
                name: "t",
                text: "pub value = 7\npub type T { pub n: Integer = 3 }",
                dependencies: &[],
            },
        ];
        let row = [Binding {
            owner: "o",
            local: "leaf",
            target: "t",
        }];
        let input = library::prepare_bound(
            &sources,
            &["o"],
            &declarations,
            LIMITS,
            if bound { &row } else { &[] },
        )
        .unwrap();
        let module = parse(lex(main)).unwrap();
        let unit = check::check_prepared_at(
            &module,
            &input,
            check::Options::default(),
            None,
        )
        .unwrap();
        let script =
            Machine::new(Some(1_000_000)).run(&compile::compile(&unit));
        let mut session = Session::with_prepared(input);
        let mut machine = Machine::new(Some(1_000_000));
        let mut session_result = Outcome::Done(Ok(Value::Unit));
        for source in main.lines() {
            if let Some(unit) = line(&mut session, source).unit {
                session_result = machine.run(&compile::compile(&unit));
            }
        }
        assert_eq!(script, session_result);
        results.push([script, session_result]);
    }
    assert_eq!(results[0], results[1], "bound and raw differ");
    results.pop().unwrap()
}

#[test]
fn declaration_field_default_follows_bound_reexport() {
    for outcome in declared_recheck(FIELD_DEFAULT, false) {
        assert_eq!(outcome, Outcome::Done(Ok(Value::Int(7))));
    }
}

#[test]
fn declaration_written_value_follows_bound_reexport() {
    for outcome in declared_recheck(WRITTEN_VALUE, false) {
        assert_eq!(outcome, Outcome::Done(Ok(Value::Int(7))));
    }
}

#[test]
fn declaration_constructor_group_follows_bound_reexport() {
    for outcome in declared_recheck(WRITTEN_CONSTRUCTOR, false) {
        assert_eq!(outcome, Outcome::Done(Ok(Value::Int(7))));
    }
}

#[test]
fn declaration_type_default_follows_bound_reexport() {
    for outcome in declared_recheck(TYPE_DEFAULT, false) {
        assert_eq!(outcome, Outcome::Done(Ok(Value::Int(3))));
    }
}

#[test]
fn declaration_group_call_default_follows_bound_reexport() {
    for outcome in declared_recheck(GROUP_DEFAULT, false) {
        assert!(matches!(outcome,
            Outcome::Request(fipe::embed::Request::Call { arguments, .. })
            if arguments == [Value::Int(7), Value::Int(7)]));
    }
}

#[test]
fn declaration_rechecks_keep_owner_defined_names() {
    for case in [
        FIELD_DEFAULT,
        WRITTEN_VALUE,
        WRITTEN_CONSTRUCTOR,
        TYPE_DEFAULT,
    ] {
        for outcome in declared_recheck(case, true) {
            assert_eq!(outcome, Outcome::Done(Ok(Value::Int(7))));
        }
    }
    for outcome in declared_recheck(GROUP_DEFAULT, true) {
        assert!(matches!(outcome,
            Outcome::Request(fipe::embed::Request::Call { arguments, .. })
            if arguments == [Value::Int(7), Value::Int(7)]));
    }
}
