//! Byte mechanics over already admitted native ranges. These helpers do not
//! grant authority, reserve budgets, drive pending work or imply durability.
use crate::{WriteCountError, WriteProgress};
use std::io::{self, Write};

/// A single write attempt's refusal, before source-level error conversion.
#[derive(Debug)]
pub enum WriteError {
    /// No bytes of the nonempty suffix were accepted.
    /// This is a distinct attempt outcome, not std's `write_all` error.
    NoProgress,
    /// The endpoint reported a count larger than the offered suffix.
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
