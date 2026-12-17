use super::*;
use std::io::Cursor;

// No backing allocation proportional to the advertised input length.
struct Repeated {
    chunk: [u8; 31],
    consumed: usize,
}
impl Read for Repeated {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("an excessive header must not reach the body reader")
    }
}
impl BufRead for Repeated {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Ok(&self.chunk)
    }
    fn consume(&mut self, count: usize) {
        self.consumed += count;
    }
}
struct Tracked {
    input: Cursor<Vec<u8>>,
    body_reads: usize,
}
impl Read for Tracked {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.body_reads += 1;
        self.input.read(bytes)
    }
}
impl BufRead for Tracked {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.input.fill_buf()
    }
    fn consume(&mut self, count: usize) {
        self.input.consume(count);
    }
}
fn padded_header(total: usize) -> Vec<u8> {
    let mut bytes = b"Content-Length: 2\r\n".to_vec();
    let mut remaining = total - bytes.len() - 2;
    while remaining != 0 {
        let length = remaining.min(MAX_HEADER_LINE);
        assert!(length >= 2);
        bytes.resize(bytes.len() + length - 2, b'x');
        bytes.extend(b"\r\n");
        remaining -= length;
    }
    bytes.extend(b"\r\n{}");
    bytes
}
#[test]
fn header_byte_limits_preserve_boundaries_and_eof_policy() {
    for bytes in [
        b"Content-Length: 2\r\nX: ok\r\n\r\n{}".to_vec(),
        b"content-length: 2\nX: ok\n\n{}".to_vec(),
        padded_header(MAX_HEADER_BYTES),
    ] {
        let mut input = Cursor::new(bytes);
        assert!(matches!(
            read(&mut input).unwrap(),
            Some(Incoming::Message(_))
        ));
    }
    let mut exact = vec![b'x'; MAX_HEADER_LINE - 2];
    exact.extend(b"\r\nContent-Length: 2\r\n\r\n{}");
    assert!(matches!(
        read(&mut Cursor::new(exact)).unwrap(),
        Some(Incoming::Message(_))
    ));
    let mut over = vec![b'x'; MAX_HEADER_LINE - 1];
    over.extend(b"\r\nContent-Length: 2\r\n\r\n{}");
    for bytes in [
        over,
        padded_header(MAX_HEADER_BYTES + 1),
        b"X: \xff\r\n\r\n".to_vec(),
    ] {
        let mut input = Tracked {
            input: Cursor::new(bytes),
            body_reads: 0,
        };
        let error = read(&mut input).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(input.body_reads, 0);
        assert!(
            input.input.position() <= u64::try_from(MAX_HEADER_BYTES).unwrap()
        );
    }
    for bytes in [
        b"X: partial".as_slice(),
        b"Content-Length: 2\r\n\r\n{".as_slice(),
    ] {
        assert!(read(&mut Cursor::new(bytes)).unwrap().is_none());
    }
    let mut repeated = Repeated {
        chunk: [b'x'; 31],
        consumed: 0,
    };
    let error = read(&mut repeated).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(error.to_string(), "header line exceeds 8192 bytes");
    assert!(repeated.consumed <= MAX_HEADER_LINE);
    let mut blanks = Repeated {
        chunk: [b'\n'; 31],
        consumed: 0,
    };
    let error = read(&mut blanks).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(error.to_string(), "headers exceed 32768 bytes");
    assert_eq!(blanks.consumed, MAX_HEADER_BYTES);
}

struct Unavailable;

impl Read for Unavailable {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("first\nsecond\u{2028}third"))
    }
}

#[test]
fn message_reads_keep_the_original_io_error_and_label_its_detail_once() {
    for prefix in [
        b"".as_slice(),
        b"Content-Length: 5\r\n\r\n{",
        b"Content-Length: 16777217\r\n\r\n{",
    ] {
        let mut plain = io::BufReader::new(prefix.chain(Unavailable));
        let mut labelled = io::BufReader::new(prefix.chain(Unavailable));
        let plain = read(&mut plain).unwrap_err();
        let (entry, error) = read_with_entry(&mut labelled).unwrap_err();
        assert_eq!(plain.kind(), error.kind());
        assert_eq!(plain.to_string(), error.to_string());
        assert_eq!(error.to_string(), "first\nsecond\u{2028}third");
        assert_eq!(
            diagnostic(entry, error),
            r"error[CLI079] cli.dap.read: first\nsecond\u{2028}third"
        );
    }
}

#[test]
fn reading_with_an_entry_keeps_the_header_limits_and_short_body_rule() {
    let mut line = vec![b'x'; MAX_HEADER_LINE - 1];
    line.extend(b"\nContent-Length: 2\n\n{}");
    for bytes in [line, padded_header(MAX_HEADER_BYTES)] {
        assert_eq!(
            read_with_entry(&mut Cursor::new(bytes)).unwrap(),
            Some(Incoming::Message(json!({})))
        );
    }
    for (bytes, id) in [
        (vec![b'x'; MAX_HEADER_LINE + 1], "CLI081"),
        (padded_header(MAX_HEADER_BYTES + 1), "CLI082"),
        (b"X: \xff\r\n\r\n".to_vec(), "CLI083"),
    ] {
        let (entry, error) =
            read_with_entry(&mut Cursor::new(&bytes)).unwrap_err();
        assert_eq!(entry.id, id);
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error.to_string(),
            read(&mut Cursor::new(&bytes)).unwrap_err().to_string()
        );
    }
    assert!(read_with_entry(&mut &b"Content-Length: 5\n\n{}"[..])
        .unwrap()
        .is_none());
}
