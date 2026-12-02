use super::super::*;
use super::support::*;
use crate::value::typework;
use crate::{
    admission::{Limits, ProducerLimits, RunLimits},
    embed::Outcome,
    vm::Machine,
};

#[test]
fn inactive_map_preserves_error_callback_output_and_downstream_authority() {
    inactive_native_callback_output(false, false);
}

#[test]
fn inactive_then_preserves_error_callback_output_and_downstream_authority() {
    inactive_native_callback_output(true, false);
}

#[test]
fn inactive_native_output_chain_retains_first_source_and_latest_owner() {
    inactive_native_callback_output(false, true);
}

fn inactive_native_callback_output(then: bool, chain: bool) {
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
    let mapper = if then {
        "mapper: Integer -> Result<String, () -> Integer> = value => Ok \"unused\""
    } else {
        "mapper: Integer -> String = value => \"unused\""
    };
    let operation = if then {
        "Result.then mapper input"
    } else {
        "input | map mapper"
    };
    let mapped_source = if chain {
        alloc::format!("intermediate: Result<String, () -> Integer> = {operation}\nmapper2: String -> Result<Integer, () -> Integer> = value => Ok 99\nmapped: Result<Integer, () -> Integer> = Result.then mapper2 intermediate")
    } else {
        alloc::format!("mapped: Result<String, () -> Integer> = {operation}")
    };
    let text = alloc::format!("use host\nerror: () -> Integer = _ => host.echo 7\n{mapper}\ninput: Result<Integer, () -> Integer> = Err error\n{mapped_source}\n(mapped, (mapped | {{ Err callback => callback (), Ok _ => 0 }}))");
    let Outcome::Done(report) = source.line(&text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.executable().unwrap();
    let definition = |name: &str| {
        code.0
            .program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == name)
            .unwrap()
    };
    let error = definition("error");
    let mapper = definition("mapper");
    let input = definition("input");
    let mapped_body = definition("mapped");
    let mut control = Machine::new(None);
    let Outcome::Request(crate::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = control.run(&code.0.program)
    else {
        panic!("original downstream error callback executes");
    };
    assert_eq!(
        code.0.program.tables.borrow().declarations[declaration].label,
        "echo"
    );
    assert_eq!(arguments, [Value::Int(7)]);
    let Outcome::Done(Ok(Value::Tuple(values))) = control.reply(
        &code.0.program,
        crate::embed::Reply::Value(Ok(Value::Int(7))),
    ) else {
        panic!("original callback completion");
    };
    assert_eq!(values[1], Value::Int(7));
    let globals = |index| {
        control
            .globals()
            .find(|(definition, _)| *definition == index)
            .unwrap()
            .1
    };
    let (
        Value::Record(original),
        Value::Record(result),
        Value::Record(returned),
    ) = (globals(input), globals(mapped_body), &values[0])
    else {
        panic!("actual Result records");
    };
    assert_eq!(result.constructor, 1);
    assert!(
        Rc::ptr_eq(original, result) && Rc::ptr_eq(result, returned),
        "inactive native returns the original physical Err record"
    );
    assert!(
        matches!(result.fields.as_slice(), [Value::Function(callback)]
        if callback.body == control.program().unwrap().definitions[error].unwrap())
    );
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admission::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let roots = InputRoots {
        callables: Vec::new(),
    };
    let mut trace = roots
        .calls_prepared(&prepared, &references, &machine, &meter)
        .unwrap();
    let native = trace.calls.iter().position(|call| matches!(
        program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
            if program.tables.borrow().declarations[index].label == if then || chain {"then"} else {"map"})).unwrap();
    let native_index = native;
    let native = &trace.calls[native];
    assert!(
        native.complete,
        "the known inactive input has no unresolved callback application"
    );
    assert!(
        matches!(native.shape.parameters().get(1), Some(hir::Type::Meaning {arguments, ..})
        if matches!(arguments.first(), Some(hir::Type::Meaning {index, ..}) if Some(*index) == if chain {prepared.prelude().string} else {prepared.prelude().integer}))
    );
    assert!(
        matches!(native.shape.result(), hir::Type::Meaning {arguments, ..}
        if matches!(arguments.first(), Some(hir::Type::Meaning {index, ..}) if Some(*index) == if chain {prepared.prelude().integer} else {prepared.prelude().string})),
        "only the unused success branch changes type"
    );
    if chain {
        let mapper2 = program.definitions[definition("mapper2")].unwrap();
        assert!(trace.contexts.iter().any(|context| context.body == mapper2));
        assert!(trace
            .contexts
            .iter()
            .filter(|context| context.body == mapper2)
            .all(|context| context.entered_by.is_none()));
    }
    let mapper = program.definitions[mapper].unwrap();
    assert!(trace.contexts.iter().any(|context| context.body == mapper));
    assert!(trace
        .contexts
        .iter()
        .filter(|context| context.body == mapper)
        .all(|context| context.entered_by.is_none()));
    assert!(
        trace.contexts.iter().any(|context| context.body
            == program.definitions[error].unwrap()
            && context.entered_by.is_some()),
        "downstream extraction enters the actual unchanged error callback"
    );
    let main = trace
        .contexts
        .iter()
        .position(|context| context.body == program.main)
        .unwrap();
    let (returned, ready) = trace
        .return_fields(program, &references, main, &[0], &meter)
        .unwrap();
    let owners = returned
        .iter()
        .filter_map(|source| match source {
            ValueSource::NativeOutput(index) => {
                Some(trace.outputs[*index].call)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(ready && !returned.is_empty(),
        "known Err readiness={ready}, sources={}, owners={owners:?}, expected owner={native_index}, main blocks={:?}",
        returned.len(), program.bodies[program.main].blocks);
    assert!(
        returned
            .iter()
            .all(|source| matches!(source, ValueSource::NativeOutput(index)
        if trace.outputs[*index].call == native_index)),
        "whole return retains the owning native result schema"
    );
    if chain {
        for source in &returned {
            let ValueSource::NativeOutput(index) = source else {
                unreachable!()
            };
            let output = trace.outputs[*index];
            assert_ne!(output.origin, output.call);
            assert!(!matches!(output.source, ValueSource::NativeOutput(_)),
                "the source remains flat after validating the intermediate result/input relation");
            assert!(
                matches!(trace.calls[output.origin].shape.parameters().get(1),
                Some(hir::Type::Meaning {arguments, ..}) if matches!(arguments.first(),
                    Some(hir::Type::Meaning {index, ..}) if Some(*index) == prepared.prelude().integer))
            );
        }
    }
    let crossing = trace
        .calls
        .iter()
        .position(|call| {
            call.context == main
                && matches!(
                    program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {
                        callee: crate::mir::Callee::Value(_),
                        ..
                    }
                )
        })
        .expect("the final tuple crosses the original callback call");
    assert!(trace
        .call_preserves_global(
            program,
            &references,
            crossing,
            mapped_body,
            &meter
        )
        .unwrap());
    let complete = trace.calls[crossing].complete;
    trace.calls[crossing].complete = false;
    assert!(
        !trace
            .call_preserves_global(
                program,
                &references,
                crossing,
                mapped_body,
                &meter
            )
            .unwrap(),
        "unresolved selected effects stay pending"
    );
    trace.calls[crossing].complete = complete;
    assert!(trace.call_preserves_global(program, &references, crossing, mapped_body, &meter).unwrap(),
        "a fresh proof observes newly available completion without a stale cache");
    {
        let mut writer = program.clone();
        writer.bodies[program.definitions[error].unwrap()].blocks[0]
            .statements
            .push(crate::mir::Statement::Store {
                definition: mapped_body,
                value: crate::mir::Operand::Local(1),
            });
        assert!(!trace.call_preserves_global(&writer, &references, crossing, mapped_body, &meter).unwrap(),
            "a mechanical reached-body Store blocks preservation of the earlier source");
    }
    let borrowed = globals(input);
    assert!(matches!(borrowed, Value::Record(record) if matches!(record.fields.as_slice(),
        [Value::Function(callback)] if callback.body == program.definitions[error].unwrap())),
        "the borrowed callback uses this prepared program's physical body mapping");
    let output_meter = Rc::new(RunMeter::new(RunLimits::default()));
    let borrowed_output = trace
        .insert_native_output(
            native_index,
            ValueSource::Value(borrowed),
            program,
            &output_meter,
        )
        .unwrap();
    let output_charges = output_meter.charges();
    assert!(
        matches!(trace.outputs[borrowed_output].source, ValueSource::Value(value)
        if core::ptr::eq(value, borrowed))
    );
    let field = trace
        .source_work(
            program,
            &references,
            SourceWork::Emit {
                source: ValueSource::NativeOutput(borrowed_output),
                fields: alloc::vec![0],
                goal: 0,
            },
            &meter,
        )
        .unwrap();
    assert!(field.complete);
    let Value::Record(record) = borrowed else {
        unreachable!()
    };
    assert!(
        field
            .values
            .iter()
            .any(|source| matches!(source, ValueSource::Value(value)
        if core::ptr::eq(*value, &raw const record.fields[0]))),
        "borrowed output projection reaches the original callback authority"
    );
    let input_type =
        trace.calls[native_index].shape.parameters().get(1).unwrap();
    let result_type = trace.calls[native_index].shape.result();
    let mut wrong = typework::copy_type(result_type, &meter).unwrap();
    let hir::Type::Meaning { arguments, .. } = &mut wrong.0[0] else {
        unreachable!()
    };
    *arguments.last_mut().unwrap() = hir::Type::Unit;
    assert!(matches!(crate::admission::machine::native_record_output_value(borrowed,
        input_type, &wrong.0[0], &program.tables.borrow(), &meter),
        Err(RunError::InvalidInputReference {..})),
        "a changed actually retained field cannot use phantom-argument relaxation");
    let exact = RunLimits {
        nodes: output_charges.nodes,
        edges: output_charges.edges,
        members: output_charges.members,
        work: output_charges.work,
    };
    let charged = control.charged();
    for (bound, zero) in [
        (None, false),
        (Some(RunBound::Nodes), true),
        (Some(RunBound::Edges), true),
        (Some(RunBound::Work), true),
        (Some(RunBound::Nodes), false),
        (Some(RunBound::Edges), false),
        (Some(RunBound::Work), false),
    ] {
        // Reset only this flat scratch node; parent source facts are unchanged.
        trace.outputs.truncate(borrowed_output);
        let mut limits = exact;
        match bound {
            Some(RunBound::Nodes) => {
                limits.nodes = if zero { 0 } else { exact.nodes - 1 }
            }
            Some(RunBound::Edges) => {
                limits.edges = if zero { 0 } else { exact.edges - 1 }
            }
            Some(RunBound::Work) => {
                limits.work = if zero { 0 } else { exact.work - 1 }
            }
            _ => (),
        }
        let attempt = Rc::new(RunMeter::new(limits));
        let result = trace.insert_native_output(
            native_index,
            ValueSource::Value(borrowed),
            program,
            &attempt,
        );
        if let Some(expected) = bound {
            assert!(
                matches!(result, Err(RunError::LimitExceeded {bound, ..}) if bound == expected)
            );
            assert_eq!(trace.outputs.len(), borrowed_output);
        } else {
            assert_eq!(result.unwrap(), borrowed_output);
            assert_eq!(attempt.charges(), output_charges);
        }
        assert!(core::ptr::eq(globals(input), borrowed));
        assert_eq!(control.charged(), charged);
    }
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn two_outcome_copies_in_one_block_have_independent_schema_proofs() {
    use crate::mir::{Rvalue, Statement};
    let ast = crate::parse::parse(crate::lex::lex(
        "r: Result<Integer, String> = Err \"e\"\nOk x = r\n\"s\"",
    ))
    .unwrap();
    let unit = crate::check::check(
        &ast,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let mut compiled = crate::compile::admission::compile(
        &unit,
        Rc::new(RunMeter::new(RunLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    let shapes: Shapes = compiled
        .shapes
        .iter()
        .map(|shape| Some(Rc::clone(shape)))
        .collect();
    let program = &mut compiled.program;
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let mut copy = None;
    for (block, current) in
        program.bodies[program.main].blocks.iter().enumerate()
    {
        for statement in 0..current.statements.len() {
            if crate::admission::machine::outcome_passthrough(
                program,
                (program.main, block, statement),
                &meter,
            )
            .unwrap()
            .is_some()
            {
                copy = Some((block, statement));
            }
        }
    }
    let (block, statement) =
        copy.expect("authentic changed-type inactive copy");
    let body = &mut program.bodies[program.main];
    let Statement::Assign(local, Rvalue::Use(operand)) =
        body.blocks[block].statements[statement]
    else {
        panic!("copy")
    };
    let mut wrong = body.locals[local].clone();
    let hir::Type::Meaning { arguments, .. } = &mut wrong.ty else {
        panic!("Result")
    };
    arguments[1] = hir::Type::Unit;
    let local = body.locals.len();
    body.locals.push(wrong);
    let second = body.blocks[block].statements.len();
    let node = body.blocks[block].nodes[statement];
    body.blocks[block]
        .statements
        .push(Statement::Assign(local, Rvalue::Use(operand)));
    body.blocks[block].nodes.insert(second, node);
    let machine = Machine::new(None);
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls(program, &shapes, &[], &machine, &meter)
    .unwrap();
    let context = trace
        .insert(
            program.main,
            Rc::new(Forest::default()),
            None,
            Vec::new(),
            &meter,
        )
        .unwrap();
    assert_eq!(
        trace
            .outcome_schema(context, block, statement, program, &meter)
            .unwrap()
            .0
            .len(),
        2
    );
    assert!(matches!(
        trace.outcome_schema(context, block, second, program, &meter),
        Err(RunError::InvalidInputReference { .. })
    ));
    assert!(
        matches!(
            trace.sources(
                program,
                &[],
                OperandUse {
                    default: None,
                    context,
                    block,
                    before: second + 1,
                    operand: crate::mir::Operand::Local(local),
                    fields: alloc::vec![0],
                },
                &meter
            ),
            Err(RunError::InvalidInputReference { .. })
        ),
        "projecting a copied field still validates its schema"
    );
    drop(trace);
    let (_, _, predecessor) = crate::admission::machine::outcome_passthrough(
        program,
        (program.main, block, statement),
        &meter,
    )
    .unwrap()
    .unwrap();
    let crate::mir::Terminator::Switch { cases, .. } =
        &program.bodies[program.main].blocks[predecessor].terminator
    else {
        panic!("Lift switch")
    };
    let active = cases
        .iter()
        .find_map(|(_, target)| (*target != block).then_some(*target))
        .unwrap();
    let body = &mut program.bodies[program.main];
    let Statement::Assign(target, _) = body.blocks[block].statements[statement]
    else {
        unreachable!()
    };
    let index = body.blocks[active].statements.len();
    body.blocks[active]
        .statements
        .push(Statement::Assign(target, Rvalue::Use(operand)));
    body.blocks[active].nodes.insert(index, node);
    assert!(
        crate::admission::machine::outcome_passthrough(
            program,
            (program.main, active, index),
            &meter,
        )
        .unwrap()
        .is_none(),
        "an active branch is not an inactive compiler copy"
    );
}

#[test]
fn an_outcome_copy_without_a_constructor_source_stays_incomplete() {
    use crate::mir::{Rvalue, Statement, Terminator};
    let ast = crate::parse::parse(crate::lex::lex(
        "r: Result<Integer, String> = Err \"e\"\nOk x = r\n\"s\"",
    ))
    .unwrap();
    let unit = crate::check::check(
        &ast,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let mut compiled = crate::compile::admission::compile(
        &unit,
        Rc::new(RunMeter::new(RunLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    let shapes: Shapes = compiled
        .shapes
        .iter()
        .map(|shape| Some(Rc::clone(shape)))
        .collect();
    let program = &mut compiled.program;
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let mut copy = None;
    for (block, current) in
        program.bodies[program.main].blocks.iter().enumerate()
    {
        for statement in 0..current.statements.len() {
            if let Some((_, _, predecessor)) =
                crate::admission::machine::outcome_passthrough(
                    program,
                    (program.main, block, statement),
                    &meter,
                )
                .unwrap()
            {
                copy = Some((block, statement, predecessor));
            }
        }
    }
    let (block, statement, predecessor) = copy.unwrap();
    let main = program.main;
    let body = &mut program.bodies[main];
    let function = body.locals.len();
    body.locals.push(crate::mir::Local {
        ty: hir::Type::Unit,
        slot: None,
    });
    let Statement::Assign(target, Rvalue::Use(operand)) =
        &mut body.blocks[block].statements[statement]
    else {
        panic!("copy")
    };
    *operand = crate::mir::Operand::Local(function);
    let target = *target;
    body.blocks[block].statements.insert(
        statement,
        Statement::Assign(
            function,
            Rvalue::Closure {
                body: main,
                captures: Vec::new(),
                meanings: Vec::new(),
            },
        ),
    );
    let node = body.blocks[block].nodes[statement];
    body.blocks[block].nodes.insert(statement, node);
    let Terminator::Switch { value, .. } =
        &mut body.blocks[predecessor].terminator
    else {
        panic!("switch")
    };
    *value = crate::mir::Operand::Local(function);
    let machine = Machine::new(None);
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls(program, &shapes, &[], &machine, &meter)
    .unwrap();
    let context = trace
        .insert(main, Rc::new(Forest::default()), None, Vec::new(), &meter)
        .unwrap();
    let (sources, complete) = trace
        .sources(
            program,
            &[],
            OperandUse {
                default: None,
                context,
                block,
                before: statement + 2,
                operand: crate::mir::Operand::Local(target),
                fields: Vec::new(),
            },
            &meter,
        )
        .unwrap();
    assert!(sources.is_empty());
    assert!(
        !complete,
        "a non-constructor source cannot certify an inactive alternative"
    );
}

#[test]
fn an_unfinished_empty_outcome_source_does_not_complete_a_proof() {
    let (machine, _, shapes) = stored_callback_fixture(
        "(1, 7, \"s\")",
        &crate::decl::Declarations::new(),
    );
    let program = machine.program().unwrap();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls(program, &shapes, &[], &machine, &meter)
    .unwrap();
    let result = trace
        .source_work(
            program,
            &[],
            SourceWork::OutcomeSources {
                sources: 0,
                goal: 0,
                context: 0,
                block: 0,
                statement: 0,
            },
            &meter,
        )
        .unwrap();
    assert!(result.values.is_empty());
    assert!(
        !result.complete,
        "an unfinished query is not an impossible alternative"
    );
}
