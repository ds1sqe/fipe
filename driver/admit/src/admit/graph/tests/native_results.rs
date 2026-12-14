use super::super::*;
use super::support::*;
use crate::{
    admit::{producer::Executable, Limits, ProducerLimits, RunLimits},
    embed::Outcome,
    vm::Machine,
};
use alloc::vec;

const NATIVE_HOST: &str = "pub echo: Integer -> Integer";

#[test]
fn arithmetic_over_call_result_completes() {
    receiver_trace(None, "inc: Integer -> Integer = x => x + 1\nwrapper: Integer -> Integer = k => (inc k) + 1\n",
        5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(7), |traced| {
            assert_eq!(traced.entered_operations("add"), [true, true],
                "the outer add reads the body's complete native return");
        });
}

#[test]
fn host_result_arithmetic_feeds_next_host_call() {
    receiver_trace(Some(NATIVE_HOST), "use methods\nwrapper: Integer -> Integer = k => methods.echo ((methods.echo k) + 2)\n",
        5, (Scalar::Int, Scalar::Int), 2, |value, _| *value == Value::Int(1), |traced| {
            assert_eq!(traced.entered_operations("echo"), [true, true]);
            assert_eq!(traced.entered_operations("add"), [true],
                "the add reads the complete host reply and feeds the next request");
        });
}

#[test]
fn written_sums_and_native_preservation_keep_exact_graph_quotas() {
    for text in [
        "mk = a => { x => a + x }\nf: Integer -> Integer = mk 2\n(f 1) + (f 2)",
        "type V: Add & Zero { n: Integer }\nimpl V: Add { add = other self => V (self.n + other.n) }\nimpl V: Zero { zero = V (len (show 12)) }\nv: V = [] | sum\nv.n",
        "type V: Add & Zero { n: Integer }\nimpl V: Add { add = other self => V (len (show (self.n + other.n))) }\nimpl V: Zero { zero = V 0 }\nv: V = [V 2, V 3] | sum\nv.n",
    ] {
        let code = Executable::check_source(
            text, crate::decl::Declarations::new(), Vec::new(),
            crate::check::Options::default(), Limits::default(), ProducerLimits::default(),
        ).unwrap();
        let machine = Machine::new(None);
        let proof = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::admit::machine::prepare_program(
            &machine, &code, &[], None, true, &proof,
        ).unwrap();
        let program = prepared.program();
        let references = crate::admit::machine::program_generation_references(
            program, prepared.shapes(), &[program.main],
            crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, &proof,
        ).unwrap();
        let roots = InputRoots { callables: Vec::new() };
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut trace = roots.calls_prepared(&prepared, &references, &machine, &meter).unwrap();
        assert!(trace.first_incomplete(program, &meter).unwrap().is_none(), "{text}");
        let charged = meter.charges();
        if text.starts_with("type V") {
            let sum = trace.calls.iter().position(|call| matches!(program.bodies[call.site.0].blocks[call.site.1].terminator, crate::mir::Terminator::Call { callee: crate::mir::Callee::Native(index), .. } if program.tables.borrow().declarations[index].label == "sum")).unwrap();
            let shape = &trace.calls[sum].shape;
            let proof = Rc::new(RunMeter::new(RunLimits::default()));
            let crate::admit::machine::WalkedComparison::Definition(add, _, _) = crate::admit::machine::walked_row(program, prepared.shapes(), (crate::admit::machine::WalkedMember::Add, shape.result()), shape.result(), None, prepared.prelude(), &proof).unwrap() else { panic!("written add") };
            let Some(crate::admit::machine::DefaultTarget::Definition { body: zero, .. } | crate::admit::machine::DefaultTarget::Global { context: Some((zero, _)), .. }) = crate::admit::machine::sum_zero_target(program, prepared.shapes(), trace.calls[sum].site, shape.result(), prepared.prelude(), &proof, Some(&prepared)).unwrap() else { panic!("written zero initializer") };
            for expected in [add, zero] {
                assert!(trace.calls[sum].targets.iter().any(|target| trace.contexts[*target].body == expected && trace.contexts[*target].entered_by.is_some()), "sum must enter both selected row bodies");
            }
        }
        if text.starts_with("mk =") {
            let definition = program.tables.borrow().definitions.iter().position(|definition| definition.label == "f").unwrap();
            let native = trace.calls.iter().position(|call| matches!(program.bodies[call.site.0].blocks[call.site.1].terminator, crate::mir::Terminator::Call { callee: crate::mir::Callee::Native(_), .. })).unwrap();
            let proof = Rc::new(RunMeter::new(RunLimits::default()));
            assert!(trace.call_preserves_global(program, &references, native, definition, &proof).unwrap());
            // A selected guard can execute stores even at a pure native call.
            let context = trace.calls[native].context;
            let site = trace.calls[native].site;
            let mut guarded = program.clone();
            guarded.bodies[site.0].blocks[site.1].statements.push(crate::mir::Statement::Store { definition, value: crate::mir::Operand::Local(0) });
            trace.guard_entries.push((context, context));
            assert!(!trace.call_preserves_global(&guarded, &references, native, definition, &proof).unwrap());
            trace.guard_entries.pop();
        }
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            for edge in [0, 1, 2] {
                let mut limits = RunLimits { nodes: charged.nodes, edges: charged.edges, members: charged.members, work: charged.work };
                match bound {
                    RunBound::Nodes => limits.nodes = if edge == 0 { 0 } else { charged.nodes - usize::from(edge == 1) },
                    RunBound::Edges => limits.edges = if edge == 0 { 0 } else { charged.edges - usize::from(edge == 1) },
                    RunBound::Work => limits.work = if edge == 0 { 0 } else { charged.work - u64::from(edge == 1) },
                    RunBound::Members => unreachable!(),
                }
                let meter = Rc::new(RunMeter::new(limits));
                let result = roots.calls_prepared(&prepared, &references, &machine, &meter)
                    .and_then(|trace| trace.first_incomplete(program, &meter));
                if edge == 2 { assert!(result.unwrap().is_none()); }
                else { assert!(matches!(result, Err(RunError::LimitExceeded { bound: actual, .. }) if actual == bound)); }
                assert_eq!(machine.charged(), 0);
                assert!(machine.program().is_none());
            }
        }
    }
}

#[test]
fn sum_over_map_output_completes() {
    receiver_trace(None, &alloc::format!("{RECEIVER_OPM}call = r d => r.op d\nms = [M 1, M 2]\nwrapper: Integer -> Integer = k => ms | map (r => call r k) | sum\n"),
        5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(13), |traced| {
            assert_eq!(traced.entered_operations("sum"), [true],
                "sum reads each mapped element's complete callback return");
            assert_eq!(traced.entered_rows(), ["op:M"]);
        });
}

#[test]
fn native_eq_of_callback_results_completes() {
    receiver_trace(None, "type M: Eq { f: Integer -> Integer }\nimpl M: Eq { eq = self other => (self.f 1) == (other.f 1) }\nleft = M (x => x)\nright = M (x => x + 1)\nwrapper: Integer -> Bool = k => left == right\n",
        1, (Scalar::Int, Scalar::Bool), 0, |value, prelude| *value == prelude.bool(false), |traced| {
            let natives = traced.entered_operations("eq");
            assert!(!natives.is_empty() && natives.iter().all(|complete| *complete),
                "native eq over both field callback returns is complete");
        });
}

#[test]
fn projected_scalar_of_host_result_completes() {
    let reply = Value::Tuple(Rc::new(vec![Value::Int(2), Value::Int(3)]));
    let (asked, outcome, traced) = receiver_graph(Some("pub pair: Integer -> Integer * Integer"),
        "use methods\nwrapper: Integer -> Integer = k => methods.pair k | { (a, b) => a + b }\n",
        5, (Scalar::Int, Scalar::Int), &reply);
    assert_eq!(asked, 1);
    assert_eq!(outcome, Outcome::Done(Ok(Value::Int(5))));
    assert_eq!(
        traced.unwrap(),
        Vec::<alloc::string::String>::new(),
        "each scalar part of the complete host reply needs no source"
    );
}

#[test]
fn unmodeled_graph_residuals_stay_incomplete() {
    let k = "type K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if self.n < other.n { Less } else { Greater } }\n";
    let sorted = |key: &str, extra: &str| {
        alloc::format!("{k}{extra}key = {key}\nwrapper: Integer -> Integer = v => {{ xs: Vec<Integer> = [v, 1]\nxs | sort --by key | sum }}\n")
    };
    for (module, defs, residual) in [
        // A written row under sequence elements, array elements, a
        // multi-constructor field, a recursive position, or a host row.
        (None, sorted("x => { items: Vec<K> = [K x]\nW items }", "type W: Ord { items: Vec<K> }\n"), "sort"),
        (None, sorted("x => W [K x]", "type W: Ord { items: [K; 1] }\n"), "sort"),
        (None, sorted("x => A (K x)", "type W: Ord { A(k: K), B(k: K) }\n"), "sort"),
        (None, sorted("x => Cons (K x) Nil", "type L: Ord { Nil, Cons(k: K, rest: L) }\n"), "sort"),
        // A `Self.x` written row selected by its witness alone.
        (None, "type U: Add & Literal { n: Integer }\nimpl U: Add { add = self other => U (self.n + other.n) }\nimpl U: Literal { literal = f => U 1 }\nlit: Add a, Literal a => a -> a = x => x + 1\nwrapper: Integer -> Integer = k => (lit (U k)).n\n".into(), "dispatch"),
        // A callable projected under a switch on a native's result that
        // is not data-only: the switch needs the scrutinee's sources.
        (None, "wrapper: Integer -> Integer = k => { xs: Vec<Integer -> Integer> = [(x => x + k), (x => x)]\nxs | first | { Just f => f 1, Nothing => 0 } }\n".into(), "value"),
        // Elements of a native's result that is not data-only.
        (None, "wrapper: Integer -> Integer = k => { xs: Vec<Integer -> Integer> = [(x => x + k), (x => x)]\nxs | enumerate | map ((i, f) => f 1) | sum }\n".into(), "map"),
    ] {
        let (asked, outcome, traced) = receiver_graph(module, &defs, 5, (Scalar::Int, Scalar::Int), &Value::Int(1));
        assert_eq!(asked, 0);
        assert!(matches!(outcome, Outcome::Done(Ok(_))), "{defs}: {outcome:?}");
        let incomplete = traced.expect("a residual is incomplete, never a refusal");
        assert!(incomplete.iter().any(|call| call == residual), "{defs}: {incomplete:?}");
    }
    // A host-declared comparison row: the VM hands it to the host.
    let (asked, _, traced) = receiver_graph(Some("pub type H: Ord { pub n: Integer }\nimpl H: Ord { cmp: Self -> (self: Self) -> Ordering }"),
        &alloc::format!("use methods\n{}", sorted("x => methods.H x", "")), 5, (Scalar::Int, Scalar::Int), &Value::Int(1));
    assert_eq!(asked, 1);
    assert!(traced.unwrap().iter().any(|call| call == "sort"));
}

#[test]
fn checked_run_of_sort_fold_and_native_call_results_matches_the_machine() {
    let defs = "type K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if self.n < other.n { Less } else { Greater } }\ntype W: Ord { inner: K }\ninc: Integer -> Integer = x => x + 1\nstep: (Integer -> Integer) -> Integer -> (Integer -> Integer) = acc item => acc\nkey: Integer -> W = x => W (K x)\nxs: Vec<Integer> = [3, 1, 2]\nf: Integer -> Integer = xs | fold (x => x + 10) step\nsorted: Vec<Integer> = xs | sort --by key\n";
    let fold = "step: (Integer -> Integer) -> Integer -> (Integer -> Integer) = acc item => acc\nxs: Vec<Integer> = [3, 1, 2]\nf: Integer -> Integer = xs | fold (x => x + 10) step\n";
    let run = |defs: &str, last: &str| {
        let mut source = crate::admit::producer::CheckedSession::new(
            crate::decl::Declarations::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(report) =
            source.line(&alloc::format!("{defs}{last}"))
        else {
            panic!("original source publication")
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = report.executable().unwrap();
        let fuel = Some(1_000_000);
        let expected = Machine::new(fuel).run(&code.0.program);
        let checked_declarations =
            crate::infer::catalog::CheckedDeclarations::check(
                &crate::decl::Declarations::new(),
                &[],
                Limits::default(),
            )
            .unwrap();
        let profile = Rc::new(
            crate::admit::profile::Profile::<(), crate::embed::Reply>::new(
                checked_declarations,
                Vec::new(),
                crate::admit::ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut owner =
            super::super::super::runtime::CheckedMachine::new(profile, fuel);
        (expected, owner.run(code, RunLimits::default()))
    };
    // Fuel parity is checked inside the runtime module; its machine is
    // private to it.
    for (defs, last, value) in [
        (defs, "(sorted | { [a, b, c] => a * 100 + b * 10 + c, _ => 0 }) + ((inc 2) + 1)", 123 + 4),
        (fold, "f 2", 12),
        // The global callable `f` read after the line's `sort --by key`
        // initializer: the sort entered its keys' written `cmp` rows as
        // targets, and none of them writes `f`.
        (defs, "(sorted | { [a, b, c] => a * 100 + b * 10 + c, _ => 0 }) + (f (inc 1)) + ((inc 2) + 1)", 123 + 12 + 4),
    ] {
        let (expected, outcome) = run(defs, last);
        assert_eq!(expected, Outcome::Done(Ok(Value::Int(value))));
        assert_eq!(outcome, Ok(expected), "{last}");
    }
    // A written `cmp` row below a sequence field of the key is not
    // entered: the sort is incomplete, and the run is refused at it.
    let nested = defs
        .replace("type W: Ord { inner: K }", "type W: Ord { items: Vec<K> }")
        .replace("W (K x)", "{ items: Vec<K> = [K x]\nW items }");
    let last = "(sorted | { [a, b, c] => a * 100 + b * 10 + c, _ => 0 }) + (f (inc 1)) + ((inc 2) + 1)";
    let (expected, outcome) = run(&nested, last);
    assert_eq!(expected, Outcome::Done(Ok(Value::Int(123 + 12 + 4))));
    let site = nested.find("sort --by key").unwrap();
    assert!(
        matches!(outcome, Err(super::super::RunError::Incomplete { at })
            if at.span.start == site),
        "{outcome:?}"
    );
}
