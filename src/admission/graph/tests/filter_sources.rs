use super::super::*;
use crate::{
    admission::{producer::Executable, Limits, ProducerLimits, RunLimits},
    embed::Outcome,
    vm::Machine,
};

#[test]
fn active_filter_output_retains_original_callable_elements_and_predicate_effects(
) {
    active_filter_output(false);
}

#[test]
fn active_filter_output_compacts_the_original_right_callable_into_position_zero(
) {
    active_filter_output(true);
}

fn active_filter_output(compact: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub keep: () -> Bool\npub echo: Integer -> Integer\npub other: Integer -> Integer").unwrap();
    let code = Executable::check_source(
        "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\npredicate: (() -> Integer) -> Bool = _ => host.keep ()\noriginal: Vec<() -> Integer> = [left, right]\nfiltered: Vec<() -> Integer> = original | filter predicate\n(filtered, (filtered | { [a, b] => (a (), b ()), [a] => (0, a ()), _ => (0, 0) }))",
        declarations, Vec::new(), crate::check::Options::default(),
        Limits::default(), ProducerLimits::default()).unwrap();
    let definition = |label: &str| {
        code.0
            .program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == label)
            .unwrap()
    };
    let mut control = Machine::new(None);
    let mut outcome = control.run(&code.0.program);
    let boolean =
        |value| Prelude::new(&code.0.program.tables.borrow()).bool(value);
    let mut requests = alloc::vec![
        ("keep", Value::Unit, boolean(!compact)),
        ("keep", Value::Unit, boolean(true))
    ];
    if !compact {
        requests.push(("echo", Value::Int(7), Value::Int(7)));
    }
    requests.push(("other", Value::Int(9), Value::Int(9)));
    for (label, argument, answer) in requests {
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("original Filter predicate and downstream callback request order: {outcome:?}");
        };
        assert_eq!(
            code.0.program.tables.borrow().declarations[declaration].label,
            label
        );
        assert_eq!(arguments, [argument]);
        outcome = control
            .reply(&code.0.program, crate::embed::Reply::Value(Ok(answer)));
    }
    let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {
        panic!("original Filter completion");
    };
    assert!(matches!(&values[1], Value::Tuple(values)
        if values.as_slice() == [Value::Int(if compact {0} else {7}), Value::Int(9)]));
    let Value::Seq(filtered) = &values[0] else {
        panic!("original filtered sequence");
    };
    assert_eq!(filtered.len(), if compact { 1 } else { 2 });
    let Value::Seq(original) = control
        .globals()
        .find(|(slot, _)| *slot == definition("original"))
        .expect("the actual input sequence is stored before Filter")
        .1
    else {
        panic!("original input Seq");
    };
    assert_eq!(original.len(), 2);
    for (index, value) in filtered.iter().enumerate() {
        let original = &original[if compact { 1 } else { index }];
        assert!(matches!((value, original), (Value::Function(value), Value::Function(original))
            if Rc::ptr_eq(value, original)), "Filter retains each original element rather than predicate Bool data");
    }
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        &code,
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
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &meter)
    .unwrap();
    let native = trace.calls.iter().position(|call| matches!(
        program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
            if program.tables.borrow().declarations[index].label == "filter")).unwrap();
    assert!(trace.calls[native].complete);
    let predicate = program.definitions[definition("predicate")].unwrap();
    assert!(trace.calls[native]
        .targets
        .iter()
        .any(|index| trace.contexts[*index].body == predicate));
    for label in ["left", "right"] {
        let body = program.definitions[definition(label)].unwrap();
        assert!(trace.contexts.iter().any(|context| context.body == body && context.entered_by.is_some()),
            "downstream Filter extraction must enter each possible original element");
    }
    let output = trace.calls[native]
        .results
        .iter()
        .find_map(|result| {
            if let CallResult::NativeOutput(index) = result {
                Some(*index)
            } else {
                None
            }
        })
        .unwrap();
    assert!(
        trace.outputs[output].kind
            == NativeOutputKind::FilterSequence { input_extent: 2 }
    );
    assert_eq!(trace.outputs[output].call, native);
    for field in 0..2 {
        let projected = trace
            .source_work(
                program,
                &references,
                SourceWork::Emit {
                    source: ValueSource::NativeOutput(output),
                    fields: alloc::vec![field],
                    goal: 0,
                },
                &meter,
            )
            .unwrap();
        assert!(projected.complete && !projected.values.is_empty());
        let mut bodies = Vec::new();
        for source in projected.values {
            let view = trace
                .view_state(source, program, prepared.shapes(), &meter)
                .unwrap()
                .unwrap();
            let body = trace.view_body(&view, program).unwrap();
            if !bodies.contains(&body) {
                bodies.push(body);
            }
        }
        let mut expected = if field == 0 {
            alloc::vec![program.definitions[definition("left")].unwrap()]
        } else {
            Vec::new()
        };
        expected.push(program.definitions[definition("right")].unwrap());
        bodies.sort_unstable();
        expected.sort_unstable();
        assert_eq!(bodies, expected,
            "compacted output0 may contain either input; output1 can only contain original right");
    }
    assert!(trace
        .preflight_source(
            ValueSource::NativeOutput(output),
            program,
            &references,
            &meter
        )
        .unwrap());
    let complete = trace.calls[native].complete;
    trace.calls[native].complete = false;
    assert!(!trace
        .preflight_source(
            ValueSource::NativeOutput(output),
            program,
            &references,
            &meter
        )
        .unwrap());
    let pending = trace
        .source_work(
            program,
            &references,
            SourceWork::Emit {
                source: ValueSource::NativeOutput(output),
                fields: alloc::vec![0],
                goal: 0,
            },
            &meter,
        )
        .unwrap();
    assert!(!pending.complete && !pending.values.is_empty(),
        "pending owner preserves known original alternatives without certifying readiness");
    trace.calls[native].complete = complete;
    let main = trace
        .contexts
        .iter()
        .position(|context| context.body == program.main)
        .unwrap();
    let (returned, ready) = trace
        .return_fields(program, &references, main, &[0], &meter)
        .unwrap();
    assert!(ready && !returned.is_empty(), "the retained filtered container is known independently of downstream Host replies");
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn receiver_preflight_follows_an_actual_capture_of_the_whole_filtered_sequence()
{
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module(
            "host",
            "pub echo: Integer -> Integer\npub other: Integer -> Integer",
        )
        .unwrap();
    declarations.module("methods", "pub type M { pub saved: () -> Vec<() -> Integer> }\nimpl M { op: (self: Self) -> Integer }").unwrap();
    let code = Executable::check_source(
        "use host\nuse methods\nwrapper = _ => {\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\npredicate: (() -> Integer) -> Bool = _ => True\noriginal: Vec<() -> Integer> = [left, right]\nfiltered: Vec<() -> Integer> = original | filter predicate\nsaved = _ => filtered\nreceiver = methods.M saved\n(saved, receiver.op)\n}\nwrapper ()",
        declarations, Vec::new(), crate::check::Options::default(),
        Limits::default(), ProducerLimits::default()).unwrap();
    let mut control = Machine::new(None);
    let outcome = control.run(&code.0.program);
    let Outcome::Request(crate::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    else {
        panic!("original receiver invocation after Filter: {outcome:?}");
    };
    assert_eq!(
        code.0.program.tables.borrow().declarations[declaration].label,
        "op"
    );
    let [Value::Record(receiver)] = arguments.as_slice() else {
        panic!("original M receiver");
    };
    let [Value::Function(saved)] = receiver.fields.as_slice() else {
        panic!("original saved field");
    };
    let [Value::Seq(filtered)] = saved.captures.as_slice() else {
        panic!("actual whole filtered sequence capture");
    };
    assert_eq!(filtered.len(), 2);
    assert!(filtered
        .iter()
        .all(|value| matches!(value, Value::Function(_))));
    assert!(control.frames().iter().any(|frame| matches!(frame, crate::vm::Frame::Body(frame)
        if frame.locals.iter().any(|value| matches!(value, Value::Seq(value) if Rc::ptr_eq(value, filtered))))),
        "saved captures the actual filtered local sequence rather than a future Global lookup");
    let mut retained = alloc::vec![(
        saved.body,
        control.program().unwrap().bodies[saved.body].node
    )];
    for value in filtered.iter() {
        let Value::Function(value) = value else {
            unreachable!()
        };
        retained.push((
            value.body,
            control.program().unwrap().bodies[value.body].node,
        ));
    }
    let saved = Rc::clone(saved);
    let saved_node = control.program().unwrap().bodies[saved.body].node;
    let Outcome::Done(Ok(Value::Tuple(values))) = control.reply(
        &code.0.program,
        crate::embed::Reply::Value(Ok(Value::Int(7))),
    ) else {
        panic!("original receiver completion");
    };
    assert!(
        matches!(&values[0], Value::Function(value) if Rc::ptr_eq(value, &saved))
    );
    assert_eq!(values[1], Value::Int(7));
    let fuel = control.charged();
    let machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &setup,
    )
    .unwrap();
    let program = prepared.program();
    assert_eq!(program.bodies[saved.body].node, saved_node);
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
    let measured = Rc::new(RunMeter::new(RunLimits::default()));
    let mut trace = roots
        .calls_prepared(&prepared, &references, &machine, &measured)
        .unwrap();
    for (body, node) in retained {
        assert_eq!(program.bodies[body].node, node);
        assert!(trace.contexts.iter().any(|context| context.body == body));
        assert!(trace.contexts.iter().filter(|context| context.body == body)
            .all(|context| context.entered_by.is_none()),
            "whole-container retention and preflight do not invoke saved or either element");
    }
    let charges = measured.charges();
    let calls = trace.calls.len();
    assert!(trace.calls.iter().any(|call| call.complete
        && trace.contexts[call.context].entered_by.is_some()
        && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                if program.tables.borrow().declarations[index].label == "op")));
    let mut captured = false;
    for context in 0..trace.contexts.len() {
        let body = trace.contexts[context].body;
        for (block, value) in program.bodies[body].blocks.iter().enumerate() {
            for (statement, value) in value.statements.iter().enumerate() {
                let crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { body, captures, .. },
                ) = value
                else {
                    continue;
                };
                if *body != saved.body {
                    continue;
                }
                assert_eq!(captures.len(), 1);
                let (sources, ready) = trace
                    .sources(
                        program,
                        &references,
                        OperandUse {
                            default: None,
                            context,
                            block,
                            before: statement,
                            operand: captures[0],
                            fields: Vec::new(),
                        },
                        &setup,
                    )
                    .unwrap();
                assert!(ready && !sources.is_empty());
                assert!(sources.iter().all(|source| matches!(source, ValueSource::NativeOutput(index)
                    if matches!(trace.outputs[*index].kind, NativeOutputKind::FilterSequence {input_extent: 2}))));
                assert!(trace
                    .preflight_source(
                        ValueSource::Closure {
                            context,
                            block,
                            statement
                        },
                        program,
                        &references,
                        &setup
                    )
                    .unwrap());
                captured = true;
            }
        }
    }
    assert!(captured);
    let exact = RunLimits {
        nodes: charges.nodes,
        edges: charges.edges,
        members: charges.members,
        work: charges.work,
    };
    for (bound, zero) in [
        (None, false),
        (Some(RunBound::Nodes), true),
        (Some(RunBound::Edges), true),
        (Some(RunBound::Work), true),
        (Some(RunBound::Nodes), false),
        (Some(RunBound::Edges), false),
        (Some(RunBound::Work), false),
    ] {
        let mut limits = exact;
        match bound {
            Some(RunBound::Nodes) => {
                limits.nodes = if zero { 0 } else { limits.nodes - 1 }
            }
            Some(RunBound::Edges) => {
                limits.edges = if zero { 0 } else { limits.edges - 1 }
            }
            Some(RunBound::Work) => {
                limits.work = if zero { 0 } else { limits.work - 1 }
            }
            _ => (),
        }
        let result = roots.calls_prepared(
            &prepared,
            &references,
            &machine,
            &Rc::new(RunMeter::new(limits)),
        );
        if let Some(bound) = bound {
            assert!(
                matches!(result, Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
            );
        } else {
            assert_eq!(result.unwrap().calls.len(), calls);
        }
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
        assert_eq!(control.charged(), fuel);
    }
}

#[test]
fn map_after_filter_retains_variable_length_original_element_authority() {
    selection_chain(true, SelectionCase::All);
}

#[test]
fn second_filter_retains_prior_selection_owner_and_original_elements() {
    selection_chain(false, SelectionCase::All);
}

#[test]
fn map_after_compacted_filter_keeps_the_original_right_capture() {
    selection_chain(true, SelectionCase::FirstCompacted);
}

#[test]
fn second_filter_can_remove_an_additional_original_element() {
    selection_chain(false, SelectionCase::SecondCompacted);
}

#[test]
fn map_after_known_empty_filter_keeps_its_mapper_unentered() {
    selection_chain(true, SelectionCase::EmptyInput);
}

#[test]
fn second_filter_after_known_empty_input_keeps_both_predicates_unentered() {
    selection_chain(false, SelectionCase::EmptyInput);
}

#[derive(Clone, Copy, PartialEq)]
enum SelectionCase {
    All,
    FirstCompacted,
    SecondCompacted,
    EmptyInput,
}

fn selection_chain(map: bool, case: SelectionCase) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub echo: Integer -> Integer\npub other: Integer -> Integer\npub keep: () -> Bool").unwrap();
    let empty = case == SelectionCase::EmptyInput;
    let compacted = matches!(
        case,
        SelectionCase::FirstCompacted | SelectionCase::SecondCompacted
    );
    let predicate = if case == SelectionCase::FirstCompacted {
        "host.keep ()"
    } else {
        "True"
    };
    let predicate2 = if case == SelectionCase::SecondCompacted {
        "host.keep ()"
    } else {
        "True"
    };
    let input = if empty { "[]" } else { "[left, right]" };
    let tail = if map {
        alloc::string::String::from("mapper: (() -> Integer) -> (() -> Integer) = callback => (_ => callback ())\noutput: Vec<() -> Integer> = filtered | map mapper")
    } else {
        alloc::format!("predicate2: (() -> Integer) -> Bool = _ => {predicate2}\noutput: Vec<() -> Integer> = filtered | filter predicate2")
    };
    let answer = if empty {
        "(0, 0)"
    } else {
        "output | { [a, b] => (a (), b ()), [a] => (0, a ()), _ => (0, 0) }"
    };
    let text = alloc::format!("use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\npredicate: (() -> Integer) -> Bool = _ => {predicate}\noriginal: Vec<() -> Integer> = {input}\nfiltered: Vec<() -> Integer> = original | filter predicate\n{tail}\n(original, filtered, output, ({answer}))");
    let code = Executable::check_source(
        &text,
        declarations,
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut control = Machine::new(None);
    let mut outcome = control.run(&code.0.program);
    if compacted {
        for answer in [false, true] {
            let Outcome::Request(crate::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("actual selection predicate request");
            };
            assert_eq!(
                code.0.program.tables.borrow().declarations[declaration].label,
                "keep"
            );
            assert_eq!(arguments, [Value::Unit]);
            let answer =
                Prelude::new(&code.0.program.tables.borrow()).bool(answer);
            outcome = control
                .reply(&code.0.program, crate::embed::Reply::Value(Ok(answer)));
        }
    }
    let requests: &[(&str, i64)] = if empty {
        &[]
    } else if compacted {
        &[("other", 9)]
    } else {
        &[("echo", 7), ("other", 9)]
    };
    for &(label, number) in requests {
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("original chained selection invokes its actual element: {outcome:?}");
        };
        assert_eq!(
            code.0.program.tables.borrow().declarations[declaration].label,
            label
        );
        assert_eq!(arguments, [Value::Int(number)]);
        outcome = control.reply(
            &code.0.program,
            crate::embed::Reply::Value(Ok(Value::Int(number))),
        );
    }
    let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {
        panic!("original selection chain completion");
    };
    assert!(
        matches!(&values[3], Value::Tuple(values) if values.as_slice() == [Value::Int(if compacted || empty {0} else {7}), Value::Int(if empty {0} else {9})])
    );
    let (Value::Seq(original), Value::Seq(filtered), Value::Seq(output)) =
        (&values[0], &values[1], &values[2])
    else {
        panic!("actual source, selected and final sequences");
    };
    assert_eq!(original.len(), if empty { 0 } else { 2 });
    assert_eq!(
        filtered.len(),
        if empty {
            0
        } else if case == SelectionCase::FirstCompacted {
            1
        } else {
            2
        }
    );
    assert_eq!(
        output.len(),
        if empty {
            0
        } else if compacted {
            1
        } else {
            2
        }
    );
    for (index, value) in filtered.iter().enumerate() {
        let original = &original[if case == SelectionCase::FirstCompacted {
            index + 1
        } else {
            index
        }];
        assert!(
            matches!((original, value), (Value::Function(original), Value::Function(value)) if Rc::ptr_eq(original, value))
        );
    }
    for (index, value) in output.iter().enumerate() {
        let filtered = &filtered[if case == SelectionCase::SecondCompacted {
            index + 1
        } else {
            index
        }];
        let (Value::Function(filtered), Value::Function(value)) =
            (filtered, value)
        else {
            panic!("actual final callable");
        };
        if map {
            assert!(!Rc::ptr_eq(filtered, value));
            assert!(
                matches!(value.captures.as_slice(), [Value::Function(value)] if Rc::ptr_eq(value, filtered))
            );
        } else {
            assert!(Rc::ptr_eq(filtered, value));
        }
    }
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        &code,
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
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &meter)
    .unwrap();
    let tail = trace.calls.iter().rposition(|call| matches!(
        program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
            if program.tables.borrow().declarations[index].label == if map {"map"} else {"filter"})).unwrap();
    assert!(trace.calls[tail].complete, "a known selected input retains its bound and original sources through the next native");
    let first = trace.calls.iter().position(|call| matches!(
        program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
            if program.tables.borrow().declarations[index].label == "filter")).unwrap();
    let prior = trace.calls[first]
        .results
        .iter()
        .find_map(|result| {
            if let CallResult::NativeOutput(index) = result {
                Some(*index)
            } else {
                None
            }
        })
        .unwrap();
    let output_source = if map {
        let index = trace.calls[tail]
            .results
            .iter()
            .find_map(|result| {
                if let CallResult::MappedOutput(index) = result {
                    Some(*index)
                } else {
                    None
                }
            })
            .unwrap();
        assert!(trace.mapped_outputs[index].layout == MapLayout::SequenceSelection(if empty {0} else {2}),
            "Map preserves an upper bound rather than inventing an exact output length");
        assert!(
            matches!(trace.mapped_outputs[index].source, ValueSource::NativeOutput(index) if index == prior)
        );
        ValueSource::MappedOutput(index)
    } else {
        let index = trace.calls[tail]
            .results
            .iter()
            .find_map(|result| {
                if let CallResult::NativeOutput(index) = result {
                    Some(*index)
                } else {
                    None
                }
            })
            .unwrap();
        assert!(
            trace.outputs[index].kind
                == NativeOutputKind::FilterSequence {
                    input_extent: if empty { 0 } else { 2 }
                }
        );
        assert!(
            matches!(trace.outputs[index].source, ValueSource::NativeOutput(index) if index == prior)
        );
        ValueSource::NativeOutput(index)
    };
    for field in 0..if empty { 0 } else { 2 } {
        let projected = trace
            .source_work(
                program,
                &references,
                SourceWork::Emit {
                    source: output_source,
                    fields: alloc::vec![field],
                    goal: 0,
                },
                &meter,
            )
            .unwrap();
        assert!(projected.complete && !projected.values.is_empty());
        let mut bodies = Vec::new();
        for source in projected.values {
            let view = trace
                .view_state(source, program, prepared.shapes(), &meter)
                .unwrap()
                .unwrap();
            if map {
                let ValueSource::Closure {
                    context,
                    block,
                    statement,
                } = view.source
                else {
                    panic!("actual mapper wrapper");
                };
                let creator = trace.contexts[context].body;
                let crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { captures, .. },
                ) = &program.bodies[creator].blocks[block].statements
                    [statement]
                else {
                    unreachable!()
                };
                assert_eq!(captures.len(), 1);
                let (sources, ready) = trace
                    .sources(
                        program,
                        &references,
                        OperandUse {
                            default: None,
                            context,
                            block,
                            before: statement,
                            operand: captures[0],
                            fields: Vec::new(),
                        },
                        &meter,
                    )
                    .unwrap();
                assert!(ready && !sources.is_empty());
                for source in sources {
                    let view = trace
                        .view_state(source, program, prepared.shapes(), &meter)
                        .unwrap()
                        .unwrap();
                    let body = trace.view_body(&view, program).unwrap();
                    if !bodies.contains(&body) {
                        bodies.push(body);
                    }
                }
            } else {
                let body = trace.view_body(&view, program).unwrap();
                if !bodies.contains(&body) {
                    bodies.push(body);
                }
            }
        }
        let definition = |label: &str| {
            program
                .tables
                .borrow()
                .definitions
                .iter()
                .position(|definition| definition.label == label)
                .unwrap()
        };
        let mut expected = if field == 0 {
            alloc::vec![program.definitions[definition("left")].unwrap()]
        } else {
            Vec::new()
        };
        expected.push(program.definitions[definition("right")].unwrap());
        bodies.sort_unstable();
        expected.sort_unstable();
        assert_eq!(bodies, expected, "each chained output preserves order-sensitive original alternatives");
    }
    assert!(trace
        .preflight_source(output_source, program, &references, &meter)
        .unwrap());
    let prior_complete = trace.calls[first].complete;
    trace.calls[first].complete = false;
    assert!(!trace
        .preflight_source(output_source, program, &references, &meter)
        .unwrap());
    let pending = trace
        .source_work(
            program,
            &references,
            SourceWork::Emit {
                source: output_source,
                fields: alloc::vec![0],
                goal: 0,
            },
            &meter,
        )
        .unwrap();
    assert!(!pending.complete && (empty || !pending.values.is_empty()),
        "a pending prior selection preserves known results without certifying a later independent mapper");
    let pending_whole = trace
        .source_work(
            program,
            &references,
            SourceWork::Emit {
                source: output_source,
                fields: Vec::new(),
                goal: 0,
            },
            &meter,
        )
        .unwrap();
    assert!(
        !pending_whole.complete && !pending_whole.values.is_empty(),
        "whole returned containers preserve earliest selection readiness too"
    );
    trace.calls[first].complete = prior_complete;

    for label in ["left", "right"] {
        let definition = program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == label)
            .unwrap();
        let body = program.definitions[definition].unwrap();
        assert_eq!(
            trace
                .contexts
                .iter()
                .any(|context| context.body == body
                    && context.entered_by.is_some()),
            !empty
        );
    }
    if empty {
        for label in ["predicate", if map { "mapper" } else { "predicate2" }] {
            let definition = program
                .tables
                .borrow()
                .definitions
                .iter()
                .position(|definition| definition.label == label)
                .unwrap();
            let body = program.definitions[definition].unwrap();
            assert!(trace.contexts.iter().any(|context| context.body == body));
            assert!(trace
                .contexts
                .iter()
                .filter(|context| context.body == body)
                .all(|context| context.entered_by.is_none()));
        }
    }
    let main = trace
        .contexts
        .iter()
        .position(|context| context.body == program.main)
        .unwrap();
    let (returned, ready) = trace
        .return_fields(program, &references, main, &[2], &meter)
        .unwrap();
    assert!(ready && !returned.is_empty());
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}
