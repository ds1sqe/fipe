use super::*;

#[test]
fn logical_carrier_scan_matches_shared_dag_work_and_exact_budget() {
    let mut value = Value::Int(7);
    for _ in 0..48 {
        value = Value::Tuple(Rc::new(vec![value.clone(), value]));
    }
    let mut whole = 0;
    assert!(
        !scan_carriers([&value], &mut |units| {
            whole += units;
            Ok::<(), Reason>(())
        })
        .unwrap()
        .0
    );
    assert_eq!(whole, 193);
    for allowance in [0, whole - 1, whole] {
        let mut left = allowance;
        let result = scan_carriers([&value], &mut |units| {
            if left < units {
                left = 0;
                return Err(Reason::Budget);
            }
            left -= units;
            Ok(())
        });
        assert_eq!(result.is_ok(), allowance == whole);
        assert_eq!(left, 0);
    }
}
