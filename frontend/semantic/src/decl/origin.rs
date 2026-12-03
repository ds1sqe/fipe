use super::Origin;
use crate::meter::transfer::{TransferBound, TransferError, TransferMeter};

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
