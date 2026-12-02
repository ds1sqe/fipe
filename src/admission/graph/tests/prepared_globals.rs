use super::super::*;
use crate::{
    admission::{Limits, ProducerLimits, RunLimits},
    embed::Outcome,
    vm::Machine,
};
use alloc::boxed::Box;

#[test]
fn prepared_main_proves_stored_global_code_without_running_it() {
    prepared_main_global_code(false);
}

#[test]
fn prepared_main_proves_named_impl_lazy_global_without_running_it() {
    prepared_main_global_code(true);
}

fn prepared_main_global_code(lazy: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer")
        .unwrap();
    let mut source = crate::admission::producer::CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let text = if lazy {
        "use host\ntype P { x: Integer }\nimpl P { origin = Self (host.echo 7) }\nP.origin.x"
    } else {
        "use host\nlazy = host.echo 7\nlazy"
    };
    let Outcome::Done(report) = source.line(text) else {
        panic!(
            "original source publication does not execute runtime host code"
        );
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.executable().unwrap();
    let mut machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        code,
        &[],
        None,
        true,
        &setup,
    )
    .unwrap();
    let program = prepared.program();
    let definition = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| {
            definition.label == if lazy { "origin" } else { "lazy" }
        })
        .unwrap();
    let initializer = program.globals[definition];
    if lazy {
        let initializer = initializer.expect("actual named impl value has no line store and retains its lazy body");
        assert_ne!(program.main, initializer);
        assert_eq!(program.bodies[initializer].arity, 0);
        assert!(program.bodies[initializer].hidden.is_empty());
    } else {
        assert!(
            initializer.is_none(),
            "original stored global has no lazy initializer body"
        );
        assert!(program.bodies[program.main].blocks.iter().any(|block|
            block.statements.iter().any(|statement| matches!(statement,
                crate::mir::Statement::Store {definition: stored, ..} if *stored == definition))),
            "actual main stores this global after computing its source");
    }
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admission::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &setup,
    )
    .unwrap();
    let roots = InputRoots {
        callables: Vec::new(),
    };
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let trace = roots
        .calls_prepared(&prepared, &references, &machine, &meter)
        .unwrap();
    assert!(trace
        .contexts
        .iter()
        .any(|context| context.body == program.main));
    if let Some(initializer) = initializer {
        assert!(trace
            .contexts
            .iter()
            .any(|context| context.body == initializer));
    }
    let tables = program.tables.borrow();
    let echo = tables
        .declarations
        .iter()
        .position(|declaration| declaration.label == "echo")
        .unwrap();
    let call = trace.calls.iter().find(|call| call.complete && matches!(
        &program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(declaration), ..}
            | crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(declaration), ..}
                if *declaration == echo)).expect("the actual computing body joins the graph");
    let (_, contract) =
        crate::admission::machine::call_contract(program, call.site, &setup)
            .unwrap()
            .expect("original selected source use");
    assert_eq!(contract.member.name, "echo");
    assert!(contract.member.provider);
    let integer = prepared.prelude().integer.unwrap();
    assert!(
        matches!(call.shape.parameters(), [hir::Type::Meaning {index, arguments}]
        if *index == integer && arguments.is_empty())
    );
    assert!(
        matches!(call.shape.result(), hir::Type::Meaning {index, arguments}
        if *index == integer && arguments.is_empty())
    );
    drop(tables);
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
    let used = meter.charges();
    drop(trace);
    for limits in [
        RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        },
        RunLimits {
            nodes: used.nodes - 1,
            ..RunLimits::default()
        },
        RunLimits {
            edges: used.edges - 1,
            ..RunLimits::default()
        },
        RunLimits {
            work: used.work - 1,
            ..RunLimits::default()
        },
    ] {
        let exact = limits.nodes == used.nodes
            && limits.edges == used.edges
            && limits.work == used.work;
        let result = roots.calls_prepared(
            &prepared,
            &references,
            &machine,
            &Rc::new(RunMeter::new(limits)),
        );
        if exact {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result, Err(RunError::LimitExceeded { .. })));
        }
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }
    let ready = prepared.finish(&[], &setup).unwrap();
    let (program, owners, lease) = ready.install(&mut machine);
    let Outcome::Request(crate::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = crate::admission::machine::run_installed(&mut machine)
    else {
        panic!("original main executes only after installation");
    };
    assert_eq!(declaration, echo);
    assert!(matches!(arguments.as_slice(), [Value::Int(7)]));
    assert!(matches!(
        machine.reply(&program, crate::embed::Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(7)))
    ));
    if !lazy {
        let old = machine
            .globals()
            .find(|(index, _)| *index == definition)
            .unwrap()
            .1;
        let charged = machine.charged();
        let repeated = crate::admission::machine::prepare_program(
            &machine,
            &lease,
            &owners,
            Some(&lease.0.catalog),
            false,
            &setup,
        )
        .unwrap();
        let program = repeated.program();
        let references =
            crate::admission::machine::program_generation_references(
                program,
                repeated.shapes(),
                &[program.main],
                crate::admission::machine::ReferenceOrigins::Bodies(
                    repeated.owners(),
                ),
                &lease.0.catalog,
                &setup,
            )
            .unwrap();
        let mut trace = roots
            .calls_prepared(&repeated, &references, &machine, &setup)
            .unwrap();
        let context = trace
            .contexts
            .iter()
            .position(|context| context.body == program.main)
            .unwrap();
        let (block, statement) = program.bodies[program.main].blocks.iter().enumerate()
            .find_map(|(block, value)| value.statements.iter().position(|value|
                matches!(value, crate::mir::Statement::Store {definition: stored, ..}
                    if *stored == definition)).map(|statement| (block, statement))).unwrap();
        let probe = Rc::new(RunMeter::new(RunLimits::default()));
        let query = |before| OperandUse {
            default: None,
            context,
            block,
            before,
            operand: crate::mir::Operand::Global(definition),
            fields: Vec::new(),
        };
        let (before, complete) = trace
            .sources(program, &references, query(statement), &probe)
            .unwrap();
        assert!(complete && before.iter().any(|source|
            matches!(source, ValueSource::Value(value) if core::ptr::eq(*value, old))),
            "the original live slot is visible before the new Store");
        let (after, complete) = trace
            .sources(program, &references, query(statement + 1), &probe)
            .unwrap();
        // The future reply is a complete Host call's Integer, which
        // needs no value source; the old slot value is never visible.
        assert!(complete && after.is_empty(),
            "the preceding Store's future Host result replaces the old physical value");
        assert!(core::ptr::eq(
            machine
                .globals()
                .find(|(index, _)| *index == definition)
                .unwrap()
                .1,
            old
        ));
        assert_eq!(machine.charged(), charged);
    }
}

#[test]
fn prepared_graph_borrows_only_surviving_initialized_globals() {
    use crate::admission::machine::{
        prepare_program, run_installed, ReferenceOrigins,
    };
    use crate::admission::producer::{CheckedReport, CheckedSession};
    fn checked(source: &mut CheckedSession, text: &str) -> CheckedReport {
        let Outcome::Done(result) = source.line(text) else {
            panic!("original source publication");
        };
        let report = result.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        report
    }
    let mut source = CheckedSession::new(
        crate::decl::Declarations::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let first = checked(&mut source, "identity: Integer -> Integer = n => n\nfactory: () -> (Integer -> Integer) = _ => identity\nsaved: Integer -> Integer = factory ()\nwrapper: () -> Integer = _ => saved 7\n(wrapper, ())");
    let code = first.executable().unwrap();
    let installed_catalog = Rc::clone(&code.0.catalog);
    let mut machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let ready = prepare_program(&machine, code, &[], None, true, &setup)
        .unwrap()
        .finish(&[], &setup)
        .unwrap();
    let (installed, owners, lease) = ready.install(&mut machine);
    let Outcome::Done(Ok(Value::Tuple(values))) = run_installed(&mut machine)
    else {
        panic!("original initialized callback and retained wrapper");
    };
    let Value::Function(wrapper) = &values[0] else {
        panic!("actual retained wrapper");
    };
    let saved = installed_catalog
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "saved")
        .unwrap();
    let saved_value = machine
        .globals()
        .find(|(index, _)| *index == saved)
        .unwrap()
        .1;
    let Value::Function(saved_closure) = saved_value else {
        panic!("initialized callable global");
    };
    assert!(installed.bodies[wrapper.body].blocks.iter().any(|block|
        block.statements.iter().any(|statement| matches!(statement,
            crate::mir::Statement::Assign(_, crate::mir::Rvalue::Use(crate::mir::Operand::Global(index)))
                if *index == saved)) || matches!(&block.terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Value(crate::mir::Operand::Global(index)), ..}
                if *index == saved)), "actual retained code reads initialized saved global");
    let next = checked(&mut source, "fresh = ()\n()");
    let next_code = next.executable().unwrap();
    let fresh = next_code
        .0
        .catalog
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "fresh")
        .unwrap();
    assert!(fresh >= installed_catalog.tables.borrow().definitions.len());
    let prepared = prepare_program(
        &machine,
        next_code,
        &owners,
        Some(&installed_catalog),
        false,
        &setup,
    )
    .unwrap();
    let program = prepared.program();
    let lookup = Rc::new(RunMeter::new(RunLimits::default()));
    assert!(core::ptr::eq(
        prepared
            .known_global(&machine, program, saved, &lookup)
            .unwrap()
            .unwrap(),
        saved_value
    ));
    assert!(
        prepared
            .known_global(&machine, program, fresh, &lookup)
            .unwrap()
            .is_none(),
        "new definitions have no prior initialized value"
    );
    assert!(
        matches!(
            crate::admission::machine::known_global(
                &machine, program, saved, &lookup
            ),
            Err(RunError::InvalidReference { .. })
        ),
        "ordinary lookup still requires exact current program"
    );
    assert!(
        matches!(
            prepared.known_global(&machine, &installed, saved, &lookup),
            Err(RunError::InvalidReference { .. })
        ),
        "a different program cannot borrow this prepared proof"
    );
    let fresh_prepared =
        prepare_program(&machine, next_code, &[], None, true, &setup).unwrap();
    assert!(fresh_prepared
        .known_global(&machine, fresh_prepared.program(), saved, &lookup)
        .unwrap()
        .is_none());
    let foreign = Machine::new(None);
    let mut visited = false;
    assert!(matches!(
        prepared.visit_entries(&foreign, &lookup, |_, _| {
            visited = true;
            Ok(())
        }),
        Err(RunError::StaleContext { .. })
    ));
    assert!(
        !visited,
        "wrong-machine stage flags are never consulted or published"
    );
    let integer = prepared.prelude().integer.unwrap();
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Unit),
        result: Box::new(hir::Type::Meaning {
            index: integer,
            arguments: Vec::new(),
        }),
    };
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &program.tables.borrow(),
        prepared.prelude(),
        &setup,
    )
    .unwrap();
    roots
        .closure_parts(program, prepared.shapes(), prepared.prelude(), &setup)
        .unwrap();
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[wrapper.body],
        ReferenceOrigins::Bodies(prepared.owners()),
        &next_code.0.catalog,
        &setup,
    )
    .unwrap();
    let fuel = machine.charged();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let trace = roots
        .calls_prepared(&prepared, &references, &machine, &meter)
        .unwrap();
    assert!(trace.calls.iter().any(|call| call.complete && call.targets.iter()
        .any(|context| trace.contexts[*context].body == saved_closure.body)),
        "actual old callback is validated and reached through prospective globals");
    let used = meter.charges();
    drop(trace);
    for limits in [
        RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        },
        RunLimits {
            nodes: 0,
            ..RunLimits::default()
        },
        RunLimits {
            edges: 0,
            ..RunLimits::default()
        },
        RunLimits {
            work: 0,
            ..RunLimits::default()
        },
        RunLimits {
            nodes: used.nodes - 1,
            ..RunLimits::default()
        },
        RunLimits {
            edges: used.edges - 1,
            ..RunLimits::default()
        },
        RunLimits {
            work: used.work - 1,
            ..RunLimits::default()
        },
    ] {
        let exact = limits.nodes == used.nodes
            && limits.edges == used.edges
            && limits.work == used.work;
        let proof = Rc::new(RunMeter::new(limits));
        let result =
            roots.calls_prepared(&prepared, &references, &machine, &proof);
        if exact {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result, Err(RunError::LimitExceeded { .. })));
        }
        assert_eq!(machine.charged(), fuel);
        assert!(core::ptr::eq(
            machine.program().unwrap(),
            &raw const *installed
        ));
        assert!(core::ptr::eq(
            machine
                .globals()
                .find(|(index, _)| *index == saved)
                .unwrap()
                .1,
            saved_value
        ));
    }
    drop(lease);
}
