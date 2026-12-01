use crate::codec::codec_enum;
use crate::meter::transfer::{TransferBound, TransferError, TransferMeter};
use alloc::string::String;

/// Where a declaration lives.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// The module being resolved.
    This,
    Prelude,
    /// The host's command namespace.
    Commands,
    /// A host module, by name.
    Host(String),
    /// A file module supplied to `resolve`, by stem.
    File(String),
    /// A declaration of a session's accepted line, by its index.
    Line(usize),
}

codec_enum!(Origin {
    This,
    Prelude,
    Commands,
    Host(a),
    File(a),
    Line(a),
});

pub fn origin(
    meter: &mut TransferMeter,
    origin: &Origin,
) -> Result<Origin, TransferError> {
    use Origin as O;
    meter.add(TransferBound::Bytes, 1)?;
    Ok(match origin {
        O::This => O::This,
        O::Prelude => O::Prelude,
        O::Commands => O::Commands,
        O::Host(name) => O::Host(meter.text(name)?),
        O::File(name) => O::File(meter.text(name)?),
        O::Line(line) => {
            meter.add(TransferBound::Bytes, 8)?;
            O::Line(*line)
        }
    })
}
