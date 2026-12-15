//! Field projections and the adapters used to call receivers.

use super::*;

#[test]
fn field_dispatch_receiver_is_the_projection_argument() {
    let (unit, program) = program(
        "type Record { n: Integer }\nget = r => r.n\na = get (Record 4)\na + 1",
    );
    let tables = unit.tables();
    let fields: Vec<_> = tables
        .dispatch
        .iter()
        .filter(|member| member.label == "n")
        .flat_map(|member| &member.rows)
        .filter(|row| matches!(row.target, hir::Implementation::Field(0)))
        .collect();
    assert!(!fields.is_empty(), "actual checked field dispatch");
    assert!(fields.iter().all(|row| row.receiver_spot == Some(0)));
    assert!(
        program.bodies.iter().flat_map(|body| &body.blocks).any(
            |block| matches!(
                block.terminator,
                mir::Terminator::Call {
                    callee: mir::Callee::Dispatch {
                        witness: mir::Witness::Value(_),
                        ..
                    },
                    ..
                }
            )
        ),
        "the generic accessor must retain its value receiver witness"
    );
}

#[test]
fn field_dispatch_receiver_projects_a_function_typed_temporary_before_calling()
{
    let (_, program) = program(
        "type F { op: Integer -> Integer }\nf = F (x => x + 1)\nf.op 7",
    );
    let mut projected = false;
    for body in &program.bodies {
        for block in &body.blocks {
            let mut locals = block.statements.iter().filter_map(|statement| {
                let mir::Statement::Assign(local, mir::Rvalue::Field(_, 0)) =
                    statement
                else {
                    return None;
                };
                matches!(body.locals[*local].ty, hir::Type::Function { .. })
                    .then_some(*local)
            });
            if let mir::Terminator::Call {
                callee: mir::Callee::Value(mir::Operand::Local(local)),
                args,
                ..
            } = &block.terminator
            {
                if locals.any(|projected| projected == *local) {
                    assert_eq!(args.len(), 1);
                    projected = true;
                }
            }
        }
    }
    assert!(projected, "project the callable into its Function-typed local, then use the normal call continuation");
}

#[test]
fn receiver_adapter_static_open_spots_are_direct_definition_calls() {
    let source = "type M { n: Integer }\nimpl M { op = a b self => self.n + a * 10 + b }\np = M.op --self (M 2)\np 3 4";
    let module = parse(lex(source)).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    assert!(!unit.tables().nodes.iter().any(|node| matches!(
        &node.kind,
        hir::Kind::Dispatch {
            receiver: hir::Receiver::Meaning(_),
            ..
        }
    )));
    assert!(unit.tables().nodes.iter().any(|node| matches!(&node.kind, hir::Kind::Call { open, .. } if open.len() == 2)));
    let program = check::program(&unit);
    assert!(program.receiver_adapters.is_empty());
    assert!(program.bodies.iter().flat_map(|body| &body.blocks).any(
        |block| matches!(
            &block.terminator,
            mir::Terminator::Call {
                callee: mir::Callee::Body(_),
                ..
            }
        )
    ));
}

#[test]
fn receiver_adapter_uses_raw_formals_and_fresh_nonphantom_context_id() {
    let source = "type M<T> { n: Integer }\nimpl M<U> { op = a b self => self.n + a * 10 + b }\nget = m => m.op\nx: M<Integer> = M 2\n(get x) 3 4";
    let module = parse(lex(source)).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    let program = check::program(&unit);
    let tables = program.tables.borrow();
    let adapter = program
        .receiver_adapters
        .iter()
        .find(|adapter| tables.dispatch[adapter.member].label == "op")
        .unwrap();
    let mir::ReceiverTarget::Definition(index) = adapter.target else {
        panic!("definition")
    };
    let raw_index = program.definitions[index].unwrap();
    let raw = &program.bodies[raw_index];
    let body = &program.bodies[adapter.body];
    assert_eq!(raw.arity, 3);
    assert_eq!(body.arity, raw.arity);
    assert!(
        raw.hidden.is_empty(),
        "ordinary phantom owner is not forced hidden"
    );
    assert_eq!(body.hidden.len(), 1);
    let hir::Type::Meaning { arguments, .. } =
        &tables.dispatch[adapter.member].rows[adapter.row].receiver
    else {
        panic!("M receiver")
    };
    assert!(!arguments
        .iter()
        .any(|ty| *ty == hir::Type::Parameter(body.hidden[0])));
    assert!(body.blocks.iter().any(|block| matches!(&block.terminator, mir::Terminator::Call { callee: mir::Callee::Body(target), args, meanings, .. } if *target == raw_index && args == &[mir::Operand::Local(2), mir::Operand::Local(3), mir::Operand::Local(1)] && meanings.is_empty())));
    assert_eq!(program.receiver_contexts.len(), program.bodies.len());
    assert!(program.receiver_contexts[adapter.body].is_some());
}
