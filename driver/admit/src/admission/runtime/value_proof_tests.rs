use super::*;

fn code(text: &str) -> Executable {
    Executable::check_script(
        text,
        "program",
        Vec::new(),
        &crate::decl::Declarations::new(),
        crate::check::Options::default(),
        super::super::Limits::default(),
        super::super::ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap()
}

#[test]
fn internal_scalar_and_constructor_failures_without_input_are_value_proofs() {
    for record in [false, true] {
        let mut code = code(if record {
            "r: Result<Integer, String> = Err \"e\"\nr"
        } else {
            "1 + 2"
        });
        let program = &mut Rc::get_mut(&mut code.0).unwrap().program;
        if record {
            let body = &mut program.bodies[program.main];
            let local = body
                .blocks
                .iter()
                .flat_map(|block| &block.statements)
                .find_map(|statement| match statement {
                    crate::mir::Statement::Assign(
                        local,
                        crate::mir::Rvalue::Construct { .. },
                    ) => Some(*local),
                    _ => None,
                })
                .unwrap();
            let crate::hir::Type::Meaning { arguments, .. } =
                &mut body.locals[local].ty
            else {
                panic!("Result");
            };
            arguments[0] = crate::hir::Type::Unit;
        } else {
            program.constants[0] = Value::text("wrong");
        }
        let mut owner = CheckedMachine::new(
            super::test_host::profile(&[], &[], None),
            None,
        );
        let error = owner
            .begin(&code, super::super::RunLimits::default())
            .unwrap_err();
        let RunError::ValueProof { at } = error else {
            panic!("{error:?}");
        };
        assert_eq!(at.body.is_some(), record);
        assert_eq!(at.block.is_some(), record);
        assert!(owner.view().is_none());
    }
}
