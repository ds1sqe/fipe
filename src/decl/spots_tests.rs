#[test]
fn metered_spots_preserve_rules_and_stop_at_the_work_boundary() {
    let module = crate::parse::parse(crate::lex::lex(
        "type Flag: Bool\ntype R {first: Flag, further: Flag}",
    ))
    .unwrap();
    let mut required = 0_u64;
    let expected = super::check(&module);
    assert!(!expected.is_empty());
    let checked = super::check_with_work(&module, &mut |amount| {
        required = required.checked_add(amount).unwrap();
        Ok::<_, ()>(())
    })
    .unwrap();
    assert_eq!(checked, expected);
    for maximum in [required, required - 1] {
        let mut spent = 0_u64;
        let result = super::check_with_work(&module, &mut |amount| {
            spent = spent.checked_add(amount).ok_or(())?;
            if spent > maximum {
                Err(())
            } else {
                Ok(())
            }
        });
        if maximum == required {
            assert_eq!(result.unwrap(), expected);
        } else {
            assert_eq!(result, Err(()));
        }
    }
}
