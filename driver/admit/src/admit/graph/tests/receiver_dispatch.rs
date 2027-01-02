use super::super::*;
use super::support::*;
use crate::{admit::RunLimits, embed::Outcome, vm::Machine};
use alloc::boxed::Box;

#[test]
fn packed_receiver_choices_keep_each_selected_row_and_payload_correlated() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("methods", "pub type Shape where self.op: Integer -> Integer\npub type M: Shape { pub n: Integer }\npub type N: Shape { pub n: Integer }\nimpl M: Shape { op: Integer -> (self: Self) -> Integer }\nimpl N: Shape { op: Integer -> (self: Self) -> Integer }").unwrap();
    let source = "use methods\nleft: methods.Shape = methods.M 7\nright: methods.Shape = methods.N 9\nget = receiver => receiver.op\nwrapper = flag => { receiver = if flag { left } else { right }\ncallable = get receiver\ncallable 13 }\n";
    let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
        "{source}wrapper"
    )))
    .unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let executed = crate::check::program(&unit);
    for (flag, label, number) in [(true, "M", 7), (false, "N", 9)] {
        let mut control = Machine::new(None);
        let input = Prelude::new(&executed.tables.borrow()).bool(flag);
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = control.run_with_input(&executed, input).unwrap()
        else {
            panic!("original selected operation");
        };
        let [Value::Int(13), Value::Record(receiver)] = arguments.as_slice()
        else {
            panic!("original receiver opening");
        };
        let joined = control.program().unwrap();
        let tables = joined.tables.borrow();
        assert_eq!(tables.meanings[receiver.meaning].label, label);
        assert!(
            matches!(receiver.fields.as_slice(), [Value::Int(n)] if *n == number)
        );
        assert!(tables.dispatch.iter().flat_map(|member| &member.rows).any(
            |row| matches!(row.target, hir::Implementation::Declared(index)
                if index == declaration)
                && matches!(row.receiver, hir::Type::Meaning {index, ..}
                    if index == receiver.meaning)
        ));
        drop(tables);
        assert!(matches!(control.reply(&executed,
            crate::embed::Reply::Value(Ok(Value::Int(number)))),
            Outcome::Done(Ok(Value::Int(n))) if n == number));
    }
    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{source}(wrapper, 7, \"s\")"),
        &declarations,
    );
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Meaning {
            index: prelude.bool.unwrap(),
            arguments: Vec::new(),
        }),
        result: Box::new(hir::Type::Meaning {
            index: prelude.integer.unwrap(),
            arguments: Vec::new(),
        }),
    };
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    roots
        .closure_parts(
            program,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let Value::Function(wrapper) = &values[0] else {
        unreachable!()
    };
    let references = crate::admit::machine::program_references(
        program,
        &shapes,
        &[wrapper.body],
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    roots.callables.truncate(1);
    let fuel = machine.charged();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let trace = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    let full_call = trace
        .calls
        .iter()
        .find(|call| {
            call.site.0 == wrapper.body
                && matches!(
                    program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {
                        callee: crate::mir::Callee::Value(_),
                        ..
                    }
                )
        })
        .unwrap();
    assert!(full_call.complete);
    assert_eq!(full_call.targets.len(), 2);
    assert_eq!(full_call.results.len(), 2);
    assert!(full_call
        .results
        .iter()
        .all(|result| matches!(result, CallResult::Body(_))));
    let tables = program.tables.borrow();
    let mut rows = Vec::new();
    for target in &full_call.targets {
        let context = &trace.contexts[*target];
        let adapter = program
            .receiver_adapters
            .iter()
            .find(|adapter| adapter.body == context.body)
            .unwrap();
        let row = &tables.dispatch[adapter.member].rows[adapter.row];
        let hir::Type::Meaning { index, .. } = row.receiver else {
            unreachable!()
        };
        let Some(Some(ArgumentSource::Sources(sources))) =
            context.only().arguments.first()
        else {
            panic!("entered receiver source");
        };
        let [ValueSource::Value(Value::Record(record))] = sources.as_slice()
        else {
            panic!("exactly one opened receiver belongs to each row");
        };
        assert_eq!(record.meaning, index);
        assert!(machine.globals().any(|(_, value)| matches!(value,
            Value::Packed(packed) if core::ptr::eq(packed.value(),
                match sources[0] { ValueSource::Value(value) => value,
                    _ => unreachable!() }))));
        rows.push((adapter.member, adapter.row));
    }
    assert_ne!(rows[0], rows[1]);
    drop(tables);
    check_graph_quotas(
        &roots,
        program,
        &shapes,
        &references,
        &machine,
        meter.charges(),
        trace.calls.len(),
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn dynamic_adapter_preserves_full_member_argument_order() {
    dynamic_adapter_full_call(false, false);
}

#[test]
fn dynamic_adapter_opens_the_actual_packed_receiver_before_full_entry() {
    dynamic_adapter_full_call(true, true);
}

#[test]
fn dynamic_adapter_preserves_the_actual_stored_receiver_before_full_entry() {
    dynamic_adapter_full_call(false, true);
}

fn dynamic_adapter_full_call(packed: bool, stored: bool) {
    let mut declarations = crate::decl::Declarations::new();
    let header = if packed {
        "pub type Shape where self.op: Integer -> String -> Integer\n pub type M: Shape { pub n: Integer }\nimpl M: Shape { op: Integer -> String -> (self: Self) -> Integer }"
    } else {
        "pub type M { pub n: Integer }\nimpl M { op: Integer -> String -> (self: Self) -> Integer }"
    };
    declarations.module("methods", header).unwrap();
    let source = if packed {
        "use methods\nreceiver: methods.Shape = methods.M 7\ninvoke = receiver number text => receiver.op number text\nwrapper = _ => invoke receiver 13 \"word\"\n"
    } else if stored {
        "use methods\nreceiver: methods.M = methods.M 7\ninvoke = receiver number text => receiver.op number text\nwrapper = _ => invoke receiver 13 \"word\"\n"
    } else {
        "use methods\ninvoke = receiver number text => receiver.op number text\nwrapper = _ => invoke (methods.M 7) 13 \"word\"\n"
    };
    let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
        "{source}wrapper ()"
    )))
    .unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let executed = crate::check::program(&unit);
    let mut control = Machine::new(None);
    let Outcome::Request(crate::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = control.run(&executed)
    else {
        panic!("original declared member")
    };
    let joined = control.program().unwrap();
    assert_eq!(joined.tables.borrow().declarations[declaration].label, "op");
    assert!(matches!(
        arguments.as_slice(),
        [Value::Int(13), Value::Text(_), Value::Record(_)]
    ));
    assert!(matches!(
        control.reply(&executed, crate::embed::Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(7)))
    ));
    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{source}(wrapper, 7, \"s\")"),
        &declarations,
    );
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    if packed {
        let receiver = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "receiver")
            .unwrap();
        assert!(
            machine.globals().any(|(index, value)| index == receiver
                && matches!(value, Value::Packed(_))),
            "actual initialized receiver retains its protocol package"
        );
    }
    let prelude = Prelude::new(&tables);
    let invoke = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "invoke")
        .and_then(|index| program.definitions[index])
        .unwrap();
    let (block, from) = program.bodies[invoke]
        .blocks
        .iter()
        .enumerate()
        .find_map(|(block, value)| {
            if let crate::mir::Terminator::Call {
                callee:
                    crate::mir::Callee::Dispatch {
                        witness: crate::mir::Witness::Value(receiver),
                        ..
                    },
                args,
                ..
            } = &value.terminator
            {
                Some((
                    block,
                    args.iter()
                        .position(|operand| operand == receiver)
                        .unwrap(),
                ))
            } else {
                None
            }
        })
        .expect("actual dynamic member call");
    assert_eq!(
        from, 0,
        "member syntax emits canonical receiver-first operands"
    );
    let crate::mir::Terminator::Call {
        callee: crate::mir::Callee::Dispatch { member, .. },
        ..
    } = &program.bodies[invoke].blocks[block].terminator
    else {
        unreachable!()
    };
    assert!(
        tables.dispatch[*member]
            .rows
            .iter()
            .any(|row| row.receiver_spot == Some(2)),
        "selected declaration retains self after number and text"
    );
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Unit),
        result: Box::new(hir::Type::Meaning {
            index: prelude.integer.unwrap(),
            arguments: Vec::new(),
        }),
    };
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    roots
        .closure_parts(
            program,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let Value::Function(wrapper) = &values[0] else {
        unreachable!()
    };
    let references = crate::admit::machine::program_references(
        program,
        &shapes,
        &[wrapper.body],
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    roots.callables.truncate(1);
    let fuel = machine.charged();
    let trace = roots
        .calls(
            program,
            &shapes,
            &references,
            &machine,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let producer = trace
        .calls
        .iter()
        .find(|call| call.site == (invoke, block))
        .unwrap();
    assert!(producer.targets.is_empty());
    assert!(producer.results.iter().any(|result|matches!(result,CallResult::View(index) if trace.views[*index].supplied==1)));
    let call = trace
        .calls
        .iter()
        .find(|call| {
            call.site.0 == invoke
                && matches!(
                    program.bodies[invoke].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {
                        callee: crate::mir::Callee::Value(_),
                        ..
                    }
                )
        })
        .expect("ordinary full application follows receiver-only Dispatch");
    assert!(
        !call.targets.is_empty(),
        "full adapter enters its original body"
    );
    assert!(call
        .results
        .iter()
        .any(|result| matches!(result, CallResult::Body(_))));
    if packed {
        let receiver = program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == "receiver")
            .unwrap();
        let (_, Value::Packed(original)) = machine
            .globals()
            .find(|(index, _)| *index == receiver)
            .unwrap()
        else {
            unreachable!()
        };
        assert!(call.targets.iter().any(|target|matches!(trace.contexts[*target].only().arguments.first(),Some(Some(ArgumentSource::Sources(sources))) if sources.iter().any(|source|matches!(source,ValueSource::Value(value) if core::ptr::eq(*value,original.value()))))),"entered adapter receiver is the original opened payload");
    }
    assert_eq!(machine.charged(), fuel);
}

const RECEIVER_ORD: &str = "type P: Ord { value: Integer }\nimpl P: Ord { cmp = self other => if self.value < other.value { Less } else { Greater } }\ntype Q: Ord { value: Integer }\nimpl Q: Ord { cmp = other self => if self.value < other.value { Less } else { Greater } }\ncompare: Ord a => a -> a -> Ordering = a b => a.cmp b\nlt: Ordering -> Integer = o => if o == Less { 1 } else { 0 }\n";

const RECEIVER_SHAPE: &str = "pub type Shape where self.op: Integer -> Integer\npub type M: Shape { pub n: Integer }\npub type N: Shape { pub n: Integer }\nimpl M: Shape { op: Integer -> (self: Self) -> Integer }\nimpl N: Shape { op: Integer -> (self: Self) -> Integer }";

const RECEIVER_OPL: &str =
    "type M { n: Integer }\nimpl M { op = delta self => self.n + delta }\n";

fn constructed(sources: &[Option<ArgumentSource<'_>>], index: usize) -> bool {
    matches!(sources.get(index), Some(Some(ArgumentSource::Sources(sources)))
        if !sources.is_empty() && sources.iter().all(|source| matches!(source,
            ValueSource::Aggregate {kind: AggregateKind::Record, ..})))
}

fn opened_records<'v>(
    sources: &[Option<ArgumentSource<'v>>],
    index: usize,
) -> Vec<&'v crate::value::Record> {
    let Some(Some(ArgumentSource::Sources(sources))) = sources.get(index)
    else {
        return Vec::new();
    };
    sources
        .iter()
        .map(|source| match source {
            ValueSource::Value(Value::Record(record)) => &**record,
            _ => panic!("an opened record operand, never its package"),
        })
        .collect()
}

#[test]
fn comparison_constructed_receivers_enter_the_rotated_row() {
    receiver_trace(None, &alloc::format!("{RECEIVER_ORD}wrapper: Integer -> Integer = k => lt (compare (Q 1) (Q 2))\n"),
        1, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(1), |traced| {
            assert_eq!(traced.entered_rows(), ["cmp:Q"]);
            let entered = traced.entered_arguments("cmp");
            assert_eq!(entered.len(), 1);
            assert!(constructed(entered[0], 0) && constructed(entered[0], 1),
                "both constructed operands reach the self-last row");
        });
}

#[test]
fn comparison_choice_keeps_each_paired_argument_source() {
    for flag in [1, 0] {
        receiver_trace(None, &alloc::format!("{RECEIVER_ORD}a = Q 1\nb = Q 2\nc = Q 0\nwrapper: Bool -> Integer = flag => {{ r = if flag {{ b }} else {{ c }}\nlt (compare a r) }}\n"),
            flag, (Scalar::Bool, Scalar::Int), 0, |value, _| *value == Value::Int(flag), |traced| {
                assert_eq!(traced.entered_rows(), ["cmp:Q"]);
                let entered = traced.entered_arguments("cmp");
                assert_eq!(entered.len(), 1);
                let fields = |records: Vec<&crate::value::Record>| {
                    let mut fields = records.iter().map(|record| match record.fields.as_slice() {
                        [Value::Int(n)] => *n, _ => unreachable!()}).collect::<Vec<_>>();
                    fields.sort_unstable();
                    fields
                };
                assert_eq!(fields(opened_records(entered[0], 0)), [1]);
                assert_eq!(fields(opened_records(entered[0], 1)), [0, 2],
                    "each chosen paired operand stays a source of the one row");
            });
    }
}

#[test]
fn comparison_correlation_keeps_packed_payload_pairs() {
    // Written eq over scalar fields: each opened payload, not its package,
    // reaches `other.n`.
    receiver_trace(None, "type M: Eq { n: Integer }\nimpl M: Eq { eq = self other => self.n == other.n }\neqp: Eq -> Eq -> Bool = a b => a == b\nleft: Eq = M 1\nright: Eq = M 2\nwrapper: Integer -> Bool = k => eqp left right\n",
        1, (Scalar::Int, Scalar::Bool), 0, |value, prelude| *value == prelude.bool(false), |traced| {
            assert_eq!(traced.entered_rows(), ["eq:M"]);
            let entered = traced.entered_arguments("eq");
            assert_eq!(entered.len(), 1);
            let numbers = |index| opened_records(entered[0], index).iter().map(|record|
                record.fields[0].clone()).collect::<Vec<_>>();
            assert_eq!(numbers(0), [Value::Int(1)]);
            assert_eq!(numbers(1), [Value::Int(2)]);
        });
    // A function field of the paired payload is reached through the pair.
    receiver_trace(None, "type M: Eq { f: Integer -> Integer }\nimpl M: Eq { eq = self other => (self.f 1) == (other.f 1) }\nleft: Eq = M (x => x)\nwrapper: Integer -> Bool = k => left == left\n",
        1, (Scalar::Int, Scalar::Bool), 0, |value, prelude| *value == prelude.bool(true), |traced| {
            assert_eq!(traced.entered_rows(), ["eq:M"]);
            let entered = traced.entered_arguments("eq");
            assert_eq!(entered.len(), 1);
            assert_eq!(opened_records(entered[0], 0).len(), 1);
            assert_eq!(opened_records(entered[0], 1).len(), 1);
            let identity = traced.trace.contexts.iter().any(|context| context.entered_by.is_some()
                && context.only().origin.is_some() && traced.program.bodies[context.body].arity == 1
                && !traced.program.receiver_adapters.iter().any(|adapter| adapter.body == context.body));
            assert!(identity, "the payload's callback is entered from the written row");
        });
}

#[test]
fn packed_comparison_tag_mismatch_does_not_enter_the_row() {
    receiver_trace(None, "type M: Eq { f: Integer -> Integer }\nimpl M: Eq { eq = self other => (self.f 1) == (other.f 1) }\ntype N: Eq { g: Integer -> Integer }\nimpl N: Eq { eq = self other => (self.g 2) == (other.g 2) }\neqp: Eq -> Eq -> Bool = a b => a == b\nleft: Eq = M (x => x)\nright: Eq = N (x => x)\nwrapper: Integer -> Bool = k => eqp left right\n",
        1, (Scalar::Int, Scalar::Bool), 0, |value, prelude| *value == prelude.bool(false), |traced| {
            assert!(traced.entered_rows().is_empty(), "the receiver's row is never entered");
            let eqp = traced_body(traced.program, "eqp");
            let applied = traced.trace.calls.iter().find(|call| call.site.0 == eqp && matches!(
                traced.program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Value(_), ..})).unwrap();
            assert!(applied.complete && applied.targets.is_empty() && applied.results.is_empty(),
                "an intrinsic tag mismatch answers false without a row");
        });
}

#[test]
fn dispatch_opens_a_pack_constructed_at_the_call() {
    receiver_trace(Some(RECEIVER_SHAPE), "use methods\ncall: methods.Shape -> Integer = s => s.op 13\nwrapper: Bool -> Integer = flag => call (methods.M 7)\n",
        1, (Scalar::Bool, Scalar::Int), 1, |value, _| *value == Value::Int(1), |traced| {
            assert_eq!(traced.entered_rows(), ["op:M"]);
            let entered = traced.entered_arguments("op");
            assert_eq!(entered.len(), 1);
            assert!(entered[0].iter().any(|argument| matches!(argument, Some(ArgumentSource::Sources(sources))
                if matches!(sources.as_slice(), [ValueSource::Aggregate {kind: AggregateKind::Record, ..}]))),
                "the adapter receives the pack's constructed payload");
        });
    // A primitive payload selects by the pack's source type alone.
    receiver_trace(None, "sh: Show -> String = x => x.show\nwrapper: Integer -> Integer = k => { s = sh k\n7 }\n",
        5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(7), |traced| {
            assert_eq!(traced.entered_rows(), ["show:Integer"]);
            let entered = traced.entered_arguments("show");
            assert!(!matches!(entered[0].first(), Some(Some(ArgumentSource::Sources(sources))) if !sources.is_empty()),
                "the opened scalar payload, which has no source, replaces its package");
        });
}

#[test]
fn dispatch_field_row_projects_the_actual_receiver_field() {
    receiver_trace(None, "type R { n: Integer }\nget = r => r.n\nwrapper: Integer -> Integer = k => get (R 4)\n",
        5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(4), |traced| {
            assert!(traced.entered_rows().is_empty());
            let get = traced_body(traced.program, "get");
            let field = traced.trace.calls.iter().find(|call| call.site.0 == get).unwrap();
            assert!(field.complete && field.targets.is_empty() && field.results.is_empty(),
                "a scalar field is the call's value itself");
        });
    receiver_trace(None, "type F { op: Integer -> Integer }\ncall = x d => x.op d\nwrapper: Integer -> Integer = k => call (F (x => x)) k\n",
        5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(5), |traced| {
            let callback = traced.wrapper_closure(0);
            let call = traced_body(traced.program, "call");
            let field = traced.trace.calls.iter().find(|call_| call_.site.0 == call && matches!(
                traced.program.bodies[call_.site.0].blocks[call_.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Dispatch {..}, ..})).unwrap();
            assert!(matches!(field.results.as_slice(), [CallResult::View(_)]),
                "the function field is the receiver-only call's value");
            assert!(traced.trace.contexts.iter().any(|context| context.body == callback
                && matches!(context.entered_by, Some(EnteredBy::Call(_)))),
                "the actual field callback is entered");
        });
}

#[test]
fn dispatch_mixed_field_and_written_rows_keep_each_selected_row() {
    for flag in [1, 0] {
        receiver_trace(None, &alloc::format!("type F {{ op: Integer -> Integer }}\n{RECEIVER_OPL}call = x d => x.op d\nf = F (x => x)\nm = M 4\nwrapper: Bool -> Integer = flag => if flag {{ call f 1 }} else {{ call m 2 }}\n"),
            flag, (Scalar::Bool, Scalar::Int), 0, |value, _| *value == Value::Int(if flag == 1 {1} else {6}), |traced| {
                assert_eq!(traced.entered_rows(), ["op:M"], "the written row enters only its own receiver");
                let entered = traced.entered_arguments("op");
                assert_eq!(entered.len(), 1);
                assert!(matches!(opened_records(entered[0], 0).as_slice(), [record] if record.fields[0] == Value::Int(4)));
                let callback = traced.stored_field_callback("f");
                assert!(traced.entered(callback), "the field row enters the stored field callback");
            });
    }
}

#[test]
fn dispatch_scalar_receiver_selects_by_concrete_context_meaning() {
    for (defs, input, places, expected) in [
        ("same = a b => a == b\nwrapper: Integer -> Bool = k => same 4 k\n", 4, (Scalar::Int, Scalar::Bool), None),
        ("same = a b => a == b\nwrapper: Integer -> Bool = k => same k 3\n", 3, (Scalar::Int, Scalar::Bool), None),
        ("sh = x => x.show\nwrapper: Integer -> Integer = n => { s = sh n\n7 }\n", 5, (Scalar::Int, Scalar::Int), Some(7)),
    ] {
        receiver_trace(None, defs, input, places, 0, |value, prelude| expected.map_or_else(|| *value == prelude.bool(true), |n| *value == Value::Int(n)), |traced| {
            let rows = traced.entered_rows();
            assert!(rows == ["eq:Integer"] || rows == ["show:Integer"], "{rows:?}");
        });
    }
}

#[test]
fn meaning_witness_dispatch_selects_the_context_literal_row() {
    receiver_trace(None, &alloc::format!("{RECEIVER_OPM}call = r => r.op 1\nwrapper: Integer -> Integer = k => call (M 4)\n"),
        5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(5), |traced| {
            assert_eq!(traced.entered_rows(), ["op:M"]);
        });
    receiver_trace(
        None,
        "lit = x => x + 1\nwrapper: Integer -> Integer = k => lit k\n",
        5,
        (Scalar::Int, Scalar::Int),
        0,
        |value, _| *value == Value::Int(6),
        |traced| {
            assert_eq!(traced.entered_rows(), ["add:Integer"]);
            let lit = traced_body(traced.program, "lit");
            let literal = traced
                .trace
                .calls
                .iter()
                .find(|call| {
                    call.site.0 == lit
                        && matches!(
                            traced.program.bodies[call.site.0].blocks
                                [call.site.1]
                                .terminator,
                            crate::mir::Terminator::Call {
                                callee: crate::mir::Callee::Dispatch {
                                    witness: crate::mir::Witness::Meaning(_),
                                    ..
                                },
                                ..
                            }
                        )
                })
                .expect("generic literal");
            assert!(literal.complete && literal.targets.is_empty());
        },
    );
}

#[test]
fn dispatch_tuple_receiver_selects_the_derived_row() {
    for (argument, row, kind) in [
        ("(k, 1)", "show:Tuple", AggregateKind::Tuple),
        ("[k, 1]", "show:Array", AggregateKind::Array),
    ] {
        receiver_trace(None, &alloc::format!("sh = x => x.show\nwrapper: Integer -> Integer = k => {{ s = sh {argument}\n7 }}\n"),
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(7), |traced| {
                assert_eq!(traced.entered_rows(), [row]);
                let entered = traced.entered_arguments("show");
                assert!(matches!(entered[0].first(), Some(Some(ArgumentSource::Sources(sources)))
                    if matches!(sources.as_slice(), [ValueSource::Aggregate {kind: actual, ..}] if *actual == kind)));
            });
    }
}

#[test]
fn constructed_receiver_with_input_scalar_field_completes() {
    for defs in [
        alloc::format!("{RECEIVER_OPM}call = r d => r.op d\nwrapper: Integer -> Integer = k => call (M k) k\n"),
        alloc::format!("{RECEIVER_OPM}mk = k => M k\ncall = r => r.op 1\nwrapper: Integer -> Integer = k => call (mk k)\n"),
    ] {
        let expected = if defs.contains("mk") {6} else {10};
        receiver_trace(None, &defs, 5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(expected), |traced| {
            assert_eq!(traced.entered_rows(), ["op:M"]);
            let entered = traced.entered_arguments("op");
            assert!(constructed(entered[0], 0), "the receiver built over the root input");
        });
    }
}

#[test]
fn host_declared_receiverless_row_is_incomplete_not_refused() {
    // A generic literal at a host meaning selects the host's declared
    // `literal` row by its witness alone; the VM hands it to the host.
    let (asked, _, traced) = receiver_graph(
        Some("pub type H: Add & Literal { pub n: Integer }\nimpl H: Add { add: Self -> (self: Self) -> Self }\nimpl H: Literal { literal: Form -> Self }"),
        "use methods\nlit: Add a, Literal a => a -> a = x => x + 1\nwrapper: Integer -> Integer = k => { h = lit (methods.H k)\n1 }\n",
        5, (Scalar::Int, Scalar::Int), &Value::Int(1));
    assert_eq!(asked, 1, "the VM asks the host for the literal");
    let incomplete =
        traced.expect("an unmodeled host row is incomplete, not a refusal");
    assert!(
        incomplete.iter().any(|call| call == "dispatch"),
        "{incomplete:?}"
    );
}

#[test]
fn derived_default_dispatch_keeps_the_unresolved_receiver_operand() {
    receiver_trace(None, "type M: Default { n: Integer = 2 }\nimpl M { op = self delta => self.n + delta }\ncall = r => r.op 1\nwrapper: Integer -> Integer = k => call M.default\n",
        5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(3), |traced| {
            assert_eq!(traced.entered_rows(), ["op:M"]);
            // A later pass selects the same row with the constructed record.
            // Only the type-selected view of r.op keeps r as an operand.
            let trace = &traced.trace;
            assert!(trace.calls.iter().flat_map(|call| &call.results).any(|result| {
                let CallResult::View(index) = result else { return false };
                let view = &trace.views[*index];
                matches!(view.source, ValueSource::Dispatch { .. })
                    && matches!(view.arguments.as_slice(), [Some(ArgumentSource::Operand(_))])
            }), "r.op retains the receiver before its default is resolved");
        });
}
