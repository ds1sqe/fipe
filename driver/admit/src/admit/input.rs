//! Delayed host input: what a run's input spot takes, described before the
//! caller reads anything, and the refusal of a combined read-and-run entry.
mod catalogue;

use super::{Executable, RunError, RunLimits};
use crate::meter::RunMeter;
use crate::{hir, value::Prelude};
use alloc::rc::Rc;

/// Bounded read-only metadata of the one input spot a run's last line
/// takes. It names no type indexes, so it grants nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum InputDescriptor {
    /// A `String` spot: the input is text.
    Text,
    /// A `Vec<U8>` spot: the input is bytes.
    Bytes,
    /// Any other spot; a reader of text or bytes refuses it.
    Other,
}

/// A refused combined read-and-run entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquireError<E> {
    /// An admission refusal, before or after the read. Before it the reader
    /// was not called; after it the read input is not rolled back.
    Refused(RunError),
    /// The reader's own failure. Nothing of the machine changed; the input
    /// it consumed is not rolled back.
    Reader(E),
}
impl<E> From<RunError> for AcquireError<E> {
    fn from(error: RunError) -> Self {
        Self::Refused(error)
    }
}

impl Executable {
    /// The input spot of this code's last line, without a machine and
    /// without reading anything: for a caller that holds its input in memory
    /// and then calls [`CheckedMachine::begin_with_input`]. `None` when the
    /// last line takes no input. This describes; it admits nothing.
    ///
    /// It is the spot that a machine finds which ran no later line of the
    /// session. A later line can fix a type that this line left open. A
    /// machine that ran it takes an input of the fixed type, and the reader
    /// of [`CheckedMachine::run_with_input_from`] gets that descriptor.
    ///
    /// [`CheckedMachine::run_with_input_from`]: super::CheckedMachine::run_with_input_from
    /// [`CheckedMachine::begin_with_input`]: super::CheckedMachine::begin_with_input
    ///
    /// # Errors
    /// `InputArity` for more than one spot; `MissingProducer` or
    /// `StaleContext` when the latest source no longer holds this code;
    /// `LimitExceeded` beyond `limits`.
    pub fn input_descriptor(
        &self,
        limits: RunLimits,
    ) -> Result<Option<InputDescriptor>, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        let code = self.to_run(None, &meter)?;
        let described = crate::admit::machine::input_spot(
            &code.0.program,
            &meter,
            |spot, tables| {
                let prelude =
                    crate::admit::machine::checked_prelude(tables, &meter)?;
                describe(spot, tables, &prelude, &meter)
            },
        );
        match described {
            Err(RunError::InputArity { spots: 0 }) => Ok(None),
            other => other.map(Some),
        }
    }
}

/// Describe the input spot `spot` over `tables`.
pub(super) fn describe(
    spot: &hir::Type,
    tables: &hir::Tables,
    prelude: &Prelude,
    meter: &RunMeter,
) -> Result<InputDescriptor, RunError> {
    let meaning = |ty| -> Result<_, RunError> {
        match fixed(ty, tables, meter)? {
            hir::Type::Meaning { index, arguments } => {
                Ok(Some((Some(*index), arguments.as_slice())))
            }
            _ => Ok(None),
        }
    };
    Ok(match meaning(spot)? {
        Some((index, [])) if index == prelude.string => InputDescriptor::Text,
        // `U8` lowers to `Integer` with its limit as an entry.
        Some((index, [element])) if index == prelude.vec => {
            match meaning(element)? {
                Some((index, [])) if index == prelude.integer => {
                    InputDescriptor::Bytes
                }
                _ => InputDescriptor::Other,
            }
        }
        _ => InputDescriptor::Other,
    })
}

/// `ty` with every session meaning a later line fixed followed. Each step
/// pays, so a cycle of fixings exhausts the meter.
fn fixed<'a>(
    mut ty: &'a hir::Type,
    tables: &'a hir::Tables,
    meter: &RunMeter,
) -> Result<&'a hir::Type, RunError> {
    loop {
        meter.work(1)?;
        match ty {
            hir::Type::Session(index) => {
                match tables.session_meanings.get(*index) {
                    Some(Some(next)) => ty = next,
                    _ => return Ok(ty),
                }
            }
            _ => return Ok(ty),
        }
    }
}
