//! Receiver dispatch, prelude methods, adapters and operation witnesses.

use super::*;

#[test]
fn bound_members_align_the_receiver_to_the_selected_row() {
    let source = "type P: Ord { value: Integer }\nimpl P: Ord { cmp = self other => if self.value < other.value { Less } else { Greater } }\ntype Q: Ord { value: Integer }\nimpl Q: Ord { cmp = other self => if self.value < other.value { Less } else { Greater } }\ncompare: Ord a => a -> a -> Ordering = a b => a.cmp b\nalias: Ord a => a -> a -> Ordering = a b => { f = a.cmp\nf b }\n(compare 1 2, compare (P 1) (P 2), compare (Q 1) (Q 2), alias (P 1) (P 2), (P 1).cmp (P 2))";
    let (observed, units, code) = equal("bound_members", source);
    let result = observed.result.unwrap();
    let Value::Tuple(parts) = result else {
        panic!("expected comparison tuple")
    };
    assert_eq!(parts.len(), 5);
    assert!(parts.iter().all(|value| matches!(value,Value::Record(record) if record.constructor == 0 && record.fields.is_empty())));
    assert!(units > 0);
    assert_eq!(code, 0);
}

#[test]
fn field_dispatch_receiver_matches_the_vm() {
    for (name, source, expected) in [
        ("field_generic", "type Record { n: Integer }\nget = r => r.n\na = get (Record 4)\na + 1", "5"),
        ("field_anonymous", "type R { name: String, size: Integer }\nxs = [R \"a\" 2, R \"b\" 1]\n(xs | map .name, xs | sort -by .size | map .name)", "([\"a\", \"b\"], [\"b\", \"a\"])") ,
        ("field_function", "type F { op: Integer -> Integer }\nf = F (x => x + 1)\nget = r => r.op\n(get f) 7", "8"),
        ("field_partial", "type F { op: Integer -> Integer -> Integer }\ntype M { n: Integer }\nimpl M { op = a b self => self.n + a * 10 + b }\ncall = x => x.op 3 4\npartial = x => x.op 3\nf = F (a b => a * 10 + b)\n(call f, call (M 2), (partial f) 4, (partial (M 2)) 4)", "(34, 36, 34, 36)"),
        ("field_mixed", "type F { op: Integer -> Integer }\ntype M { n: Integer }\nimpl M { op = delta self => self.n + delta }\ncall = x => x.op 7\n(call (F (x => x + 1)), call (M 2))", "(8, 9)"),
    ] {
        let (observed, _, code) = equal(name, source);
        assert_eq!(code, 0);
        let (_, program) = unit(source);
        assert_eq!(value::structural::show(observed.result.as_ref().unwrap(), &program.tables.borrow()), expected, "{source}");
    }
}

#[test]
fn written_concat_and_len_rows_through_prelude_words_match_the_vm() {
    for (name, source, expected) in [
        ("written_concat", "type K: Concat { n: Integer }\nimpl K: Concat { concat = other self => K (self.n + other.n) }\nap: (K -> K -> K) -> K = g => g (K 1) (K 2)\n((concat (K 1) (K 2)).n, (K 1 | concat (K 2)).n, (ap concat).n, \"a\" | concat \"b\", [1] | concat [2])", "(3, 3, 3, \"ab\", [1, 2])"),
        ("written_len", "type K: Len { n: Integer }\nimpl K: Len { len = self => 7 }\nap: (K -> Integer) -> Integer = g => g (K 1)\n(Just (K 1) | map len, [K 1] | map len, len (K 1), ap len)", "(Just 7, [7], 7, 7)"),
    ] {
        let (observed, _, code) = equal(name, source);
        assert_eq!(code, 0);
        let (_, program) = unit(source);
        assert_eq!(value::structural::show(observed.result.as_ref().unwrap(), &program.tables.borrow()), expected, "{source}");
    }
}

#[test]
fn receiver_adapters_match_raw_arity_and_prefix_application() {
    for (name, source, expected) in [
        ("receiver_positions", "type M { n: Integer }\nimpl M { first = self a b => self.n + a * 10 + b }\nimpl M { middle = a self b => self.n + a * 10 + b }\nimpl M { last = a b self => self.n + a * 10 + b }\nget = m => m.last\np = M.first (M 2)\nq = M.middle 3\nr = M.last 3\ns = get (M 2)\n(p 3 4, q (M 2) 4, r 4 (M 2), s 3 4)", "(36, 36, 36, 36)"),
        ("receiver_returned_function", "type M { n: Integer }\nimpl M { op = self => (x => self.n + x) }\nget = m => m.op\nf = get (M 7)\nf 3", "10"),
        ("receiver_derived_and_declared", "f = (Just 1).eq\nget = x => x.len\n(f (Just 1), get [1, 2])", "(True, 2)"),
    ] {
        let (observed, _, code) = equal(name, source);
        assert_eq!(code, 0);
        let (_, program) = unit(source);
        assert_eq!(value::structural::show(observed.result.as_ref().unwrap(), &program.tables.borrow()), expected, "{source}");
    }
}

/// Each route must really transport an operation witness through dynamic dispatch.
fn operation_witness_fixture(name: &str, declared: bool) {
    let (header, source, member) = if declared {
        (
            "pub type W<T> { pub value: T }\nimpl W<a> { lookup: (self: Self) -> a }",
            "use sys\nget = w => w.lookup\nget (sys.W 1)",
            "lookup",
        )
    } else {
        (
            "pub lookup: () -> a",
            "use sys\ntype W<T> { value: T }\nimpl W<a> { op: Self -> a = self => sys.lookup () }\nget = w => w.op\nget (W 1)",
            "op",
        )
    };
    let (unit, program) =
        Unit::new(source, vec![("sys".into(), header.into())], vec![])
            .expect("public generic operation witness fixture is admitted");
    {
        let tables = program.tables.borrow();
        assert!(!tables.has_resources);
        let adapters: Vec<_> = program
            .receiver_adapters
            .iter()
            .filter(|adapter| {
                tables.dispatch[adapter.member].label == member
                    && matches!(
                        (declared, &adapter.target),
                        (true, mir::ReceiverTarget::Declared(_))
                            | (false, mir::ReceiverTarget::Definition(_))
                    )
            })
            .collect();
        assert!(!adapters.is_empty(), "actual operation adapter exists");
        if !declared {
            for adapter in adapters {
                let row = &tables.dispatch[adapter.member].rows[adapter.row];
                let body = &program.bodies[adapter.body];
                let context = program.receiver_contexts[adapter.body]
                    .as_ref()
                    .expect("receiver context");
                let end = context
                    .protocol_result
                    .as_ref()
                    .map_or(body.hidden.len(), |result| result.meaning);
                let operation = &body.hidden[1..end];
                assert!(
                    !operation.is_empty(),
                    "operation witness is nonzero before the result carrier"
                );
                assert_eq!(context.protocol_result.is_some(), declared);
                if let hir::Implementation::Definition { index, meanings } =
                    &row.target
                {
                    assert_eq!(tables.definitions[*index].label, "op");
                    assert!(!tables.definitions[*index].hidden.is_empty());
                    assert_eq!(
                        meanings.len(),
                        operation.len(),
                        "raw operation witnesses retain their order/count"
                    );
                } else {
                    assert!(matches!(
                        row.target,
                        hir::Implementation::Declared(_)
                    ));
                }
                assert!(program.bodies.iter().any(|caller| caller.blocks.iter().any(|block| {
                matches!(&block.terminator,
                    mir::Terminator::Call { callee: mir::Callee::Dispatch { member, witness: mir::Witness::Value(_), .. }, .. }
                        if *member == adapter.member)
            })), "generic caller really executes Value-witness dispatch");
                eprintln!("OPERATION_WITNESS declared={declared} member={} row={} operation_count={} result_carrier={}", adapter.member, adapter.row, operation.len(), context.protocol_result.is_some());
            }
        }
    }
    if declared {
        observe_invoked_declared_operation(&program);
    }

    // Existing helper preserves complete observations, whole units and cut budgets.
    let (observed, _, code) = equal_prepared(name, source, &unit, &program);
    assert_eq!(observed.result, Ok(Value::Int(7)));
    assert_eq!(code, 0);
}

/// Inspect the pending host call using the machine's joined program.
fn observe_invoked_declared_operation(program: &Program) {
    let mut machine = Machine::new(None);
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(program)
    else {
        panic!("actual declared member reaches its Host callback")
    };
    assert_eq!(arguments.len(), 1, "self-only protocol");
    {
        let joined = machine.program().expect("actual joined bodies");
        let tables = joined.tables.borrow();
        assert_eq!(
            tables.namespaces[tables.declarations[declaration].namespace],
            "sys"
        );
        assert_eq!(tables.declarations[declaration].label, "lookup");
        let mut invoked = 0;
        for frame in machine.frames() {
            let vm::Frame::Body(frame) = frame else {
                continue;
            };
            let Some(adapter) = joined
                .receiver_adapters
                .iter()
                .find(|adapter| adapter.body == frame.body)
            else {
                continue;
            };
            if adapter.target != mir::ReceiverTarget::Declared(declaration) {
                continue;
            }
            let row = &tables.dispatch[adapter.member].rows[adapter.row];
            assert_eq!(tables.dispatch[adapter.member].label, "lookup");
            assert_eq!(row.target, hir::Implementation::Declared(declaration));
            assert_eq!(row.receiver_spot, Some(0));
            assert_eq!(adapter.receiver_spot, 0);
            let body = &joined.bodies[frame.body];
            let context = joined.receiver_contexts[frame.body]
                .as_ref()
                .expect("invoked context");
            let result = context
                .protocol_result
                .as_ref()
                .expect("actual Declared result carrier");
            let operation = &body.hidden[1..result.meaning];
            assert!(
                !operation.is_empty(),
                "ACTUALLY INVOKED adapter has nonzero operation witnesses"
            );
            assert_eq!(frame.meanings.len(), body.hidden.len());
            let integer = hir::Type::Meaning {
                index: value::Prelude::new(&tables).integer.unwrap(),
                arguments: Vec::new(),
            };
            assert!(
                frame.meanings[1..result.meaning]
                    .iter()
                    .all(|ty| *ty == integer),
                "invoked operation receives concrete Integer witnesses"
            );
            assert!(joined.bodies.iter().any(|caller| caller.blocks.iter().any(|block| matches!(&block.terminator,
                mir::Terminator::Call { callee: mir::Callee::Dispatch { member, witness: mir::Witness::Value(_), .. }, .. }
                    if *member == adapter.member))), "same invoked member has actual Value dispatch producer");
            eprintln!("INVOKED_OPERATION declared=true member={} row={} body={} self_spot={} arity={} operation_count={}", adapter.member, adapter.row, frame.body, adapter.receiver_spot, body.arity, operation.len());
            invoked += 1;
        }
        assert_eq!(
            invoked, 1,
            "one actual pending adapter, not arbitrary generated variants"
        );
    }
    assert!(matches!(
        machine.reply(program, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}

#[test]
fn receiver_definition_operation_witness_keeps_vm_work_schedule() {
    operation_witness_fixture("definition-operation-witness", false);
}

#[test]
fn receiver_declared_operation_witness_keeps_vm_work_schedule() {
    operation_witness_fixture("declared-operation-witness", true);
}
