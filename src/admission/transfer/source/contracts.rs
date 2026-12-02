use super::{Export, Import, Product, Result};
use crate::{
    capture::Requirements, hir::HostContracts, meter::transfer::invalid,
};
use alloc::rc::Rc;
use core::any::Any;

impl Product for Rc<dyn HostContracts> {
    type Owned = <Rc<Requirements> as Product>::Owned;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        (Rc::clone(self) as Rc<dyn Any>)
            .downcast::<Requirements>()
            .map_err(|_| invalid())?
            .freeze(out)
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        Ok(Rc::<Requirements>::thaw(value, input)?)
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        Rc::<Requirements>::refs(value, visit)
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        Rc::<Requirements>::remap(value, indexes)
    }
    fn release(self) {
        (self as Rc<dyn Any>)
            .downcast::<Requirements>()
            .expect("Requirements is the only HostContracts implementation")
            .release();
    }
}
