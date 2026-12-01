use super::*;
use crate::admission::{Locator, RunError, RunLimits};
use crate::mir::Length;

fn length(length: &Length, meanings: &[Type]) -> Result<Option<u64>, RunError> {
    repeat_length(length, meanings, &RunMeter::new(RunLimits::default()))
}

const INVALID: Result<Option<u64>, RunError> =
    Err(RunError::InvalidInputReference {
        at: Locator {
            body: None,
            block: None,
            node: None,
            source: None,
            member: None,
            span: crate::token::Span { start: 0, end: 0 },
        },
    });

#[test]
fn number_lengths_that_fit_are_read() {
    assert_eq!(length(&Length::Fixed(4), &[]), Ok(Some(4)));
    let meanings = [Type::Unit, Type::Number(3.into())];
    assert_eq!(length(&Length::Hidden(1), &meanings), Ok(Some(3)));
    let max = [Type::Number(u64::MAX.into())];
    assert_eq!(length(&Length::Hidden(0), &max), Ok(Some(u64::MAX)));
}

#[test]
fn unresolved_lengths_are_unknown_not_refused() {
    for meaning in [
        Type::Parameter(0),
        Type::Session(0),
        Type::Sum(alloc::vec![Type::Number(1.into())]),
    ] {
        assert_eq!(length(&Length::Hidden(0), &[meaning]), Ok(None));
    }
}

#[test]
fn wrong_kind_hidden_length_is_refused() {
    for meaning in [
        Type::Unit,
        Type::Tuple(alloc::vec![]),
        Type::Meaning {
            index: 0,
            arguments: alloc::vec![],
        },
        Type::Function {
            parameter: alloc::boxed::Box::new(Type::Unit),
            result: alloc::boxed::Box::new(Type::Unit),
        },
    ] {
        assert_eq!(length(&Length::Hidden(0), &[meaning]), INVALID);
    }
}

#[test]
fn out_of_range_hidden_length_is_refused() {
    // Past the meanings, and a Number that does not fit u64.
    assert_eq!(
        length(&Length::Hidden(1), &[Type::Number(1.into())]),
        INVALID
    );
    assert_eq!(length(&Length::Hidden(0), &[]), INVALID);
    let wide =
        crate::token::Magnitude::parse("18446744073709551616", 10).unwrap();
    assert_eq!(length(&Length::Hidden(0), &[Type::Number(wide)]), INVALID);
}
