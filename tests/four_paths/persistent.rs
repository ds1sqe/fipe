//! Persistent defaults after later definitions, rejection and withdrawal.

use super::*;

#[test]
fn persistent_default_generated_bodies_follow_later_inner_members() {
    for last in ["(item.default).n", "item.default.n", "A.default.n"] {
        assert_value(
            &[
                DERIVED_LEAF,
                "type A: Default { n: Integer = (Leaf.default).n }",
                "item = A 13",
                "warm = (item.default).n",
                "impl Leaf: Default { default = Leaf 73 }",
                last,
            ],
            &int(73),
        );
    }
}

#[test]
fn persistent_default_closures_follow_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "g = u => (Leaf.default).n",
            "impl Leaf: Default { default = Leaf 73 }",
            "g ()",
        ],
        &int(73),
    );
}

#[test]
fn persistent_default_global_alias_follows_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "g = u => (Leaf.default).n",
            "h = g",
            "impl Leaf: Default { default = Leaf 73 }",
            "h ()",
        ],
        &int(73),
    );
}

#[test]
fn persistent_default_captured_closure_follows_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "g: () -> Integer = u => (Leaf.default).n",
            "keep: (() -> Integer) -> (() -> Integer) = h => (u => h ())",
            "k = keep g",
            "impl Leaf: Default { default = Leaf 73 }",
            "k ()",
        ],
        &int(73),
    );
}

#[test]
fn persistent_default_returned_closure_follows_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "mkf = u => (v => (Leaf.default).n)",
            "k = mkf ()",
            "impl Leaf: Default { default = Leaf 73 }",
            "k ()",
        ],
        &int(73),
    );
}

#[test]
fn persistent_default_folded_closures_follows_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "g: () -> Integer = u => (Leaf.default).n",
            "fs = [g, g]",
            "impl Leaf: Default { default = Leaf 73 }",
            "fs.fold 0 (n f => n + (f ()))",
        ],
        &int(146),
    );
}

#[test]
fn persistent_default_aliased_generated_body_follows_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type A: Default { n: Integer = (Leaf.default).n }",
            "g = u => (A.default).n",
            "h = g",
            "impl Leaf: Default { default = Leaf 73 }",
            "h ()",
        ],
        &int(73),
    );
}

fn assert_written_default_uses_current_member(
    before: &[&str],
    written: &[&str],
    expression: &str,
) {
    let callable = format!("g: () -> Integer = u => {expression}");
    for stored in [false, true] {
        let mut entries = before.to_vec();
        if stored {
            entries.extend([callable.as_str(), "h = g"]);
        }
        entries.extend_from_slice(written);
        entries.push(if stored { "h ()" } else { expression });
        assert_value(&entries, &int(73));
    }
}

#[test]
fn persistent_default_written_members_follow_later_members() {
    assert_written_default_uses_current_member(
        &[
            DERIVED_LEAF,
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Leaf.default).n) }",
        ],
        &["impl Leaf: Default { default = Leaf 73 }"],
        "(B.default).m",
    );
}

#[test]
fn persistent_default_written_member_chains_follow_later_members() {
    assert_written_default_uses_current_member(
        &[
            DERIVED_LEAF,
            "type Mid: Default { m: Integer = (Leaf.default).n }",
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Mid.default).m) }",
        ],
        &[
            "impl Mid: Default { default = Mid ((Leaf.default).n) }",
            "impl Leaf: Default { default = Leaf 73 }",
        ],
        "(B.default).m",
    );
}

#[test]
fn persistent_default_generic_written_members_follow_later_members() {
    assert_written_default_uses_current_member(
        &[
            DERIVED_LEAF,
            "type B<T>: Default { m: Integer }",
            "impl B<a>: Default { default = B ((Leaf.default).n) }",
        ],
        &["impl Leaf: Default { default = Leaf 73 }"],
        "((B<Integer> 0).default).m",
    );
}

#[test]
fn persistent_default_written_members_prove_the_current_host_call() {
    let entries = [
        "use host",
        DERIVED_LEAF,
        "type B: Default { m: Integer }",
        "impl B: Default { default = B ((Leaf.default).n) }",
        "g = u => (B.default).m",
        "h = g",
        "impl Leaf: Default { default = Leaf (host.good 73) }",
        "h ()",
    ];
    for (end, calls) in ends_counted(&entries, None) {
        assert_eq!(end, End::Value(int(73)));
        assert_eq!(calls, 1);
    }
    let mut entries = entries;
    entries[6] = "impl Leaf: Default { default = Leaf (host.sentinel 73) }";
    for (end, calls) in unbound_ends(&entries[..7]) {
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
fn persistent_default_dependencies_close_three_levels_deep() {
    let entries = [
        DERIVED_LEAF,
        "type A: Default { n: Integer = (Leaf.default).n }",
        "type B: Default { n: Integer = (A.default).n }",
        "item = B 13",
        "warm = (item.default).n",
    ];
    let mut program = entries.to_vec();
    program.push("(item.default).n");
    assert_value(&program, &int(5));
    program.pop();
    program.extend([
        "impl Leaf: Default { default = Leaf 73 }",
        "(item.default).n",
    ]);
    assert_value(&program, &int(73));
}

#[test]
fn persistent_default_fold_keeps_the_default_admission_quota() {
    let entries = [
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "type Iter { units: [(); 100000] }",
        "items = (Iter).units",
        "items.fold 0 (n u => g ())",
    ];
    assert_value(&entries, &int(5));
    let mut session = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut last = None;
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no file modules")
        };
        last = Some(report.unwrap().into_executable().unwrap());
    }
    assert!(last.unwrap().preparation_charges().work < 25_000);
}

#[test]
fn persistent_default_catalog_work_is_per_shared_body() {
    fn work(definitions: usize, sites: usize, dynamic: bool) -> i64 {
        let mut session = CheckedSession::new(
            header(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let selected = if dynamic { "Leaf.default" } else { "Leaf 5" };
        let uses = vec![format!("({selected}).n"); sites].join(" + ");
        let entries = core::iter::once(DERIVED_LEAF.to_owned())
            .chain((0..definitions).map(|i| format!("k{i} = {i}")))
            .chain([format!("g = u => {uses}"), "g ()".to_owned()]);
        let mut charged = 0;
        for entry in entries {
            let Outcome::Done(report) = session.line(&entry) else {
                panic!("no file modules")
            };
            charged = report
                .unwrap()
                .into_executable()
                .unwrap()
                .preparation_charges()
                .work;
        }
        i64::try_from(charged).unwrap()
    }

    for sites in [1, 2] {
        let overhead = |n| work(n, sites, true) - work(n, sites, false);
        // One shared body adds one source-owner search, regardless of sites.
        assert_eq!(overhead(100) - overhead(0), 200, "{sites} sites");
    }
}

#[test]
fn persistent_default_structural_rows_keep_deferred_children() {
    let entries = [
        DERIVED_LEAF,
        "type Outer: Default { inner: Leaf }",
        "item = Outer (Leaf 13)",
    ];
    let mut program = entries.to_vec();
    program.push("item.default.inner.n");
    assert_value(&program, &int(5));
    program.pop();
    program.extend([
        "impl Leaf: Default { default = Leaf 73 }",
        "item.default.inner.n",
    ]);
    assert_value(&program, &int(73));
}

#[test]
fn persistent_default_type_preparation_has_only_the_catalog_term() {
    for count in [10, 20] {
        let mut declarations = Declarations::new();
        declarations.module("host", "pub good: Integer -> Integer\npub sentinel: Integer -> Integer").unwrap();
        let mut session = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut entries = Vec::new();
        for i in 0..count {
            entries.push(format!("type L{i}: Default {{ n: Integer = {i} }}"));
            entries.push(format!("g{i} = u => (L{i}.default).n"));
        }
        entries.push(
            (0..count)
                .map(|i| format!("(g{i} ())"))
                .collect::<Vec<_>>()
                .join(" + "),
        );
        let mut last = None;
        for entry in entries {
            let Outcome::Done(report) = session.line(&entry) else {
                panic!("no file modules")
            };
            last = Some(report.unwrap().into_executable().unwrap());
        }
        let charged = last.unwrap().preparation_charges();
        assert_eq!(charged.nodes, 255 * count + 84, "{count} types");
        assert_eq!(
            charged.edges,
            count * (count + 749) / 2 + 193,
            "{count} types"
        );
        // Base: 10K² + 981K + 15618; shared bodies add their catalog search.
        let base = 10 * count * count + 981 * count + 15_618;
        let catalog = 4 * count * count + 106 * count - 20;
        assert_eq!(
            charged.work,
            u64::try_from(base + catalog).unwrap(),
            "{count} types"
        );
    }
}

#[test]
fn persistent_default_calls_and_admission_follow_the_current_member() {
    for written in ["Leaf 73", "Leaf (host.good 73)"] {
        for last in ["f ()", "(item.default).n"] {
            let block = format!("impl Leaf: Default {{ default = {written} }}");
            let entries = [
                "use host",
                "type Leaf: Default { n: Integer = (host.sentinel 5) }",
                "type A: Default { n: Integer = (Leaf.default).n }",
                "item = A 13",
                "f = u => (item.default).n",
                &block,
                last,
            ];
            let calls = usize::from(written.contains("host.good"));
            let header = || {
                let mut declarations = Declarations::new();
                declarations.module("host", "pub good: Integer -> Integer\npub sentinel: Integer -> Integer").unwrap();
                declarations
            };
            for actual in ends_counted_with_header(&entries, None, header) {
                assert_eq!(actual, (End::Value(int(73)), calls), "{entries:?}");
            }
            for actual in unbound_ends(&entries) {
                assert_eq!(actual, (End::Value(int(73)), calls), "{entries:?}");
            }
        }
    }
    let entries = [
        "use host",
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "impl Leaf: Default { default = Leaf (host.sentinel 73) }",
        "g ()",
    ];
    for (end, calls) in unbound_ends(&entries) {
        assert!(
            matches!(end, End::Refused(text) if text.starts_with("MissingMember"))
        );
        assert_eq!(calls, 0);
    }
}

#[test]
fn persistent_default_members_restore_after_rejection_or_withdrawal() {
    let entries = [
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "type A: Default { n: Integer = (Leaf.default).n }",
        "item = A 13",
        "warm = (item.default).n",
        "(g ()) + (item.default).n",
    ];
    for interruption in [
        Interruption::Rejected(
            "impl Leaf: Default { default = Leaf unknown_name }",
        ),
        Interruption::Withdrawn(
            "impl Leaf: Default { default = Leaf 73 }\n1.0 / 0.0",
        ),
    ] {
        for end in ends_interrupted(&entries, Some((5, interruption))) {
            assert_eq!(end, End::Value(int(10)));
        }
        let mut replaced = entries[..5].to_vec();
        replaced.extend([
            "impl Leaf: Default { default = Leaf 73 }",
            "(g ()) + (item.default).n",
        ]);
        for end in ends_interrupted(&replaced, Some((5, interruption))) {
            assert_eq!(end, End::Value(int(146)));
        }
    }
}

#[test]
fn persistent_default_rejects_a_second_written_block() {
    assert_diagnostic(
        &[
            DERIVED_LEAF,
            "g = u => (Leaf.default).n",
            "impl Leaf: Default { default = Leaf 73 }",
            "impl Leaf: Default { default = Leaf 97 }",
            "g ()",
        ],
        &["ClaimBlock", "has a second block"],
    );
}

#[test]
fn persistent_default_closures_keep_the_original_type_after_redeclaration() {
    for (path, end) in ends(&[
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "type Leaf: Default { n: Integer = 97 }",
        "impl Leaf: Default { default = Leaf 73 }",
        "(g (), (Leaf.default).n)",
    ])
    .into_iter()
    .enumerate()
    {
        if path < 2 {
            assert!(
                matches!(end, End::Diagnostics(text) if text.contains("Duplicate"))
            );
        } else {
            assert_eq!(
                end,
                End::Value(Value::Tuple(Rc::new(vec![int(5), int(73)])))
            );
        }
    }
}
