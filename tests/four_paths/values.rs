//! First use, withdrawal and retry of written value members.

use super::*;

const WRITTEN_LEAF: &str =
    "impl Leaf: Default { default = Leaf (host.good 73) }";

/// Older closures, retained folds and generated bodies, plus static controls.
fn written_value_programs() -> Vec<Vec<&'static str>> {
    let g = "g = u => (Leaf.default).n";
    let h = "h = u => (Leaf.default).n";
    vec![
        vec![WRITTEN_LEAF, "(Leaf.default).n + (Leaf.default).n"],
        vec![
            WRITTEN_LEAF,
            "item = Leaf 13",
            "(item.default).n + item.default.n",
        ],
        vec![
            WRITTEN_LEAF,
            "item = Leaf 13",
            "(item.default).n + (Leaf.default).n",
        ],
        vec![
            WRITTEN_LEAF,
            "item = Leaf 13",
            "(Leaf.default).n + (item.default).n",
        ],
        vec![g, WRITTEN_LEAF, "(g ()) + (g ())"],
        vec![WRITTEN_LEAF, g, "(g ()) + (g ())"],
        vec![
            "g: () -> Integer = u => (Leaf.default).n",
            "fs = [g, g]",
            WRITTEN_LEAF,
            "fs.fold 0 (n f => n + (f ()))",
        ],
        vec![g, WRITTEN_LEAF, "a = g ()", "g ()"],
        vec![WRITTEN_LEAF, g, "a = g ()", "g ()"],
        vec![
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Leaf.default).n) }",
            WRITTEN_LEAF,
            "(B.default).m + (B.default).m",
        ],
        vec![
            "type A: Default { n: Integer = (Leaf.default).n }",
            "g = u => (A.default).n",
            WRITTEN_LEAF,
            "(g ()) + (g ())",
        ],
        vec![
            "type A: Default { n: Integer = (Leaf.default).n }",
            "item = A 13",
            "warm = (item.default).n",
            WRITTEN_LEAF,
            "(item.default).n + (item.default).n",
        ],
        vec![
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Leaf.default).n) }",
            "g = u => (B.default).m",
            WRITTEN_LEAF,
            "(g ()) + (g ())",
        ],
        vec![
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Leaf.default).n) }",
            "g = u => (B.default).m",
            WRITTEN_LEAF,
            "a = g ()",
            "g ()",
        ],
        vec![g, h, WRITTEN_LEAF, "(h ()) + (g ())"],
        vec![g, h, WRITTEN_LEAF, "(g ()) + (h ())"],
        vec![
            g,
            h,
            "choose = b => if b == 1 { g () } else { h () }",
            WRITTEN_LEAF,
            "(choose 1) + (choose 0)",
        ],
        vec![
            g,
            h,
            "choose = b => if b == 1 { g () } else { h () }",
            WRITTEN_LEAF,
            "(choose 0) + (choose 1)",
        ],
    ]
    .into_iter()
    .map(|tail| {
        let mut entries = vec!["use host", DERIVED_LEAF];
        entries.extend(tail);
        entries
    })
    .collect()
}

#[test]
fn written_value_members_store_once_on_every_call_route() {
    for entries in written_value_programs() {
        let expected = if entries.last() == Some(&"g ()") {
            73
        } else {
            146
        };
        CALL_TRACE.with_borrow_mut(|trace| *trace = Some(Vec::new()));
        for (end, calls) in ends_counted(&entries, None) {
            assert_eq!(
                (end, calls),
                (End::Value(int(expected)), 1),
                "{entries:?}"
            );
        }
        assert_eq!(
            CALL_TRACE.take().unwrap(),
            vec![vec![int(73)]; 4],
            "{entries:?}"
        );
    }
}

#[test]
fn written_value_untyped_fold_keeps_the_script_gate_limitation() {
    let entries = [
        "use host",
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "fs = [g, g]",
        WRITTEN_LEAF,
        "fs.fold 0 (n f => n + (f ()))",
    ];
    for (path, (end, calls)) in
        ends_counted(&entries, None).into_iter().enumerate()
    {
        if path == 1 {
            assert!(
                matches!(end, End::Refused(text) if text.contains("ValueProof"))
            );
            assert_eq!(calls, 0);
        } else {
            assert_eq!((end, calls), (End::Value(int(146)), 1));
        }
    }
}

#[test]
fn every_possible_first_value_member_call_is_proved() {
    let mut programs = written_value_programs();
    programs.push(vec![
        "use host",
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "fs = [g, g]",
        WRITTEN_LEAF,
        "fs.fold 0 (n f => n + (f ()))",
    ]);
    for entries in programs {
        let owned: Vec<_> = entries
            .iter()
            .map(|entry| entry.replace("host.good", "host.sentinel"))
            .collect();
        let entries: Vec<_> = owned.iter().map(String::as_str).collect();
        for (end, calls) in unbound_ends(&entries) {
            // The untyped script fold is refused before its value proof.
            assert!(
                matches!(&end, End::Refused(text) if text.starts_with("MissingMember") || text.contains("ValueProof")),
                "{entries:?}: {end:?}"
            );
            assert_eq!(calls, 0, "{entries:?}");
        }
    }
}

#[test]
fn generic_value_members_keep_each_uses_witnesses_and_effects() {
    let entries = [
        "use host",
        DERIVED_LEAF,
        "type B<T>: Default { m: Integer }",
        "impl B<a>: Default { default = B (host.good 73) }",
        "g = v => ((B v).default).m",
        "(g 0) + (g 1)",
    ];
    for (end, calls) in ends_counted(&entries, None) {
        assert_eq!((end, calls), (End::Value(int(146)), 2));
    }
}

#[test]
fn type_qualified_generic_value_without_witnesses_keeps_its_global() {
    let entries = [
        "use host",
        "type B<T>: Default { m: Integer }",
        "impl B<a>: Default { default = B (host.good 73) }",
        "x: B<Integer> = B.default",
        "y: B<Integer> = B.default",
        "x.m + y.m",
    ];
    for (end, calls) in ends_counted(&entries, None) {
        assert_eq!((end, calls), (End::Value(int(146)), 1));
    }
}

#[test]
fn withdrawing_a_first_use_keeps_the_earlier_members_value() {
    for before in [false, true] {
        let mut entries = vec!["use host", DERIVED_LEAF];
        if before {
            entries.push("g = u => (Leaf.default).n");
        }
        entries.push(WRITTEN_LEAF);
        if !before {
            entries.push("g = u => (Leaf.default).n");
        }
        let at = entries.len();
        entries.push("g ()");
        for (end, calls) in ends_counted(
            &entries,
            Some((at, Interruption::Withdrawn("x = g ()\nfault \"rollback\""))),
        ) {
            assert_eq!((end, calls), (End::Value(int(73)), 1));
        }
    }
}

#[test]
fn withdrawing_a_receiver_read_keeps_the_earlier_members_value() {
    let entries = [
        "use host",
        DERIVED_LEAF,
        WRITTEN_LEAF,
        "item = Leaf 13",
        "(Leaf.default).n",
    ];
    let abandoned = "x = host.good ((item.default).n + 1)\nfault \"rollback\"";
    CALL_TRACE.with_borrow_mut(|trace| *trace = Some(Vec::new()));
    for (path, (end, calls)) in
        ends_counted(&entries, Some((4, Interruption::Withdrawn(abandoned))))
            .into_iter()
            .enumerate()
    {
        assert_eq!(end, End::Value(int(73)));
        assert_eq!(calls, if path < 2 { 1 } else { 2 });
    }
    // The sessions finish the initializer before calling the host with 74.
    assert_eq!(
        CALL_TRACE.take().unwrap(),
        [73, 73, 73, 74, 73, 74].map(|n| vec![int(n)])
    );
}

#[test]
fn withdrawing_an_evaluated_member_clears_its_reused_global_slot() {
    let entries = [
        "use host",
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "impl Leaf: Default { default = Leaf (host.good 81) }",
        "g ()",
    ];
    let abandoned = "impl Leaf: Default { default = Leaf (host.good 73) }\nx = g ()\nfault \"rollback\"";
    for (path, (end, calls)) in
        ends_counted(&entries, Some((3, Interruption::Withdrawn(abandoned))))
            .into_iter()
            .enumerate()
    {
        assert_eq!(end, End::Value(int(81)));
        assert_eq!(calls, if path < 2 { 1 } else { 2 });
    }
    let entries = &entries[..3];
    let mut entries = entries.to_vec();
    entries.push("g ()");
    for (path, (end, calls)) in
        ends_counted(&entries, Some((3, Interruption::Withdrawn(abandoned))))
            .into_iter()
            .enumerate()
    {
        assert_eq!(end, End::Value(int(5)));
        assert_eq!(calls, usize::from(path >= 2));
    }
}

#[test]
fn stored_written_member_results_keep_their_original_line_history() {
    for closure in [false, true] {
        let mut entries = vec![
            "use host",
            DERIVED_LEAF,
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Leaf.default).n) }",
        ];
        if closure {
            entries.push("g = u => (B.default).m");
        }
        entries.push(if closure {
            "x = g ()"
        } else {
            "x = (B.default).m"
        });
        entries.push(WRITTEN_LEAF);
        entries.push(if closure { "g ()" } else { "(B.default).m" });
        for (path, (end, calls)) in
            ends_counted(&entries, None).into_iter().enumerate()
        {
            assert_eq!(
                (end, calls),
                (
                    End::Value(int(if path < 2 { 73 } else { 5 })),
                    usize::from(path < 2)
                )
            );
        }
    }
}

/// Retry the same script and two session lines on each machine. Queries between
/// session uses exercise producer work without resetting the runtime globals.
fn repeated_written_member_ends(body: &str, fuel: u64) -> Vec<(End, usize)> {
    let implementation = format!("impl Leaf: Default {{ default = {body} }}");
    let entries = [
        "use host",
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        &implementation,
    ];
    let text = [entries.join("\n"), "g ()".into()].join("\n");
    let ast = fipe::parse::parse(fipe::lex::lex(&text)).unwrap();
    let unit =
        check::check(&ast, &header(), &[], check::Options::default()).unwrap();
    let program = fipe::check::program(&unit);
    let mut machine = Machine::new(Some(fuel));
    let mut ends = Vec::new();
    CALLS.take();
    for _ in 0..2 {
        ends.push((ordinary(&mut machine, &program), CALLS.take()));
    }
    let code = Executable::check_script(
        &text,
        "program",
        Vec::new(),
        &header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap();
    let mut machine = CheckedMachine::new(offers_for(&header()), Some(fuel));
    for _ in 0..2 {
        ends.push((checked(&mut machine, &code), CALLS.take()));
    }
    let mut session = Session::new(header());
    let mut machine = Machine::new(Some(fuel));
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no imports")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(
            ordinary(
                &mut machine,
                &fipe::check::program(report.unit.as_ref().unwrap())
            ),
            End::Value(Value::Unit)
        );
    }
    for _ in 0..2 {
        let Outcome::Done(report) = session.line("g ()") else {
            panic!("no imports")
        };
        assert!(report.diagnostics.is_empty());
        ends.push((
            ordinary(
                &mut machine,
                &fipe::check::program(report.unit.as_ref().unwrap()),
            ),
            CALLS.take(),
        ));
    }
    let mut session = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(offers_for(&header()), Some(fuel));
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no imports")
        };
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty());
        assert_eq!(
            checked(&mut machine, &report.into_executable().unwrap()),
            End::Value(Value::Unit)
        );
    }
    for _ in 0..2 {
        let Outcome::Done(query) = session.query("g ()") else {
            panic!("no imports")
        };
        assert!(query.unwrap().diagnostics().is_empty());
        let Outcome::Done(report) = session.line("g ()") else {
            panic!("no imports")
        };
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty());
        ends.push((
            checked(&mut machine, &report.into_executable().unwrap()),
            CALLS.take(),
        ));
    }
    ends
}

#[test]
fn written_value_first_evaluation_survives_later_lines_and_queries() {
    for (at, (end, calls)) in
        repeated_written_member_ends("Leaf (host.good 73)", FUEL)
            .into_iter()
            .enumerate()
    {
        assert_eq!(end, End::Value(int(73)));
        assert_eq!(calls, usize::from(at % 2 == 0));
    }
}

#[test]
fn written_value_faults_leave_the_global_unset_for_retry() {
    for (end, calls) in
        repeated_written_member_ends("Leaf (73 / (host.good 0))", FUEL)
    {
        assert!(matches!(end, End::Fault(_)), "{end:?}");
        assert_eq!(calls, 1);
    }
}

#[test]
fn reentrant_written_values_never_publish_an_unfinished_result() {
    for body in ["Leaf ((Leaf.default).n)", "Leaf (g ())"] {
        for (end, calls) in repeated_written_member_ends(body, 1_000) {
            assert!(
                matches!(&end, End::Fault(text) if text.contains("Budget")),
                "{body}: {end:?}"
            );
            assert_eq!(calls, 0);
        }
    }
}

#[test]
fn unused_written_value_members_have_no_effects() {
    for (end, calls) in
        ends_counted(&["use host", DERIVED_LEAF, WRITTEN_LEAF, "9"], None)
    {
        assert_eq!((end, calls), (End::Value(int(9)), 0));
    }
}
