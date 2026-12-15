//! Generic claim selection, derivation and default witnesses.

use super::*;

#[test]
fn generic_derived_members_use_the_declared_bounds() {
    assert_value(
        &[
            "seed = (3).cmp 4",
            "type Leaf: Ord { n: Integer }",
            "impl Leaf: Ord { cmp = self other => Greater }",
            "type Box<T: Ord>: Ord { leaf: T }",
            "item: Box<Leaf> = Box (Leaf 13)",
            "other: Box<Leaf> = Box (Leaf 17)",
            "(item.cmp other).show",
        ],
        &Value::text("Greater"),
    );
    assert_value(
        &[
            "type Box<T: Default>: Default { leaf: T }",
            "item: Box<Bool> = Box.default",
            "item.leaf.show",
        ],
        &Value::text("False"),
    );
    assert_value(
        &[
            DERIVED_LEAF,
            "type Box<T: Default>: Default { leaf: T }",
            "item: Box<Leaf> = Box.default",
            "item.leaf.n",
        ],
        &int(5),
    );
    assert_diagnostic(
        &[
            DERIVED_LEAF,
            "type Box<T: Default>: Default { leaf: T }",
            "item = Box.default",
            "known: Box<Leaf> = item",
            "known.leaf.n",
        ],
        &["Default"],
    );
    assert_diagnostic(
        &[
            "type Box<T: Default>: Default { leaf: T }",
            "item: Box<Integer> = Box.default",
        ],
        &["Default"],
    );
    assert_value(
        &[
            DERIVED_LEAF,
            "impl Leaf: Default { default = Leaf 73 }",
            "type Box<T: Default>: Default { leaf: T }",
            "item: Box<Leaf> = Box (Leaf 13)",
            "(item.default).leaf.n",
        ],
        &int(73),
    );
    assert_value(
        &[
            "type Box<T: Eq>: Eq { leaf: [T; 1] }",
            "item = Box [13]",
            "same = item.eq",
            "(same item).show",
        ],
        &Value::text("True"),
    );
}

#[test]
fn generic_derived_selection_refuses_a_concrete_accidental_match() {
    for (class, selection) in [
        ("Eq", "fun = item.eq"),
        ("Eq", "same = a => a == a\nsame item"),
        ("Ord", "item.cmp item"),
        ("Show", "item.show"),
        ("Default", "item.default"),
    ] {
        let declaration = format!("type Box<T>: {class} {{ leaf: T }}");
        let item = "item: Box<Bool> = Box True";
        let [script, checked_script, session, checked_session] =
            ends(&[&declaration, item]);
        for end in [script, checked_script] {
            assert!(
                matches!(end, End::Diagnostics(ref text) if text.contains("ClaimBlock")),
                "{class}: {end:?}"
            );
        }
        for end in [session, checked_session] {
            assert!(matches!(end, End::Value(_)), "{class}: {end:?}");
        }
        assert_diagnostic(&[&declaration, item, selection], &[]);
    }
}

#[test]
fn a_written_block_supplies_a_pending_generic_claim() {
    let declaration = "type Box<T>: Eq { leaf: T }";
    let block = "impl Box<a>: Eq { eq = other self => True }";
    let item = "item: Box<Bool> = Box True";
    let read = "(item.eq (Box False)).show";
    assert_value(
        &[&format!("{declaration}\n{block}"), item, read],
        &Value::text("True"),
    );
    for end in ends_interrupted(
        &[declaration, item, block, read],
        Some((2, Interruption::Rejected("fun = item.eq"))),
    ) {
        assert_eq!(end, End::Value(Value::text("True")));
    }
    let withdrawn = format!("{block}\n1.0 / 0.0");
    for end in ends_interrupted(
        &[declaration, item, "fun = item.eq"],
        Some((2, Interruption::Withdrawn(&withdrawn))),
    ) {
        assert!(matches!(end, End::Diagnostics(_)), "{end:?}");
    }
}

#[test]
fn a_nested_pending_owner_cannot_supply_a_derived_member() {
    for (class, read) in [("Eq", "item.eq item"), ("Default", "item.default")] {
        let inner = format!("type Inner<T>: {class} {{ leaf: T }}");
        let outer =
            format!("type Outer<T: {class}>: {class} {{ leaf: Inner<T> }}");
        assert_diagnostic(
            &[&inner, &outer, "item = Outer (Inner True)", read],
            &[],
        );
    }
    assert_diagnostic(
        &[
            "type Box<T: Eq>: Eq { leaf: T, f: Integer -> Integer }",
            "item = Box True (x => x)",
            "fun = item.eq",
        ],
        &[],
    );
}

#[test]
fn a_later_block_preserves_the_result_of_a_ready_generic_derivation() {
    let [script, checked_script, session, checked_session] = ends(&[
        "type Box<T: Eq>: Eq { value: T }",
        "item: Box<Integer> = Box 1",
        "earlier = (item.eq (Box 2)).show",
        "impl Box<a>: Eq { eq = other self => True }",
        "(earlier, (item.eq (Box 2)).show)",
    ]);
    for (end, earlier) in [
        (script, "True"),
        (checked_script, "True"),
        (session, "False"),
        (checked_session, "False"),
    ] {
        assert_eq!(
            end,
            End::Value(Value::Tuple(Rc::new(vec![
                Value::text(earlier),
                Value::text("True")
            ])))
        );
    }
}

#[test]
fn a_derived_default_at_a_generic_function_parameter_is_refused() {
    const BOX: &str =
        "type Box<T: Default>: Default { leaf: T, k: Integer = 7 }";
    const DIRECT: &str = "direct: Box<Bool> = Box.default";
    // Without a dictionary, the run-time default of `Box<a>` would lose the
    // declared `k = 7`; each form is refused before lowering instead.
    for (generic, read, script, session) in [
        (
            "mk: Default a => a -> Box<a> = v => Box.default",
            "((mk True).k, direct.k)",
            r#"[Type(Error { span: Span { start: 94, end: 105 }, reason: MissingClaim { ty: Named { name: TypeName { origin: This, name: "Box" }, arguments: [Var(Var(0))] }, claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] } } })]"#,
            r#"[Type(Error { span: Span { start: 36, end: 47 }, reason: MissingClaim { ty: Named { name: TypeName { origin: Line(0), name: "Box" }, arguments: [Var(Var(0))] }, claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] } } })]"#,
        ),
        (
            "mk: Default a => Box<a> -> Box<a> = b => b.default",
            "((mk (Box True)).k, direct.k)",
            r#"[Type(Error { span: Span { start: 99, end: 108 }, reason: NoField { ty: Named { name: TypeName { origin: This, name: "Box" }, arguments: [Rigid("a")] }, other: Span { start: 99, end: 108 } } })]"#,
            r#"[Type(Error { span: Span { start: 41, end: 50 }, reason: NoField { ty: Named { name: TypeName { origin: Line(0), name: "Box" }, arguments: [Rigid("a")] }, other: Span { start: 100, end: 109 } } })]"#,
        ),
        (
            "mk: Default a => a -> Box<Box<a>> = v => Box.default",
            "((mk True).k, direct.k)",
            r#"[Type(Error { span: Span { start: 80, end: 91 }, reason: ClaimBlock { claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] }, problem: "has no type default" } }), Type(Error { span: Span { start: 99, end: 110 }, reason: MissingClaim { ty: Named { name: TypeName { origin: This, name: "Box" }, arguments: [Var(Var(0))] }, claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] } } })]"#,
            r#"[Type(Error { span: Span { start: 22, end: 33 }, reason: ClaimBlock { claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] }, problem: "has no type default" } }), Type(Error { span: Span { start: 41, end: 52 }, reason: MissingClaim { ty: Named { name: TypeName { origin: Line(0), name: "Box" }, arguments: [Var(Var(0))] }, claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] } } })]"#,
        ),
    ] {
        let [ls, cs, ll, cl] = ends(&[BOX, generic, DIRECT, read]);
        let script = End::Diagnostics(script.to_owned());
        let session = End::Diagnostics(session.to_owned());
        assert_eq!(ls, script, "{generic}");
        assert_eq!(cs, script, "{generic}");
        assert_eq!(ll, session, "{generic}");
        assert_eq!(cl, session, "{generic}");
        // A concrete selection beside the refused one keeps its field default.
        for end in ends_interrupted(
            &[BOX, DIRECT, "direct.k"],
            Some((1, Interruption::Rejected(generic))),
        ) {
            assert_eq!(end, End::Value(int(7)), "{generic}");
        }
    }
}

/// `sort`'s Prelude default `by = (x => x)` runs at the script's
/// own generic type, which it names as the script does, never as a
/// `prelude` meaning of that label (one undeclared, or the
/// Prelude's own `Ordering`, whose layout a written `by` met).
#[test]
fn a_prelude_default_at_a_generic_script_type_runs_on_every_path() {
    for (ty, rows, values) in [
        ("B<T>", "B<a>", "B 2, B 1"),
        ("B<T, U>", "B<a, b>", "B 2 \"a\", B 1 \"b\""),
        ("Ordering<T>", "Ordering<a>", "Ordering 2, Ordering 1"),
    ] {
        let fields = if ty.contains(',') {
            "v: T, w: U"
        } else {
            "v: T"
        };
        let declaration = format!("type {ty}: Ord {{ {fields} }}");
        let eq = format!("impl {rows}: Eq {{ eq = other self => True }}");
        let ord = format!("impl {rows}: Ord {{ cmp = other self => Equal }}");
        for walk in ["sort", "sort -by (x => x)"] {
            let line = format!("[{values}] | {walk} | len");
            gate_g::assert_ends(
                &[&declaration, &eq, &ord, &line],
                None,
                0,
                |end| *end == End::Value(int(2)),
            );
        }
    }
}
