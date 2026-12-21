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

#[test]
fn a_write_grows_the_vector_to_the_bytes_it_needs() {
    // `reserve` would round five bytes up to the smallest block of eight;
    // `reserve_exact` asks for what is needed. The standard library only
    // promises "at least", so this reads the capacity it reports today.
    let mut sink = Sink {
        out: Vec::new(),
        limit: 8,
    };
    sink.put(&[7; 5]).unwrap();
    assert_eq!(sink.out.capacity(), 5);
    sink.put(&[7; 3]).unwrap();
    assert_eq!(sink.out.capacity(), 8);
}

#[test]
fn a_record_sink_may_grow_only_to_what_is_left() {
    let mut sink = Sink {
        out: Vec::new(),
        limit: 10,
    };
    sink.put(&[1; 3]).unwrap();
    let mut record = sink.record();
    assert_eq!(record.limit, 7);
    assert_eq!(record.put(&[2; 8]), Err(WriteError::Limit));
    assert_eq!(record.out.capacity(), 0);
    record.put(&[2; 7]).unwrap();
    assert_eq!(record.out.len(), 7);
}
