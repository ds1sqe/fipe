//! Inclusive work, size and traversal limits.

use super::*;

fn minimum_work(declarations: &Declarations) -> u64 {
    let mut low = 0;
    let mut high = Limits::default().work;
    while low < high {
        let middle = low + (high - low) / 2;
        match CheckedDeclarations::check(
            declarations,
            &[],
            Limits {
                work: middle,
                ..Limits::default()
            },
        ) {
            Ok(_) => high = middle,
            Err(Error::LimitExceeded { bound: Bound::Work }) => {
                low = middle + 1;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    low
}

#[test]
fn inclusive_logical_node_and_work_limits() {
    let d = host("pub f: Integer -> Integer");
    for nodes in [true, false] {
        let mut low = 0;
        let mut high = if nodes {
            Limits::default().nodes as u64
        } else {
            Limits::default().work
        };
        while low < high {
            let middle = low + (high - low) / 2;
            let limits = if nodes {
                Limits {
                    nodes: usize::try_from(middle).unwrap(),
                    ..Limits::default()
                }
            } else {
                Limits {
                    work: middle,
                    ..Limits::default()
                }
            };
            match CheckedDeclarations::check(&d, &[], limits) {
                Ok(_) => high = middle,
                Err(Error::LimitExceeded { bound })
                    if bound
                        == if nodes { Bound::Nodes } else { Bound::Work } =>
                {
                    low = middle + 1;
                }
                Err(error) => panic!("unexpected bound refusal {error:?}"),
            }
        }
        let exact = if nodes {
            Limits {
                nodes: usize::try_from(low).unwrap(),
                ..Limits::default()
            }
        } else {
            Limits {
                work: low,
                ..Limits::default()
            }
        };
        assert!(CheckedDeclarations::check(&d, &[], exact).is_ok());
        assert!(low > 0);
        let short = if nodes {
            Limits {
                nodes: usize::try_from(low - 1).unwrap(),
                ..Limits::default()
            }
        } else {
            Limits {
                work: low - 1,
                ..Limits::default()
            }
        };
        assert!(matches!(
            CheckedDeclarations::check(&d, &[], short),
            Err(Error::LimitExceeded { .. })
        ));
    }
    assert!(CheckedDeclarations::check(
        &d,
        &[],
        Limits {
            modules: 1,
            ..Limits::default()
        }
    )
    .is_ok());
}

#[test]
fn public_source_visibility_and_owned_string_budgets() {
    refuses("pub f: Integer -> Integer", "f: Integer -> Integer", "f");
    refuses(
        "pub type R {pub n: Integer}\npub f: R -> Integer",
        "type R {pub n: Integer}\npub f: R -> Integer",
        "f",
    );
    let mut d = host("pub f: Integer -> Integer");
    let limits = Limits {
        work: minimum_work(&d),
        ..Limits::default()
    };
    assert!(CheckedDeclarations::check(&d, &[], limits).is_ok());
    d.modules[0].module.span.end = 0;
    d.modules[0].module.doc = Some(fipe::documentation::Text {
        text: "x".repeat(1_000_000),
        lines: vec![],
    });
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], limits),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
}

#[test]
fn inclusive_module_member_limits_and_symbolic_omitted_owner() {
    let declarations = host("pub ping: () -> ()");
    let exact = Limits {
        modules: 1,
        members: 1,
        ..Limits::default()
    };
    let required =
        CheckedDeclarations::check(&declarations, &[], exact).unwrap();
    let target = CheckedDeclarations::check(&declarations, &[], exact).unwrap();
    target.compatible(&required, &[0], exact).unwrap();
    for limits in [
        Limits {
            modules: 0,
            ..exact
        },
        Limits {
            members: 0,
            ..exact
        },
    ] {
        assert!(matches!(
            CheckedDeclarations::check(&declarations, &[], limits),
            Err(Error::LimitExceeded { .. })
        ));
        assert!(matches!(
            target.compatible(&required, &[0], limits),
            Err(Error::LimitExceeded { .. })
        ));
    }
    let bare =
        "pub type resource Rd<T>\nimpl Rd {inspect: (self: Rd<a>) -> Integer}";
    let original = checked_declarations(bare);
    let owner = &original.members()[index(&original, "inspect")].member.owner;
    assert!(
        matches!(owner, Some(Type::Named { arguments, .. }) if arguments == &[Type::Var(Var(0))])
    );
    matches(bare, &bare.replace("Rd<T>", "Rd<U>"), "inspect");
}

#[test]
fn selected_layout_dependencies_count_distinct_source_modules() {
    let mut declarations = Declarations::new();
    declarations
        .module("source", "pub type R {pub n: Integer}")
        .unwrap();
    declarations
        .module(
            "host",
            "pub f: source.R -> Integer\npub g: source.R -> Integer",
        )
        .unwrap();
    let required =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let target =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let selected = [index(&required, "f"), index(&required, "g")];
    target
        .compatible(
            &required,
            &selected,
            Limits {
                modules: 2,
                ..Limits::default()
            },
        )
        .unwrap();
    assert!(matches!(
        target.compatible(
            &required,
            &selected,
            Limits {
                modules: 1,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded {
            bound: Bound::Modules
        })
    ));
}

#[test]
fn public_nested_edges_are_charged_before_traversal() {
    use fipe::{
        ast::{Entry, ItemKind},
        decl::Kind,
    };
    let original = host("pub type Small: Integer where self < 10");
    let low = minimum_work(&original);
    assert!(CheckedDeclarations::check(
        &original,
        &[],
        Limits {
            work: low,
            ..Limits::default()
        }
    )
    .is_ok());
    assert!(matches!(
        CheckedDeclarations::check(
            &original,
            &[],
            Limits {
                work: low - 1,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
    let mut d = original.clone();
    let Entry::Item(item) = &mut d.modules[0].module.entries[0] else {
        panic!()
    };
    let ItemKind::Type { limits, .. } = &mut item.kind else {
        panic!()
    };
    limits.resize(100_000, limits[0].clone());
    assert!(matches!(
        CheckedDeclarations::check(
            &d,
            &[],
            Limits {
                work: low,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
    let mut d = host("pub f: (n: Integer = 1) -> Integer");
    let metadata_work = minimum_work(&d);
    assert!(CheckedDeclarations::check(
        &d,
        &[],
        Limits {
            work: metadata_work,
            ..Limits::default()
        }
    )
    .is_ok());
    let Kind::Function { spots, .. } = &mut d.modules[0].values[0].kind else {
        panic!()
    };
    spots.resize(100_000, spots[0].clone());
    assert!(matches!(
        CheckedDeclarations::check(
            &d,
            &[],
            Limits {
                work: metadata_work,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
    let mut d = original;
    let Entry::Item(item) = &mut d.modules[0].module.entries[0] else {
        panic!()
    };
    let ItemKind::Type { parameters, .. } = &mut item.kind else {
        panic!()
    };
    let donor = host("pub type Box<T> {pub x: T}");
    let Entry::Item(item) = &donor.modules[0].module.entries[0] else {
        panic!()
    };
    let ItemKind::Type {
        parameters: seed, ..
    } = &item.kind
    else {
        panic!()
    };
    parameters.resize(100_000, seed[0].clone());
    assert!(matches!(
        CheckedDeclarations::check(
            &d,
            &[],
            Limits {
                work: low,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
}

#[test]
fn bool_alias_spot_validation_has_an_inclusive_work_boundary() {
    let d = host("type First: Bool\ntype Flag: First\npub f: (first: Flag) -> (other: Flag) -> Integer");
    let low = minimum_work(&d);
    assert!(CheckedDeclarations::check(
        &d,
        &[],
        Limits {
            work: low,
            ..Limits::default()
        }
    )
    .is_ok());
    assert!(matches!(
        CheckedDeclarations::check(
            &d,
            &[],
            Limits {
                work: low - 1,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
}
