use super::{
    Codec, Decoded, Export, Import, Owner, Product, Reader, Result, Writer,
};
use crate::{
    capture::{Host, Requirements},
    hir::{host::HostSlot, HostContracts},
    meter::transfer::invalid,
    typed::contract::host::{
        HostTables, IndexedRow, IndexedTarget, IndexedUse,
    },
    typed::DeclaredExpression,
};
use alloc::{rc::Rc, vec::Vec};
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

pub struct FrozenHost {
    targets: <Vec<IndexedTarget> as Product>::Owned,
    uses: <Vec<IndexedUse> as Product>::Owned,
    rows: <Vec<IndexedRow> as Product>::Owned,
    checked: <Vec<DeclaredExpression> as Product>::Owned,
}

impl Codec for FrozenHost {
    fn put(&self, out: &mut Writer) {
        self.targets.put(out);
        self.uses.put(out);
        self.rows.put(out);
        self.checked.put(out);
    }
    fn get(input: &mut Reader<'_>) -> Decoded<Self> {
        Ok(Self {
            targets: Codec::get(input)?,
            uses: Codec::get(input)?,
            rows: Codec::get(input)?,
            checked: Codec::get(input)?,
        })
    }
}

impl Product for HostSlot {
    type Owned = FrozenHost;

    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        let host = HostTables::read(self);
        Ok(FrozenHost {
            targets: host.targets.freeze(out)?,
            uses: host.uses.freeze(out)?,
            rows: host.rows.freeze(out)?,
            checked: host.checked.freeze(out)?,
        })
    }

    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        let mut targets =
            Owner::new(Vec::<IndexedTarget>::thaw(&mut value.targets, input)?);
        let mut uses =
            Owner::new(Vec::<IndexedUse>::thaw(&mut value.uses, input)?);
        let mut rows =
            Owner::new(Vec::<IndexedRow>::thaw(&mut value.rows, input)?);
        let mut checked = Owner::new(Vec::<DeclaredExpression>::thaw(
            &mut value.checked,
            input,
        )?);
        Ok(Host(HostTables {
            targets: targets.take(),
            uses: uses.take(),
            rows: rows.take(),
            checked: checked.take(),
        })
        .into_slot())
    }

    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        Vec::<IndexedTarget>::refs(&value.targets, visit)?;
        Vec::<IndexedUse>::refs(&value.uses, visit)?;
        Vec::<IndexedRow>::refs(&value.rows, visit)?;
        Vec::<DeclaredExpression>::refs(&value.checked, visit)?;
        Ok(())
    }

    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        Vec::<IndexedTarget>::remap(&mut value.targets, indexes)?;
        Vec::<IndexedUse>::remap(&mut value.uses, indexes)?;
        Vec::<IndexedRow>::remap(&mut value.rows, indexes)?;
        Vec::<DeclaredExpression>::remap(&mut value.checked, indexes)?;
        Ok(())
    }

    fn release(mut self) {
        if let Some(host) = HostTables::get_mut(&mut self) {
            let host = core::mem::take(host);
            host.targets.release();
            host.uses.release();
            host.rows.release();
            host.checked.release();
        }
    }
}
