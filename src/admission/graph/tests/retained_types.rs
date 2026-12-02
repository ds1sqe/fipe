use super::super::*;
use super::support::*;
use crate::{admission::RunLimits, embed::Outcome, vm::Machine};
use alloc::{boxed::Box, vec};

#[test]
fn opaque_parents_keep_concrete_callback_constraints() {
    for generic in [false, true] {
        let source="positive: Integer -> Bool = x => x > 0\nwrong: Integer -> Integer = x => x + 1\nmake: (Integer -> Bool) -> Integer -> Bool = callback => { saved = callback\nn => saved n }\n(make positive, wrong, 7, \"s\")";
        let source = if generic {
            source.replace(
                "make: (Integer -> Bool) -> Integer -> Bool",
                "make: (a -> Bool) -> a -> Bool",
            )
        } else {
            source.into()
        };
        let (machine, values, shapes) =
            stored_callback_fixture(&source, &crate::decl::Declarations::new());
        let (Value::Function(parent), Value::Function(_)) =
            (&values[0], &values[1])
        else {
            panic!("original callbacks")
        };
        assert_eq!(parent.captures.len(), 1);
        assert!(matches!(&parent.captures[0], Value::Function(_)));
        let mut malformed = parent.as_ref().clone();
        malformed.captures[0] = values[1].clone();
        let malformed = Value::Function(Rc::new(malformed));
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
            &malformed,
            &expected,
            &tables,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        assert!(valid.callables.iter().all(|root| root.expected.is_none()));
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
            "opaque parent still requires its concrete Integer -> Bool capture"
        );
        assert_eq!(machine.charged(), fuel);
    }
}

#[test]
fn opaque_callback_parts_share_the_original_parent_binder() {
    let (machine,values,shapes)=stored_callback_fixture("integer_id: Integer -> Integer = x => x\nstring_id: String -> String = x => x\nmake: (a -> a) -> (a -> a) -> a -> (a * a) = left right => { first_callback = left\nsecond_callback = right\nn => (first_callback n, second_callback n) }\n(make integer_id integer_id, string_id, 7, \"s\")",&crate::decl::Declarations::new());
    let Value::Function(parent) = &values[0] else {
        panic!("original two-callback capture")
    };
    assert_eq!(parent.captures.len(), 2);
    let parameters = shapes[parent.body]
        .as_ref()
        .unwrap()
        .captures
        .0
        .iter()
        .map(|ty| match ty {
            hir::Type::Function { parameter, result } => {
                match (&**parameter, &**result) {
                    (hir::Type::Parameter(a), hir::Type::Parameter(b))
                        if a == b =>
                    {
                        *a
                    }
                    _ => panic!("original shared generic capture"),
                }
            }
            _ => panic!("captured callable"),
        })
        .collect::<Vec<_>>();
    assert_eq!(parameters[0], parameters[1]);
    let mut malformed = parent.as_ref().clone();
    malformed.captures[1] = values[1].clone();
    let malformed = Value::Function(Rc::new(malformed));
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
        &malformed,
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
        "one parent binder cannot mean both Integer and String"
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn opaque_polymorphic_children_keep_fixed_results_and_valid_use_specialization()
{
    let (machine,values,shapes)=stored_callback_fixture("generic = x => x\nwrong = x => 7\nmake: (a -> Bool) -> a -> Bool = callback => { saved = callback\nn => saved n }\n(make generic, wrong, 7, \"s\")",&crate::decl::Declarations::new());
    let Value::Function(parent) = &values[0] else {
        panic!("original captured polymorphic identity")
    };
    assert_eq!(parent.captures.len(), 1);
    let Value::Function(child) = &parent.captures[0] else {
        panic!("original identity")
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let boolean = prelude.bool.unwrap();
    let actual = crate::admission::machine::closure_callable(
        program,
        &shapes,
        child,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    assert!(
        matches!(&actual.0[0],hir::Type::Function {parameter,result} if matches!((&**parameter,&**result),(hir::Type::Parameter(a),hir::Type::Parameter(b)) if a==b)),
        "genuine raw child still has its own polymorphic scheme"
    );
    let opaque = hir::Type::Parameter(usize::MAX);
    let concrete = hir::Type::Function {
        parameter: Box::new(hir::Type::Meaning {
            index: boolean,
            arguments: Vec::new(),
        }),
        result: Box::new(hir::Type::Meaning {
            index: boolean,
            arguments: Vec::new(),
        }),
    };
    let mut roots = InputRoots::collect(
        &values[0],
        &opaque,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let mut used = InputRoots::collect(
        &values[0],
        &concrete,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let mut malformed = parent.as_ref().clone();
    malformed.captures[0] = values[1].clone();
    let malformed = Value::Function(Rc::new(malformed));
    let mut invalid = InputRoots::collect(
        &malformed,
        &opaque,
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
    used.closure_parts(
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
        "unresolved input cannot erase the fixed Bool result"
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn opaque_crossed_parent_and_child_binders_require_finite_consistency() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .commands("pub wrap: a -> Vec<a>\npub unwrap: Vec<a> -> a")
        .unwrap();
    let (machine,values,shapes)=stored_callback_fixture("make: (a -> Vec<a>) -> a -> Vec<a> = callback => { saved = callback\nn => saved n }\n(make (x => wrap x), (xs => unwrap xs), 7, \"s\")",&declarations);
    let Value::Function(parent) = &values[0] else {
        panic!("original generic carrier")
    };
    assert_eq!(parent.captures.len(), 1);
    let Value::Function(child) = &values[1] else {
        panic!("original generic reverse callback")
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let vector = prelude.vec.unwrap();
    let required = &shapes[parent.body].as_ref().unwrap().captures.0[0];
    assert!(
        matches!(required,hir::Type::Function {parameter,result} if matches!((&**parameter,&**result),(hir::Type::Parameter(a),hir::Type::Meaning {index,arguments}) if *index==vector&&matches!(arguments.as_slice(),[hir::Type::Parameter(b)] if a==b)))
    );
    let actual = crate::admission::machine::closure_callable(
        program,
        &shapes,
        child,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    assert!(
        matches!(&actual.0[0],hir::Type::Function {parameter,result} if matches!((&**parameter,&**result),(hir::Type::Meaning {index,arguments},hir::Type::Parameter(b)) if *index==vector&&matches!(arguments.as_slice(),[hir::Type::Parameter(a)] if a==b)))
    );
    let mut malformed = parent.as_ref().clone();
    malformed.captures[0] = values[1].clone();
    let malformed = Value::Function(Rc::new(malformed));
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
        &malformed,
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
        "P = Vec<Q>, Q = Vec<P> has no finite scoped type solution"
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn retained_partial_callback_keeps_its_actual_filled_result_constraint() {
    let (machine,values,shapes)=stored_callback_fixture("positive = left right => right > left\nhold_value = left right => left\npartial_of = callback => callback 7\nwrong = partial_of hold_value\nmake: (a -> Bool) -> a -> Bool = callback => { saved = callback\nn => saved n }\n(make (partial_of positive), wrong, 7, \"s\")",&crate::decl::Declarations::new());
    let (Value::Function(parent), Value::Function(child)) =
        (&values[0], &values[1])
    else {
        panic!("genuine carrier and partial")
    };
    let mut retains_integer = false;
    crate::vm::retained::visit_values(
        &values[1],
        &Rc::new(RunMeter::new(RunLimits::default())),
        |value| {
            if matches!(value, Value::Int(7)) {
                retains_integer = true;
            }
            Ok(())
        },
    )
    .unwrap();
    assert!(
        retains_integer,
        "original retained partial application keeps its supplied Integer"
    );
    assert!(
        matches!(child.filled.as_slice(), [Value::Int(7)]),
        "the original dynamic Value-call stores its supplied slot"
    );
    let program = machine.program().unwrap();
    let actual = crate::admission::machine::closure_callable(
        program,
        &shapes,
        child,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let hir::Type::Function { result, .. } = &actual.0[0] else {
        panic!("remaining callable")
    };
    assert!(matches!(&**result,hir::Type::Parameter(_)),"the genuine filled result remains erased until sibling constraints solve it");
    assert!(child.meanings.is_empty());
    let mut malformed = parent.as_ref().clone();
    malformed.captures[0] = values[1].clone();
    let malformed = Value::Function(Rc::new(malformed));
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let opaque = hir::Type::Parameter(usize::MAX);
    let mut valid = InputRoots::collect(
        &values[0],
        &opaque,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let mut invalid = InputRoots::collect(
        &malformed,
        &opaque,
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
        "the actual filled Integer cannot become a Bool result"
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn retained_alias_scopes_preserve_independent_uses_and_creator_images() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub echo: a -> a").unwrap();
    let (machine, values, shapes) =
        stored_callback_fixture(ALIAS_SCOPE_SOURCE, &declarations);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = hir::Type::Meaning {
        index: prelude.integer.unwrap(),
        arguments: Vec::new(),
    };
    let string = hir::Type::Meaning {
        index: prelude.string.unwrap(),
        arguments: Vec::new(),
    };
    let vector = prelude.vec.unwrap();
    drop(tables);
    let callable =
        |parameter: hir::Type, result: hir::Type| hir::Type::Function {
            parameter: Box::new(parameter),
            result: Box::new(result),
        };
    let mut proof = crate::admission::machine::Prototype::new(Rc::new(
        RunMeter::new(RunLimits::default()),
    ))
    .unwrap();
    let (
        Value::Function(alias),
        Value::Function(vec_alias),
        Value::Function(first),
        Value::Function(second),
    ) = (&values[0], &values[1], &values[2], &values[3])
    else {
        panic!("original source closures")
    };
    for ty in [&integer, &string] {
        assert!(
            proof
                .compare(
                    &callable(ty.clone(), ty.clone()),
                    program,
                    &shapes,
                    alias
                )
                .unwrap(),
            "one generic own image can have independent actual uses"
        );
        let vector = hir::Type::Meaning {
            index: vector,
            arguments: vec![ty.clone()],
        };
        assert!(
            proof
                .compare(
                    &callable(vector.clone(), vector),
                    program,
                    &shapes,
                    vec_alias
                )
                .unwrap(),
            "structured own images retain their arguments"
        );
    }
    assert!(proof
        .compare(
            &callable(
                integer.clone(),
                hir::Type::Tuple(vec![integer.clone(), integer.clone()])
            ),
            program,
            &shapes,
            first
        )
        .unwrap());
    assert!(proof.compare(&callable(string.clone(),hir::Type::Tuple(vec![string.clone(),string.clone()])),program,&shapes,second).unwrap(),"independently created closures do not share a creator solely by numeric spelling");
    assert_eq!(proof.settle().unwrap(), crate::types::LengthState::Settled);
    assert!(
        !proof
            .compare(
                &callable(
                    integer.clone(),
                    hir::Type::Tuple(vec![string, integer])
                ),
                program,
                &shapes,
                first
            )
            .unwrap(),
        "the same retained view cannot acquire a different creator image"
    );
}

#[test]
fn solved_retained_parts_keep_nested_callable_constraints() {
    for container in [false, true] {
        let result = if container {
            "((Integer -> Bool) * ())"
        } else {
            "(Integer -> Bool)"
        };
        let wrong = if container { "(wrong, ())" } else { "wrong" };
        let good = if container {
            "(positive, ())"
        } else {
            "positive"
        };
        let source=alloc::format!("positive: Integer -> Bool = x => x > 0\nwrong: Integer -> Integer = x => x + 1\nhold_value = left right => left\npartial_of = callback => callback {wrong}\nbad = partial_of hold_value\nmake: (a -> {result}) -> a -> {result} = callback => {{ saved = callback\nx => saved x }}\n(make (x => {good}), bad, 7, \"s\")");
        let (machine, values, shapes) =
            stored_callback_fixture(&source, &crate::decl::Declarations::new());
        let (Value::Function(parent), Value::Function(child)) =
            (&values[0], &values[1])
        else {
            panic!("genuine retained callable parts")
        };
        assert_eq!(
            child.filled.len(),
            1,
            "the original dynamic application stores its callback-bearing part"
        );
        assert!(if container {
            matches!(&child.filled[0],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Function(_),Value::Unit]))
        } else {
            matches!(&child.filled[0], Value::Function(_))
        });
        let mut malformed = parent.as_ref().clone();
        malformed.captures[0] = values[1].clone();
        let malformed = Value::Function(Rc::new(malformed));
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let opaque = hir::Type::Parameter(usize::MAX);
        let mut valid = InputRoots::collect(
            &values[0],
            &opaque,
            &tables,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut invalid = InputRoots::collect(
            &malformed,
            &opaque,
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
        assert!(matches!(invalid.closure_parts(program,&shapes,&prelude,&Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InvalidInputReference {..})),"solved expectations constrain actual nested callbacks, container={container}");
        assert_eq!(machine.charged(), fuel);
    }
}

#[test]
fn original_generalized_returned_value_records_actual_use_and_identity() {
    let source="origin = x => x\nalias = origin\nmake = x => { alias_value = alias\ny => (x, alias_value y) }\nshared = make 7\none = shared 8\ntwo = shared \"s\"\n(shared, shared, one, two, 7, \"s\")";
    let (machine, values, shapes) =
        stored_callback_fixture(source, &crate::decl::Declarations::new());
    assert!(
        matches!(&values[2],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Int(7),Value::Int(8)]))
    );
    assert!(
        matches!(&values[3],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Int(7),Value::Text(text)] if text.as_str()=="s"))
    );
    let (Value::Function(first), Value::Function(second)) =
        (&values[0], &values[1])
    else {
        panic!("original generalized returned values")
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let definition = tables
        .definitions
        .iter()
        .find(|definition| definition.label == "shared")
        .unwrap();
    let shape = shapes[first.body].as_ref().unwrap();
    assert!(
        !Rc::ptr_eq(first, second),
        "original generalized value uses recreate the returned closure"
    );
    assert_eq!(first.body, second.body);
    assert_eq!(definition.parameters.len(), 2);
    assert_eq!(definition.hidden.len(), 1);
    assert!(program.bodies[first.body].hidden.is_empty());
    assert!(first.meanings.is_empty() && second.meanings.is_empty());
    assert_eq!(shape.creator, shape.parameters.len());
}

#[test]
fn original_host_returned_value_records_generalization_and_actual_use() {
    use crate::embed::{Reply, Request};
    let source=ALIAS_SCOPE_SOURCE.replace("(alias, vector_alias, make 7, make \"s\", 7, \"s\")","shared = make 7\none = shared 8\ntwo = shared \"s\"\n(shared, shared, one, two, 7, \"s\")");
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub echo: a -> a").unwrap();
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
    let mut machine = Machine::new(None);
    let mut shapes = Vec::new();
    let mut outcome = crate::vm::retained::evaluate_prepared(
        &mut machine,
        &compiled.program,
        |_, program, mapping| {
            shapes.resize_with(program.bodies.len(), || None);
            for (original, physical) in mapping.iter().enumerate() {
                if let Some(physical) = physical {
                    shapes[*physical] =
                        Some(Rc::clone(&compiled.shapes[original]));
                }
            }
            Ok::<_, crate::admission::PrepareError>(())
        },
    )
    .unwrap();
    let mut calls = 0;
    let values = loop {
        match outcome {
            Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) => {
                assert_eq!(
                    compiled.program.tables.borrow().declarations[declaration]
                        .label,
                    "echo"
                );
                assert_eq!(arguments.len(), 1);
                calls += 1;
                outcome = machine.reply(
                    &compiled.program,
                    Reply::Value(Ok(arguments[0].clone())),
                );
            }
            Outcome::Done(Ok(Value::Tuple(values))) => break values,
            _ => panic!("original echo source must execute successfully"),
        }
    };
    assert_eq!(calls, 2);
    assert!(
        matches!(&values[2],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Int(7),Value::Int(8)]))
    );
    assert!(
        matches!(&values[3],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Int(7),Value::Text(text)] if text.as_str()=="s"))
    );
    let (Value::Function(first), Value::Function(second)) =
        (&values[0], &values[1])
    else {
        panic!("actual original generalized values")
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let definition = tables
        .definitions
        .iter()
        .find(|definition| definition.label == "shared")
        .unwrap();
    let shape = shapes[first.body].as_ref().unwrap();
    assert!(
        !Rc::ptr_eq(first, second),
        "Host-driven generalized uses create distinct actual retained views"
    );
    assert_eq!(first.body, second.body);
    assert_eq!(definition.parameters.len(), 2);
    assert_eq!(definition.hidden.len(), 2);
    assert_eq!(program.bodies[first.body].hidden.len(), 1);
    assert_eq!(shape.creator, 2);
    assert!(
        matches!((first.meanings.as_slice(),second.meanings.as_slice()),([hir::Type::Parameter(a)],[hir::Type::Parameter(b)]) if a!=b)
    );
}

#[test]
fn original_distinct_own_formals_preserve_one_shared_structured_image() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub echo: a -> a").unwrap();
    let source="pair = left right => (echo left, echo right)\nsame: a -> a -> (a * a) = pair\nvector_same: Vec<a> -> Vec<a> -> (Vec<a> * Vec<a>) = pair\n(same, vector_same, 7, \"s\")";
    let (machine, values, shapes) =
        stored_callback_fixture(source, &declarations);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = hir::Type::Meaning {
        index: prelude.integer.unwrap(),
        arguments: Vec::new(),
    };
    let string = hir::Type::Meaning {
        index: prelude.string.unwrap(),
        arguments: Vec::new(),
    };
    let vector = prelude.vec.unwrap();
    drop(tables);
    let (Value::Function(same), Value::Function(structured)) =
        (&values[0], &values[1])
    else {
        panic!("original two-formal aliases")
    };
    assert_eq!(program.bodies[same.body].hidden.len(), 2);
    assert!(
        matches!(same.meanings.as_slice(),[hir::Type::Parameter(a),hir::Type::Parameter(b)] if a==b)
    );
    assert!(
        matches!(structured.meanings.as_slice(),[hir::Type::Meaning {index:a,arguments:x},hir::Type::Meaning {index:b,arguments:y}] if *a==vector&&a==b&&matches!((x.as_slice(),y.as_slice()),([hir::Type::Parameter(p)],[hir::Type::Parameter(q)]) if p==q))
    );
    let callable = |left: hir::Type, right: hir::Type| hir::Type::Function {
        parameter: Box::new(left.clone()),
        result: Box::new(hir::Type::Function {
            parameter: Box::new(right.clone()),
            result: Box::new(hir::Type::Tuple(vec![left, right])),
        }),
    };
    let mut proof = crate::admission::machine::Prototype::new(Rc::new(
        RunMeter::new(RunLimits::default()),
    ))
    .unwrap();
    for ty in [&integer, &string] {
        assert!(proof
            .compare(&callable(ty.clone(), ty.clone()), program, &shapes, same)
            .unwrap());
        let vector = hir::Type::Meaning {
            index: vector,
            arguments: vec![ty.clone()],
        };
        assert!(proof
            .compare(
                &callable(vector.clone(), vector),
                program,
                &shapes,
                structured
            )
            .unwrap());
    }
    assert_eq!(proof.settle().unwrap(), crate::types::LengthState::Settled);
    assert!(
        !proof
            .compare(&callable(integer, string), program, &shapes, same)
            .unwrap(),
        "two original formals mapped to one image cannot diverge in one use"
    );
}

const ALIAS_SCOPE_SOURCE:&str="origin = x => echo x\nalias = origin\nvector_alias: Vec<a> -> Vec<a> = origin\nmake = x => { alias_value = alias\ny => (x, alias_value y) }\n(alias, vector_alias, make 7, make \"s\", 7, \"s\")";

#[test]
fn original_alias_images_and_independent_creators_keep_formal_scope_evidence() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub echo: a -> a").unwrap();
    let (machine, values, _) =
        stored_callback_fixture(ALIAS_SCOPE_SOURCE, &declarations);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let definition = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "origin")
        .unwrap();
    let own = &tables.definitions[definition].parameters;
    let (
        Value::Function(alias),
        Value::Function(vector),
        Value::Function(first),
        Value::Function(second),
    ) = (&values[0], &values[1], &values[2], &values[3])
    else {
        panic!("actual stored source callbacks")
    };
    let hidden = &program.bodies[alias.body].hidden;
    let position = hidden
        .iter()
        .position(|id| own.contains(id))
        .expect("original hidden own formal");
    let formal = hidden[position];
    let hir::Type::Parameter(image) = alias.meanings[position] else {
        panic!("original generic alias image: {:?}", alias.meanings)
    };
    assert_ne!(
        formal, image,
        "the genuine alias renames original Q to effective Y"
    );
    assert_eq!(alias.body, vector.body);
    assert!(
        matches!(&vector.meanings[position],hir::Type::Meaning {arguments,..} if matches!(arguments.as_slice(),[hir::Type::Parameter(_)])),
        "a structured original image survives unchanged"
    );
    assert_eq!(first.body, second.body);
    assert!(!Rc::ptr_eq(first, second));
    assert!(first
        .captures
        .iter()
        .any(|value| matches!(value, Value::Int(7))));
    assert!(second
        .captures
        .iter()
        .any(|value| matches!(value,Value::Text(text) if text.as_str()=="s")));
    assert!(
        matches!((first.meanings.as_slice(),second.meanings.as_slice()),([hir::Type::Parameter(a)],[hir::Type::Parameter(b)]) if a!=b)
    );
}

#[test]
fn checked_alias_images_preserve_the_existing_formal_and_creator_layout() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub echo: a -> a").unwrap();
    let (_executable, machine, values, shapes) =
        stored_checked_callback_fixture(ALIAS_SCOPE_SOURCE, declarations);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let definition = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "origin")
        .unwrap();
    let own = &tables.definitions[definition].parameters;
    let (
        Value::Function(alias),
        Value::Function(vector),
        Value::Function(first),
        Value::Function(second),
    ) = (&values[0], &values[1], &values[2], &values[3])
    else {
        panic!("checked stored source callbacks")
    };
    let position = program.bodies[alias.body]
        .hidden
        .iter()
        .position(|id| own.contains(id))
        .expect("original hidden own formal");
    let formal = program.bodies[alias.body].hidden[position];
    assert!(
        matches!(alias.meanings[position],hir::Type::Parameter(image) if image!=formal)
    );
    assert_eq!(alias.body, vector.body);
    assert!(
        matches!(&vector.meanings[position],hir::Type::Meaning {arguments,..} if matches!(arguments.as_slice(),[hir::Type::Parameter(_)]))
    );
    assert_eq!(first.body, second.body);
    assert!(!Rc::ptr_eq(first, second));
    for closure in [alias, vector, first, second] {
        let shape = shapes[closure.body].as_ref().unwrap();
        assert_eq!(
            closure.meanings.len(),
            program.bodies[closure.body].hidden.len() + shape.parameters.len()
        );
    }
    let prelude = Prelude::new(&tables);
    assert!(
        matches!(&first.meanings[1],hir::Type::Meaning {index,arguments} if Some(*index)==prelude.integer&&arguments.is_empty())
    );
    assert!(
        matches!(&second.meanings[1],hir::Type::Meaning {index,arguments} if Some(*index)==prelude.string&&arguments.is_empty())
    );
}
