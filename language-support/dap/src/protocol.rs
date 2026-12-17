//! The wire: Debug Adapter Protocol messages, each a JSON body after a
//! `Content-Length` header, and the few message shapes the adapter
//! sends.
#![deny(clippy::wildcard_enum_match_arm)]
use fipe_base::error::{cli, Entry};
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};

/// Label one detail in a response or event.
pub(crate) fn diagnostic(
    entry: &Entry,
    detail: impl std::fmt::Display,
) -> String {
    let detail = detail.to_string();
    format!(
        "{}: {}",
        entry.label(),
        fipe_semantic::decl::visible(&detail)
    )
}

/// The longest body the adapter reads; a longer one is discarded
/// unread and reported, never allocated.
pub const MAX_LENGTH: usize = 16 << 20;

/// Header-line bytes, including LF or CRLF.
pub const MAX_HEADER_LINE: usize = 8192;
/// All header bytes, including separators and inter-frame blank lines.
pub const MAX_HEADER_BYTES: usize = 32768;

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
                &cli::DAP_HEADER_LINE,
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "header line exceeds 8192 bytes",
                ),
            ));
        }
        if count > MAX_HEADER_BYTES - *used {
            return Err((
                &cli::DAP_HEADERS,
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
            &cli::DAP_HEADER_TEXT,
            io::Error::new(io::ErrorKind::InvalidData, error),
        )
    })
}

/// What one framed message on the input is.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    /// A body that parses as JSON.
    Message(Value),
    /// A frame the adapter cannot read: why, in words. The input goes on
    /// at the next frame.
    Malformed(String),
}

/// Read one message: `None` at the end of the input.
///
/// A header without a usable `Content-Length`, a body longer than
/// [`MAX_LENGTH`] or one that is not JSON is [`Incoming::Malformed`],
/// and the next read starts at the following frame.
///
/// # Errors
/// A failed read or a header exceeding [`MAX_HEADER_LINE`] or
/// [`MAX_HEADER_BYTES`]. Over-limit headers are fatal, not recoverable messages.
pub fn read(input: &mut impl BufRead) -> io::Result<Option<Incoming>> {
    read_message(input, |_, reason| Incoming::Malformed(reason))
        .map_err(|(_, error)| error)
}

/// Read as [`read`] does, labelling a recoverable message for the client.
/// A read that ends the session retains the original I/O error.
///
/// ```
/// use fipe_dap::protocol::{read_with_entry, Incoming};
/// let mut input = &b"Content-Length: 1\r\n\r\n{"[..];
/// let Some(Incoming::Malformed(message)) = read_with_entry(&mut input).unwrap()
///     else { panic!() };
/// assert!(message.starts_with("error[CLI087] cli.dap.json:"));
/// let mut long = &b"x".repeat(8193)[..];
/// let (entry, error) = read_with_entry(&mut long).unwrap_err();
/// assert_eq!(entry.id, "CLI081");
/// assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
/// ```
///
/// # Errors
/// The catalogue entry and I/O error for an unreadable stream or header.
pub fn read_with_entry(
    input: &mut impl BufRead,
) -> Result<Option<Incoming>, (&'static Entry, io::Error)> {
    read_message(input, |entry, reason| {
        Incoming::Malformed(diagnostic(entry, reason))
    })
}

const fn read_error(error: io::Error) -> (&'static Entry, io::Error) {
    (&cli::DAP_READ, error)
}

fn read_message(
    input: &mut impl BufRead,
    malformed: fn(&Entry, String) -> Incoming,
) -> Result<Option<Incoming>, (&'static Entry, io::Error)> {
    let mut length = None;
    let mut header = false;
    let mut used = 0;
    loop {
        let Some(line) = header_line(input, &mut used)? else {
            return Ok(None);
        };
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if header {
                break;
            }
            // Blank lines between frames are not a header.
            continue;
        }
        header = true;
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse::<usize>());
            }
        }
    }
    let length = match length {
        Some(Ok(length)) => length,
        Some(Err(_)) => {
            return Ok(Some(malformed(
                &cli::DAP_LENGTH,
                String::from("the Content-Length header is not a number"),
            )))
        }
        None => {
            return Ok(Some(malformed(
                &cli::DAP_MISSING_LENGTH,
                String::from("a message without a Content-Length header"),
            )))
        }
    };
    if length > MAX_LENGTH {
        let wanted = u64::try_from(length).unwrap_or(u64::MAX);
        io::copy(&mut input.by_ref().take(wanted), &mut io::sink())
            .map_err(read_error)?;
        return Ok(Some(malformed(
            &cli::DAP_BODY_SIZE,
            format!(
                "a message of {length} bytes is longer than the {MAX_LENGTH} \
             the adapter reads"
            ),
        )));
    }
    let mut body = vec![0; length];
    match input.read_exact(&mut body) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            return Ok(None)
        }
        Err(error) => return Err(read_error(error)),
    }
    Ok(Some(serde_json::from_slice(&body).map_or_else(
        |error| {
            malformed(&cli::DAP_JSON, format!("the body is not JSON: {error}"))
        },
        Incoming::Message,
    )))
}

/// Write one message with its header.
///
/// # Errors
/// A failed write.
pub fn write(output: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    write!(output, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    output.flush()
}

/// The messages the adapter sends, numbered in order.
#[derive(Debug, Default)]
pub struct Outgoing {
    seq: u64,
    /// Every message made so far and not yet taken.
    pub messages: Vec<Value>,
}

impl Outgoing {
    const fn next(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// A response to `request`, with a body on success or a message on
    /// failure.
    pub fn respond(&mut self, request: &Value, result: Result<Value, String>) {
        let seq = self.next();
        let mut response = json!({
            "seq": seq,
            "type": "response",
            "request_seq": request["seq"].as_u64().unwrap_or(0),
            "command": request["command"].as_str().unwrap_or_default(),
            "success": result.is_ok(),
        });
        match result {
            Ok(body) if !body.is_null() => response["body"] = body,
            Ok(_) => {}
            Err(message) => response["message"] = Value::String(message),
        }
        self.messages.push(response);
    }

    /// An event with its body.
    pub fn event(&mut self, event: &str, body: Value) {
        let seq = self.next();
        let mut message =
            json!({ "seq": seq, "type": "event", "event": event });
        if !body.is_null() {
            message["body"] = body;
        }
        self.messages.push(message);
    }

    /// Take the messages made so far.
    pub fn take(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.messages)
    }
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod header_tests;
