use super::*;

#[test]
fn a_write_past_the_limit_allocates_nothing() {
    let mut sink = Sink {
        out: Vec::new(),
        limit: 8,
    };
    // The charge comes first, so the refused bytes never reach the vector.
    assert_eq!(sink.put(&[7; 9]), Err(WriteError::Limit));
    assert_eq!((sink.out.len(), sink.out.capacity()), (0, 0));
    sink.put(&[7; 8]).unwrap();
    let capacity = sink.out.capacity();
    assert_eq!(sink.put(&[7]), Err(WriteError::Limit));
    assert_eq!((sink.out.len(), sink.out.capacity()), (8, capacity));
}
