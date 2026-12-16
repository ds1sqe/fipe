use super::{InputError, Limits};

#[test]
fn a_byte_total_must_fit_even_without_optional_limits() {
    let limits = Limits::default();
    assert_eq!(limits.add_source(1, usize::MAX - 1, 1), Ok(usize::MAX));
    let error = limits.add_source(2, usize::MAX, 1).unwrap_err();
    assert_eq!(error, InputError::TotalLimit);
    assert_eq!(error.entry().id, "ANA003");

    let limited = Limits {
        max_source_bytes: Some(0),
        ..limits
    };
    assert_eq!(
        limited.add_source(2, usize::MAX, 1),
        Err(InputError::SourceLimit { source: 2 })
    );
}
