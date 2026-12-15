//! Conversion calls, declared operators and reply dependencies.

use super::*;

#[test]
fn marked_payload_conversion_preserves_outcome_switch() {
    for source in [
        "take: Vec<U8> -> Integer = xs => len xs\nr: Result<String, String> = Ok \"abc\"\nr |: take",
        "take: Vec<U8> -> Integer = xs => len xs\nr: Result<String, String> = Err \"abc\"\nr |! take",
        "take: Vec<U8> -> Integer = xs => len xs\nr: Result<String, String> = Ok \"abc\"\nr |: (x => take x)",
    ] {
        let (unit, _) = program(source);
        let tables = unit.tables();
        let left = tables.nodes.iter().find_map(|node| match &node.kind {
            hir::Kind::Marked { left, .. } => Some(*left),
            _ => None,
        }).expect("marked pipe");
        assert!(!matches!(tables.nodes[left].kind, hir::Kind::Cast { .. }));
    }
}

#[test]
fn overloaded_conversion_call_selects_each_source_at_its_call() {
    let source = "type P: From<Integer> & From<String> { n: Integer }\nimpl P: From<Integer> { from: Integer -> Self = n => Self n }\nimpl P: From<String> { from: String -> Self = s => Self 0 }\n(P.from 1, P.from \"x\")";
    let (unit, _) = program(source);
    let tables = unit.tables();
    let mut bodies = Vec::new();
    for (text, expected) in
        [("P.from 1", "Integer"), ("P.from \"x\"", "String")]
    {
        let start = source.rfind(text).unwrap();
        let call = tables
            .nodes
            .iter()
            .find(|node| {
                node.span.start == start
                    && node.span.end == start + text.len()
                    && matches!(node.kind, hir::Kind::Call { .. })
            })
            .expect("the consuming call");
        let hir::Kind::Call {
            callee, supplies, ..
        } = &call.kind
        else {
            unreachable!()
        };
        assert_eq!(supplies.len(), 1);
        let hir::Kind::Convert {
            callee: Some(operation),
            from,
            ..
        } = &tables.nodes[*callee].kind
        else {
            panic!("the selected conversion")
        };
        let hir::Type::Meaning { index, .. } = from else {
            panic!("nominal source")
        };
        assert_eq!(tables.meanings[*index].label, expected);
        let hir::Kind::Definition { index, .. } = tables.nodes[*operation].kind
        else {
            panic!("written conversion body")
        };
        bodies.push(index);
        assert!(!tables.nodes.iter().any(|node| node.span.start == start
            && node.span.end == start + "P.from".len()));
    }
    assert_ne!(bodies[0], bodies[1]);
}

#[test]
fn declared_operator_function_result_has_an_inner_call_then_value_application()
{
    let mut host = Declarations::new();
    host.module(
        "host",
        "pub type M { pub n: Integer }\nimpl M { concat: (self: Self) -> a }",
    )
    .unwrap();
    let module=parse(lex("use host\ntext: String = \"x\"\nanswer: Integer = (host.M 7) ++ text\nanswer")).unwrap();
    let unit =
        check::check(&module, &host, &[], check::Options::default()).unwrap();
    let program = check::program(&unit);
    let tables = program.tables.borrow();
    let operation = tables
        .declarations
        .iter()
        .position(|declaration| declaration.label == "concat")
        .unwrap();
    let body = &program.bodies[program.main];
    let mut host_dest = None;
    let mut applied = false;
    for block in &body.blocks {
        if let mir::Terminator::Call {
            callee, args, dest, ..
        } = &block.terminator
        {
            if *callee == mir::Callee::Host(operation) {
                assert_eq!(args.len(), 1);
                let hir::Type::Function { parameter, result } =
                    &body.locals[*dest].ty
                else {
                    panic!("whole protocol Function")
                };
                assert!(
                    matches!(parameter.as_ref(),hir::Type::Meaning{index,..}if tables.meanings[*index].label=="String")
                );
                assert!(
                    matches!(result.as_ref(),hir::Type::Meaning{index,..}if tables.meanings[*index].label=="Integer")
                );
                host_dest = Some(*dest);
            }
            if let mir::Callee::Value(mir::Operand::Local(local)) = callee {
                let staged: Vec<_> = block
                    .statements
                    .iter()
                    .filter(|statement| {
                        !matches!(statement, mir::Statement::Charge(_))
                    })
                    .collect();
                let [mir::Statement::Assign(
                    private,
                    mir::Rvalue::Use(mir::Operand::Local(from)),
                ), mir::Statement::Assign(
                    argument,
                    mir::Rvalue::Use(mir::Operand::Global(0)),
                ), mir::Statement::Assign(
                    tuple,
                    mir::Rvalue::Admit { values, spot: 0 },
                ), mir::Statement::Assign(
                    callee_out,
                    mir::Rvalue::Field(mir::Operand::Local(callee_tuple), 0),
                ), mir::Statement::Assign(
                    argument_out,
                    mir::Rvalue::Field(mir::Operand::Local(argument_tuple), 1),
                )] = staged.as_slice()
                else {
                    panic!("the actual Host-returned function's private admission chain")
                };
                assert_eq!(Some(*from), host_dest);
                assert_eq!(
                    *values,
                    [
                        mir::Operand::Local(*private),
                        mir::Operand::Local(*argument)
                    ]
                );
                assert_eq!((callee_out, callee_tuple), (private, tuple));
                assert_eq!((argument_out, argument_tuple), (argument, tuple));
                assert_eq!(*local, *private);
                assert_eq!(args, &[mir::Operand::Local(*argument)]);
                applied = true;
            }
        }
    }
    assert!(host_dest.is_some() && applied);
}

#[test]
fn declared_reply_dependencies_keep_echo_and_structured_witnesses_but_not_sink_inputs(
) {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "host",
            "pub echo: a -> a\npub wrapped: a -> Maybe<a>\npub sink: a -> ()",
        )
        .expect("generic declared contracts");
    let module = parse(lex("use host\nforward = x => host.echo x\nstructured = x => host.wrapped x\nignore = x => host.sink x\nplain = x => x\n(forward 7, structured 7, ignore 7, plain 7)")).expect("wrappers");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("checked generic wrappers");
    let tables = unit.tables();
    for (label, count) in [
        ("forward", 1),
        ("structured", 1),
        ("ignore", 0),
        ("plain", 0),
    ] {
        let (index, definition) = tables
            .definitions
            .iter()
            .enumerate()
            .find(|(_, definition)| definition.label == label)
            .expect("actual wrapper definition");
        assert_eq!(
            definition.parameters.len(),
            1,
            "one actual generic variable for {label}"
        );
        assert_eq!(
            definition.hidden.len(),
            count,
            "only actual result-dependent witness for {label}"
        );
        assert!(tables.nodes.iter().any(|node| matches!(&node.kind, hir::Kind::Definition { index: target, meanings } if *target == index && meanings.len() == count && meanings.iter().all(|ty| matches!(ty, hir::Type::Meaning { index, arguments } if tables.meanings[*index].label == "Integer" && arguments.is_empty())))), "actual instantiated {label} reference preserves the expected witness count and Integer identity");
    }
    let program = check::program(&unit);
    assert!(!program.bodies.is_empty());
}
