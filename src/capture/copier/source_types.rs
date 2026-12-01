use super::Copier;
use crate::{meter::RunBound, types::SourceTypes};

impl Copier {
    pub(crate) fn origin(
        &self,
        origin: &crate::resolve::Origin,
    ) -> Result<crate::resolve::Origin, RunBound> {
        crate::typed::transfer::copy_origin(&self.meter, origin)
    }
    pub(crate) fn source_type(
        &self,
        root: &crate::types::Type,
    ) -> Result<SourceTypes, RunBound> {
        crate::typed::transfer::copy_source_type(&self.meter, root)
    }
}
