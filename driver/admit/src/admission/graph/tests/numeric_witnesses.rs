use super::super::*;
use super::support::*;
use crate::admission::RunLimits;
use alloc::{boxed::Box, vec};

#[test]
fn retained_numeric_callback_preserves_original_sum_specialization() {
    let (machine,values,shapes)=stored_callback_fixture("fixed: () -> [Integer; 2] = _ => [1, 2]\nmake: (() -> [Integer; n + 1]) -> () -> [Integer; n + 1] = callback => { saved = callback\n_ => saved () }\ncallback = make fixed\nchecked = callback ()\n(callback, checked, 7, \"s\")",&crate::decl::Declarations::new());
    assert!(
        matches!(&values[1],Value::Seq(values) if matches!(values.as_slice(),[Value::Int(1),Value::Int(2)])),
        "original VM executes the genuine numeric specialization"
    );
    let Value::Function(parent) = &values[0] else {
        panic!("original retained array callback")
    };
    assert_eq!(parent.captures.len(), 1);
    let Value::Function(child) = &parent.captures[0] else {
        panic!("original fixed array callback")
    };
    let program = machine.program().unwrap();
    let required = &shapes[parent.body].as_ref().unwrap().captures.0[0];
    let actual = crate::admission::machine::closure_callable(
        program,
        &shapes,
        child,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    assert!(
        matches!(required,hir::Type::Function {result,..} if matches!(&**result,hir::Type::Array {length,..} if matches!(&**length,hir::Type::Sum(parts) if parts.iter().any(|ty|matches!(ty,hir::Type::Parameter(_)))&&parts.iter().any(|ty|matches!(ty,hir::Type::Number(n) if n.to_u64()==Some(1))))))
    );
    assert!(
        matches!(&actual.0[0],hir::Type::Function {result,..} if matches!(&**result,hir::Type::Array {length,..} if matches!(&**length,hir::Type::Number(n) if n.to_u64()==Some(2))))
    );
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let expected = hir::Type::Parameter(usize::MAX);
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    let fuel = machine.charged();
    roots
        .closure_parts(
            program,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn nested_numeric_callbacks_resolve_delayed_sibling_lengths() {
    let result = "((() -> [Integer; n + m]) * (() -> [Integer; n]))";
    let source=alloc::format!("five: () -> [Integer; 5] = _ => [1, 2, 3, 4, 5]\ntwo: () -> [Integer; 2] = _ => [1, 2]\nhold_value = left right => left\npartial_of = callback => callback (five, two)\nheld = partial_of hold_value\nmake: (a -> {result}) -> a -> {result} = callback => {{ saved = callback\nx => saved x }}\nretained = make held\n(retained, five (), two (), 7, \"s\")");
    let (machine, values, shapes) =
        stored_callback_fixture(&source, &crate::decl::Declarations::new());
    assert!(
        matches!(&values[1],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)]))
    );
    assert!(
        matches!(&values[2],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2)]))
    );
    let Value::Function(parent) = &values[0] else {
        panic!("retained numeric parent")
    };
    let Value::Function(child) = &parent.captures[0] else {
        panic!("original partial")
    };
    assert_eq!(child.filled.len(), 1);
    let program = machine.program().unwrap();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let meanings = crate::admission::machine::closure_context(
        program, &shapes, parent, None, &meter,
    )
    .unwrap();
    let mut delayed = false;
    crate::admission::machine::visit_closure_parts(
        program,
        &shapes,
        parent,
        &meanings.0,
        &meter,
        |_, ty| {
            let mut pending = vec![&ty.0[0]];
            while let Some(ty) = pending.pop() {
                match ty {
                    hir::Type::Sum(parts) => {
                        delayed |= parts.len() == 2
                            && parts.iter().all(|part| {
                                matches!(part, hir::Type::Parameter(_))
                            });
                        pending.extend(parts);
                    }
                    hir::Type::Function { parameter, result }
                    | hir::Type::Array {
                        element: parameter,
                        length: result,
                    } => pending.extend([&**parameter, &**result]),
                    hir::Type::Tuple(parts) => pending.extend(parts),
                    _ => (),
                }
            }
            Ok(())
        },
    )
    .unwrap();
    assert!(
        delayed,
        "the actual retained projection still has an unresolved n + m relation"
    );
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let opaque = hir::Type::Parameter(usize::MAX);
    let mut roots = InputRoots::collect(
        &values[0],
        &opaque,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    let fuel = machine.charged();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    roots
        .closure_parts(program, &shapes, &prelude, &meter)
        .unwrap();
    let used = meter.charges();
    let snapshot = (
        parent.meanings.clone(),
        child.meanings.clone(),
        parent.captures.as_ptr(),
        child.filled.as_ptr(),
        Rc::strong_count(parent),
        Rc::strong_count(child),
    );
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        work: used.work,
        ..RunLimits::default()
    };
    for bound in [
        None,
        Some(RunBound::Nodes),
        Some(RunBound::Edges),
        Some(RunBound::Work),
    ] {
        for zero in [false, true] {
            if bound.is_none() && zero {
                continue;
            }
            let mut limits = exact;
            match bound {
                Some(RunBound::Nodes) => {
                    limits.nodes = if zero { 0 } else { used.nodes - 1 }
                }
                Some(RunBound::Edges) => {
                    limits.edges = if zero { 0 } else { used.edges - 1 }
                }
                Some(RunBound::Work) => {
                    limits.work = if zero { 0 } else { used.work - 1 }
                }
                _ => (),
            }
            let mut trial = InputRoots::collect(
                &values[0],
                &opaque,
                &program.tables.borrow(),
                &prelude,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            let outcome = trial.closure_parts(
                program,
                &shapes,
                &prelude,
                &Rc::new(RunMeter::new(limits)),
            );
            if let Some(bound) = bound {
                assert!(
                    matches!(outcome,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
            } else {
                outcome.unwrap();
            }
            assert_eq!(machine.charged(), fuel);
            assert_eq!((parent.meanings.clone(),child.meanings.clone(),parent.captures.as_ptr(),child.filled.as_ptr(),Rc::strong_count(parent),Rc::strong_count(child)),snapshot,"proof refusal preserves original closure witnesses, buffers and Rc owners");
        }
    }
}

#[test]
fn original_numeric_ambiguity_is_distinct_from_inconsistency_and_later_resolution(
) {
    let ambiguous =
        "same: [a; n + m] -> [a; n + m] = xs => xs\nsame [1, 2, 3, 4, 5]";
    let module = crate::parse::parse(crate::lex::lex(ambiguous)).unwrap();
    let Err(errors) = crate::check::check(
        &module,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    ) else {
        panic!("the original checker accepted an unresolved numeric use")
    };
    assert!(errors.iter().any(|error|matches!(error,crate::check::Error::Type(crate::infer::Error {reason:crate::infer::Reason::Ambiguous {class},..}) if class=="length")),"{errors:?}");
    let impossible = "need: [Integer; n + 1] -> () = _ => ()\nneed []";
    let module = crate::parse::parse(crate::lex::lex(impossible)).unwrap();
    let Err(errors) = crate::check::check(
        &module,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    ) else {
        panic!("a nonnegative length plus1 cannot be0")
    };
    assert!(errors
        .iter()
        .any(|error| matches!(error, crate::check::Error::Type(_))));
    assert!(
        !errors.iter().any(|error| matches!(
            error,
            crate::check::Error::Type(crate::infer::Error {
                reason: crate::infer::Reason::Ambiguous { .. },
                ..
            })
        )),
        "inconsistent is not unresolved"
    );
    let (_,values,_)=stored_callback_fixture("same: [a; n + m] -> [a; n] -> [a; n + m] = xs _ => xs\n(same [1, 2, 3, 4, 5] [1, 2], 7, \"s\")",&crate::decl::Declarations::new());
    assert!(
        matches!(&values[0],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)])),
        "later sibling n=2 discharges the valid n+m=5 use"
    );
}

#[test]
fn original_creator_arguments_preserve_a_valid_retained_numeric_sum() {
    extern crate std;
    let source = CREATOR_NUMERIC_SOURCE;
    let (machine, values, shapes) =
        stored_callback_fixture(source, &crate::decl::Declarations::new());
    assert!(
        matches!(&values[1],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)])),
        "original creator use resolves n=2,m=3 and executes"
    );
    let Value::Function(parent) = &values[0] else {
        panic!("actual returned callback")
    };
    assert!(
        matches!(parent.captures.as_slice(), [Value::Function(_)]),
        "unused source arrays do not become value captures"
    );
    let program = machine.program().unwrap();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let meanings = crate::admission::machine::closure_context(
        program, &shapes, parent, None, &meter,
    )
    .unwrap();
    std::println!("creator numeric body={} hidden={:?} suffix={:?} creator={} retained={:?} context={:?}",parent.body,program.bodies[parent.body].hidden,shapes[parent.body].as_ref().unwrap().parameters,shapes[parent.body].as_ref().unwrap().creator,parent.meanings,meanings.0);
    crate::admission::machine::visit_closure_parts(
        program,
        &shapes,
        parent,
        &meanings.0,
        &meter,
        |_, ty| {
            std::println!("original retained callback type={:?}", ty.0);
            Ok(())
        },
    )
    .unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let mut roots = InputRoots::collect(
        &values[0],
        &hir::Type::Parameter(usize::MAX),
        &tables,
        &prelude,
        &meter,
    )
    .unwrap();
    drop(tables);
    let fuel = machine.charged();
    roots
        .closure_parts(program, &shapes, &prelude, &meter)
        .unwrap();
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn checked_creator_arguments_keep_the_original_numeric_witnesses() {
    let (_executable, machine, values, shapes) =
        stored_checked_callback_fixture(
            CREATOR_NUMERIC_SOURCE,
            crate::decl::Declarations::new(),
        );
    assert!(
        matches!(&values[1],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)]))
    );
    let Value::Function(parent) = &values[0] else {
        panic!("checked retained callback")
    };
    assert!(matches!(parent.captures.as_slice(), [Value::Function(_)]));
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let make = tables
        .definitions
        .iter()
        .find(|definition| definition.label == "make")
        .unwrap();
    let hir::Type::Function {
        parameter: left,
        result,
    } = &make.ty
    else {
        panic!("original make signature")
    };
    let hir::Type::Function {
        parameter: right, ..
    } = &**result
    else {
        panic!("original second parameter")
    };
    let (
        hir::Type::Array { length: n, .. },
        hir::Type::Array { length: m, .. },
    ) = (&**left, &**right)
    else {
        panic!("original numeric argument places")
    };
    let (hir::Type::Parameter(n), hir::Type::Parameter(m)) = (&**n, &**m)
    else {
        panic!("original number binder IDs")
    };
    assert_ne!(n, m);
    let body = &program.bodies[parent.body];
    let shape = shapes[parent.body].as_ref().unwrap();
    for (id, expected) in [(*n, 2), (*m, 3)] {
        let position = body
            .hidden
            .iter()
            .chain(&shape.parameters)
            .position(|known| *known == id)
            .expect("original retained number binder");
        assert!(matches!(&parent.meanings[position],hir::Type::Number(value) if value.to_u64()==Some(expected)),"actual creator numeric binding preserves original ID, not vector order");
    }
    drop(tables);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let meanings = crate::admission::machine::closure_context(
        program, &shapes, parent, None, &meter,
    )
    .unwrap();
    let mut exact = false;
    crate::admission::machine::visit_closure_parts(program,&shapes,parent,&meanings.0,&meter,|_,ty|{exact=matches!(&ty.0[0],hir::Type::Function {result,..} if matches!(&**result,hir::Type::Array {length,..} if matches!(&**length,hir::Type::Number(n) if n.to_u64()==Some(5))));Ok(())}).unwrap();
    assert!(exact);
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let mut roots = InputRoots::collect(
        &values[0],
        &hir::Type::Parameter(usize::MAX),
        &tables,
        &prelude,
        &meter,
    )
    .unwrap();
    let integer = prelude.integer.unwrap();
    drop(tables);
    let fuel = machine.charged();
    roots
        .closure_parts(program, &shapes, &prelude, &meter)
        .unwrap();
    assert_eq!(machine.charged(), fuel);
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Unit),
        result: Box::new(hir::Type::Array {
            element: Box::new(hir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
            length: Box::new(hir::Type::Sum(vec![
                hir::Type::Number(2.into()),
                hir::Type::Number(3.into()),
            ])),
        }),
    };
    let mut typed = InputRoots::collect(
        &values[0],
        &expected,
        &program.tables.borrow(),
        &prelude,
        &meter,
    )
    .unwrap();
    typed
        .closure_parts(program, &shapes, &prelude, &meter)
        .unwrap();
    let mut wrong = parent.as_ref().clone();
    wrong.captures[0] = values[2].clone();
    let wrong = Value::Function(Rc::new(wrong));
    for expected in [hir::Type::Parameter(usize::MAX), expected] {
        let mut invalid = InputRoots::collect(
            &wrong,
            &expected,
            &program.tables.borrow(),
            &prelude,
            &meter,
        )
        .unwrap();
        assert!(
            matches!(
                invalid.closure_parts(program, &shapes, &prelude, &meter),
                Err(RunError::InvalidInputReference { .. })
            ),
            "preserved n2/m3 and actual expected5 cannot accept four"
        );
    }
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn checked_retained_array_validation_uses_its_normalized_numeric_length() {
    let source="make: [Integer; n] -> [Integer; m] -> [Integer; n + m] -> () -> [Integer; n + m] = left right values => { saved = values\n_ => saved }\nretained = make [1, 2] [3, 4, 5] [1, 2, 3, 4, 5]\nactual = retained ()\n(retained, actual, [1, 2, 3, 4], 7, \"s\")";
    let (_executable, machine, values, shapes) =
        stored_checked_callback_fixture(
            source,
            crate::decl::Declarations::new(),
        );
    assert!(
        matches!(&values[1],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)]))
    );
    let Value::Function(parent) = &values[0] else {
        panic!("checked retained array")
    };
    assert!(
        matches!(parent.captures.as_slice(),[Value::Seq(parts)] if parts.len()==5)
    );
    let program = machine.program().unwrap();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let meanings = crate::admission::machine::closure_context(
        program, &shapes, parent, None, &meter,
    )
    .unwrap();
    let mut normalized = false;
    crate::admission::machine::visit_closure_parts(program,&shapes,parent,&meanings.0,&meter,|_,ty|{normalized=matches!(&ty.0[0],hir::Type::Array {length,..} if matches!(&**length,hir::Type::Number(n) if n.to_u64()==Some(5)));Ok(())}).unwrap();
    assert!(normalized);
    let mut wrong = parent.as_ref().clone();
    wrong.captures[0] = values[2].clone();
    let wrong = Value::Function(Rc::new(wrong));
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let expected = hir::Type::Parameter(usize::MAX);
    let mut valid =
        InputRoots::collect(&values[0], &expected, &tables, &prelude, &meter)
            .unwrap();
    let mut invalid =
        InputRoots::collect(&wrong, &expected, &tables, &prelude, &meter)
            .unwrap();
    drop(tables);
    let fuel = machine.charged();
    valid
        .closure_parts(program, &shapes, &prelude, &meter)
        .unwrap();
    assert!(
        matches!(
            invalid.closure_parts(program, &shapes, &prelude, &meter),
            Err(RunError::InvalidInputReference { .. })
        ),
        "a known numeric length5 does not admit an actual array4"
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn original_parent_array_lengths_share_one_numeric_constraint() {
    let source="make: [Integer; n] -> [Integer; n] -> () -> ([Integer; n] * [Integer; n]) = left right => { saved_left = left\nsaved_right = right\n_ => (saved_left, saved_right) }\nretained = make [1, 2] [3, 4]\nactual = retained ()\n(retained, actual, [5, 6, 7], 7, \"s\")";
    let (machine, values, shapes) =
        stored_callback_fixture(source, &crate::decl::Declarations::new());
    let Value::Function(parent) = &values[0] else {
        panic!("original shared-length parent")
    };
    assert!(
        matches!(parent.captures.as_slice(),[Value::Seq(a),Value::Seq(b)] if a.len()==2&&b.len()==2)
    );
    assert!(
        matches!(&values[1],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Seq(a),Value::Seq(b)] if matches!(a.as_slice(),[Value::Int(1),Value::Int(2)])&&matches!(b.as_slice(),[Value::Int(3),Value::Int(4)])))
    );
    let mut wrong = parent.as_ref().clone();
    wrong.captures[0] = values[2].clone();
    let wrong = Value::Function(Rc::new(wrong));
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let expected = hir::Type::Parameter(usize::MAX);
    let mut valid = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let mut invalid = InputRoots::collect(
        &wrong,
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    let fuel = machine.charged();
    valid
        .closure_parts(
            program,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert!(
        matches!(
            invalid.closure_parts(
                program,
                &shapes,
                &prelude,
                &Rc::new(RunMeter::new(RunLimits::default()))
            ),
            Err(RunError::InvalidInputReference { .. })
        ),
        "one typed n cannot be both an actual length2 and length3"
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn original_parent_arrays_and_callback_join_one_retained_sum_proof() {
    let source="five: () -> [Integer; 5] = _ => [1, 2, 3, 4, 5]\nfour: () -> [Integer; 4] = _ => [1, 2, 3, 4]\nmake: [Integer; n] -> [Integer; m] -> (() -> [Integer; n + m]) -> () -> ([Integer; n] * [Integer; m] * [Integer; n + m]) = left right callback => { saved_left = left\nsaved_right = right\nsaved_callback = callback\n_ => (saved_left, saved_right, saved_callback ()) }\nretained = make [1, 2] [3, 4, 5] five\nactual = retained ()\n(retained, actual, four, 7, \"s\")";
    let (machine, values, shapes) =
        stored_callback_fixture(source, &crate::decl::Declarations::new());
    let Value::Function(parent) = &values[0] else {
        panic!("original retained parent")
    };
    assert_eq!(parent.captures.len(), 3);
    assert_eq!(
        parent
            .captures
            .iter()
            .filter(|value| matches!(value, Value::Seq(_)))
            .count(),
        2
    );
    let callback = parent
        .captures
        .iter()
        .position(|value| matches!(value, Value::Function(_)))
        .unwrap();
    assert!(
        matches!(&values[1],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Seq(a),Value::Seq(b),Value::Seq(c)] if a.len()==2&&b.len()==3&&matches!(c.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)])))
    );
    let mut wrong = parent.as_ref().clone();
    wrong.captures[callback] = values[2].clone();
    let wrong = Value::Function(Rc::new(wrong));
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let expected = hir::Type::Parameter(usize::MAX);
    let mut valid = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let mut invalid = InputRoots::collect(
        &wrong,
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    let fuel = machine.charged();
    valid
        .closure_parts(
            program,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert!(
        matches!(
            invalid.closure_parts(
                program,
                &shapes,
                &prelude,
                &Rc::new(RunMeter::new(RunLimits::default()))
            ),
            Err(RunError::InvalidInputReference { .. })
        ),
        "actual n2/m3 and callback length4 are inconsistent together"
    );
    assert_eq!(machine.charged(), fuel);
}

const CREATOR_NUMERIC_SOURCE:&str="five: () -> [Integer; 5] = _ => [1, 2, 3, 4, 5]\nfour: () -> [Integer; 4] = _ => [1, 2, 3, 4]\nmake: [Integer; n] -> [Integer; m] -> (() -> [Integer; n + m]) -> () -> [Integer; n + m] = left right callback => { saved = callback\n_ => saved () }\nretained = make [1, 2] [3, 4, 5] five\nactual = retained ()\n(retained, actual, four, 7, \"s\")";
