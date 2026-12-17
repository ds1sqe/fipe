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
            frame(&mut input).unwrap(),
            Some(Frame::Message(_))
        ));
    }
    let mut exact = vec![b'x'; MAX_HEADER_LINE - 2];
    exact.extend(b"\r\nContent-Length: 2\r\n\r\n{}");
    assert!(matches!(
        frame(&mut Cursor::new(exact)).unwrap(),
        Some(Frame::Message(_))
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
        let error = frame(&mut input).unwrap_err();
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
        assert!(frame(&mut Cursor::new(bytes)).unwrap().is_none());
    }
    let mut repeated = Repeated {
        chunk: [b'x'; 31],
        consumed: 0,
    };
    let error = frame(&mut repeated).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(error.to_string(), "header line exceeds 8192 bytes");
    assert!(repeated.consumed <= MAX_HEADER_LINE);
}

#[test]
fn transport_labels_distinguish_missing_lengths_and_the_last_supplied_length() {
    for (bytes, entry) in [
        (&b"X: x\n\n"[..], &cli::LSP_MISSING_LENGTH),
        (
            &b"Content-Length: 1\nContent-Length: no\n\n"[..],
            &cli::LSP_LENGTH,
        ),
        (&b"X: \xff\n\n"[..], &cli::LSP_HEADER_TEXT),
    ] {
        let (found, error) =
            frame_with_entry(&mut Cursor::new(bytes)).unwrap_err();
        assert_eq!(found, entry);
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
    let mut input = &b"Content-Length: no\ncontent-length: 2\n\n{}"[..];
    assert_eq!(
        frame_with_entry(&mut input).unwrap(),
        Some(Frame::Message(serde_json::json!({})))
    );
}

const DETAIL: &str = "reader or writer\n雪\u{2028}line\u{2029}\tend";
fn stopped() -> io::Error {
    io::Error::other(io::Error::new(io::ErrorKind::InvalidData, DETAIL))
}

struct Closed;
impl Read for Closed {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(stopped())
    }
}
impl BufRead for Closed {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Err(stopped())
    }
    fn consume(&mut self, _: usize) {}
}
impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(stopped())
    }
    fn flush(&mut self) -> io::Result<()> {
        Err(stopped())
    }
}

fn check_source(error: &io::Error) {
    assert_eq!(error.kind(), io::ErrorKind::Other);
    let source = error
        .get_ref()
        .unwrap()
        .downcast_ref::<io::Error>()
        .unwrap();
    assert_eq!(source.kind(), io::ErrorKind::InvalidData);
    assert_eq!(source.to_string(), DETAIL);
}

#[test]
fn stream_errors_keep_the_original_detail_and_source() {
    use crate::{serve, serve_with_entry, Options};
    let options = Options::default();
    for first in [
        &b"Content-Len"[..],
        &b"Content-Length: 3\n\n{"[..],
        &b"Content-Length: 67108865\n\n{"[..],
    ] {
        let input = || first.chain(Closed);
        let (entry, error) =
            serve_with_entry(&mut input(), &mut Vec::new(), &options)
                .unwrap_err();
        assert_eq!(entry, &cli::LSP_READ);
        check_source(&error);
        check_source(
            &serve(&mut input(), &mut Vec::new(), &options).unwrap_err(),
        );
    }
    let input = || &b"Content-Length: 2\n\n{}"[..];
    let (entry, error) =
        serve_with_entry(&mut input(), &mut Closed, &options).unwrap_err();
    assert_eq!(entry, &cli::LSP_WRITE);
    check_source(&error);
    check_source(&serve(&mut input(), &mut Closed, &options).unwrap_err());
    assert_eq!(
        crate::labelled(entry, error),
        r"error[CLI123] cli.lsp.write: reader or writer\n雪\u{2028}line\u{2029}\tend"
    );
}
