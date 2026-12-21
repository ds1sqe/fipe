//! Exact transfer quotas and allocation allowances for export and import.

use super::*;

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the same inclusive/one-less/zero matrix covers data and checked callables"
)]
fn export_quotas_accept_exact_and_refuse_one_less_without_effects() {
    for text in [
        "s = \"λ\\0\"\n(s, [s, s], 18446744073709551616)",
        "use io\nf: Integer -> Integer = n => io.echo (n + 1)\nf",
    ] {
        let generous = TransferLimits {
            allocations: 256 * 1024 * 1024,
            ..TransferLimits::default()
        };
        let signature = "pub echo: Integer -> Integer";
        let calls = Rc::new(Cell::new(0));
        let mut source = CheckedSession::new(
            header(signature),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let code = code(&mut source, text);
        let mut machine = CheckedMachine::new(
            counting_offers(signature, true, Rc::clone(&calls)),
            None,
        );
        let _ = machine.run(&code, RunLimits::default()).unwrap();
        let root = machine.retain_result().unwrap();
        let charges = machine.export(&root, generous).unwrap().charges();
        for bound in [
            TransferBound::Bytes,
            TransferBound::Payload,
            TransferBound::Allocations,
            TransferBound::Depth,
            TransferBound::Roots,
        ] {
            let mut limits = generous;
            let maximum = match bound {
                TransferBound::Bytes => &mut limits.bytes,
                TransferBound::Payload => &mut limits.payload,
                TransferBound::Allocations => &mut limits.allocations,
                TransferBound::Depth => &mut limits.depth,
                TransferBound::Roots => &mut limits.roots,
            };
            *maximum = match bound {
                TransferBound::Bytes => charges.bytes,
                TransferBound::Payload => charges.payload,
                TransferBound::Allocations => charges.allocations,
                TransferBound::Depth => charges.depth,
                TransferBound::Roots => charges.roots,
            };
            assert!(*maximum > 0);
            let exact = limits;
            assert!(machine.export(&root, exact).is_ok(), "exact {bound:?}");
            match bound {
                TransferBound::Bytes => limits.bytes -= 1,
                TransferBound::Payload => limits.payload -= 1,
                TransferBound::Allocations => limits.allocations -= 1,
                TransferBound::Depth => limits.depth -= 1,
                TransferBound::Roots => limits.roots -= 1,
            }
            assert!(
                matches!(machine.export(&root, limits), Err(TransferError::LimitExceeded { bound: refused, .. }) if refused == bound),
                "one less {bound:?}"
            );
            match bound {
                TransferBound::Bytes => limits.bytes = 0,
                TransferBound::Payload => limits.payload = 0,
                TransferBound::Allocations => limits.allocations = 0,
                TransferBound::Depth => limits.depth = 0,
                TransferBound::Roots => limits.roots = 0,
            }
            assert!(
                matches!(machine.export(&root, limits), Err(TransferError::LimitExceeded { bound: refused, .. }) if refused == bound),
                "zero {bound:?}"
            );
            assert_eq!(calls.get(), 0);
        }
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let mut limits = generous;
            match bound {
                RunBound::Nodes => limits.run.nodes = charges.run.nodes,
                RunBound::Edges => limits.run.edges = charges.run.edges,
                RunBound::Work => limits.run.work = charges.run.work,
                RunBound::Members => unreachable!(),
            }
            assert!(machine.export(&root, limits).is_ok(), "exact {bound:?}");
            match bound {
                RunBound::Nodes => limits.run.nodes -= 1,
                RunBound::Edges => limits.run.edges -= 1,
                RunBound::Work => limits.run.work -= 1,
                RunBound::Members => unreachable!(),
            }
            assert!(
                matches!(machine.export(&root, limits), Err(TransferError::Run(RunError::LimitExceeded { bound: refused, .. })) if refused == bound),
                "one less {bound:?}"
            );
            match bound {
                RunBound::Nodes => limits.run.nodes = 0,
                RunBound::Edges => limits.run.edges = 0,
                RunBound::Work => limits.run.work = 0,
                RunBound::Members => unreachable!(),
            }
            assert!(
                matches!(machine.export(&root, limits), Err(TransferError::Run(RunError::LimitExceeded { bound: refused, .. })) if refused == bound),
                "zero {bound:?}"
            );
            assert_eq!(calls.get(), 0);
        }
    }
}

#[test]
fn data_allocation_allowances_stay_within_measured_envelopes() {
    // The integer ceiling retains the original three-times envelope.
    // The string reference measures the shared registry on a 64-bit build.
    for (kind, values, actual, ratio) in [
        (
            "Integer",
            Value::seq((0..100_000).map(Value::Int).collect()),
            4_800_872usize,
            3,
        ),
        (
            "String",
            Value::seq(
                (0..100_000)
                    .map(|index| Value::text(&index.to_string()))
                    .collect(),
            ),
            16_475_674usize,
            6,
        ),
    ] {
        let mut source = session();
        let code = code(
            &mut source,
            &format!("identity: Vec<{kind}> -> Vec<{kind}> = v => v\nidentity"),
        );
        let mut machine = CheckedMachine::new(offers(), None);
        let _ = machine.run(&code, RunLimits::default()).unwrap();
        let function = machine.retain_result().unwrap();
        let outcome = machine
            .run_root(
                &function,
                Some(values),
                RunLimits {
                    nodes: 4_000_000,
                    edges: 8_000_000,
                    ..RunLimits::default()
                },
            )
            .unwrap();
        assert!(matches!(&outcome, Outcome::Done(Ok(Value::Seq(_)))));
        let root = machine.retain_result().unwrap();
        let packet = machine.export(&root, TransferLimits::default()).unwrap();
        assert!(
            packet.charges().allocations <= actual * ratio,
            "{kind}: {:?}",
            packet.charges()
        );
    }
}

#[test]
fn captured_allocation_allowances_stay_within_measured_envelopes() {
    // Counting-allocator reference requests on the qualified 64-bit build.
    for (kind, values, actual) in [
        (
            "Integer",
            Value::seq((0..100_000).map(Value::Int).collect()),
            204_397_889usize,
        ),
        (
            "String",
            Value::seq(
                (0..5_000)
                    .map(|index| Value::text(&index.to_string()))
                    .collect(),
            ),
            83_620_555usize,
        ),
    ] {
        let mut source = session();
        let code = code(
            &mut source,
            &format!("hold: Vec<{kind}> -> (Integer -> Vec<{kind}>) = xs => (n => xs)\nhold"),
        );
        let mut machine = CheckedMachine::new(offers(), None);
        let _ = machine.run(&code, RunLimits::default()).unwrap();
        let hold = machine.retain_result().unwrap();
        let limits = RunLimits {
            nodes: 4_000_000,
            edges: 8_000_000,
            ..RunLimits::default()
        };
        let outcome = machine.run_root(&hold, Some(values), limits).unwrap();
        assert!(matches!(&outcome, Outcome::Done(Ok(Value::Function(_)))));
        let root = machine.retain_result().unwrap();
        let packet = machine
            .export(
                &root,
                TransferLimits {
                    run: limits,
                    ..TransferLimits::default()
                },
            )
            .unwrap();
        assert!(
            packet.charges().allocations <= actual * 3,
            "{kind}: {:?}",
            packet.charges()
        );
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "keep measured fixtures beside their transactional charge assertions"
)]
fn allocation_allowances_pin_export_and_import_layouts() {
    // An external Rust 1.98.1 counting allocator measured the two calls
    // five times on a 64-bit build, excluding the cost of building offers.
    for (
        kind,
        values,
        captured,
        export,
        import,
        export_actual,
        import_actual,
    ) in [
        (
            "String",
            Value::text(&"x".repeat(4 << 20)),
            false,
            4_195_264,
            4_194_584,
            4_194_776,
            4_194_536,
        ),
        (
            "Vec<Integer>",
            Value::seq((0..100_000).map(Value::Int).collect()),
            false,
            8_801_504,
            8_000_280,
            2_400_696,
            1_600_232,
        ),
        (
            "Vec<Integer>",
            Value::seq((0..100_000).map(Value::Int).collect()),
            true,
            312_419_706,
            312_397_702,
            179_927_612,
            193_735_945,
        ),
        (
            "Vec<String>",
            Value::seq(
                (0..5_000)
                    .map(|index| Value::text(&index.to_string()))
                    .collect(),
            ),
            true,
            157_071_438,
            155_026_512,
            81_345_976,
            96_083_067,
        ),
        (
            "Vec<Vec<Integer>>",
            Value::seq(
                (0..300)
                    .map(|_| Value::seq((0..300).map(Value::Int).collect()))
                    .collect(),
            ),
            true,
            290_391_430,
            291_423_174,
            131_978_933,
            147_305_478,
        ),
    ] {
        let text = if captured {
            format!(
                "hold: {kind} -> (Integer -> {kind}) = xs => (n => xs)\nhold"
            )
        } else {
            format!("identity: {kind} -> {kind} = v => v\nidentity")
        };
        let mut source = session();
        let executable = code(&mut source, &text);
        let mut machine = CheckedMachine::new(offers(), None);
        let _ = machine.run(&executable, RunLimits::default()).unwrap();
        let function = machine.retain_result().unwrap();
        let run = RunLimits {
            nodes: 4_000_000,
            edges: 8_000_000,
            ..RunLimits::default()
        };
        let outcome = machine.run_root(&function, Some(values), run).unwrap();
        assert!(matches!(outcome, Outcome::Done(Ok(_))));
        let root = machine.retain_result().unwrap();
        let limits = TransferLimits {
            run,
            ..TransferLimits::default()
        };
        let mut packet = machine.export(&root, limits).unwrap();
        assert_eq!(
            packet.charges().allocations,
            export,
            "{kind}, captured={captured}"
        );
        assert!(
            export >= export_actual,
            "export charge below allocator requests"
        );
        assert!(
            import >= import_actual,
            "import charge below allocator requests"
        );
        if !captured && kind == "Vec<Integer>" {
            // The public export visits each value, then copies the one
            // vector backing. Integers are inline.
            let charges = packet.charges().run;
            assert_eq!(charges.nodes, 100_002);
            assert_eq!(charges.edges, 200_001);
            assert!(charges.work <= 400_100);
        }
        let charges = packet.charges();
        for allocations in [import_actual - 1, import - 1] {
            let Err(failure) = CheckedMachine::import(
                packet,
                offers(),
                None,
                TransferLimits {
                    allocations,
                    ..limits
                },
            ) else {
                panic!("import accepted less than the reference: {kind}, captured={captured}")
            };
            let (returned, error) = failure.into_parts();
            assert!(
                matches!(
                    error,
                    TransferError::LimitExceeded {
                        bound: TransferBound::Allocations,
                        ..
                    }
                ),
                "{kind}: {error:?}"
            );
            assert_eq!(returned.charges(), charges);
            packet = returned;
        }
        let (mut destination, imported) =
            unwrap_import(CheckedMachine::import(
                packet,
                offers(),
                None,
                TransferLimits {
                    allocations: import,
                    ..limits
                },
            ));
        let input = captured.then_some(Value::Int(0));
        let Outcome::Done(Ok(expected)) =
            machine.run_root(&root, input.clone(), run).unwrap()
        else {
            panic!("source result")
        };
        let Outcome::Done(Ok(actual)) =
            destination.run_root(&imported, input, run).unwrap()
        else {
            panic!("imported result")
        };
        assert_eq!(actual, expected, "{kind}, captured={captured}");
    }
}
