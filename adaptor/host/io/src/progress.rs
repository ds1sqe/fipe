/// A checked accepted prefix of one already admitted byte range.
///
/// This cursor borrows the original storage. Admission, authority, accounting
/// and cancellation checkpoints belong to the caller, before each attempt.
#[derive(Debug)]
pub struct WriteProgress<'a> {
    bytes: &'a [u8],
    accepted: usize,
}

/// A count that cannot advance a nonempty offered suffix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteCountError {
    /// The endpoint accepted no bytes of a nonempty suffix.
    NoProgress,
    /// The endpoint reported more bytes than were offered.
    Protocol,
}

impl<'a> WriteProgress<'a> {
    /// Borrow an already admitted native range without copying it.
    #[must_use]
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, accepted: 0 }
    }

    /// The known accepted prefix length, never exceeding the original range.
    #[must_use]
    pub const fn accepted(&self) -> usize {
        self.accepted
    }

    /// The only suffix that the next independently admitted attempt may offer.
    #[must_use]
    pub fn remaining(&self) -> &'a [u8] {
        &self.bytes[self.accepted..]
    }

    /// Accept the endpoint's count only if it fits the offered suffix.
    ///
    /// Invalid counts leave the cursor unchanged. A zero count is allowed only
    /// for an already empty range; no physical effect is implied by that case.
    pub const fn advance(
        &mut self,
        count: usize,
    ) -> Result<(), WriteCountError> {
        let remaining = self.bytes.len() - self.accepted;
        if count > remaining {
            return Err(WriteCountError::Protocol);
        }
        if count == 0 && remaining != 0 {
            return Err(WriteCountError::NoProgress);
        }
        self.accepted += count;
        Ok(())
    }
}
