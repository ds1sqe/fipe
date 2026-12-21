//! Catalog identity, signatures and generic arguments.

use super::*;

#[test]
fn generic_catalog_is_original_and_subset_ignores_extra() {
    let a = checked_declarations("pub echo: a -> a");
    let b =
        checked_declarations("## shifted\npub extra: Bool\npub echo: b -> b");
    let echo = &a.members()[index(&a, "echo")];
    assert_eq!(echo.scheme.variables, [Var(0)]);
    assert_eq!(
        echo.scheme.ty,
        Type::function(Type::Var(Var(0)), Type::Var(Var(0)))
    );
    b.compatible(&a, &[index(&a, "echo")], Limits::default())
        .unwrap();
    refuses("pub echo: a -> a", "pub echo: a -> String", "echo");
    refuses("pub echo: a -> a", "pub echo: Show a => a -> a", "echo");
}
#[test]
fn labels_defaults_receiver_and_lazy_invalid_defaults() {
    matches(
        "pub f: (value: Integer = 10) -> Integer",
        "## shifted\npub other: String\npub f: (value: Integer = 10) -> Integer",
        "f",
    );
    refuses(
        "pub f: (value: Integer = 10) -> Integer",
        "pub f: (value: Integer = 11) -> Integer",
        "f",
    );
    refuses(
        "pub f: (value: Integer) -> Integer",
        "pub f: (other: Integer) -> Integer",
        "f",
    );
    matches(
        "pub f: (value: Integer = (nonexistent ())) -> Integer",
        "pub f: (value: Integer = (nonexistent ())) -> Integer",
        "f",
    );
}
#[test]
fn named_limits_layout_resource_and_parameters() {
    matches(
        "pub type Small: Integer where self < 10\npub take: Small -> Integer",
        "## shifted\npub type Small: Integer where self < 10\npub take: Small -> Integer",
        "take",
    );
    refuses(
        "pub type Small: Integer where self < 10\npub take: Small -> Integer",
        "pub type Small: Integer where self < 11\npub take: Small -> Integer",
        "take",
    );
    refuses(
        "pub type R {pub x: Integer}\npub take: R -> Integer",
        "pub type R {pub x: String}\npub take: R -> Integer",
        "take",
    );
    refuses(
        "pub type R\npub take: R -> Integer",
        "pub type resource R\npub take: R -> Integer",
        "take",
    );
}

#[test]
fn checked_catalog_owns_snapshots_and_refuses_indices_and_bounds() {
    let mut d = host("pub f: Integer -> Integer");
    let a = CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
    d.modules.clear();
    let b = checked_declarations("pub f: Integer -> Integer");
    b.compatible(&a, &[index(&a, "f")], Limits::default())
        .unwrap();
    assert_eq!(
        b.compatible(&a, &[usize::MAX], Limits::default()),
        Err(Error::InvalidMember {
            required: usize::MAX
        })
    );
    for (limits, bound) in [
        (
            Limits {
                modules: 0,
                ..Limits::default()
            },
            Bound::Modules,
        ),
        (
            Limits {
                members: 0,
                ..Limits::default()
            },
            Bound::Members,
        ),
        (
            Limits {
                nodes: 0,
                ..Limits::default()
            },
            Bound::Nodes,
        ),
        (
            Limits {
                work: 0,
                ..Limits::default()
            },
            Bound::Work,
        ),
    ] {
        assert!(
            matches!(CheckedDeclarations::check(&host("pub f: Integer -> Integer"),&[],limits),Err(Error::LimitExceeded{bound:actual}) if actual==bound)
        );
    }
    let files = vec![("helper".into(), parse(lex("pub value = 3")).unwrap())];
    assert!(CheckedDeclarations::check(
        &host("pub f: Integer -> Integer"),
        &files,
        Limits::default()
    )
    .is_ok());
}

#[test]
fn malformed_catalogs_and_missing_members_are_typed_refusals() {
    let a = checked_declarations("pub f: Integer -> Integer");
    let b = checked_declarations("pub other: Integer -> Integer");
    assert_eq!(
        b.compatible(&a, &[index(&a, "f")], Limits::default()),
        Err(Error::MissingMember { required: 0 })
    );
    let mut d = host("pub f: Integer -> Integer");
    d.modules[0].module.entries.clear();
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], Limits::default()),
        Err(Error::InvalidContract { .. })
    ));
    let mut d = host("pub f: Integer -> Integer");
    d.modules.push(d.modules[0].clone());
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], Limits::default()),
        Err(Error::InvalidContract { .. })
    ));
    assert!(matches!(
        CheckedDeclarations::check(
            &host("pub f: Unknown -> Integer"),
            &[],
            Limits::default()
        ),
        Err(Error::InvalidContract { .. })
    ));
}

#[test]
fn overloaded_members_require_original_claim_and_shape() {
    let required = checked_declarations(
        "pub type resource R\nimpl R: From<Integer> {from: Integer -> Self}",
    );
    let target = checked_declarations("pub type resource R\nimpl R: From<String> {from: String -> Self}\nimpl R: From<Integer> {from: Integer -> Self}");
    target
        .compatible(&required, &[index(&required, "from")], Limits::default())
        .unwrap();
    let wrong = checked_declarations(
        "pub type resource R\nimpl R: From<String> {from: String -> Self}",
    );
    assert!(matches!(
        wrong.compatible(
            &required,
            &[index(&required, "from")],
            Limits::default()
        ),
        Err(Error::MissingMember { .. })
    ));
}

#[test]
fn parsed_generic_arguments_retain_original_binder_positions() {
    let source = "pub probe: c -> Bool\npub keep: (x: a) -> (y: b) -> (z: Bool = (probe<a> ())) -> Bool";
    matches(
        source,
        &source
            .replace("x: a", "x: p")
            .replace("y: b", "y: q")
            .replace("probe<a>", "probe<p>"),
        "keep",
    );
    refuses(source, &source.replace("probe<a>", "probe<b>"), "keep");
}
