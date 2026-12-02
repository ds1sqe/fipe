use super::*;

#[test]
fn ordinary_constructors_cannot_change_an_unused_type_argument() {
    let ast = crate::parse::parse(crate::lex::lex(
        "r: Result<Integer, String> = Err \"e\"\nr",
    ))
    .unwrap();
    let unit = crate::check::check(
        &ast,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let compiled = crate::compile::admission::compile(
        &unit,
        Rc::new(RunMeter::new(crate::admission::RunLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    let program = &compiled.program;
    let shapes: alloc::vec::Vec<_> = compiled
        .shapes
        .iter()
        .map(|shape| Some(Rc::clone(shape)))
        .collect();
    let meter = Rc::new(RunMeter::new(crate::admission::RunLimits::default()));
    let body = &program.bodies[program.main];
    let (block, statement, local) = body
        .blocks
        .iter()
        .enumerate()
        .find_map(|(block, value)| {
            value.statements.iter().enumerate().find_map(
                |(statement, value)| match value {
                    crate::mir::Statement::Assign(
                        local,
                        crate::mir::Rvalue::Construct { .. },
                    ) => Some((block, statement, *local)),
                    _ => None,
                },
            )
        })
        .unwrap();
    let mut expected =
        local_context(program, &shapes, program.main, local, &[], &meter)
            .unwrap();
    let Type::Meaning { arguments, .. } = &mut expected.0[0] else {
        panic!("Result");
    };
    arguments[0] = Type::Unit;
    assert!(matches!(
        constructed_fields(
            program,
            &shapes,
            (program.main, block, statement),
            &[],
            &expected.0[0],
            &meter
        ),
        Err(crate::admission::RunError::InvalidInputReference { .. })
    ));
    assert!(outcome_passthrough(
        program,
        (program.main, block, statement),
        &meter
    )
    .unwrap()
    .is_none());
}
