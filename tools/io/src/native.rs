//! Byte mechanics over already admitted native ranges. These helpers do not
//! grant authority, reserve budgets, drive pending work or imply durability.
use crate::{WriteCountError, WriteProgress};
use std::{
    fs::File,
    io::{self, Write},
    path::Path,
};

/// A single write attempt's refusal, before source-level error conversion.
#[derive(Debug)]
pub enum WriteError {
    /// No bytes of the nonempty suffix were accepted.
    NoProgress,
    /// A provider returned a count beyond its offered suffix.
    /// Its possible physical effects must be handled conservatively by the owner.
    Protocol,
    /// The original native error, with its payload and full diagnostic intact.
    Native(io::Error),
}

/// Make one write attempt over the cursor's already admitted suffix.
///
/// Empty completion makes no native call. Every other call makes exactly one
/// attempt, including `Interrupted` and `WouldBlock`. Errors never advance the
/// cursor; the caller owns all admission and continuation checkpoints.
pub fn write_once(
    writer: &mut dyn Write,
    progress: &mut WriteProgress<'_>,
) -> Result<usize, WriteError> {
    if progress.remaining().is_empty() {
        return Ok(0);
    }
    let count = writer
        .write(progress.remaining())
        .map_err(WriteError::Native)?;
    progress.advance(count).map_err(|error| match error {
        WriteCountError::NoProgress => WriteError::NoProgress,
        WriteCountError::Protocol => WriteError::Protocol,
    })?;
    Ok(count)
}

/// Complete legacy output over an already admitted range, retrying Interrupted.
///
/// Accepted prefixes are never replayed. Other errors stop immediately and
/// retain their original native payload. This unbounded legacy retry loop is
/// not an aggregate for a new bounded source operation. It never flushes.
pub fn legacy_write_all(
    writer: &mut dyn Write,
    bytes: &[u8],
) -> io::Result<()> {
    let mut progress = WriteProgress::new(bytes);
    while !progress.remaining().is_empty() {
        match write_once(writer, &mut progress) {
            Ok(_) => {}
            Err(WriteError::Native(error))
                if error.kind() == io::ErrorKind::Interrupted => {}
            Err(WriteError::Native(error)) => return Err(error),
            Err(WriteError::NoProgress) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write whole buffer",
                ))
            }
            Err(WriteError::Protocol) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "write count exceeds offered range",
                ))
            }
        }
    }
    Ok(())
}

/// Create or truncate a legacy object destination and complete its bytes.
///
/// The caller has already admitted the path and native range. Like
/// `std::fs::write`, this does not flush, sync, atomically replace or remove
/// the destination; native open/write errors are returned unchanged.
pub fn legacy_write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    complete_file(&mut File::create(path)?, bytes)
}

// Keep the file-completion flush contract observable: File::flush is a no-op.
fn complete_file(writer: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    legacy_write_all(writer, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    #[test]
    fn object_completion_never_flushes_even_for_empty_bytes() {
        struct Destination {
            bytes: Vec<u8>,
            flushes: usize,
        }
        impl Write for Destination {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                self.flushes += 1;
                Err(io::Error::other("object flush must not run"))
            }
        }
        let mut destination = Destination {
            bytes: Vec::new(),
            flushes: 0,
        };
        complete_file(&mut destination, b"ABCD").unwrap();
        complete_file(&mut destination, b"").unwrap();
        assert_eq!(destination.bytes, b"ABCD");
        assert_eq!(destination.flushes, 0);
    }
}
