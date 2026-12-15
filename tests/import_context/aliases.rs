//! Alias identity, shadowing and dependencies through reexports.

use super::*;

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
            let result = machine.run(&check::program(&unit));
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
        Machine::new(Some(1_000_000)).run(&check::program(&checked.unit)),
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
    let expected = Machine::new(Some(1_000_000)).run(&check::program(&raw));
    assert_eq!(expected, Outcome::Done(Ok(run(&input, "use o.x\nx"))));
}
