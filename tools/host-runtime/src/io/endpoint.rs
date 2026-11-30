//! One shared io entry: a Reader and a Writer over one native Owner.
use super::{Budget, Caller, IoError, Kind, Progress, Read};
use crate::buffer::{Charge, Dimension};
use crate::native_io::Right;
use crate::work::{Host, Refusal};
use crate::Owner;
use fipe::value::{resource::ResourceType, Value};
use fipe_io::{
    native::{write_once, WriteError},
    WriteProgress,
};
use std::{
    io::{self, Read as _, Write as _},
    rc::Rc,
};

/// One io entry over an [`Owner`], with a Reader and a Writer alias.
///
/// The Reader reads; the Writer writes and flushes. Both share the Owner's
/// grants, busy, close and retirement state, and every attempt is charged
/// to the caller's Budget. There is no io close: the application closes
/// through the Owner.
pub struct Endpoint {
    owner: Owner,
}

/// Why an inline use stopped: io data for the script, or an engine refusal
/// raised before any charge or native call.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Io(IoError),
    Refused(Refusal),
}

/// Io data of `kind` with no progress.
pub fn stop(kind: Kind) -> Failure {
    Failure::Io(IoError::new(kind, Progress::None, &format!("{kind:?}")))
}

fn native(error: &io::Error, progress: Progress) -> Failure {
    let kind = match error.kind() {
        io::ErrorKind::WouldBlock => Kind::WouldBlock,
        io::ErrorKind::Interrupted => Kind::Interrupted,
        _ => Kind::Native,
    };
    Failure::Io(IoError::new(kind, progress, &error.to_string()))
}

impl From<crate::Refusal> for Failure {
    // `bind` and `begin_use` raise only the first eight; the rest keep their
    // nearest engine name.
    fn from(refusal: crate::Refusal) -> Self {
        use crate::Refusal as Native;
        match refusal {
            Native::Grant => stop(Kind::Denied),
            Native::Closed | Native::Session => stop(Kind::Closed),
            Native::Busy => stop(Kind::Busy),
            Native::Issuer => Self::Refused(Refusal::Issuer),
            Native::Type => Self::Refused(Refusal::Type),
            Native::Key | Native::Slot => Self::Refused(Refusal::Key),
            Native::Generation => Self::Refused(Refusal::Stale),
            Native::Path => Self::Refused(Refusal::Name),
            Native::Exhausted => Self::Refused(Refusal::Exhausted),
            Native::Association => Self::Refused(Refusal::Association),
            Native::Worker => Self::Refused(Refusal::Setup),
            Native::Source => Self::Refused(Refusal::Source),
            Native::Profile => Self::Refused(Refusal::Profile),
        }
    }
}

/// Reserve one attempt before its native call. A spent dimension is io
/// `Limit` data and a closed caller io `Closed`; identity is a refusal.
fn reserve(
    budget: &Budget,
    host: &Host,
    active: &Rc<Caller>,
    amounts: &[(Dimension, u64)],
) -> Result<Charge, Failure> {
    budget
        .reserve(host, active, amounts)
        .map_err(|refusal| match refusal {
            Refusal::Budget(dimension) => stop(Kind::Limit(dimension)),
            Refusal::Closed => stop(Kind::Closed),
            other => Failure::Refused(other),
        })
}

impl Endpoint {
    #[must_use]
    pub const fn new(owner: Owner) -> Self {
        Self { owner }
    }
    /// The Owner, for the application's grants and close.
    pub const fn owner_mut(&mut self) -> &mut Owner {
        &mut self.owner
    }
    /// Whether this entry issued `alias`.
    pub(crate) fn issued(&self, alias: &Value) -> bool {
        self.owner.issued(alias)
    }
    /// Bind the Reader or Writer witness and issue its alias.
    pub(crate) fn bind(
        &mut self,
        right: Right,
        witness: &ResourceType,
    ) -> Result<Value, Failure> {
        Ok(self.owner.bind(right, witness)?)
    }

    /// One read attempt of at most `max` bytes: zero bytes is `Eof`, and a
    /// native error, `WouldBlock` and `Interrupted` included, is returned
    /// as it is, without a retry.
    pub(crate) fn read(
        &self,
        alias: &Value,
        max: usize,
        budget: &Budget,
        host: &Host,
        active: &Rc<Caller>,
    ) -> Result<Read, Failure> {
        let mut using = self.owner.begin_use(alias, Right::Read)?;
        let bound = u64::try_from(max)
            .ok()
            .filter(|&bound| bound != 0)
            .ok_or_else(|| stop(Kind::InvalidRange))?;
        let mut charge = reserve(
            budget,
            host,
            active,
            &[(Dimension::Requests, 1), (Dimension::InputBytes, bound)],
        )?;
        // Allocated only once the input bound is admitted.
        let mut buffer = vec![0; max];
        let result = using.stream().read(&mut buffer);
        charge.commit(Dimension::Requests, 1);
        match result {
            Ok(0) => Ok(Read::Eof),
            Ok(count) => {
                charge.commit(Dimension::InputBytes, count as u64);
                buffer.truncate(count);
                Ok(Read::Data(buffer))
            }
            Err(error) => Err(native(&error, Progress::None)),
        }
    }

    /// One write attempt of the cursor's remaining bytes, advancing it by
    /// the accepted count. An empty remainder makes no call and no charge.
    pub(crate) fn write(
        &self,
        alias: &Value,
        progress: &mut WriteProgress<'_>,
        budget: &Budget,
        host: &Host,
        active: &Rc<Caller>,
    ) -> Result<usize, Failure> {
        let mut using = self.owner.begin_use(alias, Right::Write)?;
        let offered = progress.remaining().len() as u64;
        if offered == 0 {
            return Ok(0);
        }
        let mut charge = reserve(
            budget,
            host,
            active,
            &[
                (Dimension::Requests, 1),
                (Dimension::OutputBytes, offered),
                (Dimension::NativeWrittenBytes, offered),
            ],
        )?;
        let result = write_once(using.stream(), progress);
        charge.commit(Dimension::Requests, 1);
        let prefix = |uncertain: bool| match progress.accepted() {
            0 if !uncertain => Progress::None,
            accepted => Progress::WritePrefix {
                accepted,
                uncertain,
            },
        };
        match result {
            Ok(count) => {
                charge.commit(Dimension::OutputBytes, count as u64);
                charge.commit(Dimension::NativeWrittenBytes, count as u64);
                Ok(count)
            }
            Err(WriteError::NoProgress) => Err(Failure::Io(IoError::new(
                Kind::NoProgress,
                prefix(false),
                "the writer accepted no bytes",
            ))),
            Err(WriteError::Protocol) => {
                // The effect is unknown: commit the offered bound physically.
                charge.commit(Dimension::NativeWrittenBytes, offered);
                Err(Failure::Io(IoError::new(
                    Kind::Protocol,
                    prefix(true),
                    "the writer reported more bytes than offered",
                )))
            }
            Err(WriteError::Native(error)) => {
                Err(native(&error, prefix(false)))
            }
        }
    }

    /// One flush attempt, charged as a request even with nothing pending.
    pub(crate) fn flush(
        &self,
        alias: &Value,
        budget: &Budget,
        host: &Host,
        active: &Rc<Caller>,
    ) -> Result<(), Failure> {
        let mut using = self.owner.begin_use(alias, Right::Write)?;
        let mut charge =
            reserve(budget, host, active, &[(Dimension::Requests, 1)])?;
        let result = using.stream().flush();
        charge.commit(Dimension::Requests, 1);
        result.map_err(|error| native(&error, Progress::None))
    }
}

#[cfg(test)]
mod tests;
