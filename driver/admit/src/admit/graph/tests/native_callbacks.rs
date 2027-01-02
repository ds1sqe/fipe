use super::super::*;
use super::support::*;
use crate::{
    admit::{producer::Executable, Limits, ProducerLimits, RunLimits},
    embed::Outcome,
    vm::Machine,
};
use alloc::vec;

#[test]
fn then_active_payload_enters_callback_and_keeps_completed_result() {
    native_selected_callback(true, true);
}

#[test]
fn then_inactive_constructor_keeps_callback_unentered() {
    native_selected_callback(true, false);
}

#[test]
fn filter_actual_elements_enter_callback_without_return_aliasing() {
    native_selected_callback(false, true);
}

#[test]
fn filter_empty_sequence_keeps_callback_unentered() {
    native_selected_callback(false, false);
}

fn native_selected_callback(then: bool, active: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module(
            "host",
            "pub echo: Integer -> Integer\npub keep: Integer -> Bool",
        )
        .unwrap();
    let mut source = crate::admit::producer::CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let callback = if then {
        "callback: Integer -> Maybe<Integer> = value => Just (host.echo value)"
    } else {
        "callback: Integer -> Bool = value => host.keep value"
    };
    let input = if then {
        if active {
            "input: Maybe<Integer> = Just 7"
        } else {
            "input: Maybe<Integer> = Nothing"
        }
    } else if active {
        "input: [Integer; 1] = [7]"
    } else {
        "input: [Integer; 0] = []"
    };
    let call = if then {
        "Maybe.then callback input"
    } else {
        "input | filter callback"
    };
    let Outcome::Done(report) =
        source.line(&alloc::format!("use host\n{callback}\n{input}\n{call}"))
    else {
        panic!("original callback source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.executable().unwrap();
    let mut control = Machine::new(None);
    let mut outcome = control.run(&code.0.program);
    if active {
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("original active callback: {outcome:?}");
        };
        assert_eq!(
            code.0.program.tables.borrow().declarations[declaration].label,
            if then { "echo" } else { "keep" }
        );
        assert_eq!(arguments, [Value::Int(7)]);
        let answer = if then {
            Value::Int(7)
        } else {
            Prelude::new(&code.0.program.tables.borrow()).bool(true)
        };
        outcome = control
            .reply(&code.0.program, crate::embed::Reply::Value(Ok(answer)));
    }
    if then {
        assert!(matches!(outcome, Outcome::Done(Ok(Value::Record(record)))
            if record.constructor == usize::from(!active)
                && record.fields.len() == usize::from(active)));
    } else {
        assert!(matches!(outcome, Outcome::Done(Ok(Value::Seq(values)))
            if values.len() == usize::from(active)
                && values.first().is_none_or(|value| *value == Value::Int(7))));
    }
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admit::machine::prepare_program(
        &machine,
        code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let roots = InputRoots {
        callables: Vec::new(),
    };
    let trace = roots
        .calls_prepared(&prepared, &references, &machine, &meter)
        .unwrap();
    let native = trace.calls.iter().position(|call| matches!(
        program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
            if program.tables.borrow().declarations[index].label == if then {"then"} else {"filter"}))
        .expect("the original selected operation reaches its actual native implementation");
    let callback = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "callback")
        .unwrap();
    let callback = program.definitions[callback].unwrap();
    assert!(trace
        .contexts
        .iter()
        .any(|context| context.body == callback));
    let call = &trace.calls[native];
    assert!(call.complete);
    assert_eq!(
        call.targets
            .iter()
            .any(|target| trace.contexts[*target].body == callback),
        active
    );
    assert_eq!(
        trace.contexts.iter().any(|context| context.body == callback
            && context.entered_by == Some(EnteredBy::Call(native))),
        active
    );
    assert!(!call.results.is_empty());
    if then {
        assert!(call.results.iter().all(|result|
            matches!(result, CallResult::NativeOutput(_)) != active),
            "active Then completes callback returns; inactive Then preserves the input source");
    } else {
        assert!(call.results.iter().all(|result| matches!(result, CallResult::NativeOutput(index)
            if matches!(trace.outputs[*index].kind, NativeOutputKind::FilterSequence {..}))),
            "Filter output retains original input elements independently of predicate Bool returns");
    }
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

/// Runs the original program with scripted Host replies, then traces it.
fn callback_native_trace(
    host: &str,
    text: &str,
    replies: &[(&str, i64, i64)],
    done: impl FnOnce(&Value) -> bool,
    check: impl for<'a> FnOnce(
        &mut Trace<'a>,
        &'a crate::mir::Program,
        &[(usize, usize)],
        &Rc<RunMeter>,
    ),
) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", host).unwrap();
    let mut source = crate::admit::producer::CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.executable().unwrap();
    let mut control = Machine::new(None);
    let mut outcome = control.run(&code.0.program);
    for (label, argument, answer) in replies {
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("original Host request order: {outcome:?}");
        };
        assert_eq!(
            code.0.program.tables.borrow().declarations[declaration].label,
            *label
        );
        assert_eq!(arguments, [Value::Int(*argument)]);
        outcome = control.reply(
            &code.0.program,
            crate::embed::Reply::Value(Ok(Value::Int(*answer))),
        );
    }
    let Outcome::Done(Ok(value)) = outcome else {
        panic!("original completion: {outcome:?}");
    };
    assert!(done(&value), "original result {value:?}");
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admit::machine::prepare_program(
        &machine,
        code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &meter)
    .unwrap();
    check(&mut trace, program, &references, &meter);
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

fn traced_native(
    trace: &Trace<'_>,
    program: &crate::mir::Program,
    label: &str,
) -> usize {
    trace.calls.iter().position(|call| matches!(
        program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
            if program.tables.borrow().declarations[index].label == label))
        .expect("the original operation reaches its actual native implementation")
}

/// The closure body a definition's own body creates.
fn created_closure(program: &crate::mir::Program, body: usize) -> usize {
    program.bodies[body]
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .find_map(|statement| {
            if let crate::mir::Statement::Assign(
                _,
                crate::mir::Rvalue::Closure { body, .. },
            ) = statement
            {
                Some(*body)
            } else {
                None
            }
        })
        .expect("the original closure")
}

/// The distinct callable bodies a source set can denote.
fn source_bodies<'a>(
    trace: &Trace<'a>,
    program: &'a crate::mir::Program,
    values: Vec<ValueSource<'a>>,
    meter: &Rc<RunMeter>,
) -> Vec<usize> {
    let mut bodies = Vec::new();
    for source in values {
        let view = trace
            .view_state(source, program, trace.shapes, meter)
            .unwrap()
            .unwrap();
        let body = trace.view_body(&view, program).unwrap();
        if !bodies.contains(&body) {
            bodies.push(body);
        }
    }
    bodies.sort_unstable();
    bodies
}

/// The callable bodies the original result's first field can denote.
fn first_result_bodies<'a>(
    trace: &mut Trace<'a>,
    program: &'a crate::mir::Program,
    references: &[(usize, usize)],
    meter: &Rc<RunMeter>,
) -> Vec<usize> {
    let main = trace
        .contexts
        .iter()
        .position(|context| context.body == program.main)
        .unwrap();
    let (values, ready) = trace
        .return_fields(program, references, main, &[0], meter)
        .unwrap();
    assert!(
        ready && !values.is_empty(),
        "the original result sources are known"
    );
    source_bodies(trace, program, values, meter)
}

#[test]
fn fold_actual_accumulator_enters_callback_and_keeps_result_source() {
    callback_native_trace(
        "pub echo: Integer -> Integer\npub other: Integer -> Integer",
        "use host\ninit: () -> Integer = _ => host.echo 0\nstep: (() -> Integer) -> Integer -> (() -> Integer) = acc item => (_ => host.other (acc ()))\nfolded: () -> Integer = [1, 2] | fold init step\n(folded, folded ())",
        &[("echo", 0, 0), ("other", 0, 5), ("other", 5, 6)],
        |value| matches!(value, Value::Tuple(values) if values[1] == Value::Int(6)),
        |trace, program, references, meter| {
            let native = traced_native(trace, program, "fold");
            let (init, step) = (traced_body(program, "init"), traced_body(program, "step"));
            let returned = created_closure(program, step);
            let call = &trace.calls[native];
            assert!(call.complete, "known Fold certifies its accumulator and callback sources");
            assert!(call.targets.iter().any(|target| trace.contexts[*target].body == step
                && trace.contexts[*target].entered_by == Some(EnteredBy::Call(native))));
            assert!(call.results.iter().any(|result| matches!(result, CallResult::Body(context)
                if trace.contexts[*context].body == step)), "the callback return is a Fold result");
            for body in [init, returned] {
                assert!(trace.contexts.iter().any(|context| context.body == body && context.entered_by.is_some()),
                    "the stored callback enters both the returned closure and its threaded accumulator");
            }
            let mut expected = vec![init, returned];
            expected.sort_unstable();
            assert_eq!(first_result_bodies(trace, program, references, meter), expected,
                "the Fold result is the initial accumulator or an actual callback return");
        },
    );
}

#[test]
fn fold_empty_input_returns_initial_without_entry() {
    callback_native_trace(
        "pub echo: Integer -> Integer\npub other: Integer -> Integer",
        "use host\ninit: () -> Integer = _ => host.echo 0\nstep: (() -> Integer) -> Integer -> (() -> Integer) = acc item => (_ => host.other item)\nempty: [Integer; 0] = []\nfolded: () -> Integer = empty | fold init step\n(folded, folded ())",
        &[("echo", 0, 0)],
        |value| matches!(value, Value::Tuple(values) if values[1] == Value::Int(0)),
        |trace, program, references, meter| {
            let native = traced_native(trace, program, "fold");
            let (init, step) = (traced_body(program, "init"), traced_body(program, "step"));
            let call = &trace.calls[native];
            assert!(call.complete);
            assert!(call.targets.iter().all(|target| trace.contexts[*target].body != step));
            assert!(trace.contexts.iter().filter(|context| context.body == step)
                .all(|context| context.entered_by.is_none()), "an empty Fold never enters its callback");
            assert_eq!(first_result_bodies(trace, program, references, meter), [init]);
        },
    );
}

#[test]
fn sort_comparison_walk_keeps_original_element_sources() {
    callback_native_trace(
        "pub echo: Integer -> Integer\npub other: Integer -> Integer\npub rank: Integer -> Integer",
        "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\nkey: (() -> Integer) -> Integer = callback => host.rank (callback ())\noriginal: Vec<() -> Integer> = [left, right]\nsorted: Vec<() -> Integer> = original | sort --by key\nsorted | { [a, b] => (a (), b ()), _ => (0, 0) }",
        &[("echo", 7, 7), ("rank", 7, 2), ("other", 9, 9), ("rank", 9, 1), ("other", 9, 9), ("echo", 7, 7)],
        |value| matches!(value, Value::Tuple(values) if values.as_slice() == [Value::Int(9), Value::Int(7)]),
        |trace, program, references, meter| {
            let native = traced_native(trace, program, "sort");
            let (left, right, key) = (traced_body(program, "left"), traced_body(program, "right"),
                traced_body(program, "key"));
            let call = &trace.calls[native];
            assert!(call.complete);
            assert!(call.targets.iter().any(|target| trace.contexts[*target].body == key
                && trace.contexts[*target].entered_by == Some(EnteredBy::Call(native))));
            assert!(!call.results.iter().any(|result| matches!(result, CallResult::Body(_))),
                "key returns feed only the comparison walk, never the sorted sequence");
            let [CallResult::NativeOutput(output)] = call.results.as_slice() else {
                panic!("Sort owns one permutation of its original input");
            };
            let output = *output;
            assert!(trace.outputs[output].kind == NativeOutputKind::SortSequence {input_extent: 2});
            let mut expected = vec![left, right];
            expected.sort_unstable();
            for field in 0..2 {
                let projected = trace.source_work(program, references, SourceWork::Emit {
                    source: ValueSource::NativeOutput(output), fields: vec![field], goal: 0,
                }, meter).unwrap();
                assert!(projected.complete);
                assert_eq!(source_bodies(trace, program, projected.values, meter), expected,
                    "each sorted position may hold any original element");
            }
            assert!(trace.preflight_source(ValueSource::NativeOutput(output), program, references, meter).unwrap());
            for body in [left, right] {
                assert!(trace.contexts.iter().any(|context| context.body == body && context.entered_by.is_some()));
            }
        },
    );
}

#[test]
fn sort_written_key_comparison_enters_the_actual_cmp_row() {
    callback_native_trace(
        "pub echo: Integer -> Integer\npub other: Integer -> Integer\npub weigh: Integer -> Integer",
        "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\ntype K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if (host.weigh self.n) < other.n { Less } else { Greater } }\nkey: (() -> Integer) -> K = callback => K (callback ())\noriginal: Vec<() -> Integer> = [left, right]\nsorted: Vec<() -> Integer> = original | sort --by key\nsorted | { [a, b] => (a (), b ()), _ => (0, 0) }",
        &[("echo", 7, 7), ("other", 9, 9), ("weigh", 9, 1), ("other", 9, 9), ("echo", 7, 7)],
        |value| matches!(value, Value::Tuple(values) if values.as_slice() == [Value::Int(9), Value::Int(7)]),
        |trace, program, _, _| {
            let native = traced_native(trace, program, "sort");
            let key = traced_body(program, "key");
            let call = &trace.calls[native];
            assert!(call.complete);
            let tables = program.tables.borrow();
            let member = tables.dispatch.iter().position(|member| member.label == "cmp").unwrap();
            let row = tables.dispatch[member].rows.iter().position(|row|
                matches!(row.receiver, hir::Type::Meaning {index, ..} if tables.meanings[index].label == "K")).unwrap();
            let hir::Implementation::Definition {index, ..} = tables.dispatch[member].rows[row].target else {
                panic!("the key's written comparison row");
            };
            let written = program.definitions[index].unwrap();
            let entered = call.targets.iter().copied().filter(|target| trace.contexts[*target].body == written)
                .collect::<Vec<_>>();
            assert_eq!(entered.len(), 2, "the written row enters once per actual receiver key");
            let spot = tables.dispatch[member].rows[row].receiver_spot.unwrap();
            let mut receivers = Vec::new();
            for entered in entered {
                assert_eq!(trace.contexts[entered].entered_by, Some(EnteredBy::Call(native)));
                for index in 0..2 {
                    let Some(Some(ArgumentSource::Sources(sources))) = trace.contexts[entered].only().arguments.get(index) else {
                        panic!("both keys reach the row");
                    };
                    assert!(sources.iter().all(|source| matches!(source,
                        ValueSource::Aggregate {kind: AggregateKind::Record, context, ..}
                            if trace.contexts[*context].body == key)),
                        "each operand is a key the actual key callback constructs");
                    assert_eq!(sources.len(), if index == spot {1} else {2},
                        "the receiver key is paired with every actual key");
                    if index == spot {receivers.push(sources[0]);}
                }
            }
            assert!(receivers[0] != receivers[1], "each receiver is a distinct actual key");
            assert!(trace.calls.iter().any(|call| trace.contexts[call.context].body == written
                && trace.contexts[call.context].entered_by.is_some() && call.complete
                && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                        if tables.declarations[index].label == "weigh")),
                "the written comparison body runs its actual host request");
            assert!(!trace.contexts.iter().any(|context| context.entered_by.is_some()
                && program.receiver_adapters.iter().any(|adapter| adapter.body == context.body)),
                "receiver-only adapter contexts remain unentered");
        },
    );
}

/// The definition body of `K`'s written `cmp` row.
fn written_cmp_body(
    program: &crate::mir::Program,
    label: &str,
) -> (usize, usize) {
    let tables = program.tables.borrow();
    let member = tables
        .dispatch
        .iter()
        .position(|member| member.label == "cmp")
        .unwrap();
    let row = tables.dispatch[member].rows.iter().position(|row|
        matches!(row.receiver, hir::Type::Meaning {index, ..} if tables.meanings[index].label == label)).unwrap();
    let hir::Implementation::Definition { index, .. } =
        tables.dispatch[member].rows[row].target
    else {
        panic!("the written comparison row");
    };
    (
        program.definitions[index].unwrap(),
        tables.dispatch[member].rows[row].receiver_spot.unwrap(),
    )
}

const SORT_KEY_HOST: &str = "pub echo: Integer -> Integer\npub other: Integer -> Integer\npub weigh: Integer -> Integer";

const SORT_KEY_HEADER: &str = "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\ntype K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if (host.weigh self.n) < other.n { Less } else { Greater } }\n";

#[test]
fn sort_nested_field_written_cmp_enters_the_field_row() {
    let text = alloc::format!("{SORT_KEY_HEADER}type W: Ord {{ inner: K }}\nkey: (() -> Integer) -> W = callback => W (K (callback ()))\noriginal: Vec<() -> Integer> = [left, right]\nsorted: Vec<() -> Integer> = original | sort --by key\nsorted | {{ [a, b] => (a (), b ()), _ => (0, 0) }}");
    callback_native_trace(
        SORT_KEY_HOST,
        &text,
        &[
            ("echo", 7, 7),
            ("other", 9, 9),
            ("weigh", 9, 1),
            ("other", 9, 9),
            ("echo", 7, 7),
        ],
        |value| matches!(value, Value::Tuple(values) if values.as_slice() == [Value::Int(9), Value::Int(7)]),
        |trace, program, _, _| {
            let native = traced_native(trace, program, "sort");
            let key = traced_body(program, "key");
            let (written, spot) = written_cmp_body(program, "K");
            let call = &trace.calls[native];
            assert!(
                call.complete,
                "every comparison row the structural walk reaches is entered"
            );
            let entered = call
                .targets
                .iter()
                .copied()
                .filter(|target| trace.contexts[*target].body == written)
                .collect::<Vec<_>>();
            assert_eq!(
                entered.len(),
                2,
                "the field's written row enters once per actual inner key"
            );
            let mut receivers = Vec::new();
            for entered in entered {
                assert_eq!(
                    trace.contexts[entered].entered_by,
                    Some(EnteredBy::Call(native))
                );
                for index in 0..2 {
                    let Some(Some(ArgumentSource::Sources(sources))) =
                        trace.contexts[entered].only().arguments.get(index)
                    else {
                        panic!("both inner keys reach the row");
                    };
                    assert!(sources.iter().all(|source| matches!(source,
                        ValueSource::Aggregate {kind: AggregateKind::Record, context, ..}
                            if trace.contexts[*context].body == key)),
                        "each operand is the projected inner K the key callback constructs");
                    assert_eq!(
                        sources.len(),
                        if index == spot { 1 } else { 2 }
                    );
                    if index == spot {
                        receivers.push(sources[0]);
                    }
                }
            }
            assert!(
                receivers[0] != receivers[1],
                "each receiver is a distinct actual inner key"
            );
            let tables = program.tables.borrow();
            assert!(trace.calls.iter().any(|call| trace.contexts[call.context].body == written
                && trace.contexts[call.context].entered_by.is_some() && call.complete
                && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                        if tables.declarations[index].label == "weigh")),
                "the nested written comparison runs its actual host request");
        },
    );
}

#[test]
fn sort_unmodeled_reachable_cmp_is_incomplete() {
    // The walk reaches K's written row through sequence elements, which
    // the graph cannot place at a known field.
    let text = alloc::format!("{SORT_KEY_HEADER}type W: Ord {{ items: Vec<K> }}\nkey: (() -> Integer) -> W = callback => {{ items: Vec<K> = [K (callback ())]\nW items }}\noriginal: Vec<() -> Integer> = [left, right]\nsorted: Vec<() -> Integer> = original | sort --by key\nsorted | {{ [a, b] => (a (), b ()), _ => (0, 0) }}");
    callback_native_trace(
        SORT_KEY_HOST,
        &text,
        &[
            ("echo", 7, 7),
            ("other", 9, 9),
            ("weigh", 9, 1),
            ("other", 9, 9),
            ("echo", 7, 7),
        ],
        |value| matches!(value, Value::Tuple(values) if values.as_slice() == [Value::Int(9), Value::Int(7)]),
        |trace, program, _, _| {
            let native = traced_native(trace, program, "sort");
            assert!(!trace.calls[native].complete,
                "a reachable written comparison the graph does not enter never certifies the Sort");
        },
    );
}

#[test]
fn sort_single_element_enters_no_comparison() {
    let text = alloc::format!("{SORT_KEY_HEADER}key: (() -> Integer) -> K = callback => K (callback ())\noriginal: Vec<() -> Integer> = [left]\nsorted: Vec<() -> Integer> = original | sort --by key\nsorted | {{ [a] => a (), _ => 0 }}");
    callback_native_trace(
        SORT_KEY_HOST,
        &text,
        &[("echo", 7, 7), ("echo", 7, 7)],
        |value| *value == Value::Int(7),
        |trace, program, _, _| {
            let native = traced_native(trace, program, "sort");
            let key = traced_body(program, "key");
            let (written, _) = written_cmp_body(program, "K");
            let call = &trace.calls[native];
            assert!(call.complete);
            assert!(
                call.targets
                    .iter()
                    .any(|target| trace.contexts[*target].body == key),
                "the single key is still computed"
            );
            assert!(
                trace
                    .contexts
                    .iter()
                    .filter(|context| context.body == written)
                    .all(|context| context.entered_by.is_none()),
                "a one-element merge performs no comparison"
            );
        },
    );
}

#[test]
fn len_of_callback_container_keeps_owner_without_entry() {
    callback_native_trace(
        "pub echo: Integer -> Integer",
        "use host\nleft: () -> Integer = _ => host.echo 7\noriginal: Vec<() -> Integer> = [left]\ncount: Natural = len original\n(count, original | { [a] => a (), _ => 0 })",
        &[("echo", 7, 7)],
        |value| matches!(value, Value::Tuple(values) if values.as_slice() == [Value::Int(1), Value::Int(7)]),
        |trace, program, _, _| {
            let left = traced_body(program, "left");
            let native = traced_native(trace, program, "len");
            let call = &trace.calls[native];
            assert!(call.complete && call.targets.is_empty() && call.results.is_empty(),
                "len reads only the container extent");
            assert!(!trace.contexts.iter().any(|context| context.entered_by == Some(EnteredBy::Call(native))));
            assert!(trace.contexts.iter().any(|context| context.body == left
                && matches!(context.entered_by, Some(EnteredBy::Call(call)) if call != native)),
                "the container owner still reaches its later actual element call");
        },
    );
}

#[test]
fn apply_supplied_callback_enters_actual_context() {
    callback_native_trace(
        "pub echo: Integer -> Integer",
        "use host\napply: (Integer -> Integer) -> Integer -> Integer = f x => f x\ncallback: Integer -> Integer = value => host.echo value\napply callback 7",
        &[("echo", 7, 7)],
        |value| *value == Value::Int(7),
        |trace, program, _, _| {
            let (apply, callback) = (traced_body(program, "apply"), traced_body(program, "callback"));
            let applied = trace.calls.iter().position(|call| call.site.0 == apply && matches!(
                program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Value(_), ..}))
                .expect("apply calls its supplied callback value");
            let call = &trace.calls[applied];
            assert!(call.complete);
            assert!(trace.contexts[call.context].entered_by.is_some());
            assert!(call.targets.iter().any(|target| trace.contexts[*target].body == callback
                && trace.contexts[*target].entered_by == Some(EnteredBy::Call(applied))),
                "the supplied callback enters from the actual apply context");
        },
    );
}

#[test]
fn written_sort_preserves_a_global_through_its_entered_rows() {
    let text = "use fs\ntype K: Ord { n: Integer }\nimpl K: Ord { cmp = other self => Less }\ntype W: Ord { inner: K }\nxs: Vec<Integer> = [fs.good 3, 1, 2]\nf: Integer -> Integer = x => x + 10\nsorted: Vec<Integer> = xs | sort --by (x => W (K x))\n(sorted | len) + (f 2)";
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("fs", "pub good: Integer -> Integer")
        .unwrap();
    let code = Executable::check_source(
        text,
        declarations,
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admit::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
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
    let table = program.tables.borrow();
    let definition = table
        .definitions
        .iter()
        .position(|definition| definition.label == "f")
        .unwrap();
    let sort = trace.calls.iter().position(|call| matches!(program.bodies[call.site.0].blocks[call.site.1].terminator, crate::mir::Terminator::Call { callee: crate::mir::Callee::Native(index), .. } if table.declarations[index].label == "sort")).expect("runtime sort");
    assert!(trace.calls[sort].complete);
    drop(table);
    // The trace scans each entered body by its own references, as
    // the retained proof does.
    let mut bodies = alloc::vec![program.main];
    bodies.extend(trace.contexts.iter().map(|context| context.body));
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &bodies,
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    // The complete sort entered K's written `cmp` row, which writes
    // no global.
    assert!(trace
        .call_preserves_global(program, &references, sort, definition, &meter)
        .unwrap());
    // Each entered body, the key callback and the `cmp` row, is
    // visited: a store of `f` in any of them is seen.
    let targets = trace.calls[sort].targets.clone();
    assert!(targets.len() >= 2, "{targets:?}");
    for target in targets {
        let body = trace.contexts[target].body;
        let mut writer = program.clone();
        writer.bodies[body].blocks[0].statements.push(
            crate::mir::Statement::Store {
                definition,
                value: crate::mir::Operand::Local(0),
            },
        );
        assert!(!trace
            .call_preserves_global(
                &writer,
                &references,
                sort,
                definition,
                &meter
            )
            .unwrap());
    }
    // Without the completeness proof the sort's targets prove nothing.
    trace.calls[sort].complete = false;
    assert!(!trace
        .call_preserves_global(program, &references, sort, definition, &meter)
        .unwrap());
}

const ECHO_HOST: &str = "pub echo: Integer -> Integer";

#[test]
fn member_walks_into_written_rows_stay_incomplete() {
    // Each walk reaches a written row whose body asks the host: the VM
    // runs it (one request), so the graph, which does not enter it, must
    // leave the walking call incomplete rather than certify it.
    let k_eq = "type K: Eq { n: Integer }\nimpl K: Eq { eq = self other => (methods.echo self.n) == other.n }\n";
    let k_show = "type K: Show { n: Integer }\nimpl K: Show { show = self => { x = methods.echo 1\n\"k\" } }\ntype W: Show { inner: K }\n";
    let int = (Scalar::Int, Scalar::Int);
    let bool = (Scalar::Int, Scalar::Bool);
    for (defs, places, walk) in [
        ("type C: Len { n: Integer }\nimpl C: Len { len: Self -> Natural = self => { x = methods.echo 1\n2 } }\nwrapper: Integer -> Integer = k => len (C k)\n".into(), int, "len"),
        (alloc::format!("{k_show}wrapper: Integer -> Integer = k => {{ s = show (W (K k))\n1 }}\n"), int, "show"),
        (alloc::format!("{k_show}sh = x => x.show\nwrapper: Integer -> Integer = k => {{ s = sh (W (K k))\n1 }}\n"), int, "derived Show"),
        (alloc::format!("{k_eq}type W: Eq {{ inner: K }}\nwrapper: Integer -> Bool = k => (W (K k)) == (W (K 1))\n"), bool, "derived Eq"),
        (alloc::format!("{k_eq}type W: Eq {{ inner: K }}\nsame = a b => a == b\nwrapper: Integer -> Bool = k => same (W (K k)) (W (K 1))\n"), bool, "derived Eq"),
        ("type K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if (methods.echo self.n) < other.n { Less } else { Greater } }\ntype W: Ord { inner: K }\nwrapper: Integer -> Bool = k => (W (K k)) < (W (K 1))\n".into(), bool, "derived Cmp"),
        (alloc::format!("{k_eq}wrapper: Integer -> Integer = k => {{ xs: Vec<K> = [K k, K 1]\nc = xs | count\n1 }}\n"), int, "count"),
    ] {
        let defs = alloc::format!("use methods\n{defs}");
        let (asked, outcome, traced) = receiver_graph(Some(ECHO_HOST), &defs, 5, places, &Value::Int(1));
        assert_eq!(asked, 1, "{defs}: the VM runs the written row");
        assert!(matches!(outcome, Outcome::Done(Ok(_))), "{defs}: {outcome:?}");
        let incomplete = traced.unwrap();
        assert!(incomplete.iter().any(|call| call == walk), "{defs}: {incomplete:?}");
    }
    // Negative controls: walks that meet no written row stay complete.
    for (defs, places) in [
        ("type W: Eq { n: Integer }\nwrapper: Integer -> Bool = k => (W k) == (W 1)\n", bool),
        ("wrapper: Integer -> Integer = k => { xs: Vec<Integer> = [k]\nlen xs }\n", int),
        ("type P: Show { n: Integer }\nwrapper: Integer -> Integer = k => { s = show (P k)\n1 }\n", int),
    ] {
        let (asked, outcome, traced) = receiver_graph(None, defs, 5, places, &Value::Int(1));
        assert_eq!(asked, 0);
        assert!(matches!(outcome, Outcome::Done(Ok(_))), "{defs}: {outcome:?}");
        assert_eq!(traced.unwrap(), Vec::<alloc::string::String>::new(), "{defs}");
    }
}

#[test]
fn fold_scalar_accumulator_completes() {
    for (step, expected) in [("acc + x", 8), ("x + acc", 8), ("x + 1", 3)] {
        receiver_trace(None, &alloc::format!("wrapper: Integer -> Integer = k => [1, 2] | fold k (acc x => {step})\n"),
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(expected), |traced| {
                assert_eq!(traced.entered_operations("fold"), [true]);
                assert!(traced.entered_operations("add").iter().all(|complete| *complete),
                    "the step reads a scalar accumulator without a source");
            });
    }
}

#[test]
fn fold_identity_callable_accumulator_completes() {
    // `acc item => acc` returns the threaded accumulator: the Fold result
    // is its least fixpoint, the initial callback, never unknown.
    receiver_trace(None, "step: (Integer -> Integer) -> Integer -> (Integer -> Integer) = acc item => acc\nwrapper: Integer -> Integer = k => { f = [1, 2] | fold (x => x + k) step\nf 1 }\n",
        5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(6), |traced| {
            assert_eq!(traced.entered_operations("fold"), [true]);
            let initial = traced.wrapper_closure(0);
            assert!(traced.trace.contexts.iter().any(|context| context.body == initial
                && matches!(context.entered_by, Some(EnteredBy::Call(_)))),
                "the applied Fold result enters the initial callback");
        });
    // A step that returns either the accumulator or a new closure: both
    // reach the application.
    receiver_trace(None, "step: (Integer -> Integer) -> Integer -> (Integer -> Integer) = acc item => if item > 1 { acc } else { x => x + item }\nwrapper: Integer -> Integer = k => { f = [1, 2] | fold (x => x + k) step\nf 1 }\n",
        5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(2), |traced| {
            let step = traced_body(traced.program, "step");
            let returned = created_closure(traced.program, step);
            assert!(traced.trace.contexts.iter().any(|context| context.body == returned
                && matches!(context.entered_by, Some(EnteredBy::Call(_)))),
                "the step's own closure is entered by the application");
        });
}

#[test]
fn walked_comparison_written_criterion_matches_installed_natives() {
    // `walked_comparison` counts a declared row as written outside the
    // prelude; the VM counts it written when no native implements it.
    // Both agree when every prelude row is a checked native and no host
    // row is.
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("methods", "pub type H: Ord { pub n: Integer }\nimpl H: Ord { cmp: Self -> (self: Self) -> Ordering }").unwrap();
    let module = crate::parse::parse(crate::lex::lex("use methods\ntype K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if self.n < other.n { Less } else { Greater } }\ncompare: Ord a => a -> a -> Ordering = a b => a.cmp b\nh: methods.H -> methods.H -> Ordering = a b => compare a b\n(compare 1 2, compare (K 1) (K 2), h)")).unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let program = crate::check::program(&unit);
    let program = &program;
    // Dispatch rows are lowered as the run reaches their member.
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(program), Outcome::Done(Ok(_))));
    let tables = program.tables.borrow();
    let mut seen = (false, false);
    for member in tables
        .dispatch
        .iter()
        .filter(|member| member.label == "cmp")
    {
        for row in &member.rows {
            let hir::Implementation::Declared(declaration) = row.target else {
                continue;
            };
            let prelude = Some(tables.declarations[declaration].namespace)
                == tables.prelude_namespace;
            let native = crate::admit::machine::native_callback(
                program,
                declaration,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .is_ok();
            assert_eq!(
                prelude, native,
                "{}",
                tables.declarations[declaration].label
            );
            if prelude {
                seen.0 = true;
            } else {
                seen.1 = true;
            }
        }
    }
    assert_eq!(
        seen,
        (true, true),
        "both a prelude and a host cmp row are checked"
    );
}

#[test]
fn then_over_a_stored_inactive_value_passes_it_through() {
    // The stored `Nothing` is an actual record of constructor 1: `then`
    // passes it through and never enters the callback.
    receiver_trace(None, "nothing: Maybe<Integer> = Nothing\nwrapper: Integer -> Integer = k => { r = Maybe.then (x => Just (x + k)) nothing\n7 }\n",
        5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(7), |traced| {
            assert_eq!(traced.entered_operations("then"), [true]);
            assert!(!traced.entered(traced.wrapper_closure(0)), "the callback stays unentered");
            let wrapper = traced_body(traced.program, "wrapper");
            let then = traced.trace.calls.iter().find(|call| call.site.0 == wrapper).unwrap();
            assert!(then.targets.is_empty());
            assert!(matches!(then.results.as_slice(), [CallResult::NativeOutput(_)]),
                "the passed-through value is the call's one output");
        });
}
