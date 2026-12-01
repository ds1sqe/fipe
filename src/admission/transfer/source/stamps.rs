use super::Local;
use crate::ir::resource_cache::{ResourceCache, Store};
use alloc::rc::Rc;
#[cfg(test)]
use alloc::vec::Vec;
use core::cell::RefCell;

/// A view of stamps minted by this unpublished reconstruction arena.
/// Its private constructor cannot wrap a caller-supplied catalog stamp.
pub struct FreshStamps<'a>(pub(super) &'a [Local]);
impl FreshStamps<'_> {
    pub(crate) fn get(&self, ordinal: usize) -> Option<&Rc<()>> {
        match self.0.get(ordinal) {
            Some(Local::Stamp(stamp)) => Some(stamp),
            _ => None,
        }
    }
}
#[cfg(test)]
pub fn test_fresh_stamps<T>(
    count: usize,
    visit: impl FnOnce(&FreshStamps<'_>) -> T,
) -> T {
    let locals: Vec<_> =
        (0..count).map(|_| Local::Stamp(Rc::new(()))).collect();
    visit(&FreshStamps(&locals))
}

impl ResourceCache {
    /// Only validated private transfer reconstruction may install this fresh
    /// local map. Ordinals are indexes into staging's freshly minted stamp
    /// registry; no `ResourceRef`, domain, grant or source stamp is imported.
    pub(crate) fn transfer_reconstruct(
        entries: &[(usize, usize)],
        stamps: &FreshStamps<'_>,
        meanings: usize,
        meter: &mut crate::meter::transfer::TransferMeter,
    ) -> Result<Self, crate::meter::transfer::TransferError> {
        use crate::meter::{
            transfer::{TransferBound, TransferError},
            Locator,
        };
        let invalid = || TransferError::InvalidPacket {
            at: Locator::default(),
        };
        meter.node()?;
        meter.add(TransferBound::Bytes, 8)?;
        if entries.is_empty() {
            return Ok(Self::default());
        }
        // The shared box: its two reference counts and the store.
        meter.allocation::<(usize, usize, Store)>(1)?;
        let mut store = Store::default();
        for (index, ordinal) in entries {
            meter.node()?;
            meter.edges(1)?;
            let seen = store.by_meaning.len();
            meter.identity_work(seen)?;
            if *index >= meanings || store.by_meaning.contains_key(index) {
                return Err(invalid());
            }
            meter.identity_insert::<usize, Rc<()>>(seen)?;
            meter.identity_insert::<*const (), usize>(seen)?;
            meter.add(TransferBound::Bytes, 16)?;
            let stamp = stamps.get(*ordinal).ok_or_else(invalid)?;
            // One stamp names one meaning; a genuine cache never shares one.
            if store.by_stamp.contains_key(&Rc::as_ptr(stamp)) {
                return Err(invalid());
            }
            store.insert(*index, Rc::clone(stamp));
        }
        Ok(Self(RefCell::new(Some(Rc::new(store)))))
    }
}

#[cfg(test)]
#[path = "stamps_transfer_cache_tests.rs"]
mod transfer_cache_tests;

#[cfg(test)]
#[path = "stamps_cache_index_tests.rs"]
mod cache_index_tests;
