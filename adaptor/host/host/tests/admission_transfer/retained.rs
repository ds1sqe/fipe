//! Retained callables, aliases and proof of destination members and defaults.

use super::*;

#[test]
fn retained_callable_runs_on_another_thread_without_replaying_main() {
    let (packet, expected_fuel) = std::thread::spawn(|| {
        let mut source = CheckedSession::new(header("pub echo: Integer -> Integer"), check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let code = code(&mut source, "use io\nio.echo 999\nf: Integer -> Integer = n => io.echo (n + 1)\nf");
        let mut machine = CheckedMachine::new(tracing_offers(), None);
        let mut calls = Vec::new();
        let outcome = machine.run(&code, RunLimits::default()).unwrap();
        assert!(matches!(finish_trace(&mut machine, &mut calls, outcome), Value::Function(_)));
        assert_eq!(calls, [999]);
        let root = machine.retain_result().unwrap();
        calls.clear();
        let outcome = machine.run_root(&root, Some(Value::Int(7)), RunLimits::default()).unwrap();
        assert_eq!(finish_trace(&mut machine, &mut calls, outcome), Value::Int(8));
        assert_eq!(calls, [8]);
        let fuel = machine.charged();
        let packet = machine.export(&root, TransferLimits { allocations: 256 * 1024 * 1024, ..TransferLimits::default() }).unwrap();
        (packet, fuel)
    }).join().unwrap();
    std::thread::spawn(move || {
        let (mut machine, root) = unwrap_import(CheckedMachine::import(
            packet,
            tracing_offers(),
            None,
            TransferLimits {
                allocations: 256 * 1024 * 1024,
                ..TransferLimits::default()
            },
        ));
        let mut calls = Vec::new();
        let outcome = machine
            .run_root(&root, Some(Value::Int(7)), RunLimits::default())
            .unwrap();
        assert_eq!(
            finish_trace(&mut machine, &mut calls, outcome),
            Value::Int(8)
        );
        assert_eq!(calls, [8], "source main's 999 call never runs here");
        assert_eq!(machine.charged(), expected_fuel);
        let outcome = machine
            .run_root(&root, Some(Value::Int(9)), RunLimits::default())
            .unwrap();
        assert_eq!(
            finish_trace(&mut machine, &mut calls, outcome),
            Value::Int(10)
        );
        assert_eq!(calls, [8, 10]);
    })
    .join()
    .unwrap();
}

#[test]
fn retained_walk_rows_prove_destination_members_before_effects() {
    let show = "type P: Show { x: Integer }\nimpl P: Show { show = self => show (io.echo self.x) }\n";
    let eq = "type P: Eq { x: Integer }\nimpl P: Eq { eq = other self => (io.echo self.x) == other.x }\n";
    let cmp = "type P: Ord { x: Integer }\nimpl P: Ord { cmp = other self => (io.echo self.x).cmp other.x }\n";
    let read = "type P: Read { x: Integer }\nimpl P: Read { read = s => Ok (P (io.echo (len s))) }\n";
    let sum = "type P: Add & Zero { x: Integer }\nimpl P: Add { add = self other => P ((io.echo self.x) + other.x) }\nimpl P: Zero { zero = P (io.echo 0) }\n";
    for (prefix, body, input) in [
        (show.to_owned(), "f: Integer -> String = n => show (P n)\nf", Value::Int(4)),
        (format!("{show}type Outer: Show {{ inner: P }}\n"), "f: Integer -> String = n => show (Outer (P n))\nf", Value::Int(4)),
        (show.to_owned(), "f: Integer -> String = n => show [P n]\nf", Value::Int(4)),
        (eq.to_owned(), "f: Integer -> Bool = n => (P n) == (P n)\nf", Value::Int(4)),
        (eq.to_owned(), "f: Integer -> Vec<Count<P>> = n => [P n, P n] | count\nf", Value::Int(4)),
        (cmp.to_owned(), "f: Integer -> Ordering = n => (P n).cmp (P n)\nf", Value::Int(4)),
        (read.to_owned(), "f: String -> Integer = s => read<P> s | { Ok p => p.x, Err e => 0 }\nf", Value::text("abcd")),
        (sum.to_owned(), "f: Integer -> Integer = n => { xs: Vec<P> = [P n, P n]\n(xs | sum).x }\nf", Value::Int(4)),
        (sum.to_owned(), "f: Integer -> Integer = n => { xs: Vec<P> = []\n(xs | sum).x }\nf", Value::Int(4)),
    ] {
        let mut session = CheckedSession::new(header("pub echo: Integer -> Integer"), check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let source = code(&mut session, &format!("use io\n{prefix}{body}"));
        let mut machine = CheckedMachine::new(tracing_offers(), None);
        let mut calls = Vec::new();
        let outcome = machine.run(&source, RunLimits::default()).unwrap();
        let _ = finish_trace(&mut machine, &mut calls, outcome);
        let root = machine.retain_result().unwrap();
        calls.clear();
        let outcome = machine.run_root(&root, Some(input.clone()), RunLimits::default()).unwrap();
        let expected = finish_trace(&mut machine, &mut calls, outcome);
        let packet = machine.export(&root, TransferLimits::default()).unwrap();
        let charges = packet.charges();
        let destination_calls = Rc::new(Cell::new(0));
        let mut packet = packet;
        for (signature, bound) in [("pub echo: Integer -> Integer", false), ("pub echo: String -> String", true)] {
            let Err(failure) = CheckedMachine::import(packet, counting_offers(signature, bound, Rc::clone(&destination_calls)), None, TransferLimits::default()) else { panic!("row requirements: {body}") };
            let (returned, error) = failure.into_parts();
            assert!(matches!(error, TransferError::Run(RunError::MissingMember { .. } | RunError::IncompatibleDeclaration { .. })), "{body}: {error:?}");
            assert_eq!(returned.charges(), charges);
            assert_eq!(destination_calls.get(), 0);
            packet = returned;
        }
        let (mut destination, root) = unwrap_import(CheckedMachine::import(packet, tracing_offers(), None, TransferLimits::default()));
        let outcome = destination.run_root(&root, Some(input), RunLimits::default()).unwrap();
        let mut destination_calls = Vec::new();
        assert_eq!(finish_trace(&mut destination, &mut destination_calls, outcome), expected, "{body}");
        assert_eq!(destination_calls, calls, "{body}");
    }
}

#[test]
fn transferred_default_chains_keep_precedence_and_destination_proof() {
    let leaf = "type Leaf: Default { n: Integer = 5 }";
    let effect = "type Leaf: Default { n: Integer = (io.echo 5) }";
    let member = "type P { x: Integer }\nimpl P { mk = self => Leaf self.x }";
    let wrapper = "type W: Default { leaf: Leaf }";
    for (program, expected, expected_calls) in [
        (format!("{leaf}\nimpl Leaf: Default {{ default = Leaf 73 }}"), "(Leaf n).default.n", 73, &[][..]),
        (format!("{leaf}\n{member}"), "(P n).mk.default.n", 5, &[][..]),
        (format!("{leaf}\ntype H {{ leaf: Leaf }}"), "(H (Leaf n)).leaf.default.n", 5, &[][..]),
        (format!("{leaf}\ntype W<T: Default>: Default {{ t: T, k: Integer = 9 }}"), "(W (Leaf n) n).default.t.n", 5, &[][..]),
        (format!("{leaf}\n{wrapper}\ntype P {{ x: Integer }}\nimpl P {{ mk = self => W (Leaf self.x) }}\nimpl Leaf: Default {{ default = Leaf (io.echo 73) }}"), "(P n).mk.default.leaf.n", 73, &[73][..]),
        (format!("{effect}\n{member}"), "(P n).mk.default.n", 5, &[5][..]),
        (format!("{effect}\ntype H {{ leaf: Leaf }}"), "(H (Leaf n)).leaf.default.n", 5, &[5][..]),
        (format!("{effect}\ntype W<T: Default>: Default {{ t: T, k: Integer = 9 }}"), "(W (Leaf n) n).default.t.n", 5, &[5][..]),
        (format!("{effect}\nimpl Leaf: Default {{ default = Leaf 73 }}\n{member}"), "(P n).mk.default.n", 73, &[][..]),
        (format!("{effect}\n{wrapper}\ntype Outer: Default {{ w: W }}"), "(Outer (W (Leaf n))).default.w.leaf.n", 5, &[5][..]),
    ].into_iter().map(|(prefix, expression, expected, calls)| {
        (format!("use io\n{prefix}\nf: Integer -> Integer = n => {expression}\nf"), expected, calls)
    }).chain(core::iter::once((
        // Session mode retains a generated row before the written one arrives.
        format!("use io\n{leaf}\nf: Integer -> Integer = n => (Leaf n).default.n\nimpl Leaf: Default {{ default = Leaf (io.echo 73) }}\nf"),
        73,
        &[73][..],
    ))) {
        // Both a single checked build and accumulated session rows travel.
        for joined in [false, true] {
            let mut source = CheckedSession::new(header("pub echo: Integer -> Integer"), check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
            let mut machine = CheckedMachine::new(tracing_offers(), None);
            let mut calls = Vec::new();
            let entries: Vec<_> = if joined { program.lines().collect() } else { vec![program.as_str()] };
            for entry in entries {
                let executable = code(&mut source, entry);
                let outcome = machine.run(&executable, RunLimits::default()).unwrap();
                let _ = finish_trace(&mut machine, &mut calls, outcome);
            }
            assert!(calls.is_empty(), "defaults remain inside the retained body");
            let root = machine.retain_result().unwrap();
            let outcome = machine.run_root(&root, Some(Value::Int(13)), RunLimits::default()).unwrap();
            assert_eq!(finish_trace(&mut machine, &mut calls, outcome), Value::Int(expected), "{program}");
            assert_eq!(calls, expected_calls, "{program}");
            let fuel = machine.charged();
            let mut packet = machine.export(&root, TransferLimits::default()).unwrap();
            let charges = packet.charges();
            let destination_calls = Rc::new(Cell::new(0));
            let unbound = counting_offers("pub echo: Integer -> Integer", false, Rc::clone(&destination_calls));
            if expected_calls.is_empty() {
                let (mut destination, imported) = unwrap_import(CheckedMachine::import(packet, unbound, None, TransferLimits::default()));
                assert!(matches!(destination.run_root(&imported, Some(Value::Int(13)), RunLimits::default()).unwrap(), Outcome::Done(Ok(Value::Int(value))) if value == expected), "{program}");
                assert_eq!(destination_calls.get(), 0);
                assert_eq!(destination.charged(), fuel);
                packet = machine.export(&root, TransferLimits::default()).unwrap();
            } else {
                let Err(failure) = CheckedMachine::import(packet, unbound, None, TransferLimits::default()) else { panic!("unproved default: {program}") };
                let (returned, error) = failure.into_parts();
                assert!(matches!(error, TransferError::Run(RunError::MissingMember { .. })), "{program}: {error:?}");
                assert_eq!(returned.charges(), charges);
                assert_eq!(destination_calls.get(), 0);
                packet = returned;
            }
            let (mut destination, root) = unwrap_import(CheckedMachine::import(packet, tracing_offers(), None, TransferLimits::default()));
            let mut destination_calls = Vec::new();
            let outcome = destination.run_root(&root, Some(Value::Int(13)), RunLimits::default()).unwrap();
            assert_eq!(finish_trace(&mut destination, &mut destination_calls, outcome), Value::Int(expected), "{program}");
            assert_eq!(destination_calls, expected_calls, "{program}");
            assert_eq!(destination.charged(), fuel, "{program}");
        }
    }
}

#[test]
fn stored_alias_transfers_later_delivered_member_bodies() {
    // Exercise export from both the writing unit and a following unit. Unit's
    // delivery list is consumed before Code/Program enter the packet graph.
    for return_with_member in [false, true] {
        let mut source = CheckedSession::new(
            header("pub echo: Integer -> Integer"),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut machine = CheckedMachine::new(tracing_offers(), None);
        let mut calls = Vec::new();
        let implementation =
            "impl P: Show { show = self => show (io.echo self.n) }";
        let writing_line = if return_with_member {
            format!("{implementation}\nh")
        } else {
            implementation.to_owned()
        };
        let mut entries = vec![
            "use io",
            "type P: Show { n: Integer }",
            "g: Integer -> String = n => (P n).show",
            "h = g",
            writing_line.as_str(),
        ];
        if !return_with_member {
            entries.push("h");
        }
        for entry in entries {
            let executable = code(&mut source, entry);
            let outcome =
                machine.run(&executable, RunLimits::default()).unwrap();
            let _ = finish_trace(&mut machine, &mut calls, outcome);
        }
        assert!(calls.is_empty());
        let root = machine.retain_result().unwrap();
        let outcome = machine
            .run_root(&root, Some(Value::Int(13)), RunLimits::default())
            .unwrap();
        assert_eq!(
            finish_trace(&mut machine, &mut calls, outcome),
            Value::text("13")
        );
        assert_eq!(calls, [13]);
        let packet = machine.export(&root, TransferLimits::default()).unwrap();
        let charges = packet.charges();
        let destination_calls = Rc::new(Cell::new(0));
        let Err(failure) = CheckedMachine::import(
            packet,
            counting_offers(
                "pub echo: Integer -> Integer",
                false,
                Rc::clone(&destination_calls),
            ),
            None,
            TransferLimits::default(),
        ) else {
            panic!("unbound delivered body")
        };
        let (packet, error) = failure.into_parts();
        assert!(
            matches!(error, TransferError::Run(RunError::MissingMember { .. })),
            "{error:?}"
        );
        assert_eq!(destination_calls.get(), 0);
        assert_eq!(packet.charges(), charges);
        let (mut destination, imported) =
            unwrap_import(CheckedMachine::import(
                packet,
                tracing_offers(),
                None,
                TransferLimits::default(),
            ));
        let outcome = destination
            .run_root(&imported, Some(Value::Int(13)), RunLimits::default())
            .unwrap();
        let mut calls = Vec::new();
        assert_eq!(
            finish_trace(&mut destination, &mut calls, outcome),
            Value::text("13")
        );
        assert_eq!(calls, [13]);
    }
}

#[test]
fn retained_collection_walk_keeps_its_proof_after_transfer() {
    let mut source = CheckedSession::new(
        header(
            "pub echo: Integer -> Integer\npub sentinel: Integer -> Integer",
        ),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(tracing_offers(), None);
    let mut calls = Vec::new();
    for entry in [
        "use io", "type P: Show { n: Integer }",
        "g: Integer -> String = n => (P n).show", "fs = [g, g]",
        "impl P: Show { show = self => show (if False { io.sentinel 0 } else { io.echo self.n }) }",
        "fold: Integer -> String = n => fs.fold \"\" (s f => f n)\nfold",
    ] {
        let executable = code(&mut source, entry);
        let outcome = machine.run(&executable, RunLimits::default()).unwrap();
        let _ = finish_trace(&mut machine, &mut calls, outcome);
    }
    assert!(calls.is_empty());
    let root = machine.retain_result().unwrap();
    let outcome = machine
        .run_root(&root, Some(Value::Int(13)), RunLimits::default())
        .unwrap();
    assert_eq!(
        finish_trace(&mut machine, &mut calls, outcome),
        Value::text("13")
    );
    assert_eq!(calls, [13, 13]);
    let packet = machine.export(&root, TransferLimits::default()).unwrap();
    let destination_calls = Rc::new(Cell::new(0));
    let Err(failure) = CheckedMachine::import(
        packet,
        counting_offers(
            "pub echo: Integer -> Integer",
            false,
            Rc::clone(&destination_calls),
        ),
        None,
        TransferLimits::default(),
    ) else {
        panic!("unbound written body")
    };
    let (packet, error) = failure.into_parts();
    assert!(
        matches!(error, TransferError::Run(RunError::MissingMember { .. })),
        "{error:?}"
    );
    assert_eq!(destination_calls.get(), 0);
    let (mut destination, imported) = unwrap_import(CheckedMachine::import(
        packet,
        tracing_offers(),
        None,
        TransferLimits::default(),
    ));
    let outcome = destination
        .run_root(&imported, Some(Value::Int(13)), RunLimits::default())
        .unwrap();
    let mut calls = Vec::new();
    assert_eq!(
        finish_trace(&mut destination, &mut calls, outcome),
        Value::text("13")
    );
    assert_eq!(calls, [13, 13]);
}
