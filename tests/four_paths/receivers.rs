//! Session field and default chains that retain receivers.

use super::*;

#[test]
fn session_default_chains_keep_earlier_receivers() {
    for written in [false, true] {
        let mut entries = vec![DERIVED_LEAF];
        if written {
            entries.push("impl Leaf: Default { default = Leaf 73 }");
        }
        entries.push("item = Leaf 13");
        for last in ["item.default.n", "(item.default).n"] {
            let mut program = entries.clone();
            program.push(last);
            let expected = int(if written { 73 } else { 5 });
            assert_value(&program, &expected);
            assert_value(&[&program.join("\n")], &expected);
        }
    }
}

#[test]
fn session_default_on_a_written_members_result_keeps_nested_written_rows() {
    assert_value(
        &[
            "type Leaf: Default { n: Integer = 5 }",
            "impl Leaf: Default { default = Leaf 73 }",
            "type W: Default { l: Leaf }",
            "type P { x: Integer }",
            "impl P { mk = self => W (Leaf self.x) }",
            "p = P 1",
            "p.mk.default.l.n",
        ],
        &int(73),
    );
}

#[test]
fn session_default_on_a_written_members_result_proves_nested_host_calls() {
    for bound in [true, false] {
        let body = if bound {
            "host.good 73"
        } else {
            "(host.good 1) + (host.sentinel 72)"
        };
        let written =
            format!("impl Leaf: Default {{ default = Leaf ({body}) }}");
        let entries = [
            "use host",
            "type Leaf: Default { n: Integer = 5 }",
            &written,
            "type W: Default { l: Leaf }",
            "type P { x: Integer }",
            "impl P { mk = self => W (Leaf self.x) }",
            "p = P 1",
            "p.mk.default.l.n",
        ];
        if bound {
            for (end, calls) in ends_counted(&entries, None) {
                assert_eq!((end, calls), (End::Value(int(73)), 1));
            }
        } else {
            for (end, calls) in unbound_ends(&entries) {
                assert!(
                    matches!(&end, End::Refused(text) if text.starts_with("MissingMember")),
                    "{end:?}"
                );
                assert_eq!(calls, 0);
            }
        }
    }
}

#[test]
fn session_field_head_keeps_written_default_receiver() {
    assert_value(
        &[
            DERIVED_LEAF,
            "impl Leaf: Default { default = Leaf 73 }",
            "type H: Default { leaf: Leaf }",
            "h = H (Leaf 1)",
            "h.leaf.default.n",
        ],
        &int(73),
    );
}

#[test]
fn session_field_head_keeps_written_default_receiver_two_fields_deep() {
    assert_value(
        &[
            DERIVED_LEAF,
            "impl Leaf: Default { default = Leaf 73 }",
            "type H: Default { leaf: Leaf }",
            "type Outer: Default { h: H }",
            "o = Outer (H (Leaf 1))",
            "o.h.leaf.default.n",
        ],
        &int(73),
    );
}

#[test]
fn session_field_head_keeps_generated_default_receiver() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type H: Default { leaf: Leaf }",
            "h = H (Leaf 1)",
            "h.leaf.default.n",
        ],
        &int(5),
    );
}

#[test]
fn session_field_head_keeps_written_show_receiver() {
    assert_value(
        &[
            "type Leaf: Show { n: Integer }",
            "impl Leaf: Show { show = self => \"written\" }",
            "type H { leaf: Leaf }",
            "h = H (Leaf 1)",
            "h.leaf.show.len",
        ],
        &int(7),
    );
}

#[test]
fn session_field_head_keeps_nested_written_show_parts() {
    assert_value(
        &[
            "type Part: Show { n: Integer }",
            "impl Part: Show { show = self => \"written\" }",
            "type Leaf: Show { part: Part }",
            "type H { leaf: Leaf }",
            "h = H (Leaf (Part 1))",
            "h.leaf.show.len",
        ],
        &int(12),
    );
}

#[test]
fn session_default_chains_keep_captures_parameters_and_elements() {
    let routes = [
        ("item = Leaf 13", "get = u => item.default.n", "get ()"),
        (
            "get: Leaf -> Integer = item => item.default.n",
            "item = Leaf 13",
            "get item",
        ),
        ("items = [Leaf 13]", "[item] = items", "item.default.n"),
    ];
    for (first, second, last) in routes {
        assert_value(&[DERIVED_LEAF, first, second, last], &int(5));
    }
    assert_value(
        &[
            DERIVED_LEAF,
            "type Inner: Default { leaf: Leaf }",
            "type Outer: Default { inner: Inner }",
            "item = Outer (Inner (Leaf 13))",
            "item.default.inner.leaf.n",
        ],
        &int(5),
    );
}

#[test]
fn session_default_generated_body_beats_an_earlier_type_only_row() {
    for use_site in ["(item.default).n", "item.default.n"] {
        let entries = [
            DERIVED_LEAF,
            "t = True",
            "item = Leaf 13\nb = t.default",
            use_site,
        ];
        assert_value(&entries, &int(5));
        assert_value(&[&entries.join("\n")], &int(5));
        for block in [3, 4] {
            let mut program = entries.to_vec();
            program.insert(block, "impl Leaf: Default { default = Leaf 73 }");
            program.push(use_site);
            assert_value(&program, &int(73));
        }
    }
}

#[test]
fn session_default_inside_a_field_expression_keeps_its_body() {
    for inner in ["(Leaf.default).n", "Leaf.default.n", "((Leaf 0).default).n"]
    {
        for last in ["(item.default).n", "item.default.n"] {
            let outer =
                format!("type Outer: Default {{ n: Integer = {inner} }}");
            let entries = [DERIVED_LEAF, &outer, "item = Outer 1", last];
            assert_value(&entries, &int(5));
            assert_value(&[&entries.join("\n")], &int(5));
            assert_value(
                &[
                    DERIVED_LEAF,
                    "impl Leaf: Default { default = Leaf 73 }",
                    &outer,
                    "item = Outer 1",
                    last,
                ],
                &int(73),
            );
        }
    }
}

#[test]
fn session_default_static_chain_inside_a_nested_field_keeps_its_rows() {
    for value in ["Leaf.default.n", "(Leaf.default).n"] {
        let inner = format!("type Inner: Default {{ n: Integer = {value} }}");
        for written in [false, true] {
            let mut program = vec![
                DERIVED_LEAF,
                &inner,
                "type Outer: Default { inner: Inner }",
                "Outer.default.inner.n",
            ];
            if written {
                program.insert(1, "impl Leaf: Default { default = Leaf 73 }");
            }
            assert_value(&program, &int(if written { 73 } else { 5 }));
        }
    }
}

#[test]
fn session_default_chains_survive_rejected_and_withdrawn_entries() {
    for interruption in [
        Interruption::Rejected("unknown_session_default_name"),
        Interruption::Withdrawn("fault \"rollback\""),
    ] {
        for entries in session_default_effect_programs("good") {
            let entries: Vec<_> = entries.iter().map(String::as_str).collect();
            for end in ends_interrupted(
                &entries,
                Some((entries.len() - 1, interruption)),
            ) {
                assert_eq!(end, End::Value(int(5)), "{entries:?}");
            }
        }
    }
}

#[test]
fn session_default_of_a_redeclared_type_uses_the_new_receiver() {
    let results = ends(&[
        DERIVED_LEAF,
        "item = Leaf 13",
        "warm = (item.default).n",
        "type Leaf: Default { n: Integer = 6 }",
        "item2 = Leaf 13",
        "item2.default.n",
    ]);
    for (path, end) in results.into_iter().enumerate() {
        if path < 2 {
            assert!(
                matches!(&end, End::Diagnostics(text) if text.contains("Duplicate")),
                "{end:?}"
            );
        } else {
            assert_eq!(end, End::Value(int(6)));
        }
    }
}

#[test]
fn session_default_receiver_collection_also_keeps_derived_show_parts() {
    for last in ["item.show.len", "(item.show).len"] {
        assert_value(
            &[
                "type Leaf: Show { n: Integer }",
                "impl Leaf: Show { show = self => \"written\" }",
                "type Outer: Show { leaf: Leaf }",
                "item = Outer (Leaf 13)",
                last,
            ],
            &int(13),
        );
    }
}

/// The four session gaps, with the effect in the innermost field default.
fn session_default_effect_programs(member: &str) -> Vec<Vec<String>> {
    let leaf =
        format!("type Leaf: Default {{ n: Integer = (host.{member} 5) }}");
    [
        vec![
            leaf.clone(),
            "item = Leaf 13".into(),
            "item.default.n".into(),
        ],
        vec![
            leaf.clone(),
            "t = True".into(),
            "item = Leaf 13\nb = t.default".into(),
            "(item.default).n".into(),
        ],
        vec![
            leaf.clone(),
            "type Outer: Default { n: Integer = (Leaf.default).n }".into(),
            "item = Outer 1".into(),
            "(item.default).n".into(),
        ],
        vec![
            leaf,
            "type Inner: Default { n: Integer = Leaf.default.n }".into(),
            "type Outer: Default { inner: Inner }".into(),
            "Outer.default.inner.n".into(),
        ],
    ]
    .into_iter()
    .map(|mut entries| {
        entries.insert(0, "use host".into());
        entries
    })
    .collect()
}

#[test]
fn session_default_repairs_execute_bound_host_calls_on_every_path() {
    for entries in session_default_effect_programs("good") {
        let entries: Vec<_> = entries.iter().map(String::as_str).collect();
        for (end, calls) in ends_counted(&entries, None) {
            assert_eq!((end, calls), (End::Value(int(5)), 1), "{entries:?}");
        }
    }
}

#[test]
fn session_default_repairs_refuse_unbound_calls_before_any_effect() {
    for entries in session_default_effect_programs("sentinel") {
        let entries: Vec<_> = entries
            .iter()
            .map(|entry| {
                entry.replace(
                    "(host.sentinel 5)",
                    "((host.good 1) + (host.sentinel 4))",
                )
            })
            .collect();
        let entries: Vec<_> = entries.iter().map(String::as_str).collect();
        for (end, calls) in unbound_ends(&entries) {
            assert!(
                matches!(&end, End::Refused(text) if text.starts_with("MissingMember")),
                "{entries:?}: {end:?}"
            );
            assert_eq!(calls, 0, "{entries:?}");
        }
    }
}

#[test]
fn session_field_access_does_not_add_unrequested_default_receivers() {
    let mut session = Session::new(header());
    let entries = [
        "type Leaf: Default { n: Integer = 5 }",
        "type H: Default { leaf: Leaf, k: Integer = 2 }",
        "h = H (Leaf 1) 3",
        "t = True",
        "(h.leaf.n, t.default)",
    ];
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no file modules")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        if entry != entries[entries.len() - 1] {
            continue;
        }
        let tables = report.unit.as_ref().unwrap().tables();
        let member = tables
            .dispatch
            .iter()
            .find(|member| member.label == "default")
            .unwrap();
        assert_eq!(member.rows.len(), 1, "{:?}", member.rows);
        let fipe::hir::Type::Meaning { index, .. } = &member.rows[0].receiver
        else {
            panic!("Bool receiver")
        };
        assert_eq!(tables.meanings[*index].label, "Bool");
    }
}

#[test]
fn session_default_chains_keep_concrete_nested_type_arguments() {
    let results = ends(&[
        "type Inner: Default { n: Integer = 5 }",
        "type Box<T: Default>: Default { t: T, i: Inner = (Inner 9) }",
        "t = True",
        "bb = Box t (Inner 3)\nz = t.default",
        "a = Box (Inner 1) (Inner 2)",
        "w = (a.default).i.n",
        "type O: Default { b: Box<Bool> }",
        "o = O bb",
        "(o.default).b.i.n",
    ]);
    for end in results {
        assert_eq!(end, End::Value(int(9)));
    }
}
