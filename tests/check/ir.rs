//! Index checks for lowered programs and examples that read relative fixtures.

use fipe::{check, decl::Declarations, hir, lex::lex, parse::parse};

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

#[path = "ir/defaults.rs"]
mod defaults;
#[path = "ir/items.rs"]
mod items;
#[path = "ir/resources.rs"]
mod resources;
