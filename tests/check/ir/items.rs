//! Indexed values, calls and dispatch in the lowered tree.

use super::*;

#[test]
fn indexed_literals_and_functions_need_no_source_tree() {
    for source in [
        "1",
        "id = x => x\nid 1",
        "f: Integer -> String = { 0 => \"a\", _ => \"b\" }\nf 1",
        "type Mask: Literal & Eq { bits: U8 }\nimpl Mask: Literal { literal = f => Self 0 }\nf: Mask -> String = { 0 => \"a\", _ => \"b\" }",
    ] {
        let unit = {
            let module = parse(lex(source)).unwrap();
            check::check(&module, &Declarations::new(), &[], check::Options::default()).unwrap()
        };
        let tables = unit.tables();
        assert_ne!(unit.main, [] as [usize; 0]);
        for index in &unit.main { assert!(*index < tables.nodes.len()); }
        assert!(tables.nodes.iter().any(|node| matches!(node.kind, hir::Kind::Literal { .. })));
    }
}

#[test]
fn indexed_calls_keep_defaults_and_dispatch_rows() {
    let mut declarations = Declarations::new();
    declarations
        .commands("copy: (value: a) -> (other: a = value) -> a")
        .unwrap();
    for source in [
        "copy 1",
        "copy \"text\"",
        "inc = x => x + 1\ninc 4",
        "same = x => x == x\nsame 4",
        "type Point { x: Integer }\nget = p => p.x\nget (Point 1)",
    ] {
        let module = parse(lex(source)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        for node in &unit.tables().nodes {
            if let hir::Kind::Dispatch { member, .. } = node.kind {
                assert!(
                    !unit.tables().dispatch[member].rows.is_empty(),
                    "{source}"
                );
            }
        }
    }
}

#[test]
fn indexed_closures_capture_outer_slots() {
    let module = parse(lex("outer = x => (y => (x, y))\nouter 1")).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    assert!(unit.tables().nodes.iter().any(|node| matches!(&node.kind, hir::Kind::Function { captures, .. } if captures.len() == 1)));
    assert!(unit
        .tables()
        .nodes
        .iter()
        .any(|node| matches!(node.kind, hir::Kind::Capture { .. })));
}

#[test]
fn indexed_gates_reference_checked_tests() {
    let module = parse(lex("type Positive: Integer where self > 0\ntype Other: Integer & !Positive\nf: Integer -> Integer = { Positive x => x, Other x => x }\nf 1")).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    assert_ne!(unit.tables().tests, [] as [fipe::hir::Test; 0]);
}

#[test]
fn indexed_operations_keep_comparisons_and_lifts() {
    for (source, lift) in [
        ("1 < 2", false),
        ("1 != 2", false),
        ("Just x = Just 1\nx + 1", true),
    ] {
        let module = parse(lex(source)).unwrap();
        let unit = check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap();
        assert_eq!(
            unit.tables()
                .nodes
                .iter()
                .any(|node| matches!(node.kind, hir::Kind::Lift { .. })),
            lift
        );
    }
}

#[test]
fn indexed_supplied_limits_and_constants_have_bodies() {
    let mut declarations = Declarations::new();
    declarations.module("host", "pub type Box<T: Eq> { v: T } where self.v == self.v\npub get: Box<Integer>\npub answer = 42").unwrap();
    let module = parse(lex("use host\n(host.get, host.answer)")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    assert_ne!(unit.tables().tests, [] as [fipe::hir::Test; 0]);
    assert_ne!(unit.tables().definitions, [] as [fipe::hir::Definition; 0]);
}

#[test]
fn a_pipe_stage_that_calls_is_typed_as_its_result_after_the_cast() {
    let module = parse(lex("a: U8 = 5\na | hypot 3")).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let pipe = &tables.nodes[*unit.main.last().unwrap()];
    let hir::Kind::Pipe { left, stage } = pipe.kind else {
        panic!("{:?}", pipe.kind)
    };
    assert!(matches!(tables.nodes[left].kind, hir::Kind::Cast { .. }));
    assert_eq!(tables.nodes[left].ty, pipe.ty);
    assert_eq!(tables.nodes[stage].ty, pipe.ty);
    assert!(matches!(
        &tables.nodes[stage].kind,
        hir::Kind::Call { supplies, .. } if supplies.len() == 2
    ));
}

#[test]
fn a_member_of_a_type_member_lowers_to_a_field_of_its_definition() {
    let module = parse(lex(
        "type P { x: Integer }\nimpl P { origin = Self 1 }\nP.origin.x",
    ))
    .unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let hir::Kind::Field { value, index: 0 } = tables.nodes[unit.main[0]].kind
    else {
        panic!("{:?}", tables.nodes[unit.main[0]].kind)
    };
    assert!(matches!(
        tables.nodes[value].kind,
        hir::Kind::Definition { .. }
    ));
}

#[test]
fn a_callee_or_a_member_is_held_once_in_the_unit() {
    let constructor = |kind: &hir::Kind, _: &hir::Tables| {
        matches!(
            kind,
            hir::Kind::Constructor { .. } | hir::Kind::Construct { .. }
        )
    };
    let field = |kind: &hir::Kind, _: &hir::Tables| {
        matches!(kind, hir::Kind::Field { .. })
    };
    let declared = |kind: &hir::Kind, tables: &hir::Tables| {
        matches!(kind, hir::Kind::Declared(index)
            if tables.declarations[*index].label == "len")
    };
    for (source, counted, expected) in [
        (
            "type Point { x: Integer, y: Integer = 0 }\nPoint 1",
            &constructor as &dyn Fn(&hir::Kind, &hir::Tables) -> bool,
            1,
        ),
        (
            "type Point { x: Integer, y: Integer = 0 }\nPoint",
            &constructor,
            1,
        ),
        ("Nothing || 4", &constructor, 1),
        ("type P { x: Integer }\np = P 3\np.x", &field, 1),
        (
            "type P { x: Integer }\nimpl P { origin = Self 1 }\nP.origin.x",
            &field,
            1,
        ),
    ] {
        let module = parse(lex(source)).unwrap();
        let unit = check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap();
        let tables = unit.tables();
        let namespace = tables.nodes[unit.main[0]].namespace;
        let count = tables
            .nodes
            .iter()
            .filter(|node| {
                node.namespace == namespace && counted(&node.kind, &tables)
            })
            .count();
        assert_eq!(count, expected, "{source}");
    }
    // A word's dispatch rows hold their own target nodes; the call's
    // callee is still one node.
    let module = parse(lex("len [1, 2]")).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let callees = tables
        .nodes
        .iter()
        .filter_map(|node| match node.kind {
            hir::Kind::Call { callee, .. } => Some(callee),
            _ => None,
        })
        .filter(|callee| declared(&tables.nodes[*callee].kind, &tables))
        .count();
    assert_eq!(callees, 1);
}

#[test]
fn indexed_conversions_keep_result_adapters() {
    let declarations = Declarations::new();
    for (source, mode) in [
        ("type Box: From<Integer> { value: Integer }\nimpl Box: From<Integer> { from = n => Self n }\n1 | try<Box>", hir::ConversionMode::Wrap),
        ("type Box: TryFrom<Integer, String> { value: Integer }\nimpl Box: TryFrom<Integer, String> { try_from = n => Ok (Self n) }\n1 | to<Box>", hir::ConversionMode::Unwrap),
        ("1 | try<U8>", hir::ConversionMode::TryCheck),
        ("1 | to<U8>", hir::ConversionMode::Check),
    ] {
        let module = parse(lex(source)).unwrap();
        let unit = check::check(&module, &declarations, &[], check::Options::default()).unwrap();
        assert!(unit.tables().nodes.iter().any(|node| matches!(node.kind, hir::Kind::Convert { mode: found, .. } if found == mode)), "{source}");
    }
}

#[test]
fn indexed_primitives_keep_declaration_order() {
    let mut declarations = Declarations::new();
    declarations
        .commands("alpha: Integer -> Integer\nbeta: Integer -> Integer")
        .unwrap();
    let module = parse(lex("beta 2\nalpha 1")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let tables = unit.tables();
    for (name, ordinal) in [("alpha", 0), ("beta", 1)] {
        let declaration = tables
            .declarations
            .iter()
            .find(|declaration| declaration.label == name)
            .unwrap();
        assert_eq!(declaration.index, ordinal);
        assert_eq!(tables.namespaces[declaration.namespace], "commands");
    }
}

#[test]
fn indexed_reply_and_input_entries_name_entries() {
    let mut declarations = Declarations::new();
    declarations.commands("small: Integer -> U8").unwrap();
    let module =
        parse(lex("z = small 1\nf: U8 -> Integer = n => n\nf")).unwrap();
    let mut unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let entries = {
        let tables = unit.tables();
        assert!(tables.declarations.iter().any(|d| d.reply.is_some()));
        tables.entries.len()
    };
    assert!(unit.input.is_some());
    check_indices(&unit);
    unit.input = Some(entries);
    let forged = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        check_indices(&unit);
    }));
    assert!(forged.is_err(), "accepted an input past the entries");
}

#[test]
fn indexed_empty_outcomes_keep_unit_payloads() {
    for source in [
        "value: Maybe<()> = [:]",
        "value: Maybe<()> = [!]",
        "value: Result<(), String> = [:]",
    ] {
        let module = parse(lex(source)).unwrap();
        let unit = check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap();
        check_indices(&unit);
    }
}

#[test]
fn indexed_modules_initialize_dependencies_before_first_use() {
    let files: Vec<_> = [
        (
            "z",
            "use b
pub z = b.value",
        ),
        ("b", "pub value = 2"),
        ("a", "pub value = 1"),
    ]
    .into_iter()
    .map(|(name, text)| (name.into(), parse(lex(text)).unwrap()))
    .collect();
    let module = parse(lex("use z a b
z.z"))
    .unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &files,
        check::Options::default(),
    )
    .unwrap();
    assert_eq!(
        unit.tables()
            .modules
            .iter()
            .map(|module| module.label.as_str())
            .collect::<Vec<_>>(),
        ["b", "z", "a"]
    );
    check_indices(&unit);
}

#[test]
fn indexed_nested_entries_keep_projection_paths() {
    let mut declarations = Declarations::new();
    declarations
        .commands("input: Vec<Integer>\nnumber: Integer")
        .unwrap();
    let module = parse(lex(
        "values: Vec<U8> = input\npair: U8 * U8 = (number, number)",
    ))
    .unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    assert!(unit
        .plan
        .iter()
        .any(|entry| entry.path == [hir::Projection::Element]));
    let tables = unit.tables();
    for node in &tables.nodes {
        if let hir::Kind::Enter { entry, value } = node.kind {
            assert!(entry < tables.entries.len());
            assert!(value < tables.nodes.len());
        }
    }
}

#[test]
fn indexed_text_casts_keep_selected_implementations() {
    let source = "type D: Read & Show { value: Integer }\nimpl D: Read { read = s => Ok (Self 7) }\nimpl D: Show { show = self => \"d\" }\nvalue: D = \"7\"\ntext: String = value";
    let module = parse(lex(source)).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    for row in [hir::CastRow::Read, hir::CastRow::Show] {
        assert!(tables.nodes.iter().any(|node| matches!(&node.kind, hir::Kind::Cast { row: actual, operation: Some(operation), .. } if *actual == row && matches!(tables.nodes[*operation].kind, hir::Kind::Definition { .. }))));
    }
}

#[test]
fn indexed_host_constants_supply_member_receivers() {
    let mut declarations = Declarations::new();
    declarations
        .commands("type Point { pub x: Integer }\npoint: Point")
        .unwrap();
    let module = parse(lex("point.x")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    check_indices(&unit);
    let tables = unit.tables();
    assert!(tables.nodes.iter().any(|node| matches!(node.kind, hir::Kind::Field { value, .. } if matches!(tables.nodes[value].kind, hir::Kind::Declared(_)))));
}

#[test]
fn indexed_sum_entries_visit_only_the_matching_constructor() {
    let module = parse(lex("type Choice<A> { Pick(value: A), Empty }\nf: Choice<Integer> -> Choice<U8> = x => x")).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    check_indices(&unit);
    assert!(unit.plan.iter().any(|entry| entry.path
        == [hir::Projection::CaseField {
            constructor: 0,
            field: 0
        }]));
}

#[test]
fn indexed_nested_lifts_keep_the_remainder_type() {
    let module = parse(lex("Just x = Just 1\nJust y = Just 2\nx + y")).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    check_indices(&unit);
    let tables = unit.tables();
    for node in &tables.nodes {
        if let hir::Kind::Lift { body, .. } = node.kind {
            let hir::Kind::Block(parts) = &tables.nodes[body].kind else {
                panic!("lift remainder")
            };
            assert_eq!(
                tables.nodes[body].ty,
                tables.nodes[*parts.last().unwrap()].ty
            );
        }
    }
}

#[test]
fn indexed_main_free_meanings_are_not_hidden_arguments() {
    for source in ["[]", "Nothing", "([], Nothing)"] {
        let module = parse(lex(source)).unwrap();
        let unit = check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap();
        assert_ne!(unit.parameters, [] as [usize; 0]);
        check_indices(&unit);
    }
}

#[test]
fn a_whole_fraction_at_an_integer_place_is_handed_over_as_the_integer() {
    let unit = |source: &str| {
        let module = parse(lex(source)).unwrap();
        check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap()
    };
    let integer = unit("n: U8 = 2.0");
    let tables = integer.tables();
    assert!(
        tables.nodes.iter().any(|node| matches!(
            &node.kind,
            hir::Kind::Literal { form: hir::Form::Whole { magnitude, negative: false, .. }, .. }
                if *magnitude == fipe::token::Magnitude::from(2)
        )),
        "{:?}",
        tables.nodes
    );
    assert!(!tables.nodes.iter().any(|node| matches!(
        node.kind,
        hir::Kind::Literal {
            form: hir::Form::Fraction { .. },
            ..
        }
    )));
    let float = unit("x: F64 = 2.0");
    let tables = float.tables();
    assert!(tables.nodes.iter().any(|node| matches!(
        node.kind,
        hir::Kind::Literal {
            form: hir::Form::Fraction { .. },
            ..
        }
    )));
}

#[test]
fn operands_past_the_spot_list_lower_to_a_call_of_the_bound_call() {
    let module = parse(lex("g = a => { b => a + b }\ng 1 2")).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let outer = &tables.nodes[*unit.main.last().unwrap()];
    let hir::Kind::Call {
        callee, supplies, ..
    } = &outer.kind
    else {
        panic!("{:?}", outer.kind)
    };
    assert_eq!(supplies.len(), 1);
    let inner = &tables.nodes[*callee];
    assert!(
        matches!(inner.ty, hir::Type::Function { .. }),
        "{:?}",
        inner.ty
    );
    assert!(matches!(
        &inner.kind,
        hir::Kind::Call { supplies, .. } if supplies.len() == 1
    ));
}

#[test]
fn a_literal_pattern_lays_out_the_bool_its_equality_yields() {
    let module =
        parse(lex("f: Integer -> String = { 0 => \"a\", _ => \"b\" }"))
            .unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let bool = tables
        .meanings
        .iter()
        .find(|meaning| meaning.label == "Bool")
        .expect("the equality yields a Bool");
    let labels: Vec<_> = bool
        .constructors
        .iter()
        .map(|constructor| constructor.label.as_str())
        .collect();
    assert_eq!(labels, ["True", "False"]);
}

#[test]
fn owner_receiverless_rows_share_receiver_and_selected_type_arguments() {
    let mut declarations = Declarations::new();
    declarations.module("csv", "pub make: () -> a").unwrap();
    let source="use csv\ntype W<T>: Zero & Add { value: T }\nimpl W<a>: Zero { zero = csv.make () }\nimpl W<a>: Add { add = other self => self }\nxs: Vec<W<Integer>> = []\nys: Vec<W<String>> = []\n(xs | sum, ys | sum)";
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let tables = unit.tables();
    let rows:Vec<_>=tables.dispatch.iter().filter(|d|d.label=="zero").flat_map(|d|&d.rows).filter(|r|matches!(&r.receiver,hir::Type::Meaning{index,..}if tables.meanings[*index].label=="W")).collect();
    assert!(!rows.is_empty());
    for row in rows {
        let hir::Type::Meaning { arguments, .. } = &row.receiver else {
            unreachable!()
        };
        let hir::Implementation::Definition { meanings, .. } = &row.target
        else {
            panic!("written zero target")
        };
        assert_eq!(
            meanings, arguments,
            "owner/result target correlation: {row:?}"
        );
    }
}
