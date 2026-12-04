use super::*;
use crate::vm::retained::{evaluate_prepared, install_shapes};
use crate::vm::shape::project_context;
use crate::{
    admission::{RunError, RunLimits},
    embed::Outcome,
    value::{typework, Value},
};
use alloc::{boxed::Box, vec, vec::Vec};

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn original_prefix_only_closures_project_from_actual_callable_without_caller() {
    let module=crate::parse::parse(crate::lex::lex("make = x => { y => (x,y) }\nidentity = x => x\n(make 7, identity, identity \"s\")")).unwrap();
    let unit = crate::check::check(
        &module,
        &crate::decl::Declarations::new(),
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
    let mut mapping = Vec::new();
    // Run the original prefix-only representation, retaining the actual join
    // mapping so later checked metadata names those same physical bodies.
    let outcome =
        evaluate_prepared(&mut machine, &compiled.program, |_, _, actual| {
            mapping.extend_from_slice(actual);
            Ok::<_, crate::admission::PrepareError>(())
        })
        .unwrap();
    let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {
        panic!("original returned closures")
    };
    assert!(matches!(&values[2],Value::Text(text) if text.as_str()=="s"));
    let program = machine.joined();
    install_shapes(
        &mut machine,
        &program,
        &mapping,
        &compiled.shapes,
        &RunMeter::new(RunLimits::default()),
    )
    .unwrap();
    let tables = program.tables.borrow();
    let prelude = crate::value::Prelude::new(&tables);
    let scalar = |index| Type::Meaning {
        index,
        arguments: Vec::new(),
    };
    let integer = prelude.integer.unwrap();
    let string = prelude.string.unwrap();
    let expected = [
        Type::Function {
            parameter: Box::new(scalar(string)),
            result: Box::new(Type::Tuple(vec![
                scalar(integer),
                scalar(string),
            ])),
        },
        Type::Function {
            parameter: Box::new(scalar(integer)),
            result: Box::new(scalar(integer)),
        },
    ];
    drop(tables);
    for (value, expected) in values.iter().zip(&expected) {
        let Value::Function(closure) = value else {
            panic!("actual original function")
        };
        let body = &program.bodies[closure.body];
        let shape = machine.admission_shapes[closure.body].as_ref().unwrap();
        assert_eq!(
            closure.meanings.len(),
            body.hidden.len(),
            "genuine legacy prefix-only layout"
        );
        assert!(!shape.parameters.is_empty());
        let owners = Rc::strong_count(closure);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let meanings = closure_context(
            &program,
            &machine.admission_shapes,
            closure,
            Some(expected),
            &meter,
        )
        .unwrap();
        assert_eq!(
            meanings.0.len(),
            body.hidden.len() + shape.parameters.len()
        );
        let work = typework::Work::bounded(Rc::new(RunMeter::new(
            RunLimits::default(),
        )));
        let projected = project_context(
            &shape.callable.0[0],
            body,
            shape,
            &meanings.0,
            &program.tables.borrow(),
            &work,
        )
        .unwrap();
        assert!(
            typework::equal_current(&projected.0[0], expected, &work).unwrap()
        );
        if !closure.captures.is_empty() {
            assert_eq!(closure.captures.len(), 1);
            assert!(matches!(closure.captures[0], Value::Int(7)));
            let capture = project_context(
                &shape.captures.0[0],
                body,
                shape,
                &meanings.0,
                &program.tables.borrow(),
                &work,
            )
            .unwrap();
            assert!(
                matches!(&capture.0[0],Type::Meaning {index,..} if *index==integer)
            );
        }
        assert_eq!(Rc::strong_count(closure), owners);
        assert_eq!(
            closure.meanings.len(),
            body.hidden.len(),
            "scratch evidence never replaces the original Rc"
        );
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        closure_context(
            &program,
            &machine.admission_shapes,
            closure,
            Some(expected),
            &Rc::new(RunMeter::new(exact)),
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
                matches!(closure_context(&program,&machine.admission_shapes,closure,Some(expected),&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
        }
        for case in 0..6 {
            let mut invalid = closure.as_ref().clone();
            match case {
                0 => invalid.body = usize::MAX,
                1 => invalid.filled = vec![Value::Unit; body.arity + 1],
                2 => {
                    invalid.captures = vec![Value::Unit; body.captures + 1];
                }
                3 => {
                    invalid.meanings = vec![Type::Unit; meanings.0.len() + 1];
                }
                4 => invalid.guards.push(crate::value::Guard {
                    spot: 0,
                    entry: usize::MAX,
                    predicate: hir::Predicate::All(Vec::new()),
                    witnesses: Rc::from([]),
                }),
                5 => {
                    invalid.meanings =
                        vec![Type::Session(usize::MAX); meanings.0.len()];
                }
                _ => unreachable!(),
            }
            assert!(matches!(
                closure_context(
                    &program,
                    &machine.admission_shapes,
                    &invalid,
                    Some(expected),
                    &Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InvalidInputReference { .. })
            ));
        }
    }
}
