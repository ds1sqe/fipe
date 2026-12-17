//! The base protocol: messages framed by a `Content-Length` header over
//! a byte stream, one JSON value each.
#![deny(clippy::wildcard_enum_match_arm)]

use std::io::{self, BufRead, Read, Write};

use fipe_base::error::{cli, Entry};
use serde_json::Value;

/// The longest body a message may have. A longer one is read and
/// dropped, never held, so a peer cannot make the server allocate it.
pub const MAX_LENGTH: usize = 64 << 20;

/// Header-line bytes, including LF or CRLF.
pub const MAX_HEADER_LINE: usize = 8192;
/// All header bytes, including separators and inter-frame blank lines.
pub const MAX_HEADER_BYTES: usize = 32768;

const fn read_error(error: io::Error) -> (&'static Entry, io::Error) {
    (&cli::LSP_READ, error)
}

fn header_line(
    input: &mut impl BufRead,
    used: &mut usize,
) -> Result<Option<String>, (&'static Entry, io::Error)> {
    let mut line = Vec::new();
    loop {
        let available = input.fill_buf().map_err(read_error)?;
        if available.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            break;
        }
        let count = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |at| at + 1);
        if count > MAX_HEADER_LINE - line.len() {
            return Err((
                &cli::LSP_HEADER_LINE,
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "header line exceeds 8192 bytes",
                ),
            ));
        }
        if count > MAX_HEADER_BYTES - *used {
            return Err((
                &cli::LSP_HEADERS,
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "headers exceed 32768 bytes",
                ),
            ));
        }
        let complete = available[count - 1] == b'\n';
        line.extend_from_slice(&available[..count]);
        *used += count;
        input.consume(count);
        if complete {
            break;
        }
    }
    String::from_utf8(line).map(Some).map_err(|error| {
        (
            &cli::LSP_HEADER_TEXT,
            io::Error::new(io::ErrorKind::InvalidData, error),
        )
    })
}

/// What one frame held: a JSON value, or why it is not one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    Message(Value),
    /// A body longer than [`MAX_LENGTH`], dropped unread.
    TooLong(usize),
    /// A body that is not JSON, with the parser's reason.
    Unparsable(String),
}

/// Read one frame. Return `None` at the end of the stream, including
/// when the stream ends inside a body. The last `Content-Length` wins.
///
/// ```
/// use fipe_lsp::transport::frame;
/// let mut missing = &b"X: 1\r\n\r\n"[..];
/// assert_eq!(frame(&mut missing).unwrap_err().to_string(), "no Content-Length");
/// let mut empty = &b"Content-Length: 2\r\nContent-Length:\r\n\r\n"[..];
/// let error = frame(&mut empty).unwrap_err();
/// assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
/// assert_eq!(error.to_string(), "invalid Content-Length");
/// ```
///
/// # Errors
/// Reading fails, a header exceeds its byte limit or contains non-UTF-8
/// text, or the final `Content-Length` is missing or unreadable.
pub fn frame(input: &mut impl BufRead) -> io::Result<Option<Frame>> {
    frame_with_entry(input).map_err(|(_, error)| error)
}

pub(crate) fn frame_with_entry(
    input: &mut impl BufRead,
) -> Result<Option<Frame>, (&'static Entry, io::Error)> {
    let mut length = None;
    let mut used = 0;
    loop {
        let Some(line) = header_line(input, &mut used)? else {
            return Ok(None);
        };
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse::<u64>());
            }
        }
    }
    let length = match length {
        Some(Ok(length)) => length,
        Some(Err(_)) => {
            return Err((
                &cli::LSP_LENGTH,
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid Content-Length",
                ),
            ))
        }
        None => {
            return Err((
                &cli::LSP_MISSING_LENGTH,
                io::Error::new(io::ErrorKind::InvalidData, "no Content-Length"),
            ))
        }
    };
    let fits = usize::try_from(length).ok().filter(|n| *n <= MAX_LENGTH);
    let Some(fits) = fits else {
        let dropped = io::copy(&mut input.take(length), &mut io::sink())
            .map_err(read_error)?;
        if dropped < length {
            return Ok(None);
        }
        return Ok(Some(Frame::TooLong(
            usize::try_from(length).unwrap_or(usize::MAX),
        )));
    };
    let mut body = vec![0; fits];
    match input.read_exact(&mut body) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            return Ok(None);
        }
        Err(error) => return Err(read_error(error)),
    }
    Ok(Some(match serde_json::from_slice(&body) {
        Ok(value) => Frame::Message(value),
        Err(error) => Frame::Unparsable(error.to_string()),
    }))
}

/// Read one JSON message. Return `None` when the stream ends before
/// a complete message arrives.
///
/// ```
/// use fipe_lsp::transport::read;
/// let mut input = &b"Content-Length: 2\n\n42Content-Length: none\n\n"[..];
/// assert_eq!(read(&mut input).unwrap().unwrap(), 42);
/// assert_eq!(read(&mut input).unwrap_err().to_string(), "invalid Content-Length");
/// ```
///
/// # Errors
/// Returns the errors from [`frame`], including a missing or unreadable
/// final `Content-Length`. Also reports a body that exceeds [`MAX_LENGTH`]
/// or cannot be read as JSON.
pub fn read(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    match frame(input)? {
        None => Ok(None),
        Some(Frame::Message(value)) => Ok(Some(value)),
        Some(Frame::TooLong(length)) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a body of {length} bytes is too long"),
        )),
        Some(Frame::Unparsable(reason)) => {
            Err(io::Error::new(io::ErrorKind::InvalidData, reason))
        }
    }
}

/// Write one message and flush it.
///
/// # Errors
/// A write failure.
pub fn write(output: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    write!(output, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    output.flush()
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod header_tests;
