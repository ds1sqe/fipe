use super::*;
use crate::{hir::Type, value::Packed};

fn counted(value: &Value, logical: bool) -> u64 {
    let mut count = 0;
    let mut pay = |units| {
        count += units;
        Ok::<(), core::convert::Infallible>(())
    };
    assert!(scan_data(value, &mut pay, logical).unwrap());
    count
}

#[test]
fn logical_scan_ignores_pack_evidence_but_construction_keeps_its_fast_path() {
    let payload = Value::Tuple(Rc::new(alloc::vec![Value::Int(7)]));
    let checked = Value::Packed(Rc::new(Packed::checked(
        Type::Unit,
        Type::Unit,
        payload.clone(),
        alloc::vec![],
    )));
    let descriptive = Value::Packed(Rc::new(
        Packed::from_data(Type::Unit, Type::Unit, &payload).unwrap(),
    ));
    assert_eq!(checked, descriptive);
    assert_eq!(counted(&checked, true), 4);
    assert_eq!(counted(&descriptive, true), 4);
    assert_eq!(counted(&descriptive, false), 1);
    let mut nested = descriptive;
    for _ in 0..96 {
        nested = Value::Packed(Rc::new(
            Packed::from_data(Type::Unit, Type::Unit, &nested).unwrap(),
        ));
    }
    assert_eq!(counted(&nested, false), 1);
    assert_eq!(counted(&nested, true), 100);
}

#[test]
fn logical_scan_keeps_shared_dags_bounded_and_pays_before_pushing() {
    let mut value = Value::Int(7);
    for _ in 0..48 {
        value = Value::Tuple(Rc::new(alloc::vec![value.clone(), value]));
    }
    let whole = counted(&value, true);
    assert_eq!(whole, 193);
    for allowance in [0, whole - 1, whole] {
        let mut left = allowance;
        let result = logical_data_only(&value, &mut |units| {
            if left < units {
                left = 0;
                return Err(());
            }
            left -= units;
            Ok(())
        });
        assert_eq!(
            result,
            if allowance == whole {
                Ok(true)
            } else {
                Err(())
            }
        );
        assert_eq!(left, 0);
    }
}

/// Search and Allocation units of one bounded scan.
fn searched(value: &Value) -> (u64, u64) {
    let (mut search, mut allocation) = (0, 0);
    assert!(bounded_data_only(
        value,
        &mut |kind, units| {
            match kind {
                DataCharge::Search => search += units,
                DataCharge::Allocation => allocation += units,
                _ => (),
            }
            Ok::<(), core::convert::Infallible>(())
        },
        true,
    )
    .unwrap());
    (search, allocation)
}

#[test]
fn bounded_scan_pays_one_search_per_lookup_not_per_comparison() {
    for n in [1_u64, 64, 4096] {
        let distinct = Value::Seq(Rc::new(
            (0..n)
                .map(|i| {
                    Value::Tuple(Rc::new(alloc::vec![Value::Int(
                        i64::try_from(i).unwrap()
                    )]))
                })
                .collect(),
        ));
        // The root Seq is one more allocation and one more lookup.
        assert_eq!(searched(&distinct), (n + 1, n + 1));
        let shared = Value::Tuple(Rc::new(alloc::vec![Value::Int(7)]));
        let shared =
            Value::Seq(Rc::new((0..n).map(|_| shared.clone()).collect()));
        assert_eq!(searched(&shared), (n + 1, 2));
    }
}
