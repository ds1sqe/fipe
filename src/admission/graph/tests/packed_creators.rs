use super::super::*;
use super::support::*;
use crate::admission::RunLimits;
use alloc::{boxed::Box, vec};

fn packed_numeric_creator(generic: bool) {
    let element = if generic { "a" } else { "Integer" };
    let choice = alloc::format!("((() -> [{element}; n + m]) | ())");
    let source=alloc::format!("five: () -> [Integer; 5] = _ => [1, 2, 3, 4, 5]\nmake: [{element}; n] -> [{element}; m] -> {choice} -> () -> {choice} = left right callback => {{ saved = callback\n_ => saved }}\nleft_values: [Integer; 2] = [1, 2]\nright_values: [Integer; 3] = [3, 4, 5]\nretained = make left_values right_values five\nactual = retained ()\nknown = five ()\n(retained, actual, known, 7, \"s\")");
    let (machine, values, shapes) =
        stored_callback_fixture(&source, &crate::decl::Declarations::new());
    assert!(
        matches!(&values[2],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)]))
    );
    let Value::Function(parent) = &values[0] else {
        panic!("original packed-value parent")
    };
    let [Value::Packed(packed)] = parent.captures.as_slice() else {
        panic!("actual packed capture")
    };
    assert!(matches!(packed.value(), Value::Function(_)));
    assert!(
        matches!(packed.source_type(),hir::Type::Function {result,..} if matches!(&**result,hir::Type::Array {length,..} if matches!(&**length,hir::Type::Number(n) if n.to_u64()==Some(5))))
    );
    assert!(
        matches!(&values[1],Value::Packed(actual) if Rc::ptr_eq(actual,packed)),
        "original execution returns the retained immutable packed value"
    );
    let program = machine.program().unwrap();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let meanings = crate::admission::machine::closure_context(
        program, &shapes, parent, None, &meter,
    )
    .unwrap();
    let mut symbolic = false;
    crate::admission::machine::visit_closure_parts(program,&shapes,parent,&meanings.0,&meter,|_,ty|{symbolic=matches!(&ty.0[0],hir::Type::Packed(parts) if parts.iter().any(|part|matches!(part,hir::Type::Function {result,..} if matches!(&**result,hir::Type::Array {length,..} if matches!(&**length,hir::Type::Sum(parts) if parts.len()==2&&parts.iter().all(|part|matches!(part,hir::Type::Parameter(_))))))));Ok(())}).unwrap();
    assert!(
        symbolic,
        "original retained expected choice still contains the erased n+m"
    );
    if generic {
        let capture = &shapes[parent.body].as_ref().unwrap().captures.0[0];
        assert!(
            matches!(capture,hir::Type::Packed(parts) if parts.iter().any(|part|matches!(part,hir::Type::Function {result,..} if matches!(&**result,hir::Type::Array {element,..} if matches!(&**element,hir::Type::Parameter(_)))))),
            "original generic expected element a remains erased"
        );
    }
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let expected = hir::Type::Parameter(usize::MAX);
    let collect = || {
        InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap()
    };
    let fuel = machine.charged();
    let original = parent.meanings.clone();
    let owners = (Rc::strong_count(parent), Rc::strong_count(packed));
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    collect()
        .closure_parts(program, &shapes, &prelude, &meter)
        .unwrap();
    let used = meter.charges();
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        let amount = match bound {
            RunBound::Nodes => used.nodes as u64,
            RunBound::Edges => used.edges as u64,
            RunBound::Work => used.work,
            RunBound::Members => unreachable!(),
        };
        for quota in [0, amount - 1, amount] {
            let mut limits = RunLimits::default();
            match bound {
                RunBound::Nodes => {
                    limits.nodes = usize::try_from(quota).unwrap();
                }
                RunBound::Edges => {
                    limits.edges = usize::try_from(quota).unwrap();
                }
                RunBound::Work => limits.work = quota,
                RunBound::Members => unreachable!(),
            }
            let meter = Rc::new(RunMeter::new(limits));
            let result =
                collect().closure_parts(program, &shapes, &prelude, &meter);
            if quota == amount {
                assert!(result.is_ok());
                assert_eq!(meter.exhausted(), None);
            } else {
                assert!(
                    matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
                assert_eq!(meter.exhausted(), Some(bound));
            }
            assert_eq!(parent.meanings, original);
            assert_eq!(
                (Rc::strong_count(parent), Rc::strong_count(packed)),
                owners
            );
            assert_eq!(machine.charged(), fuel);
        }
    }
    let bad = Value::Packed(Rc::new(
        crate::value::Packed::from_data(
            packed.source_type().clone(),
            packed.target_type().clone(),
            &Value::Int(7),
        )
        .unwrap(),
    ));
    let mut wrong = parent.as_ref().clone();
    wrong.captures[0] = bad;
    let wrong = Value::Function(Rc::new(wrong));
    let mut invalid = InputRoots::collect(
        &wrong,
        &expected,
        &tables,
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
        "immutable descriptive source does not admit a wrong actual payload"
    );
}

#[test]
fn original_packed_numeric_callback_preserves_its_valid_creator_use() {
    packed_numeric_creator(false);
}

#[test]
fn original_packed_generic_numeric_callback_preserves_its_valid_creator_use() {
    packed_numeric_creator(true);
}

#[test]
fn original_packed_alternative_respects_its_retained_sibling_values() {
    let source="flip: Integer -> Bool = value => value > 0\nmake: a -> b -> ((a -> b) | (b -> a)) -> () -> (a * b * ((a -> b) | (b -> a))) = left right callback => { saved_left = left\nsaved_right = right\nsaved_callback = callback\n_ => (saved_left, saved_right, saved_callback) }\nleft_value: Bool = True\nright_value: Integer = 7\nretained = make left_value right_value flip\nactual = retained ()\n(retained, actual, 7, \"s\")";
    let (machine, values, shapes) =
        stored_callback_fixture(source, &crate::decl::Declarations::new());
    let Value::Function(parent) = &values[0] else {
        panic!("original two-choice creator")
    };
    assert_eq!(parent.captures.len(), 3);
    let packed = parent
        .captures
        .iter()
        .find_map(|value| {
            if let Value::Packed(packed) = value {
                Some(packed)
            } else {
                None
            }
        })
        .unwrap();
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let boolean = prelude.bool.unwrap();
    assert!(
        matches!(packed.source_type(),hir::Type::Function {parameter,result} if matches!(&**parameter,hir::Type::Meaning {index,arguments} if *index==integer&&arguments.is_empty())&&matches!(&**result,hir::Type::Meaning {index,arguments} if *index==boolean&&arguments.is_empty()))
    );
    assert!(parent.captures.iter().any(|value| prelude.is_true(value)));
    assert!(parent
        .captures
        .iter()
        .any(|value| matches!(value, Value::Int(7))));
    assert!(
        matches!(&values[1],Value::Tuple(parts) if parts.len()==3&&prelude.is_true(&parts[0])&&matches!(parts[1],Value::Int(7)))
    );
    let meanings = crate::admission::machine::closure_context(
        program,
        &shapes,
        parent,
        None,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let mut open = 0;
    crate::admission::machine::visit_closure_parts(
        program,
        &shapes,
        parent,
        &meanings.0,
        &Rc::new(RunMeter::new(RunLimits::default())),
        |_, ty| {
            if matches!(&ty.0[0], hir::Type::Parameter(_)) {
                open += 1;
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        open, 2,
        "both original sibling types remain erased before proof"
    );
    let fuel = machine.charged();
    let expected = hir::Type::Parameter(usize::MAX);
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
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
fn packed_replay_checks_later_choices_and_branch_exposed_callbacks() {
    let source="five: () -> [Integer; 5] = _ => [1, 2, 3, 4, 5]\nmake: [Integer; n] -> [Integer; m] -> ((() -> [Integer; n + m]) | ()) -> () -> ((() -> [Integer; n + m]) | ()) = left right callback => { saved = callback\n_ => saved }\nleft: [Integer; 2] = [1, 2]\nright: [Integer; 3] = [3, 4, 5]\nretained = make left right five\n(retained, five, [1, 2], [3, 4, 5], 7, \"s\")";
    let (machine, values, shapes) =
        stored_callback_fixture(source, &crate::decl::Declarations::new());
    let Value::Function(parent) = &values[0] else {
        panic!("original numeric packed creator")
    };
    let [packed @ Value::Packed(schema)] = parent.captures.as_slice() else {
        panic!("original immutable packed callback")
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let array = |length| hir::Type::Array {
        element: Box::new(hir::Type::Meaning {
            index: integer,
            arguments: Vec::new(),
        }),
        length: Box::new(length),
    };
    let callable = |length| hir::Type::Function {
        parameter: Box::new(hir::Type::Unit),
        result: Box::new(array(length)),
    };
    let p = usize::MAX - 1;
    let q = usize::MAX - 2;
    let a = usize::MAX - 3;
    let double = callable(hir::Type::Sum(vec![
        hir::Type::Parameter(p),
        hir::Type::Parameter(p),
    ]));
    let sum = callable(hir::Type::Sum(vec![
        hir::Type::Parameter(p),
        hir::Type::Parameter(q),
    ]));
    assert!(
        matches!(schema.source_type(),hir::Type::Function {result,..} if matches!(&**result,hir::Type::Array {length,..} if matches!(&**length,hir::Type::Number(n) if n.to_u64()==Some(5))))
    );
    // The values and bodies are genuine; only these alternative equations
    // are mechanical, isolating scheduler fairness and late discovery.
    let fuel = machine.charged();
    for sibling in [false, true] {
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut proof =
            crate::admission::machine::Prototype::new(Rc::clone(&meter))
                .unwrap();
        proof
            .retain(
                packed,
                &hir::Type::Packed(vec![double.clone(), sum.clone()]),
                &tables,
            )
            .unwrap();
        if sibling {
            proof
                .retain(&values[2], &array(hir::Type::Parameter(p)), &tables)
                .unwrap();
            proof
                .retain(&values[3], &array(hir::Type::Parameter(q)), &tables)
                .unwrap();
        }
        assert!(proof.validate(program,&shapes,&prelude).unwrap(),"later finite choice must survive the impossible first numeric branch and sibling constraints");
    }
    for (value, valid) in [(&values[1], true), (&values[4], false)] {
        let mut proof = crate::admission::machine::Prototype::new(Rc::new(
            RunMeter::new(RunLimits::default()),
        ))
        .unwrap();
        proof
            .retain(
                packed,
                &hir::Type::Packed(vec![
                    hir::Type::Parameter(a),
                    hir::Type::Unit,
                ]),
                &tables,
            )
            .unwrap();
        proof
            .retain(value, &hir::Type::Parameter(a), &tables)
            .unwrap();
        assert_eq!(
            proof.validate(program, &shapes, &prelude).unwrap(),
            valid,
            "the branch exposes a concrete callback obligation in the sibling"
        );
    }
    let mut proof = crate::admission::machine::Prototype::new(Rc::new(
        RunMeter::new(RunLimits::default()),
    ))
    .unwrap();
    proof
        .retain(
            packed,
            &hir::Type::Packed(vec![
                callable(hir::Type::Parameter(p)),
                callable(hir::Type::Parameter(q)),
            ]),
            &tables,
        )
        .unwrap();
    proof
        .retain(&values[2], &array(hir::Type::Parameter(p)), &tables)
        .unwrap();
    proof
        .retain(&values[3], &array(hir::Type::Parameter(q)), &tables)
        .unwrap();
    assert!(
        !proof.validate(program, &shapes, &prelude).unwrap(),
        "neither alternative may evade the retained length2/3 equations"
    );
    assert_eq!(machine.charged(), fuel);
    let array_type = array(hir::Type::Number(3.into()));
    let array_value = Value::Packed(Rc::new(
        crate::value::Packed::from_data(
            array_type.clone(),
            hir::Type::Packed(vec![array_type, hir::Type::Unit]),
            &values[3],
        )
        .unwrap(),
    ));
    for (value, valid) in [(&values[3], true), (&values[2], false)] {
        let mut proof = crate::admission::machine::Prototype::new(Rc::new(
            RunMeter::new(RunLimits::default()),
        ))
        .unwrap();
        proof
            .retain(
                &array_value,
                &hir::Type::Packed(vec![
                    hir::Type::Parameter(a),
                    hir::Type::Unit,
                ]),
                &tables,
            )
            .unwrap();
        proof
            .retain(value, &hir::Type::Parameter(a), &tables)
            .unwrap();
        assert_eq!(
            proof.validate(program, &shapes, &prelude).unwrap(),
            valid,
            "a branch-exposed Array retains its actual length obligation"
        );
    }
    let inner_type =
        hir::Type::Packed(vec![schema.source_type().clone(), hir::Type::Unit]);
    let outer = Value::Packed(Rc::new(
        crate::value::Packed::from_data(
            inner_type.clone(),
            hir::Type::Packed(vec![inner_type, hir::Type::Unit]),
            packed,
        )
        .unwrap(),
    ));
    let bad_inner = Value::Packed(Rc::new(
        crate::value::Packed::from_data(
            schema.source_type().clone(),
            schema.target_type().clone(),
            &Value::Int(7),
        )
        .unwrap(),
    ));
    for (value, valid) in [(packed, true), (&bad_inner, false)] {
        let mut proof = crate::admission::machine::Prototype::new(Rc::new(
            RunMeter::new(RunLimits::default()),
        ))
        .unwrap();
        proof
            .retain(
                &outer,
                &hir::Type::Packed(vec![
                    hir::Type::Parameter(a),
                    hir::Type::Unit,
                ]),
                &tables,
            )
            .unwrap();
        proof
            .retain(value, &hir::Type::Parameter(a), &tables)
            .unwrap();
        assert_eq!(proof.validate(program,&shapes,&prelude).unwrap(),valid,"a branch-exposed Packed sibling is strictly rechecked with its payload");
    }
}

#[test]
fn original_independent_packed_creators_align_without_shared_payload_identity()
{
    for reverse in [false, true] {
        let (first, second) = if reverse {
            ("second_identity", "first_identity")
        } else {
            ("first_identity", "second_identity")
        };
        let source=alloc::format!("first_identity = value => value\nsecond_identity = value => value\nmake: a -> () -> (a | ()) = value => {{ saved: (a | ()) = value\n_ => saved }}\nretain: (() -> (a | ())) -> (() -> (a | ())) -> () -> ((a | ()) * (a | ())) = first second => {{ saved_first = first\nsaved_second = second\n_ => (saved_first (), saved_second ()) }}\nretained = retain (make {first}) (make {second})\nactual = retained ()\n(retained, actual, 7, \"s\")");
        let (machine, values, shapes) =
            stored_callback_fixture(&source, &crate::decl::Declarations::new());
        let Value::Function(parent) = &values[0] else {
            panic!("original independent creator parent")
        };
        let [Value::Function(first), Value::Function(second)] =
            parent.captures.as_slice()
        else {
            panic!("two independently created child values")
        };
        assert!(!Rc::ptr_eq(first, second));
        let ([Value::Packed(a)], [Value::Packed(b)]) =
            (first.captures.as_slice(), second.captures.as_slice())
        else {
            panic!("actual independent packed captures")
        };
        for packed in [a, b] {
            assert!(matches!(packed.source_type(),hir::Type::Function {parameter,result} if matches!((&**parameter,&**result),(hir::Type::Parameter(a),hir::Type::Parameter(b)) if a==b)),"each original independent source remains an abstract repeated-parameter function");
        }
        let (Value::Function(a), Value::Function(b)) = (a.value(), b.value())
        else {
            panic!("actual independent callback payloads")
        };
        assert!(!Rc::ptr_eq(a, b));
        assert_ne!(a.body, b.body);
        assert!(matches!(&values[1],Value::Tuple(parts) if parts.len()==2));
        let program = machine.program().unwrap();
        let meanings = crate::admission::machine::closure_context(
            program,
            &shapes,
            parent,
            None,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut binder = None;
        let mut count = 0;
        crate::admission::machine::visit_closure_parts(
            program,
            &shapes,
            parent,
            &meanings.0,
            &Rc::new(RunMeter::new(RunLimits::default())),
            |_, ty| {
                let hir::Type::Function { parameter, result } = &ty.0[0] else {
                    panic!("original parent capture is callable")
                };
                assert!(matches!(&**parameter, hir::Type::Unit));
                let hir::Type::Packed(parts) = &**result else {
                    panic!("original child returns choice")
                };
                let [hir::Type::Parameter(id), hir::Type::Unit] =
                    parts.as_slice()
                else {
                    panic!("original shared abstract capture result")
                };
                if let Some(prior) = binder {
                    assert_eq!(prior, *id);
                } else {
                    binder = Some(*id);
                }
                count += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(count, 2);
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let fuel = machine.charged();
        let mut roots = InputRoots::collect(
            &values[0],
            &hir::Type::Parameter(usize::MAX),
            &tables,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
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
}

#[test]
fn original_distinct_packed_creators_preserve_their_shared_caller_image() {
    let source="identity = value => value\nmake: a -> () -> (a | ()) = value => { saved: (a | ()) = value\n_ => saved }\nretain: (() -> (a | ())) -> (() -> (a | ())) -> () -> ((a | ()) * (a | ())) = first second => { saved_first = first\nsaved_second = second\n_ => (saved_first (), saved_second ()) }\ntogether = value => retain (make value) (make value)\nretained = together identity\nactual = retained ()\n(retained, actual, 7, \"s\")";
    let (machine, values, shapes) =
        stored_callback_fixture(source, &crate::decl::Declarations::new());
    let Value::Function(parent) = &values[0] else {
        panic!("original shared caller parent")
    };
    let [Value::Function(first), Value::Function(second)] =
        parent.captures.as_slice()
    else {
        panic!("two actually retained child creators")
    };
    assert!(!Rc::ptr_eq(first, second));
    assert_eq!(first.body, second.body);
    let ([Value::Packed(a)], [Value::Packed(b)]) =
        (first.captures.as_slice(), second.captures.as_slice())
    else {
        panic!("original child packed values")
    };
    assert!(crate::hir::owned::type_equal(
        a.source_type(),
        b.source_type()
    ));
    assert_eq!(first.meanings, second.meanings);
    assert!(
        matches!(a.source_type(),hir::Type::Function {parameter,result} if matches!((&**parameter,&**result),(hir::Type::Parameter(a),hir::Type::Parameter(b)) if a==b))
    );
    assert!(
        matches!((a.value(),b.value()),(Value::Function(a),Value::Function(b)) if Rc::ptr_eq(a,b)),
        "one actual caller value was packed twice"
    );
    assert!(matches!(&values[1],Value::Tuple(parts) if parts.len()==2));
    let program = machine.program().unwrap();
    assert!(program.bodies[parent.body].hidden.is_empty());
    assert!(parent.meanings.is_empty());
    assert_eq!(shapes[parent.body].as_ref().unwrap().creator, 1);
    for child in [first, second] {
        assert_eq!(program.bodies[child.body].hidden.len(), 1);
        assert!(
            matches!(child.meanings.as_slice(),[hir::Type::Function {parameter,result}] if matches!((&**parameter,&**result),(hir::Type::Parameter(a),hir::Type::Parameter(b)) if a==b))
        );
    }
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let expected = hir::Type::Parameter(usize::MAX);
    let fuel = machine.charged();
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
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
fn original_numeric_packed_creators_preserve_their_shared_caller_image() {
    let source="twice: [(); n + n] -> [(); n + n] = value => value\nmake: a -> () -> (a | ()) = value => { saved: (a | ()) = value\n_ => saved }\nretain: (() -> (a | ())) -> (() -> (a | ())) -> () -> ((a | ()) * (a | ())) = first second => { saved_first = first\nsaved_second = second\n_ => (saved_first (), saved_second ()) }\ntogether = value => retain (make value) (make value)\nretained = together twice\nactual = retained ()\n(retained, actual, 7, \"s\")";
    let (machine, values, shapes) =
        stored_callback_fixture(source, &crate::decl::Declarations::new());
    let Value::Function(parent) = &values[0] else {
        panic!("original shared caller parent")
    };
    let [Value::Function(first), Value::Function(second)] =
        parent.captures.as_slice()
    else {
        panic!("two actually retained child creators")
    };
    assert!(!Rc::ptr_eq(first, second));
    assert_eq!(first.body, second.body);
    let ([Value::Packed(a)], [Value::Packed(b)]) =
        (first.captures.as_slice(), second.captures.as_slice())
    else {
        panic!("original child packed values")
    };
    assert!(crate::hir::owned::type_equal(
        a.source_type(),
        b.source_type()
    ));
    assert_eq!(first.meanings, second.meanings);
    for packed in [a, b] {
        let hir::Type::Function { parameter, result } = packed.source_type()
        else {
            panic!("original numeric callback source")
        };
        assert!(crate::hir::owned::type_equal(parameter, result));
        let hir::Type::Array { element, length } = &**parameter else {
            panic!("original symbolic array parameter: {parameter:?}")
        };
        assert!(matches!(&**element, hir::Type::Unit));
        assert!(matches!(&**length,hir::Type::Sum(parts) if matches!(parts.as_slice(),[hir::Type::Parameter(a),hir::Type::Parameter(b)] if a==b)),"original source retains doubled abstract numeric parameter: {length:?}");
    }
    assert!(
        matches!((a.value(),b.value()),(Value::Function(a),Value::Function(b)) if Rc::ptr_eq(a,b)),
        "one actual caller value was packed twice"
    );
    assert!(matches!(&values[1],Value::Tuple(parts) if parts.len()==2));
    let program = machine.program().unwrap();
    assert!(program.bodies[parent.body].hidden.is_empty());
    assert!(parent.meanings.is_empty());
    assert_eq!(shapes[parent.body].as_ref().unwrap().creator, 1);
    for child in [first, second] {
        assert_eq!(program.bodies[child.body].hidden.len(), 1);
        assert_eq!(child.meanings.len(), 1);
        assert!(crate::hir::owned::type_equal(
            &child.meanings[0],
            a.source_type()
        ));
    }
    let meanings = crate::admission::machine::closure_context(
        program,
        &shapes,
        parent,
        None,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let mut binder = None;
    let mut count = 0;
    crate::admission::machine::visit_closure_parts(
        program,
        &shapes,
        parent,
        &meanings.0,
        &Rc::new(RunMeter::new(RunLimits::default())),
        |_, ty| {
            let hir::Type::Function { parameter, result } = &ty.0[0] else {
                panic!("original parent callable capture")
            };
            assert!(matches!(&**parameter, hir::Type::Unit));
            let hir::Type::Packed(parts) = &**result else {
                panic!("original child choice")
            };
            let [hir::Type::Parameter(id), hir::Type::Unit] = parts.as_slice()
            else {
                panic!("original shared requirement")
            };
            if let Some(prior) = binder {
                assert_eq!(prior, *id);
            } else {
                binder = Some(*id);
            }
            count += 1;
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(count, 2);
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let expected = hir::Type::Parameter(usize::MAX);
    let fuel = machine.charged();
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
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
fn original_abstract_pack_sources_retain_shared_creator_witness_images() {
    let source="identity = x => x\nmake: a -> () -> ((a | ()) * (a | ())) = value => { first: (a | ()) = value\nsecond: (a | ()) = value\n_ => (first, second) }\nobserve = retained => (retained, retained ())\nobserved = observe (make identity)\nother = make identity\n(observed, other, 7, \"s\")";
    let (machine, values, shapes) =
        stored_callback_fixture(source, &crate::decl::Declarations::new());
    let Value::Tuple(observed) = &values[0] else {
        panic!("one original observed instance")
    };
    let (Value::Function(parent), Value::Function(other)) =
        (&observed[0], &values[1])
    else {
        panic!("original generic creators")
    };
    let [Value::Packed(first), Value::Packed(second)] =
        parent.captures.as_slice()
    else {
        panic!("two original packed captures")
    };
    assert!(!Rc::ptr_eq(first, second));
    let Value::Tuple(parts) = &observed[1] else {
        panic!("original returned pair")
    };
    assert_eq!(parts.len(), 2);
    for value in parts.iter() {
        let Value::Packed(actual) = value else {
            panic!("actual packed return")
        };
        assert!(
            matches!(actual.source_type(),hir::Type::Packed(parts) if parts.len()==2&&parts.iter().any(|part|crate::hir::owned::type_equal(part,first.source_type()))),
            "original return adds a descriptive outer Packed layer"
        );
    }
    let hir::Type::Function { parameter, result } = first.source_type() else {
        panic!("original packed generic function source")
    };
    let (hir::Type::Parameter(q), hir::Type::Parameter(r)) =
        (&**parameter, &**result)
    else {
        panic!("expected genuine residual abstract source")
    };
    assert_eq!(q, r);
    assert!(crate::hir::owned::type_equal(
        first.source_type(),
        second.source_type()
    ));
    assert!(parent.meanings.iter().any(|meaning|crate::hir::owned::type_equal(meaning,first.source_type())),"original retained witness carries the whole shared abstract function image");
    let program = machine.program().unwrap();
    assert_eq!(parent.body, other.body);
    assert!(
        matches!(other.meanings.as_slice(),[hir::Type::Function {parameter,result}] if matches!((&**parameter,&**result),(hir::Type::Parameter(a),hir::Type::Parameter(b)) if a==b&&a!=q)),
        "independent creator keeps its distinct actual image"
    );
    let mut producers = 0;
    for body in &program.bodies {
        for block in &body.blocks {
            for statement in &block.statements {
                if let crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Pack {
                        tag: hir::Type::Parameter(id),
                        ..
                    },
                ) = statement
                {
                    assert!(body.hidden.contains(id));
                    producers += 1;
                }
            }
        }
    }
    assert_eq!(producers, 2);
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let expected = hir::Type::Parameter(usize::MAX);
    let fuel = machine.charged();
    for value in [&observed[0], &values[1]] {
        let mut roots = InputRoots::collect(
            value,
            &expected,
            &tables,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
    }
    assert_eq!(machine.charged(), fuel);
    // Mechanical alpha-renaming of the second genuine view gives equal
    // raw IDs without claiming the two creator instances share history.
    let mut renamed = other.as_ref().clone();
    renamed.meanings = parent.meanings.clone();
    for capture in &mut renamed.captures {
        let Value::Packed(original) = capture else {
            panic!("original second packed capture")
        };
        *capture = Value::Packed(Rc::new(
            crate::value::Packed::from_data(
                first.source_type().clone(),
                first.target_type().clone(),
                original.value(),
            )
            .unwrap(),
        ));
    }
    let required = |id| hir::Type::Function {
        parameter: Box::new(hir::Type::Unit),
        result: Box::new(hir::Type::Tuple(vec![
            hir::Type::Packed(vec![hir::Type::Parameter(id), hir::Type::Unit]),
            hir::Type::Packed(vec![hir::Type::Parameter(id), hir::Type::Unit]),
        ])),
    };
    for shared in [false, true] {
        let mut proof = crate::admission::machine::Prototype::new(Rc::new(
            RunMeter::new(RunLimits::default()),
        ))
        .unwrap();
        assert!(proof
            .compare(&required(usize::MAX - 1), program, &shapes, parent)
            .unwrap());
        assert!(proof
            .compare(
                &required(if shared {
                    usize::MAX - 1
                } else {
                    usize::MAX - 2
                }),
                program,
                &shapes,
                &renamed
            )
            .unwrap());
        assert!(proof.validate(program,&shapes,&prelude).unwrap(),"independent alpha-equivalent views may align through a shared requirement without claiming shared history");
    }
    for reverse in [false, true] {
        let run = |limits| {
            let meter = Rc::new(RunMeter::new(limits));
            let result = (|| {
                let mut proof = crate::admission::machine::Prototype::new(
                    Rc::clone(&meter),
                )?;
                let left = usize::MAX - 1;
                let right = usize::MAX - 2;
                let callback = hir::Type::Function {
                    parameter: Box::new(hir::Type::Parameter(left)),
                    result: Box::new(hir::Type::Parameter(right)),
                };
                if reverse {
                    proof.retain(first.value(), &callback, &tables)?;
                }
                for (child, id) in if reverse {
                    [(&renamed, right), (parent.as_ref(), left)]
                } else {
                    [(parent.as_ref(), left), (&renamed, right)]
                } {
                    assert!(proof.compare(
                        &required(id),
                        program,
                        &shapes,
                        child
                    )?);
                }
                if !reverse {
                    proof.retain(first.value(), &callback, &tables)?;
                }
                proof.validate(program, &shapes, &prelude)
            })();
            (result, meter.charges(), meter.exhausted())
        };
        let (result, used, exhausted) = run(RunLimits::default());
        assert_eq!(result, Ok(true));
        assert_eq!(exhausted, None);
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let amount = match bound {
                RunBound::Nodes => used.nodes as u64,
                RunBound::Edges => used.edges as u64,
                RunBound::Work => used.work,
                RunBound::Members => unreachable!(),
            };
            for quota in [0, amount - 1, amount] {
                let mut limits = RunLimits::default();
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = usize::try_from(quota).unwrap();
                    }
                    RunBound::Edges => {
                        limits.edges = usize::try_from(quota).unwrap();
                    }
                    RunBound::Work => limits.work = quota,
                    RunBound::Members => unreachable!(),
                }
                let (result, _, exhausted) = run(limits);
                if quota == amount {
                    assert_eq!(result, Ok(true));
                    assert_eq!(exhausted, None);
                } else {
                    assert!(
                        matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                    );
                    assert_eq!(exhausted, Some(bound));
                }
                assert_eq!(machine.charged(), fuel);
            }
        }
    }
}
