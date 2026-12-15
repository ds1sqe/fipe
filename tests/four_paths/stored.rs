//! Delivery of written members to stored calls and aliases.

use super::*;

// The annotations keep the capture and collection script twins within the
// current gate's admitted shapes; unannotated twins have a separate limitation.
fn written_member_routes(
    claim: &str,
    ty: &str,
    expression: &str,
    member: &str,
) {
    let declaration = format!("type P: {claim} {{ n: Integer }}");
    let callable = format!("g: () -> {ty} = u => {expression}");
    let implementation = format!("impl P: {claim} {{ {member} }}");
    let generated = format!("type Box {{ n: {ty} = ({expression}) }}");
    let captured =
        format!("keep: (() -> {ty}) -> (() -> {ty}) = f => (u => f ())");
    let returned = format!("mkf = u => (v => {expression})");
    let initial = match ty {
        "String" => "\"\"",
        "Bool" => "True",
        _ => "Less",
    };
    let fold = format!("fs.fold {initial} (s f => f ())");
    let routes = [
        vec![
            declaration.as_str(),
            &callable,
            "h = g",
            &implementation,
            "h ()",
        ],
        vec![
            &declaration,
            &callable,
            &captured,
            "k = keep g",
            &implementation,
            "k ()",
        ],
        vec![
            &declaration,
            &returned,
            "h = mkf ()",
            &implementation,
            "h ()",
        ],
        vec![
            &declaration,
            &callable,
            "fs = [g, g]",
            &implementation,
            &fold,
        ],
        vec![
            &declaration,
            &generated,
            "g = u => (Box).n",
            "h = g",
            &implementation,
            "h ()",
        ],
    ];
    for (route, entries) in routes.iter().enumerate() {
        let [script, checked_script, session, checked_session] = ends(entries);
        let expected = match ty {
            "String" => End::Value(Value::text("written")),
            // Prelude meaning indices differ between scripts and sessions.
            "Bool" | "Ordering" => {
                let constructor = usize::from(ty == "Ordering");
                for end in [&script, &checked_script, &session] {
                    assert!(
                        matches!(end, End::Value(Value::Record(value))
                        if value.constructor == constructor && value.fields.is_empty()),
                        "{claim} route {route}: {end:?}"
                    );
                }
                checked_script.clone()
            }
            _ => unreachable!(),
        };
        if ty == "String" {
            for end in [&script, &checked_script, &session] {
                assert_eq!(end, &expected, "{claim} route {route}");
            }
        }
        if ty == "String" {
            assert_eq!(checked_session, expected, "{claim} route {route}");
        } else {
            assert!(
                matches!(&checked_session, End::Value(Value::Record(value))
                if value.constructor == usize::from(ty == "Ordering") && value.fields.is_empty()),
                "{claim} route {route}: {checked_session:?}"
            );
        }
    }
}

#[test]
fn stored_show_routes_receive_later_written_bodies() {
    written_member_routes(
        "Show",
        "String",
        "(P 1).show",
        "show = self => \"written\"",
    );
}

#[test]
fn stored_eq_routes_receive_later_written_bodies() {
    written_member_routes(
        "Eq",
        "Bool",
        "(P 1) == (P 2)",
        "eq = other self => True",
    );
}

#[test]
fn stored_cmp_routes_receive_later_written_bodies() {
    written_member_routes(
        "Ord",
        "Ordering",
        "(P 1).cmp (P 2)",
        "cmp = other self => Equal",
    );
}

#[test]
fn stored_callable_uses_previous_member_after_withdrawal() {
    let entries = [
        "type P: Show { n: Integer }",
        "g: () -> String = u => (P 1).show",
        "h = g",
        "h ()",
    ];
    for end in ends_interrupted(&entries, Some((3, Interruption::Withdrawn(
        "impl P: Show { show = self => \"withdrawn\" }\nfault \"rollback\""
    )))) {
        assert_eq!(end, End::Value(Value::text("P 1")));
    }
}

#[test]
fn delivered_host_body_is_proved_at_stored_use() {
    let entries = [
        "use host",
        "type P: Show { n: Integer }",
        "g: () -> String = u => (P 1).show",
        "h = g",
        "impl P: Show { show = self => show (host.good 73) }",
        "h ()",
    ];
    for (end, calls) in ends_counted(&entries, None) {
        assert_eq!(end, End::Value(Value::text("73")));
        assert_eq!(calls, 1);
    }
    let mut entries = entries;
    entries[4] = "impl P: Show { show = self => show (host.sentinel 73) }";
    // Every preceding line, including impl, runs without requiring the handler.
    for (end, calls) in unbound_ends(&entries[..5]) {
        assert!(matches!(end, End::Value(_)), "{end:?}");
        assert_eq!(calls, 0);
    }
    for (end, calls) in unbound_ends(&entries) {
        assert!(
            matches!(&end, End::Refused(text) if text.starts_with("MissingMember")),
            "{end:?}"
        );
        assert_eq!(calls, 0);
    }
}

#[test]
fn stored_callable_uses_rewritten_member_after_withdrawal() {
    let entries = [
        "type P: Show { n: Integer }",
        "g: () -> String = u => (P 1).show",
        "h = g",
        "impl P: Show { show = self => \"latest\" }",
        "h ()",
    ];
    for end in ends_interrupted(&entries, Some((3, Interruption::Withdrawn(
        "impl P: Show { show = self => \"withdrawn\" }\nfault \"rollback\""
    )))) {
        assert_eq!(end, End::Value(Value::text("latest")));
    }
}

#[test]
fn delivered_member_keeps_second_claim_block_refused() {
    assert_diagnostic(
        &[
            "type P: Show { n: Integer }",
            "impl P: Show { show = self => \"first\" }",
            "impl P: Show { show = self => \"second\" }",
        ],
        &["ClaimBlock", "has a second block"],
    );
}

#[test]
fn written_delivery_is_paid_by_the_writer_and_not_the_stored_use() {
    // Oracles from the recorded base, with this target's one-member header.
    for (count, base_writer, base_use) in [
        (10, (2_364, 3_024, 0, 25_847), (2_534, 3_264, 0, 26_392)),
        (80, (16_294, 20_034, 0, 87_801), (16_464, 20_274, 0, 88_348)),
    ] {
        let mut session = CheckedSession::new(
            header(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut entries = vec![
            "type P: Show { n: Integer }".to_owned(),
            "g: () -> String = u => (P 1).show".to_owned(),
            "h = g".to_owned(),
            "impl P: Show { show = self => \"written\" }".to_owned(),
        ];
        for i in 0..count {
            entries.extend([
                format!("type Q{i}: Show {{ n: Integer }}"),
                format!("impl Q{i}: Show {{ show = self => \"q\" }}"),
                format!("x{i} = Q{i} {i}"),
            ]);
        }
        entries.push("h ()".to_owned());
        for (index, entry) in entries.iter().enumerate() {
            let Outcome::Done(report) = session.line(entry) else {
                panic!("no files")
            };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            let charges = report.executable().unwrap().preparation_charges();
            let actual =
                (charges.nodes, charges.edges, charges.members, charges.work);
            if index == 3 {
                assert_eq!(actual, (2_047, 2_310, 3, 45_588));
            } else if index == 3 * count + 2 {
                // The member follows 2*count+1 definitions. Source-owner
                // discovery contributes two work per preceding definition.
                let delta = 76 + 2 * u64::try_from(2 * count + 1).unwrap();
                assert_eq!(
                    actual,
                    (
                        base_writer.0 + 24,
                        base_writer.1 + 49,
                        base_writer.2,
                        base_writer.3 + delta
                    )
                );
            } else if index == entries.len() - 1 {
                assert_eq!(actual, base_use);
            }
        }
    }
}

#[test]
fn other_written_members_deliver_through_stored_aliases() {
    for (declaration, stored, implementation, use_alias, expected) in [
        ("type P: Read { n: Integer }", "g: Read a => String -> Result<a, ParseError> = s => read s", "impl P: Read { read = s => Ok (P 7) }", "result: Result<P, ParseError> = h \"p\"\nresult | { Ok p => p.n, Err e => 0 }", 7),
        ("type P: Add { n: Integer }", "g: Add a => a -> a -> a = x y => x + y", "impl P: Add { add = self other => P (self.n + other.n) }", "(h (P 1) (P 2)).n", 3),
        ("type P: Add & Zero { n: Integer }\nimpl P: Add { add = self other => P (self.n + other.n) }", "g: Add a, Zero a => Vec<a> -> a = xs => sum xs", "impl P: Zero { zero = P 7 }", "xs: Vec<P> = []\n(h xs).n", 7),
        ("type Get where self.get: Integer\ntype P: Get { n: Integer }", "g: Get a => a -> Integer = x => x.get", "impl P: Get { get = self => self.n }", "h (P 1)", 1),
    ] {
        assert_value(&[declaration, stored, "h = g", implementation, use_alias], &Value::Int(expected));
    }
}

#[test]
fn stored_len_receives_body_on_every_path() {
    assert_value(
        &[
            "type P: Len { n: Integer }",
            "g: Len a => a -> Natural = x => len x",
            "h = g",
            "impl P: Len { len = self => 7 }",
            "h (P 1)",
        ],
        &Value::Int(7),
    );
}

#[test]
fn repeated_stored_claim_calls_keep_the_global_preservation_refusal() {
    for (tail, expected) in [
        ("(hs (), hs ())", "ss"),
        ("(hs (), he ())", "se"),
        ("(hs (), hc ())", "sc"),
        ("(he (), hc ())", "ec"),
        ("(hs (), he (), hc ())", "sec"),
        ("(gs (), hs ())", "ss"),
    ] {
        for impl_first in [false, true] {
            let declaration = "type P: Show & Ord { n: Integer }";
            let implementation = "impl P: Show { show = self => \"written\" }\nimpl P: Eq { eq = other self => True }\nimpl P: Ord { cmp = other self => Equal }";
            let mut entries = vec![declaration];
            if impl_first {
                entries.push(implementation);
            }
            entries.extend([
                "gs: () -> String = u => (P 1).show",
                "ge: () -> Bool = u => (P 1) == (P 2)",
                "gc: () -> Ordering = u => (P 1).cmp (P 2)",
                "hs = gs",
                "he = ge",
                "hc = gc",
            ]);
            if !impl_first {
                entries.push(implementation);
            }
            entries.push(tail);
            for (path, (end, calls)) in
                ends_counted(&entries, None).into_iter().enumerate()
            {
                assert_eq!(calls, 0);
                if path == 3 && !impl_first {
                    // A completed derived walk still cannot preserve the alias
                    // global through the preceding call on this ordinary run.
                    assert!(
                        matches!(&end, End::Refused(text) if text.starts_with("Incomplete")),
                        "{tail}: {end:?}"
                    );
                    continue;
                }
                let End::Value(Value::Tuple(fields)) = end else {
                    panic!("{tail}: {end:?}")
                };
                assert_eq!(fields.len(), expected.len());
                for (field, kind) in fields.iter().zip(expected.chars()) {
                    if kind == 's' {
                        assert_eq!(field, &Value::text("written"));
                    } else {
                        assert!(
                            matches!(field, Value::Record(record) if record.constructor == usize::from(kind == 'c') && record.fields.is_empty()),
                            "{field:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn generic_written_show_keeps_the_walk_instance_refusal() {
    for tail in ["g1 ()", "h1 ()", "(h1 (), h2 ())"] {
        let [script, checked_script, session, checked_session] = ends(&[
            "type B<T: Show>: Show { v: T }",
            "g1: () -> String = u => (B 1).show",
            "g2: () -> String = u => (B \"s\").show",
            "h1 = g1",
            "h2 = g2",
            "impl B<a>: Show { show = self => \"b\" }",
            tail,
        ]);
        let expected = if tail.starts_with('(') {
            End::Value(Value::Tuple(Rc::new(vec![Value::text("b"); 2])))
        } else {
            End::Value(Value::text("b"))
        };
        for end in [script, checked_script, session] {
            assert_eq!(end, expected, "{tail}");
        }
        // Structural written walks do not select rows at generic instances.
        assert!(
            matches!(&checked_session, End::Refused(text) if text.starts_with("Incomplete")),
            "{tail}: {checked_session:?}"
        );
    }
}

#[test]
fn unbounded_generic_show_is_not_selected() {
    let [script, checked_script, session, checked_session] = ends(&[
        "type B<T>: Show { v: T }",
        "g1: () -> String = u => (B 1).show",
        "g1 ()",
    ]);
    // Without a written block, a script rejects the claim.
    let whole = End::Diagnostics(
        r#"[Type(Error { span: Span { start: 11, end: 15 }, reason: ClaimBlock { claim: Named { name: TypeName { origin: Prelude, name: "Show" }, arguments: [] }, problem: "cannot derive this member from the type parameter bounds" } }), Type(Error { span: Span { start: 49, end: 59 }, reason: NoField { ty: Named { name: TypeName { origin: This, name: "B" }, arguments: [Var(Var(0))] }, other: Span { start: 49, end: 59 } } })]"#
            .to_owned(),
    );
    // A session keeps the claim pending and refuses only the selection.
    let pending = End::Diagnostics(
        r#"[Type(Error { span: Span { start: 24, end: 34 }, reason: NoField { ty: Named { name: TypeName { origin: Line(0), name: "B" }, arguments: [Var(Var(0))] }, other: Span { start: 50, end: 60 } } })]"#
            .to_owned(),
    );
    assert_eq!(script, whole);
    assert_eq!(checked_script, whole);
    assert_eq!(session, pending);
    assert_eq!(checked_session, pending);
}
