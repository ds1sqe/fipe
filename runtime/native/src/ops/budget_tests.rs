use super::*;
use std::rc::Rc;

fn shared(depth: usize) -> Value {
    let mut value = Value::Unit;
    for _ in 0..depth {
        value = Value::Tuple(Rc::new(vec![value.clone(), value]));
    }
    value
}

#[test]
fn size_zero_exact_and_shared_occurrence_prices() {
    assert_eq!(visited(&Value::Unit, 0), Some(0));
    assert_eq!(visited(&Value::Tuple(Rc::new(Vec::new())), 0), Some(0));
    let value = shared(4);
    assert_eq!(visited(&value, 29), None);
    assert_eq!(visited(&value, 30), Some(30));
    assert_eq!(visited(&value, 31), Some(30));
    assert_eq!(
        size(Native::Show, core::slice::from_ref(&value), 30),
        Some(30)
    );
    assert_eq!(size(Native::Eq, &[value.clone(), value], 30), Some(30));
}

#[test]
fn size_wide_empty_and_deep_shared_bounds() {
    let empty = Value::Tuple(Rc::new(Vec::new()));
    let wide = Value::Tuple(Rc::new(vec![empty; 1024]));
    assert_eq!(visited(&wide, 1), None);
    assert_eq!(visited(&wide, 1023), None);
    assert_eq!(visited(&wide, 1024), Some(1024));
    assert_eq!(visited(&shared(14), 4), None);
}

#[test]
fn size_checked_arithmetic_distinguishes_max_from_overflow() {
    assert_eq!(capped(Some(0), 0), Some(0));
    assert_eq!(capped(u64::MAX.checked_add(0), u64::MAX), Some(u64::MAX));
    assert_eq!(capped(u64::MAX.checked_add(1), u64::MAX), None);
    assert_eq!(capped(u64::MAX.checked_mul(1), u64::MAX), Some(u64::MAX));
    assert_eq!(capped(u64::MAX.checked_mul(2), u64::MAX), None);
    assert_eq!(capped(Some(u64::MAX), u64::MAX - 1), None);
}

#[test]
fn size_flatten_and_scalar_prices_keep_their_bounds() {
    let two = Value::seq(vec![Value::Unit; 2]);
    let one = Value::seq(vec![Value::Unit]);
    let outer = Value::seq(vec![two.clone(), one.clone()]);
    assert_eq!(
        size(Native::Flatten, core::slice::from_ref(&outer), 4),
        None
    );
    assert_eq!(size(Native::Flatten, &[outer], 5), Some(5));
    let wide = Value::seq(vec![Value::seq(Vec::new()); 1024]);
    assert_eq!(size(Native::Flatten, core::slice::from_ref(&wide), 1), None);
    assert_eq!(size(Native::Flatten, &[wide], 1024), Some(1024));
    assert_eq!(size(Native::Zip, &[two.clone(), one], 2), None);
    assert_eq!(
        size(
            Native::Zip,
            &[two.clone(), Value::seq(vec![Value::Unit])],
            3
        ),
        Some(3)
    );
    assert_eq!(size(Native::Take, &[Value::Int(1), two], 1), Some(1));
    assert_eq!(size(Native::Mul, &[Value::Int(3), Value::Int(4)], 0), None);
    assert_eq!(
        size(Native::Mul, &[Value::Int(3), Value::Int(4)], 1),
        Some(1)
    );
    assert_eq!(size(Native::First, &[Value::seq(Vec::new())], 0), Some(0));
}

fn payer(allowance: u64) -> State {
    let (_, program) =
        fipe_codegen_core::codec::Unit::new("()", vec![], vec![]).unwrap();
    State::new(program, Some(allowance), crate::host::Host::unreached())
}

#[test]
fn size_payment_consumes_exact_remaining_without_a_root_fee() {
    let mut zero = payer(0);
    assert_eq!(zero.pay_native(Native::Show, &[Value::Unit]), Ok(()));
    assert_eq!(zero.charged, 0);
    let value = shared(1);
    for allowance in [0, 1, 2, 3] {
        let mut state = payer(allowance);
        let result =
            state.pay_native(Native::Show, core::slice::from_ref(&value));
        assert_eq!(
            result,
            if allowance < 2 {
                Err(Reason::Budget)
            } else {
                Ok(())
            }
        );
        assert_eq!(state.charged, allowance.min(2));
    }
    let mut last = payer(u64::MAX);
    assert_eq!(last.pay(u64::MAX - 1), Ok(()));
    assert_eq!(last.pay_native(Native::Show, &[value]), Err(Reason::Budget));
    assert_eq!(last.charged, u64::MAX);
}
