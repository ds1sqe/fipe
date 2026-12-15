use super::*;
use crate::{check::Evaluated, value::Reason};

#[test]
fn compile_diagnostic_keeps_the_source_and_what_was_evaluated() {
    let origin = Origin::File("math".into());
    let span = Span { start: 8, end: 13 };
    let error = Error::Compile {
        origin: origin.clone(),
        span,
        what: Evaluated::Demand,
        reason: Reason::DivideByZero,
    };
    assert_eq!(
        error.diagnostic(),
        (
            origin,
            span,
            "error[CHK002] check.divide-by-zero: the value demanded at compile time Faults: division by zero".into()
        )
    );
}
