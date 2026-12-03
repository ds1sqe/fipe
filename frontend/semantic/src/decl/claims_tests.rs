#[test]
fn metered_claims_preserve_errors_and_the_inclusive_boundary() {
    let module =
        crate::parse::parse(crate::lex::lex("type V\nimpl V: Zero {}"))
            .unwrap();
    let prelude = crate::decl::Declarations::new();
    let others = [("prelude", &prelude.prelude.module)];
    let mut expected = alloc::vec::Vec::new();
    super::check(&module, &others, &mut expected);
    assert!(!expected.is_empty());
    let mut required = 0_u64;
    let mut actual = alloc::vec::Vec::new();
    super::check_with_work(&module, &others, &mut actual, &mut |amount| {
        required = required.checked_add(amount).unwrap();
        Ok::<_, ()>(())
    })
    .unwrap();
    assert_eq!(actual, expected);
    for maximum in [required, required - 1] {
        let mut spent = 0_u64;
        let mut actual = alloc::vec::Vec::new();
        let result = super::check_with_work(
            &module,
            &others,
            &mut actual,
            &mut |amount| {
                spent = spent.checked_add(amount).ok_or(())?;
                if spent > maximum {
                    Err(())
                } else {
                    Ok(())
                }
            },
        );
        if maximum == required {
            result.unwrap();
            assert_eq!(actual, expected);
        } else {
            assert_eq!(result, Err(()));
        }
    }
}
