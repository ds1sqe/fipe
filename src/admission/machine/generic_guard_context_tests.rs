use super::*;
use crate::vm::retained::{evaluate_prepared, install_meter, install_shapes};
use crate::{
    admission::RunLimits,
    embed::{Outcome, Reply, Request},
    value::Value,
};
use alloc::{vec, vec::Vec};

// These bytes are the admitted original generic Sorted runtime fixture.
const CAPTURE_SOURCE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Sorted<a> -> Integer = xs => host.after ()\napply = f x => f x\ngo = xs => apply keep xs\ngo (host.items ())\n";

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn genuine_generic_retained_tests_separate_creator_witnesses_and_local_suffixes(
) {
    for name in ["Integer", "String"] {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host",&alloc::format!("pub items: () -> Vec<{name}>\npub after: () -> Integer\npub save: a -> ()")).unwrap();
        let source=CAPTURE_SOURCE
            .replace("type Sorted<T: Ord>: Vec<T> where is_sorted self","type Marker<T> { unit: () }\ntype Sorted<T: Ord>: Vec<T> where { marker: Marker<b> = Marker ()\nis_sorted self }")
            .replace("apply = f x => f x","apply = f x => { host.save f\nf x }");
        let module = crate::parse::parse(crate::lex::lex(&source)).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
            crate::capture::requirements,
        )
        .unwrap();
        let mut machine = crate::vm::Machine::new(None);
        let outcome = evaluate_prepared(
            &mut machine,
            &compiled.program,
            |machine, program, mapping| {
                install_shapes(
                    machine,
                    program,
                    mapping,
                    &compiled.shapes,
                    &RunMeter::new(RunLimits::default()),
                )?;
                install_meter(
                    machine,
                    Rc::new(RunMeter::new(RunLimits::default())),
                );
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let Outcome::Request(Request::Call { declaration, .. }) = outcome
        else {
            panic!("original items request")
        };
        assert_eq!(
            machine.joined().tables.borrow().declarations[declaration].label,
            "items"
        );
        let values = if name == "Integer" {
            vec![Value::Int(1), Value::Int(2)]
        } else {
            vec![Value::text("a"), Value::text("b")]
        };
        let outcome = machine.reply(
            &compiled.program,
            Reply::Value(Ok(Value::Seq(Rc::new(values)))),
        );
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("original post-Enter save request")
        };
        let program = machine.joined();
        let tables = program.tables.borrow();
        assert_eq!(tables.declarations[declaration].label, "save");
        let [Value::Function(closure)] = arguments.as_slice() else {
            panic!("actual escaped guarded callback")
        };
        assert!(!closure.guards.is_empty());
        let prelude = crate::value::Prelude::new(&tables);
        let expected = if name == "Integer" {
            prelude.integer.unwrap()
        } else {
            prelude.string.unwrap()
        };
        let fuel = machine.charged();
        let mut found = 0;
        for guard in &closure.guards {
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let mut projected = None;
            guard_test_contexts(
                &program,
                &machine.admission_shapes,
                guard,
                TestReach::References,
                &meter,
                |body, meanings, _direct| {
                    assert!(projected.is_none());
                    projected = Some((body, meanings));
                    Ok(())
                },
            )
            .unwrap();
            let Some((body, meanings)) = projected else {
                continue;
            };
            found += 1;
            let dormant = crate::value::Guard {
                spot: guard.spot,
                entry: guard.entry,
                predicate: hir::Predicate::All(vec![
                    hir::Predicate::Function {
                        parameter: alloc::boxed::Box::new(
                            guard.predicate.clone(),
                        ),
                        result: alloc::boxed::Box::new(hir::Predicate::All(
                            Vec::new(),
                        )),
                    },
                ]),
                witnesses: Rc::clone(&guard.witnesses),
            };
            let mut dormant_count = 0;
            guard_test_contexts(
                &program,
                &machine.admission_shapes,
                &dormant,
                TestReach::Value,
                &Rc::new(RunMeter::new(RunLimits::default())),
                |_, _, _| {
                    dormant_count += 1;
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(dormant_count,0,"ordinary Function beneath All never executes its Test children");
            let mut invalid = (*program).clone();
            let test = invalid
                .tests
                .iter()
                .position(|known| *known == Some(body))
                .unwrap();
            invalid.tests[test] = None;
            assert!(matches!(guard_test_contexts(&invalid,&machine.admission_shapes,&dormant,TestReach::Value,&Rc::new(RunMeter::new(RunLimits::default())),|_,_,_|Ok(())),Err(crate::admission::RunError::InvalidInputReference {..})),"dormant Function syntax still validates original Test body mapping");
            let raw = &program.bodies[body];
            let shape = machine.admission_shapes[body].as_ref().unwrap();
            assert_eq!(
                raw.hidden.len(),
                1,
                "one original Sorted owner parameter"
            );
            assert!(
                !shape.parameters.is_empty(),
                "fresh annotation-only Marker<b> is in the private suffix"
            );
            assert!(!guard.witnesses.is_empty());
            assert!(
                raw.hidden.iter().any(|parameter| !guard
                    .witnesses
                    .iter()
                    .any(|(id, _)| id == parameter)),
                "test formals and creator capture IDs are distinct"
            );
            assert!(
                matches!(&meanings.0[0],Type::Meaning {index,arguments} if *index==expected&&arguments.is_empty())
            );
            for (parameter, meaning) in
                shape.parameters.iter().zip(&meanings.0[raw.hidden.len()..])
            {
                assert!(
                    matches!(meaning,Type::Parameter(actual) if actual==parameter),
                    "local suffix retains its original scope"
                );
            }
            let call = raw
                .blocks
                .iter()
                .enumerate()
                .find_map(|(block, body)| {
                    matches!(
                        body.terminator,
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Body(_),
                            ..
                        }
                    )
                    .then_some(block)
                })
                .expect("original is_sorted invocation");
            let actual = call_context(
                &program,
                &machine.admission_shapes,
                (body, call),
                &meanings.0,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            assert!(
                matches!(actual.parameters(),[Type::Meaning {index,arguments}] if Some(*index)==prelude.vec&&matches!(arguments.as_slice(),[Type::Meaning {index,..}] if *index==expected))
            );
            assert!(
                matches!(actual.result(),Type::Meaning {index,..} if Some(*index)==prelude.bool)
            );
            assert!(
                matches!(actual.witnesses(),[Type::Meaning {index,..}] if *index==expected)
            );
            let used = meter.charges();
            let exact = RunLimits {
                nodes: used.nodes,
                edges: used.edges,
                members: used.members,
                work: used.work,
            };
            guard_test_contexts(
                &program,
                &machine.admission_shapes,
                guard,
                TestReach::References,
                &Rc::new(RunMeter::new(exact)),
                |_, _, _| Ok(()),
            )
            .unwrap();
            for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => limits.nodes -= 1,
                    RunBound::Edges => limits.edges -= 1,
                    RunBound::Work => limits.work -= 1,
                    RunBound::Members => unreachable!(),
                }
                assert!(
                    matches!(guard_test_contexts(&program,&machine.admission_shapes,guard,TestReach::References,&Rc::new(RunMeter::new(limits)),|_,_,_|Ok(())),Err(crate::admission::RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
            }
        }
        assert!(found > 0);
        assert_eq!(machine.charged(), fuel);
    }
}
