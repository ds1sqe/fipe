use super::*;
use std::io::Cursor;

struct HeaderOnly {
    header: Cursor<[u8; 8]>,
    body_reads: usize,
}
impl Read for HeaderOnly {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.header.position() == 8 {
            self.body_reads += 1;
            panic!("excessive length reached body reader");
        }
        self.header.read(bytes)
    }
}
fn framed(payload: &[u8]) -> Vec<u8> {
    let mut bytes =
        u64::try_from(payload.len()).unwrap().to_le_bytes().to_vec();
    bytes.extend(payload);
    bytes
}
#[test]
fn native_reply_reader_bounds_lengths_before_body_and_preserves_valid_errors() {
    for reply in [Ok(Value::Int(7)), Err("denied".into())] {
        let bytes = codec::encode_reply(&reply).unwrap();
        assert_eq!(
            read_reply(&mut Cursor::new(framed(&bytes))).unwrap(),
            reply
        );
    }
    for length in 0..8 {
        let error = read_reply(&mut Cursor::new(vec![0; length])).unwrap_err();
        assert!(
            matches!(error, Error::Io(error) if error.kind() == io::ErrorKind::UnexpectedEof)
        );
    }
    let mut short = 24_u64.to_le_bytes().to_vec();
    short.extend([0; 8]);
    assert!(matches!(read_reply(&mut Cursor::new(short)),
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof));
    for length in [codec::MAX_REPLY_BYTES + 1, u64::MAX] {
        let mut input = HeaderOnly {
            header: Cursor::new(length.to_le_bytes()),
            body_reads: 0,
        };
        assert!(matches!(read_reply(&mut input),
                Err(Error::Codec(codec::Error::TooLong(actual))) if actual == length));
        assert_eq!(input.body_reads, 0);
    }
    assert!(matches!(
        read_reply(&mut Cursor::new(framed(&99_u64.to_le_bytes()))),
        Err(Error::Codec(codec::Error::Tag(99)))
    ));
    let invalid_utf8: Vec<_> = [1_u64, 1]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .chain([255])
        .collect();
    assert!(matches!(
        read_reply(&mut Cursor::new(framed(&invalid_utf8))),
        Err(Error::Codec(codec::Error::Malformed))
    ));
    // Real production limit, not a small test-only substitute. Chain avoids
    // allocating another framing copy of the 64 MiB payload.
    let length = usize::try_from(codec::MAX_REPLY_BYTES).unwrap() - 24;
    let value = Value::Text(std::rc::Rc::new("x".repeat(length)));
    let payload = codec::encode_reply(&Ok(value.clone())).unwrap();
    assert_eq!(
        u64::try_from(payload.len()).unwrap(),
        codec::MAX_REPLY_BYTES
    );
    let mut input = Cursor::new(codec::MAX_REPLY_BYTES.to_le_bytes())
        .chain(Cursor::new(payload.as_slice()));
    assert_eq!(read_reply(&mut input).unwrap(), Ok(value));
}

#[test]
fn the_first_pipe_reason_survives_another_call_and_send() {
    let mut host = Host::unreached();
    let request = Request::Call {
        declaration: 0,
        arguments: vec![codec::function()],
        environment: vec![],
    };
    let tables = Tables::default();
    let call = |host: &mut Host| {
        host.call(&request, (0, &hir::Type::Unit, &[]), &[], &tables)
            .unwrap_err()
    };
    let first = call(&mut host);
    assert!(matches!(*first, Error::Codec(codec::Error::Opaque)));
    assert_eq!(first.entry(), &nat::OPAQUE);
    assert_eq!(first.kind(), fipe_base::error::Kind::Refused);
    let later = call(&mut host);
    assert!(matches!(*later, Error::Absent));
    assert_eq!(later.entry(), &nat::DEFECT);
    let done = Frame::Done {
        result: Ok(Value::Unit),
        lines: vec![],
        charged: 0,
    };
    assert!(matches!(host.send(&done), Err(Error::Absent)));
    let Host::Pipe {
        failed: Some(kept), ..
    } = host
    else {
        panic!("expected a recorded pipe error")
    };
    assert!(Rc::ptr_eq(&first, &kept));
}

#[test]
fn read_and_write_details_stay_on_one_diagnostic_line() {
    let detail = "a é\tb\nsecond line";
    let error = Error::Io(io::Error::other(detail));
    assert_eq!(
        error.diagnostic().to_string(),
        "error[NAT015] native.pipe-io: the host pipe failed: a é\\tb\\nsecond line"
    );
    let Error::Io(kept) = error else {
        unreachable!()
    };
    assert_eq!(kept.to_string(), detail);
    let mut host = Host::Pipe {
        requests: File::open("/dev/null").unwrap(),
        replies: File::open("/dev/null").unwrap(),
        failed: None,
    };
    let done = Frame::Done {
        result: Ok(Value::Int(7)),
        lines: vec![],
        charged: 0,
    };
    let error = host.send(&done).unwrap_err();
    assert!(matches!(error, Error::Io(_)));
    assert_eq!(error.entry(), &nat::PIPE_IO);
}
