use fipe::{check, decl::Declarations, hir, lex::lex, parse::parse};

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
fn indexed_raw_records_keep_instantiated_defaults() {
    let module = parse(lex(
        "type Point { x: Integer, y: Integer = x }\nPoint { x: 3 }",
    ))
    .unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    assert!(unit.tables().nodes.iter().any(|node| matches!(&node.kind, hir::Kind::Call { defaults, .. } if defaults.len() == 1)));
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
fn indexed_documentation_examples() {
    let mut declarations = Declarations::new();
    declarations
        .commands(include_str!("../fixtures/host/commands.fipe"))
        .unwrap();
    for (name, source) in [
        ("fs", include_str!("../fixtures/host/fs.fipe")),
        ("sys", include_str!("../fixtures/host/sys.fipe")),
        ("cli", include_str!("../fixtures/host/cli.fipe")),
        ("text", include_str!("../fixtures/host/text.fipe")),
    ] {
        declarations.module(name, source).unwrap();
    }
    let geometry = parse(lex(include_str!(
        "../../Documentation/examples/geometry.fipe"
    )))
    .unwrap();
    let files = [(String::from("geometry"), geometry)];
    for source in [
        include_str!("../../Documentation/examples/01-files.fipe"),
        include_str!("../../Documentation/examples/02-outcomes.fipe"),
        include_str!("../../Documentation/examples/03-types.fipe"),
        include_str!("../../Documentation/examples/04-text.fipe"),
        include_str!("../../Documentation/examples/05-modules.fipe"),
        include_str!("../../Documentation/examples/geometry.fipe"),
    ] {
        let module = parse(lex(source)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &files,
            check::Options::default(),
        )
        .unwrap();
        check_indices(&unit);
    }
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
fn indexed_local_defaults_keep_each_call_and_lexical_scope() {
    {
        let source = "copy = x (other = x) => other\n(copy 1, copy \"text\")";
        let module = parse(lex(source)).unwrap();
        let unit = check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap();
        let tables = unit.tables();
        let mut calls = Vec::new();
        for node in &tables.nodes {
            if let hir::Kind::Call {
                slots, defaults, ..
            } = &node.kind
            {
                for (spot, value) in defaults {
                    if let hir::Kind::Local { slot, .. } =
                        tables.nodes[*value].kind
                    {
                        assert!(slots[..*spot].contains(&slot));
                        calls.push(slot);
                    }
                }
            }
        }
        assert_eq!(calls.len(), 2);
        assert_ne!(calls[0], calls[1]);
    }
}

#[test]
fn defaults_reject_enclosing_function_locals_at_the_name() {
    let source = "outer = x => (copy = (other = x) => other\ncopy)";
    let module = parse(lex(source)).unwrap();
    let errors = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap_err();
    assert!(errors.iter().any(|error| matches!(error, check::Error::Resolve(error) if error.reason == fipe::resolve::Reason::DefaultScope && &source[error.span.start..error.span.end] == "x")));
    for source in [
        "value = 7\ncopy = (other = value) => other\ncopy",
        "copy = x (other = x) => other\ncopy 1",
    ] {
        let module = parse(lex(source)).unwrap();
        check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap();
    }
}

#[test]
fn a_default_naming_its_own_binding_is_refused_before_lowering() {
    for source in [
        "f = (n = f) => n\nf",
        "h = (n = 1) (m = h) => n + m\nh",
        "a = (n = 1) (m = (a 2)) => n + m",
    ] {
        let module = parse(lex(source)).unwrap();
        let errors = check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap_err();
        assert!(
            errors.iter().any(|error| matches!(
                error,
                check::Error::Resolve(error)
                    if error.reason == fipe::resolve::Reason::SelfDefault
            )),
            "{source}: {errors:?}"
        );
    }
}

#[test]
fn no_derived_constructor_outside_over_a_private_field_without_default() {
    let file = parse(lex("pub type Hidden { pub x: I64, secret: U64 }\n\
         pub type Filled { pub x: I64, secret: U64 = 1 }\n\
         pub type Listed { pub x: I64, secret: Vec<U8> }\n\
         pub w = Hidden 1 2"))
    .unwrap();
    let files = [("pq".to_string(), file)];
    let refused = |source: &str| {
        let module = parse(lex(source)).unwrap();
        let errors = check::check(
            &module,
            &Declarations::new(),
            &files,
            check::Options::default(),
        )
        .unwrap_err();
        let [check::Error::Type(error)] = errors.as_slice() else {
            panic!("{source}: {errors:?}")
        };
        assert_eq!(
            error.reason,
            fipe::infer::Reason::NoConstructor {
                field: "secret".into()
            },
            "{source}"
        );
        source[error.span.start..error.span.end].to_string()
    };
    assert_eq!(refused("use pq\npq.Hidden 1"), "pq.Hidden");
    assert_eq!(refused("use pq\nhh = pq.Hidden 1"), "pq.Hidden");
    assert_eq!(refused("use pq\npq.Hidden { x: 1 }"), "pq.Hidden { x: 1 }");
    // Every private field defaults, by declaration or by type: the
    // constructor exists outside, and the module's own value is fine.
    for source in ["use pq\npq.Filled 1", "use pq\npq.Listed 1", "use pq\npq.w"]
    {
        let module = parse(lex(source)).unwrap();
        check::check(
            &module,
            &Declarations::new(),
            &files,
            check::Options::default(),
        )
        .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    }
}

#[test]
fn indexed_constant_defaults_share_nodes() {
    let mut declarations = Declarations::new();
    declarations
        .commands("copy: (value: Integer = 7) -> Integer")
        .unwrap();
    let module = parse(lex("copy\ncopy")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let tables = unit.tables();
    let defaults: Vec<_> = unit
        .main
        .iter()
        .map(|index| {
            let hir::Kind::Call { defaults, .. } = &tables.nodes[*index].kind
            else {
                panic!("default call")
            };
            defaults[0].1
        })
        .collect();
    assert_eq!(defaults.len(), 2);
    assert_eq!(defaults[0], defaults[1]);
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

/// The host input's and each host reply's entry name an entry.
fn check_carried_entries(unit: &hir::Unit, tables: &hir::Tables) {
    let named = |entry: Option<usize>| {
        entry.is_none_or(|entry| entry < tables.entries.len())
    };
    assert!(named(unit.input), "input entry {:?}", unit.input);
    for declaration in &tables.declarations {
        assert!(named(declaration.reply), "reply entry {declaration:?}");
    }
}

fn check_indices(unit: &hir::Unit) {
    let tables = unit.tables();
    check_carried_entries(unit, &tables);
    // A host reply's or host input's entry is carried by its declaration
    // or by the unit and entered where the call returns or the input
    // arrives, not by an `Enter` node.
    for (index, entry) in tables.entries.iter().enumerate() {
        let carried = unit.input == Some(index)
            || tables
                .declarations
                .iter()
                .any(|declaration| declaration.reply == Some(index));
        assert!(carried || tables.nodes.iter().any(|node| matches!(node.kind, hir::Kind::Enter { entry, .. } if entry == index)), "unattached entry: {entry:?}");
    }
    for index in &unit.main {
        assert!(*index < tables.nodes.len());
    }
    for definition in &tables.definitions {
        assert!(definition.body < tables.nodes.len());
        assert!(definition.slot < tables.slots.len());
        assert!(definition.namespace < tables.namespaces.len());
        assert!(definition
            .hidden
            .iter()
            .all(|p| definition.parameters.contains(p)));
    }
    check_tables(&tables);
    for node in &tables.nodes {
        if let hir::Kind::Definition { meanings, .. }
        | hir::Kind::Local { meanings, .. }
        | hir::Kind::Capture { meanings, .. } = &node.kind
        {
            assert!(meanings
                .iter()
                .all(|ty| !uses_parameters(ty, &unit.parameters)));
        }
        check_edges(&tables, &node.kind);
        check_type(&tables, &node.ty);
        assert!(node.namespace < tables.namespaces.len());
        match &node.kind {
            hir::Kind::Call {
                callee,
                slots,
                supplies,
                defaults,
                open,
            } => check_call(
                &tables, node, *callee, slots, supplies, defaults, open,
            ),
            hir::Kind::Local { slot, meanings }
            | hir::Kind::Capture { slot, meanings } => {
                assert!(*slot < tables.slots.len());
                assert_eq!(meanings.len(), tables.slots[*slot].hidden.len());
            }
            hir::Kind::Definition { index, meanings } => {
                assert!(*index < tables.definitions.len());
                assert_eq!(
                    meanings.len(),
                    tables.definitions[*index].hidden.len()
                );
            }
            hir::Kind::Declared(index) => {
                assert!(*index < tables.declarations.len());
            }
            hir::Kind::Construct {
                meaning,
                constructor,
                fields,
            } => {
                let layout =
                    &tables.meanings[*meaning].constructors[*constructor];
                assert_eq!(
                    fields.len(),
                    layout.fields.len(),
                    "{}",
                    layout.label
                );
                for field in fields {
                    assert!(*field < tables.nodes.len());
                }
            }
            hir::Kind::Function {
                parameters,
                hidden,
                captures,
                arms,
            } => {
                assert!(hidden.iter().all(|p| parameters.contains(p)));
                for slot in captures {
                    assert!(*slot < tables.slots.len());
                }
                for arm in arms {
                    assert!(arm.body < tables.nodes.len());
                    assert!(arm
                        .guard
                        .is_none_or(|guard| guard < tables.nodes.len()));
                }
            }
            _ => (),
        }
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

fn check_call(
    tables: &hir::Tables,
    node: &hir::Node,
    callee: usize,
    slots: &[usize],
    supplies: &[hir::Supply],
    defaults: &[(usize, usize)],
    open: &[usize],
) {
    assert!(callee < tables.nodes.len());
    for slot in slots {
        assert!(*slot < tables.slots.len());
    }
    let mut filled = vec![false; slots.len()];
    for supply in supplies {
        assert!(supply.value < tables.nodes.len());
        assert!(supply.spot < slots.len());
        assert!(!filled[supply.spot] || supply.element);
        filled[supply.spot] = true;
    }
    for (spot, value) in defaults {
        assert!(*spot < slots.len());
        assert!(*value < tables.nodes.len());
        assert!(!filled[*spot]);
        filled[*spot] = true;
    }
    for spot in open {
        assert!(*spot < slots.len());
        assert!(!filled[*spot]);
        filled[*spot] = true;
    }
    assert!(filled.iter().all(|filled| *filled));
    let mut ty = &tables.nodes[callee].ty;
    let mut arity = 0;
    while let hir::Type::Function { result, .. } = ty {
        arity += 1;
        ty = result;
    }
    assert!(
        arity >= slots.len(),
        "call {:?}: {} spots, callee {:?} has {arity}",
        node.span,
        slots.len(),
        tables.nodes[callee]
    );
}

#[test]
fn indexed_field_defaults_select_written_default_members() {
    let module = parse(lex("type D: Default { value: Integer }\nimpl D: Default { default = Self 7 }\ntype Box { value: D }\nBox {}" )).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let defaults: Vec<_> = tables
        .nodes
        .iter()
        .filter_map(|node| {
            let hir::Kind::Call { defaults, .. } = &node.kind else {
                return None;
            };
            defaults
                .first()
                .map(|(_, index)| &tables.nodes[*index].kind)
        })
        .collect();
    assert!(defaults.iter().any(|kind| matches!(kind, hir::Kind::Definition { index, .. } if tables.definitions[*index].label == "default")));
}

#[test]
fn indexed_nested_defaults_keep_field_dependencies() {
    let source = "type Inner { x: Integer = 7, y: Integer = x }\ntype Outer { inner: Inner, copies: [Inner; 2] }\nOuter {}";
    let module = parse(lex(source)).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    check_indices(&unit);
    let tables = unit.tables();
    assert!(tables
        .nodes
        .iter()
        .any(|node| matches!(node.kind, hir::Kind::Repeat { .. })));
    let mut records = 0;
    for node in &tables.nodes {
        let hir::Kind::Call {
            slots,
            defaults,
            callee,
            ..
        } = &node.kind
        else {
            continue;
        };
        let hir::Kind::Constructor { meaning, .. } = tables.nodes[*callee].kind
        else {
            continue;
        };
        if tables.meanings[meaning].label != "Inner" {
            continue;
        }
        records += 1;
        assert_eq!(defaults.len(), 2);
        let value = defaults[1].1;
        assert!(
            matches!(tables.nodes[value].kind, hir::Kind::Local { slot, .. } if slot == slots[0])
        );
    }
    assert_eq!(records, 2);
}

#[test]
fn indexed_private_constructor_fields_keep_defaults() {
    let file = parse(lex(
        "pub type Record { secret: Integer = 7, pub value: Integer }",
    ))
    .unwrap();
    let module = parse(lex("use data\ndata.Record 3")).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[("data".into(), file)],
        check::Options::default(),
    )
    .unwrap();
    check_indices(&unit);
    let tables = unit.tables();
    let node = &tables.nodes[*unit.main.last().unwrap()];
    let hir::Kind::Call {
        slots,
        defaults,
        callee,
        ..
    } = &node.kind
    else {
        panic!("constructor call")
    };
    assert_eq!(slots.len(), 2);
    assert_eq!(defaults.len(), 1);
    let hir::Kind::Constructor { fields, .. } = &tables.nodes[*callee].kind
    else {
        panic!("raw constructor")
    };
    assert_eq!(fields, &[1, 0]);
}

#[test]
fn indexed_derived_defaults_construct_written_field_values() {
    let module =
        parse(lex("type D: Default { value: Integer = 7 }\nD.default"))
            .unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    check_indices(&unit);
    let tables = unit.tables();
    assert!(tables.nodes.iter().any(|node| matches!(&node.kind, hir::Kind::Call { callee, defaults, .. } if defaults.len() == 1 && matches!(tables.nodes[*callee].kind, hir::Kind::Constructor { .. }))));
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

fn check_type(tables: &hir::Tables, ty: &hir::Type) {
    match ty {
        hir::Type::Meaning { index, arguments } => {
            assert!(*index < tables.meanings.len());
            for ty in arguments {
                check_type(tables, ty);
            }
        }
        hir::Type::Session(index) => {
            assert!(*index < tables.session_meanings.len());
        }
        hir::Type::Function { parameter, result }
        | hir::Type::Array {
            element: parameter,
            length: result,
        } => {
            check_type(tables, parameter);
            check_type(tables, result);
        }
        hir::Type::Tuple(parts)
        | hir::Type::Packed(parts)
        | hir::Type::All(parts)
        | hir::Type::Sum(parts) => {
            for ty in parts {
                check_type(tables, ty);
            }
        }
        hir::Type::Not(ty) => check_type(tables, ty),
        hir::Type::Unit | hir::Type::Parameter(_) | hir::Type::Number(_) => (),
    }
}

fn check_tables(tables: &hir::Tables) {
    for meaning in &tables.meanings {
        assert!(meaning.namespace < tables.namespaces.len());
        for field in meaning
            .constructors
            .iter()
            .flat_map(|constructor| &constructor.fields)
        {
            check_type(tables, &field.ty);
        }
    }
    for slot in &tables.slots {
        check_type(tables, &slot.ty);
        assert!(slot
            .definition
            .is_none_or(|index| index < tables.definitions.len()));
    }
    for declaration in &tables.declarations {
        assert!(declaration.namespace < tables.namespaces.len());
        check_type(tables, &declaration.ty);
    }
    for module in &tables.modules {
        for node in &module.lines {
            assert!(*node < tables.nodes.len());
        }
    }
    for test in &tables.tests {
        assert!(test.namespace < tables.namespaces.len());
        assert!(test.body < tables.nodes.len());
        assert!(test.self_slot < tables.slots.len());
    }
    for entry in &tables.entries {
        assert!(entry.namespace < tables.namespaces.len());
        check_predicate(tables, &entry.predicate);
    }
    for row in tables.dispatch.iter().flat_map(|dispatch| &dispatch.rows) {
        check_type(tables, &row.receiver);
        if let Some(argument) = &row.argument {
            check_type(tables, argument);
        }
        match &row.target {
            hir::Implementation::Field(index) => {
                let hir::Type::Meaning { index: meaning, .. } = &row.receiver
                else {
                    panic!("field receiver")
                };
                assert!(
                    *index
                        < tables.meanings[*meaning].constructors[0]
                            .fields
                            .len()
                );
            }
            hir::Implementation::Definition { index, meanings } => {
                assert!(*index < tables.definitions.len());
                assert_eq!(
                    meanings.len(),
                    tables.definitions[*index].hidden.len()
                );
                for ty in meanings {
                    check_type(tables, ty);
                }
            }
            hir::Implementation::Declared(index) => {
                assert!(*index < tables.declarations.len());
            }
            hir::Implementation::Derived { ty, .. } => check_type(tables, ty),
        }
    }
    for ty in tables.session_meanings.iter().flatten() {
        check_type(tables, ty);
    }
}

fn check_predicate(tables: &hir::Tables, predicate: &hir::Predicate) {
    match predicate {
        hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
            for part in parts {
                check_predicate(tables, part);
            }
        }
        hir::Predicate::Not(part) => check_predicate(tables, part),
        hir::Predicate::Test { index, meanings } => {
            assert!(*index < tables.tests.len());
            assert_eq!(meanings.len(), tables.tests[*index].parameters.len());
            for ty in meanings {
                check_type(tables, ty);
            }
        }
        hir::Predicate::Function { parameter, result } => {
            check_predicate(tables, parameter);
            check_predicate(tables, result);
        }
        hir::Predicate::Nonzero { .. } => (),
    }
}

fn check_pattern(tables: &hir::Tables, pattern: &hir::Pattern) {
    match &pattern.kind {
        hir::PatternKind::Any => (),
        hir::PatternKind::Slot(slot) => assert!(*slot < tables.slots.len()),
        hir::PatternKind::Literal {
            value,
            equality,
            self_spot,
        } => {
            assert!(*value < tables.nodes.len());
            assert!(*equality < tables.nodes.len());
            assert!(*self_spot < 2);
        }
        hir::PatternKind::Constructor {
            meaning,
            constructor,
            parts,
        } => {
            assert!(
                *constructor < tables.meanings[*meaning].constructors.len()
            );
            for part in parts {
                check_pattern(tables, part);
            }
        }
        hir::PatternKind::Record {
            meaning,
            constructor,
            fields,
        } => {
            let layout = &tables.meanings[*meaning].constructors[*constructor];
            for (index, part) in fields {
                assert!(*index < layout.fields.len());
                check_pattern(tables, part);
            }
        }
        hir::PatternKind::Side { payload, .. } => {
            if let Some(payload) = payload {
                check_pattern(tables, payload);
            }
        }
        hir::PatternKind::Gate { predicate, payload } => {
            check_predicate(tables, predicate);
            check_pattern(tables, payload);
        }
        hir::PatternKind::Tag { meaning, payload } => {
            assert!(*meaning < tables.meanings.len());
            check_pattern(tables, payload);
        }
        hir::PatternKind::Tuple(parts) | hir::PatternKind::List(parts) => {
            for part in parts {
                check_pattern(tables, part);
            }
        }
    }
}

fn check_value_edges(tables: &hir::Tables, kind: &hir::Kind) {
    let node = |index: usize| assert!(index < tables.nodes.len());
    match kind {
        hir::Kind::Timing { value, .. }
        | hir::Kind::Ordering { value, .. }
        | hir::Kind::Field { value, .. } => node(*value),
        hir::Kind::Literal { reader, .. } => {
            if let Some(reader) = reader {
                node(*reader);
            }
        }
        hir::Kind::Local { meanings, .. }
        | hir::Kind::Capture { meanings, .. }
        | hir::Kind::Definition { meanings, .. } => {
            for ty in meanings {
                check_type(tables, ty);
            }
        }
        hir::Kind::Declared(_)
        | hir::Kind::Call { .. }
        | hir::Kind::Construct { .. }
        | hir::Kind::Convert { .. }
        | hir::Kind::Cast { .. }
        | hir::Kind::Function { .. } => (),
        hir::Kind::Derived { ty, .. } => check_type(tables, ty),
        hir::Kind::Constructor {
            meaning,
            constructor,
            fields,
        } => {
            let layout = &tables.meanings[*meaning].constructors[*constructor];
            for field in fields {
                assert!(*field < layout.fields.len());
            }
        }
        hir::Kind::Tuple(parts)
        | hir::Kind::Array(parts)
        | hir::Kind::Block(parts) => {
            for part in parts {
                node(*part);
            }
        }
        hir::Kind::Repeat { value, length } => {
            node(*value);
            check_type(tables, length);
        }
        hir::Kind::Dispatch { receiver, member } => {
            assert!(*member < tables.dispatch.len());
            match receiver {
                hir::Receiver::Value(value) => node(*value),
                hir::Receiver::Meaning(ty) => check_type(tables, ty),
            }
        }
        hir::Kind::If {
            condition,
            then_body,
            else_body,
        } => {
            node(*condition);
            node(*then_body);
            node(*else_body);
        }
        hir::Kind::Bind { pattern, value } => {
            node(*value);
            check_pattern(tables, pattern);
        }
        hir::Kind::With { key, value, body } => {
            assert!(*key < tables.keys.len());
            node(*value);
            node(*body);
        }
        hir::Kind::Lift {
            pattern,
            value,
            body,
            ..
        } => {
            check_pattern(tables, pattern);
            node(*value);
            node(*body);
        }
        hir::Kind::Pipe { left, stage }
        | hir::Kind::Marked { left, stage, .. } => {
            node(*left);
            node(*stage);
        }
        hir::Kind::Or { left, right, .. }
        | hir::Kind::And { left, right, .. } => {
            node(*left);
            node(*right);
        }
        hir::Kind::Pack { tag, value } => {
            check_type(tables, tag);
            node(*value);
        }
        hir::Kind::Enter { entry, value } => {
            assert!(*entry < tables.entries.len());
            node(*value);
        }
    }
}

fn check_edges(tables: &hir::Tables, kind: &hir::Kind) {
    let node = |index: usize| assert!(index < tables.nodes.len());
    match kind {
        hir::Kind::Convert {
            callee,
            from,
            to,
            parameter,
            target,
            ..
        } => {
            if let Some(callee) = callee {
                node(*callee);
            }
            check_type(tables, from);
            check_type(tables, to);
            check_predicate(tables, parameter);
            check_predicate(tables, target);
        }
        hir::Kind::Cast {
            operation,
            from,
            to,
            value,
            ..
        } => {
            node(*value);
            if let Some(operation) = operation {
                node(*operation);
            }
            check_type(tables, from);
            check_type(tables, to);
        }
        hir::Kind::Function { arms, .. } => {
            for pattern in arms.iter().flat_map(|arm| &arm.patterns) {
                check_pattern(tables, pattern);
            }
        }
        _ => check_value_edges(tables, kind),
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
fn indexed_bare_argument_words_keep_text_values() {
    let mut declarations = Declarations::new();
    declarations
        .commands(include_str!("../fixtures/host/commands.fipe"))
        .unwrap();
    let module = parse(lex("find x |: cat")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    check_indices(&unit);
}

fn uses_parameters(ty: &hir::Type, parameters: &[usize]) -> bool {
    match ty {
        hir::Type::Parameter(index) => parameters.contains(index),
        hir::Type::Meaning { arguments, .. }
        | hir::Type::Tuple(arguments)
        | hir::Type::Packed(arguments)
        | hir::Type::All(arguments)
        | hir::Type::Sum(arguments) => {
            arguments.iter().any(|ty| uses_parameters(ty, parameters))
        }
        hir::Type::Function { parameter, result }
        | hir::Type::Array {
            element: parameter,
            length: result,
        } => {
            uses_parameters(parameter, parameters)
                || uses_parameters(result, parameters)
        }
        hir::Type::Not(inner) => uses_parameters(inner, parameters),
        hir::Type::Unit | hir::Type::Session(_) | hir::Type::Number(_) => false,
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
fn resource_classification_reaches_real_ir_without_running_acquisition() {
    let mut declarations = Declarations::new();
    declarations.module("csv", "pub type resource Table\npub acquire: Vec<U8> -> Table\npub inspect: Table -> Vec<(String * String * Bool)>").unwrap();
    for source in ["1", "use csv\nf = bytes => csv.acquire bytes"] {
        let module = parse(lex(source)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let tables = unit.tables();
        assert!(tables.has_resources);
        let table = tables.meanings.iter().find(|m| m.label == "Table");
        if source == "1" {
            assert!(table.is_none());
        } else {
            let table = table.unwrap();
            assert!(table.resource);
            assert!(table.constructors.is_empty());
            assert_eq!(tables.namespaces[table.namespace], "csv");
        }
    }
    let mut ordinary = Declarations::new();
    ordinary.module("data", "pub type Packet").unwrap();
    let module = parse(lex("1")).unwrap();
    assert!(
        !check::check(&module, &ordinary, &[], check::Options::default())
            .unwrap()
            .tables()
            .has_resources
    );
}

#[test]
fn resource_generic_module_and_unit_arguments_keep_checked_shapes() {
    let mut declarations = Declarations::new();
    declarations.module("full.api", "pub ping: ()").unwrap();
    declarations.commands("pub type resource Rd<Api>\npub unit: Rd<()>\npub module: Rd<full.api>\npub nested: Rd<Vec<(Integer * Bool)>>").unwrap();
    let module = parse(lex("f = _ => (unit, module, nested)")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let tables = unit.tables();
    assert!(tables.has_resources);
    let rd = tables
        .meanings
        .iter()
        .position(|m| m.label == "Rd")
        .unwrap();
    assert!(tables.meanings[rd].resource);
    assert_eq!(tables.meanings[rd].parameters.len(), 1);
    let arguments: Vec<_> = tables
        .declarations
        .iter()
        .filter_map(|d| match &d.ty {
            hir::Type::Meaning { index, arguments } if *index == rd => {
                Some(arguments)
            }
            _ => None,
        })
        .collect();
    assert!(arguments.iter().any(|a| a.as_slice() == [hir::Type::Unit]));
    assert!(arguments.iter().any(|a| matches!(a.as_slice(), [hir::Type::Meaning { index, .. }] if tables.meanings[*index].label == "full.api" && !tables.meanings[*index].resource)));
    assert!(arguments.iter().any(|a| matches!(a.as_slice(), [hir::Type::Meaning { index, arguments }] if tables.meanings[*index].label == "Vec" && matches!(arguments.as_slice(), [hir::Type::Tuple(parts)] if matches!(parts.as_slice(), [hir::Type::Meaning { index: integer, arguments: ia }, hir::Type::Meaning { index: boolean, arguments: ba }] if tables.meanings[*integer].label == "Integer" && ia.is_empty() && tables.meanings[*boolean].label == "Bool" && ba.is_empty())))));
    assert_eq!(arguments.len(), 3);
}

#[test]
fn resource_host_module_argument_precedes_unused_forbidden_file_parent() {
    let mut declarations = Declarations::new();
    declarations.module("text.open", "pub ping: ()").unwrap();
    declarations
        .commands("pub type resource Rd<Api>\npub get: Rd<text.open>")
        .unwrap();
    let files = vec![(
        "text".into(),
        parse(lex("pub type resource Forbidden")).unwrap(),
    )];
    let module = parse(lex("f = _ => get")).unwrap();
    let unit =
        check::check(&module, &declarations, &files, check::Options::default())
            .unwrap();
    let tables = unit.tables();
    let declared = tables
        .declarations
        .iter()
        .find(|declared| declared.label == "get")
        .unwrap();
    let hir::Type::Meaning { index, arguments } = &declared.ty else {
        panic!("{:?}", declared.ty)
    };
    assert!(tables.meanings[*index].resource);
    let [hir::Type::Meaning { index, arguments }] = arguments.as_slice() else {
        panic!("{arguments:?}")
    };
    assert!(arguments.is_empty());
    let marker = &tables.meanings[*index];
    assert_eq!(marker.label, "text.open");
    assert_eq!(tables.namespaces[marker.namespace], "text.open");
    assert!(!marker.resource);
    assert!(marker.constructors.is_empty());
    assert!(tables
        .meanings
        .iter()
        .all(|meaning| tables.namespaces[meaning.namespace] != "text"));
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
