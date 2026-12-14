use super::checked_session::{execute_metered, CheckedSession};
use super::preparation::CompileContext;
use super::*;
use crate::check;
use crate::embed::Outcome;
use crate::hir;
use crate::{
    admit::{Limits, ProducerLimits, RunLimits},
    value::Value,
    vm::Machine,
};
#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn genuine_leaf_show_and_concat_keep_values_fuel_and_exact_quotas() {
    let big = "9".repeat(512);
    for (source, expected) in [
        (alloc::format!("show {big}"), Value::Text(Rc::new(big))),
        (
            String::from(r#"show "é\n\t\"""#),
            Value::Text(Rc::new(String::from("\"é\\n\\t\\\"\""))),
        ),
        (
            String::from(r#""é" ++ "雪""#),
            Value::Text(Rc::new(String::from("é雪"))),
        ),
        (
            String::from(r#""" ++ "é""#),
            Value::Text(Rc::new(String::from("é"))),
        ),
        (
            String::from(r#""é" ++ """#),
            Value::Text(Rc::new(String::from("é"))),
        ),
        (
            String::from("[1, 2] ++ [3]"),
            Value::seq(alloc::vec![
                Value::Int(1),
                Value::Int(2),
                Value::Int(3)
            ]),
        ),
        (
            String::from("xs: [Integer; 0] = []\nxs ++ [3]"),
            Value::seq(alloc::vec![Value::Int(3)]),
        ),
        (
            String::from("xs: [Integer; 0] = []\n[3] ++ xs"),
            Value::seq(alloc::vec![Value::Int(3)]),
        ),
        (
            String::from("\"x\\ny\\n\" | lines"),
            Value::seq(alloc::vec![Value::text("x"), Value::text("y")]),
        ),
        (
            String::from("\"a b  c\" | words"),
            Value::seq(alloc::vec![
                Value::text("a"),
                Value::text("b"),
                Value::text("c")
            ]),
        ),
        (
            String::from("\"a,b\" | split --at \",\""),
            Value::seq(alloc::vec![Value::text("a"), Value::text("b")]),
        ),
        (
            String::from("\"é\" | split --at \"\""),
            Value::seq(alloc::vec![
                Value::text(""),
                Value::text("é"),
                Value::text("")
            ]),
        ),
        (
            String::from("\"\" | split --at \"\""),
            Value::seq(alloc::vec![Value::text(""), Value::text("")]),
        ),
        (
            String::from("[\"é\", \"雪\"] | join --sep \"-\""),
            Value::text("é-雪"),
        ),
        (String::from("\"ΟΣ\" | lower"), Value::text("ος")),
        (String::from("\"İ\" | lower"), Value::text("i̇")),
        (String::from("\"ßﬃ\" | upper"), Value::text("SSFFI")),
        (
            String::from("\"ab\" | replace --from \"\" --to \"é\""),
            Value::text("éaébé"),
        ),
        (
            String::from("\"hé\" | bytes"),
            Value::seq(alloc::vec![
                Value::Int(104),
                Value::Int(195),
                Value::Int(169)
            ]),
        ),
        (
            String::from("x: Vec<Vec<Integer>> = [[1,2],[],[3]]\nx | flatten"),
            Value::seq(alloc::vec![
                Value::Int(1),
                Value::Int(2),
                Value::Int(3)
            ]),
        ),
        (
            String::from("[1,2,3] | reverse"),
            Value::seq(alloc::vec![
                Value::Int(3),
                Value::Int(2),
                Value::Int(1)
            ]),
        ),
        (
            String::from("[1,2,3] | take 2"),
            Value::seq(alloc::vec![Value::Int(1), Value::Int(2)]),
        ),
        (
            String::from("[1,2,3] | drop 2"),
            Value::seq(alloc::vec![Value::Int(3)]),
        ),
        (String::from("len \"é雪\""), Value::Int(2)),
        (
            alloc::format!("({big} + 1) - {big}", big = "9".repeat(80)),
            Value::Int(1),
        ),
        (
            alloc::format!("({big} * 3) / {big}", big = "9".repeat(80)),
            Value::Int(3),
        ),
        (
            alloc::format!("({big} * 3 + 7) % {big}", big = "9".repeat(80)),
            Value::Int(7),
        ),
    ] {
        check(&source, |value, _| assert_eq!(*value, expected, "{source}"));
    }
}

#[test]
fn genuine_numeric_read_and_literal_outputs_keep_exact_quotas() {
    for (source, expected) in [
        (r#""7" | read<Integer>"#, "Ok 7"),
        (
            r#""x" | read<Integer>"#,
            r#"Err (ParseError "not an integer: \"x\"")"#,
        ),
        (r#""1.5" | read<F64>"#, "Ok 1.5"),
        (
            r#""NaN" | read<F64>"#,
            r#"Err (ParseError "not a number: \"NaN\"")"#,
        ),
        ("x: Integer = 2e3\nx", "2000"),
        ("x: Integer = 250e-1\nx", "25"),
        ("x: F64 = 1.25\nx", "1.25"),
    ] {
        check(source, |value, tables| {
            assert_eq!(
                crate::value::structural::show(value, tables),
                expected,
                "{source}"
            );
        });
    }
}

#[test]
fn genuine_native_wrappers_and_pending_starts_keep_known_outputs() {
    for (source, expected) in [
        (r#""hé" | bytes | utf8"#, r#"Ok "hé""#),
        ("x: Vec<U8> = [104,255]\nx | utf8", "Err (Utf8Error 1)"),
        (r#""é雪" | contains "雪""#, "True"),
        (r#""é雪" | starts_with "é""#, "True"),
        (r#""é雪" | ends_with "é""#, "False"),
        ("[1,2] | enumerate", "[(0, 1), (1, 2)]"),
        (r#"zip [1,2] ["x"]"#, r#"[(1, "x")]"#),
        ("[Ok 1, Ok 2] | collect", "Ok [1, 2]"),
        (r#"[Ok 1, Err "no", Err "late"] | collect"#, r#"Err "no""#),
        ("[1,2] | map (x => x + 1)", "[2, 3]"),
        ("[1,2] | fold 0 (a b => a + b)", "3"),
        ("[1,2,3] | filter (x => x > 1)", "[2, 3]"),
        ("[1,2,3] | sum", "6"),
        ("[3,1,2] | sort", "[1, 2, 3]"),
        ("[1,2,1] | count", "[Count 1 2, Count 2 1]"),
        (r#"[["b"],["a"]] | sort"#, r#"[["a"], ["b"]]"#),
        ("[[1],[2],[1]] | count", "[Count [1] 2, Count [2] 1]"),
        ("small = _ => 200\nx: U8 = small ()\nx", "200"),
        ("f: U8 -> U8 = n => n\ng = n => map f [n]\ng 3", "[3]"),
        ("[1,2] | map to<U8>", "[1, 2]"),
        ("[1,2] | map try<U8>", "[Ok 1, Ok 2]"),
        ("type Box { value: () }\nBox {}", "Box ()"),
    ] {
        check(source, |value, tables| {
            assert_eq!(
                crate::value::structural::show(value, tables),
                expected,
                "{source}"
            );
        });
    }
}

fn check(source: &str, expected: impl Fn(&Value, &hir::Tables)) {
    let mut session = CheckedSession::new(
        crate::decl::Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report)) = session.line(source) else {
        panic!("genuine source: {source}")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{source}: {:?}",
        report.diagnostics()
    );
    let code = &report.executable().unwrap().0;
    let context = CompileContext::new(
        Rc::clone(&session.owner),
        Rc::new(RunMeter::new(ProducerLimits::default())),
        Limits::default(),
    );
    let verify = |outcome| {
        let Outcome::Done(Ok(value)) = outcome else {
            panic!("source must finish: {source}")
        };
        expected(&value, &code.program.tables.borrow());
    };
    let mut legacy = Machine::new(None);
    verify(legacy.run(&code.program));
    let (outcome, fuel, meter) =
        execute_metered(&session, code, &context, RunLimits::default());
    verify(outcome);
    assert_eq!(fuel, legacy.charged());
    let charges = meter.charges();
    let exact = RunLimits {
        nodes: charges.nodes,
        edges: charges.edges,
        members: charges.members,
        work: charges.work,
    };
    verify(execute_metered(&session, code, &context, exact).0);
    for (limits, bound) in [
        (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
        (
            RunLimits {
                nodes: exact.nodes - 1,
                ..exact
            },
            RunBound::Nodes,
        ),
        (RunLimits { edges: 0, ..exact }, RunBound::Edges),
        (
            RunLimits {
                edges: exact.edges - 1,
                ..exact
            },
            RunBound::Edges,
        ),
        (RunLimits { work: 0, ..exact }, RunBound::Work),
        (
            RunLimits {
                work: exact.work - 1,
                ..exact
            },
            RunBound::Work,
        ),
    ] {
        let (outcome, _, meter) =
            execute_metered(&session, code, &context, limits);
        assert!(matches!(
            outcome,
            Outcome::Done(Err(crate::vm::Fault {
                reason: crate::value::Reason::Budget,
                ..
            }))
        ));
        assert_eq!(meter.exhausted(), Some(bound));
    }
    verify(execute_metered(&session, code, &context, RunLimits::default()).0);
}
