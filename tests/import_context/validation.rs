//! Invalid rows, binding collisions and preparation limits.

use super::*;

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
