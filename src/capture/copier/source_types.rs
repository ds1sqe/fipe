use crate::value::copy::Copier;
use crate::{meter::RunBound, types::SourceTypes};

pub fn origin(
    copier: &Copier,
    origin: &crate::resolve::Origin,
) -> Result<crate::resolve::Origin, RunBound> {
    crate::typed::transfer::copy_origin(&copier.meter, origin)
}
pub fn source_type(
    copier: &Copier,
    root: &crate::types::Type,
) -> Result<SourceTypes, RunBound> {
    crate::typed::transfer::copy_source_type(&copier.meter, root)
}
