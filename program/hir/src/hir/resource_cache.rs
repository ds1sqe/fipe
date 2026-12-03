use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};
use core::{
    cell::{RefCell, RefMut},
    fmt,
};

/// Nominal identities indexed both ways, so a lookup never scans.
#[derive(Clone, Default)]
pub struct Store {
    pub by_meaning: BTreeMap<usize, Rc<()>>,
    /// Keyed by the address of a stamp that `by_meaning` keeps alive, so a
    /// key address is never reused while it is a key. Never iterate this
    /// map: its order is allocation order.
    pub by_stamp: BTreeMap<*const (), usize>,
}
impl Store {
    pub fn insert(&mut self, index: usize, stamp: Rc<()>) {
        self.by_stamp.insert(Rc::as_ptr(&stamp), index);
        self.by_meaning.insert(index, stamp);
    }
}

/// Sparse nominal identities. Copying Tables deliberately starts a fresh context.
/// An empty cache allocates nothing.
#[derive(Default)]
pub struct ResourceCache(pub RefCell<Option<Rc<Store>>>);

/// The identities a cache held when a pending expectation was captured.
#[derive(Default)]
pub struct Issued(Option<Rc<Store>>);
impl Issued {
    #[must_use]
    pub fn contains(&self, stamp: &Rc<()>) -> bool {
        self.0.as_ref().is_some_and(|store| {
            store.by_stamp.contains_key(&Rc::as_ptr(stamp))
        })
    }
}

impl ResourceCache {
    /// Only the authenticated transfer exporter may inspect these existing
    /// identities. Unlike `stamp`/`preserving_copy`, this never seeds the source.
    pub fn transfer_snapshot(
        &self,
        meanings: usize,
        meter: &mut crate::meter::transfer::TransferMeter,
    ) -> Result<Vec<(usize, Rc<()>)>, crate::meter::transfer::TransferError>
    {
        use crate::meter::{
            transfer::{TransferBound, TransferError},
            Locator,
        };
        meter.node()?;
        meter.add(TransferBound::Bytes, 8)?;
        let store = self.0.borrow().clone();
        let empty = BTreeMap::new();
        let entries = store.as_ref().map_or(&empty, |store| &store.by_meaning);
        let mut copied = Vec::new();
        meter.grow(&mut copied, entries.len())?;
        // Meanings are unique keys; the meter still charges the identity
        // check the wire form needs.
        for (seen, (index, stamp)) in entries.iter().enumerate() {
            meter.node()?;
            meter.edges(1)?;
            meter.identity_work(seen)?;
            if *index >= meanings {
                return Err(TransferError::InvalidPacket {
                    at: Locator::default(),
                });
            }
            meter.identity_insert::<usize, ()>(seen)?;
            meter.add(TransferBound::Bytes, 16)?;
            copied.push((*index, Rc::clone(stamp)));
        }
        Ok(copied)
    }
}

#[cfg(test)]
#[path = "resource_cache_index_tests.rs"]
mod cache_index_tests;
impl Clone for ResourceCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}
impl PartialEq for ResourceCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for ResourceCache {}
impl fmt::Debug for ResourceCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ResourceCache")
    }
}
impl ResourceCache {
    /// Seed the original context before publishing a private immutable snapshot.
    /// The complete reservation precedes even the temporary index and cache writes.
    pub fn preserving_copy(
        &self,
        meanings: usize,
        meter: &crate::meter::RunMeter,
    ) -> Result<Self, crate::meter::RunBound> {
        use crate::meter::{Charges, RunBound};
        let work = meanings
            .checked_mul(4)
            .and_then(|n| n.checked_add(self.len()))
            .and_then(|n| u64::try_from(n).ok())
            .ok_or(RunBound::Work)?;
        let nodes = meanings.checked_mul(3).ok_or(RunBound::Nodes)?;
        let edges = meanings.checked_mul(2).ok_or(RunBound::Edges)?;
        meter.reserve(Charges {
            nodes,
            edges,
            members: 0,
            work,
        })?;
        // Original journal truncation removes retired slots. A snapshot must
        // never carry an identity outside its actual materialized meanings.
        let mut copied = Store::default();
        for index in 0..meanings {
            copied.insert(index, self.stamp(index));
        }
        Ok(Self(RefCell::new(Some(Rc::new(copied)))))
    }
    /// Copy-on-write: clones the store only while an `Issued` shares it.
    // ponytail: that clone is O(meanings) and unmetered; only a sparse
    // ordinary cache mutated under a pending Host call reaches it. Meter it
    // or move to a persistent map if such a cache grows large.
    fn store(&self) -> RefMut<'_, Store> {
        RefMut::map(self.0.borrow_mut(), |store| {
            Rc::make_mut(store.get_or_insert_with(Rc::default))
        })
    }
    fn read<T>(&self, f: impl FnOnce(&Store) -> T) -> Option<T> {
        self.0.borrow().as_deref().map(f)
    }
    pub fn len(&self) -> usize {
        self.read(|store| store.by_meaning.len()).unwrap_or(0)
    }
    /// Returns whether the cache holds no nominal identities.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn stamp(&self, index: usize) -> Rc<()> {
        if let Some(stamp) = self
            .read(|store| store.by_meaning.get(&index).cloned())
            .flatten()
        {
            return stamp;
        }
        let stamp = Rc::new(());
        self.store().insert(index, Rc::clone(&stamp));
        stamp
    }
    pub fn index(&self, stamp: &Rc<()>) -> Option<usize> {
        self.read(|store| store.by_stamp.get(&Rc::as_ptr(stamp)).copied())
            .flatten()
    }
    pub fn issued(&self) -> Issued {
        Issued(self.0.borrow().clone())
    }
    pub fn truncate(&self, length: usize) {
        let retiring =
            |store: &Store| store.by_meaning.range(length..).next().is_some();
        if self.read(retiring) != Some(true) {
            return;
        }
        let mut store = self.store();
        let retired = store.by_meaning.split_off(&length);
        for stamp in retired.values() {
            store.by_stamp.remove(&Rc::as_ptr(stamp));
        }
    }
}
