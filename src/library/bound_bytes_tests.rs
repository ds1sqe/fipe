use super::{source_bytes, Error};
#[test]
fn text_and_row_growth_refuse_overflow_before_allocation() {
    assert_eq!(source_bytes(usize::MAX, 1, 0), Err(Error::SourceByteLimit));
    assert_eq!(source_bytes(0, usize::MAX, 1), Err(Error::SourceByteLimit));
    assert_eq!(source_bytes(usize::MAX - 2, 1, 1), Ok(usize::MAX));
}
