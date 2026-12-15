//! Import edges and initialization order with prepared rows.

use super::*;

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
    let program = check::program(&unit);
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
    let program = check::program(&unit);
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
