//! Opaque Host references. These types prove checked language identity only;
//! liveness, grants, payloads and closing remain the Host's responsibility.
use crate::{
    ir::{self, Type},
    value::Value,
};
use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};
use core::{
    cell::{RefCell, RefMut},
    fmt,
};

/// Iteratively release only last-owned value containers; shared aliases stay intact.
#[derive(Default)]
pub(crate) struct Values(pub(crate) Vec<Value>);
impl Values {
    pub(crate) fn take(&mut self, index: usize) -> Value {
        core::mem::replace(&mut self.0[index], Value::Unit)
    }
    pub(crate) fn drain(value: Value) {
        drop(Self(alloc::vec![value]));
    }
    /// Drain a final container field without cloning any strong alias.
    pub(crate) fn shared(values: &mut Rc<Vec<Value>>) {
        if Rc::strong_count(values) == 1 {
            // make_mut only detaches Weak pointers here; the Vec is moved, not cloned.
            drop(Self(core::mem::take(Rc::make_mut(values))));
        } else {
            // Release this strong alias now: a later field may own its other alias.
            drop(core::mem::replace(values, Rc::new(Vec::new())));
        }
    }
    fn append(&mut self, mut values: Vec<Value>) {
        if self.0.is_empty() {
            self.0 = values;
        } else {
            self.0.append(&mut values);
        }
    }
}
impl Drop for Values {
    fn drop(&mut self) {
        while let Some(value) = self.0.pop() {
            match value {
                Value::Seq(values) | Value::Tuple(values) => {
                    if let Ok(values) = Rc::try_unwrap(values) {
                        self.append(values);
                    }
                }
                Value::Record(record) => {
                    if let Ok(record) = Rc::try_unwrap(record) {
                        self.append(record.fields);
                    }
                }
                Value::Function(closure) => {
                    if let Ok(mut closure) = Rc::try_unwrap(closure) {
                        drop(Forest(core::mem::take(&mut closure.meanings)));
                        self.append(core::mem::take(&mut closure.filled));
                        self.append(core::mem::take(&mut closure.captures));
                    }
                }
                Value::Packed(packed) => {
                    if let Ok(mut packed) = Rc::try_unwrap(packed) {
                        self.0.push(core::mem::replace(
                            &mut packed.value,
                            Value::Unit,
                        ));
                    }
                }
                Value::Unit
                | Value::Resource(_)
                | Value::Int(_)
                | Value::Big(_)
                | Value::F32(_)
                | Value::F64(_)
                | Value::Text(_)
                | Value::Meaning(_) => (),
            }
        }
    }
}

/// A Host issuer identity. Cloning preserves the issuer; `new` creates another.
#[derive(Clone)]
pub struct ResourceDomain(Rc<()>);
impl ResourceDomain {
    #[must_use]
    pub fn new() -> Self {
        Self(Rc::new(()))
    }
    /// Wrap an already authorized Host entry. This does not acquire or validate it.
    #[must_use]
    pub fn issue(&self, ty: &ResourceType, key: Rc<[u8]>) -> Value {
        Value::Resource(Rc::new(ResourceRef {
            domain: self.clone(),
            ty: ty.clone(),
            key,
        }))
    }
}
impl Default for ResourceDomain {
    fn default() -> Self {
        Self::new()
    }
}
impl PartialEq for ResourceDomain {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ResourceDomain {}
impl fmt::Debug for ResourceDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<resource>")
    }
}

/// An exact checked resource type, independent of later table mutation.
#[derive(Clone)]
pub struct ResourceType(pub(crate) Rc<Descriptor>);
/// A pointer-like reference whose hidden entry key is interpreted only by its Host.
#[derive(Clone, PartialEq, Eq)]
pub struct ResourceRef {
    domain: ResourceDomain,
    ty: ResourceType,
    key: Rc<[u8]>,
}
impl ResourceRef {
    #[must_use]
    pub const fn domain(&self) -> &ResourceDomain {
        &self.domain
    }
    #[must_use]
    pub const fn resource_type(&self) -> &ResourceType {
        &self.ty
    }
    #[must_use]
    pub fn key(&self) -> &[u8] {
        &self.key
    }
}
impl fmt::Debug for ResourceRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<resource>")
    }
}
impl fmt::Debug for ResourceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<resource>")
    }
}

/// One explicit position in a pending result's frozen structural type.
/// Ordinals belong to that result schema, not payloads or portable identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceStep {
    Tuple(usize),
    Field {
        constructor: usize,
        field: usize,
    },
    /// The homogeneous type element, not an instance index.
    Element,
    Packed(usize),
}

/// Why a checked resource witness cannot be obtained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceError {
    NotFound,
    Ambiguous,
    NotResource,
    NotMonomorphic,
    NoPendingCall,
    NotResourceResult,
    NonConcrete,
    InvalidPath { step: usize },
    Budget,
}
impl fmt::Display for ResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Self::InvalidPath { step } = self {
            return write!(f, "invalid resource result path at step {step}");
        }
        f.write_str(match self {
            Self::NotFound => "resource type not found",
            Self::Ambiguous => "ambiguous resource type",
            Self::NotResource => "type is not a resource",
            Self::NotMonomorphic => "resource type requires arguments",
            Self::NoPendingCall => "no pending Host call",
            Self::NotResourceResult => "result is not a direct resource",
            Self::NonConcrete => "resource identity is not concrete",
            Self::Budget => {
                "resource result projection exceeded the run budget"
            }
            Self::InvalidPath { .. } => unreachable!("handled above"),
        })
    }
}
impl core::error::Error for ResourceError {}

/// Nominal identities indexed both ways, so a lookup never scans.
#[derive(Clone, Default)]
struct Store {
    by_meaning: BTreeMap<usize, Rc<()>>,
    /// Keyed by the address of a stamp that `by_meaning` keeps alive, so a
    /// key address is never reused while it is a key. Never iterate this
    /// map: its order is allocation order.
    by_stamp: BTreeMap<*const (), usize>,
}
impl Store {
    fn insert(&mut self, index: usize, stamp: Rc<()>) {
        self.by_stamp.insert(Rc::as_ptr(&stamp), index);
        self.by_meaning.insert(index, stamp);
    }
}

/// Sparse nominal identities. Copying Tables deliberately starts a fresh context.
/// An empty cache allocates nothing.
#[derive(Default)]
pub(crate) struct ResourceCache(RefCell<Option<Rc<Store>>>);

/// The identities a cache held when a pending expectation was captured.
#[derive(Default)]
pub(crate) struct Issued(Option<Rc<Store>>);
impl Issued {
    pub(crate) fn contains(&self, stamp: &Rc<()>) -> bool {
        self.0.as_ref().is_some_and(|store| {
            store.by_stamp.contains_key(&Rc::as_ptr(stamp))
        })
    }
}

impl ResourceCache {
    /// Only the authenticated transfer exporter may inspect these existing
    /// identities. Unlike `stamp`/`preserving_copy`, this never seeds the source.
    pub(crate) fn transfer_snapshot(
        &self,
        meanings: usize,
        meter: &mut crate::admission::transfer::Meter,
    ) -> Result<Vec<(usize, Rc<()>)>, crate::admission::TransferError> {
        use crate::admission::{Locator, TransferBound, TransferError};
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

    /// Only validated private transfer reconstruction may install this fresh
    /// local map. Ordinals are indexes into staging's freshly minted stamp
    /// registry; no `ResourceRef`, domain, grant or source stamp is imported.
    pub(crate) fn transfer_reconstruct(
        entries: &[(usize, usize)],
        stamps: &crate::admission::transfer::source::FreshStamps<'_>,
        meanings: usize,
        meter: &mut crate::admission::transfer::Meter,
    ) -> Result<Self, crate::admission::TransferError> {
        use crate::admission::{Locator, TransferBound, TransferError};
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
mod transfer_cache_tests {
    use super::*;
    use crate::admission::{
        transfer::Meter, CheckedSession, Limits, ProducerLimits, RunBound,
        RunError, TransferError, TransferLimits,
    };

    #[test]
    fn checked_cache_copy_and_reconstruction_have_exact_bounds() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("io", "pub type resource File\npub open: () -> File")
            .unwrap();
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let crate::embed::Outcome::Done(first) =
            session.line("use io\nio.open")
        else {
            panic!("no files")
        };
        assert!(first.unwrap().executable().is_some());
        let crate::embed::Outcome::Done(report) = session.line("()") else {
            panic!("no files")
        };
        let report = report.unwrap();
        let code = report.executable().expect("genuine checked catalog");
        let tables = code.0.catalog.tables.borrow();
        let source = &tables.resource_cache;
        let mut measured = Meter::new(TransferLimits::default()).unwrap();
        let entries = source
            .transfer_snapshot(tables.meanings.len(), &mut measured)
            .unwrap();
        assert!(!entries.is_empty());
        let required = measured.finish().run.nodes;
        for nodes in [required, required - 1] {
            let mut limits = TransferLimits::default();
            limits.run.nodes = nodes;
            let mut meter = Meter::new(limits).unwrap();
            let copied =
                source.transfer_snapshot(tables.meanings.len(), &mut meter);
            if nodes == required {
                assert_eq!(copied.unwrap().len(), entries.len());
            } else {
                assert!(matches!(
                    copied,
                    Err(TransferError::Run(RunError::LimitExceeded {
                        bound: RunBound::Nodes,
                        ..
                    }))
                ));
            }
        }
        let indexes: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(ordinal, (index, _))| (*index, ordinal))
            .collect();
        crate::admission::transfer::source::test_fresh_stamps(
            entries.len(),
            |fresh| {
                for nodes in [required, required - 1] {
                    let mut limits = TransferLimits::default();
                    limits.run.nodes = nodes;
                    let mut meter = Meter::new(limits).unwrap();
                    let rebuilt = ResourceCache::transfer_reconstruct(
                        &indexes,
                        fresh,
                        tables.meanings.len(),
                        &mut meter,
                    );
                    if nodes == required {
                        let rebuilt = rebuilt.unwrap();
                        for (ordinal, (index, old)) in
                            entries.iter().enumerate()
                        {
                            let stamp = fresh.get(ordinal).unwrap();
                            assert!(!Rc::ptr_eq(old, stamp));
                            assert_eq!(rebuilt.index(stamp), Some(*index));
                            assert_eq!(source.index(old), Some(*index));
                        }
                    } else {
                        assert!(matches!(
                            rebuilt,
                            Err(TransferError::Run(RunError::LimitExceeded {
                                bound: RunBound::Nodes,
                                ..
                            }))
                        ));
                    }
                }
            },
        );
    }
}
#[cfg(test)]
mod cache_index_tests {
    use super::*;
    use crate::admission::{transfer::Meter, TransferError, TransferLimits};

    #[test]
    fn issued_snapshot_keeps_capture_time_membership() {
        let cache = ResourceCache::default();
        let old = cache.stamp(0);
        let retired = cache.stamp(5);
        let issued = cache.issued();
        cache.truncate(3);
        let new = cache.stamp(1);
        let foreign = Rc::new(());
        assert!(issued.contains(&old) && issued.contains(&retired));
        assert!(!issued.contains(&new) && !issued.contains(&foreign));
        assert_eq!(cache.index(&old), Some(0));
        assert_eq!(cache.index(&new), Some(1));
        assert_eq!(
            (cache.index(&retired), cache.index(&foreign)),
            (None, None)
        );
        assert!(!cache.issued().contains(&retired));
        assert!(Rc::ptr_eq(&old, &cache.stamp(0)));
    }

    #[test]
    fn reconstruction_refuses_one_stamp_for_two_meanings() {
        crate::admission::transfer::source::test_fresh_stamps(2, |fresh| {
            let rebuild = |entries: &[(usize, usize)]| {
                let mut meter = Meter::new(TransferLimits::default()).unwrap();
                ResourceCache::transfer_reconstruct(
                    entries,
                    fresh,
                    usize::MAX,
                    &mut meter,
                )
            };
            let cache = rebuild(&[(7, 1), (3, 0)]).unwrap();
            assert_eq!(cache.index(fresh.get(0).unwrap()), Some(3));
            for entries in [[(0, 0), (1, 0)], [(0, 0), (0, 1)]] {
                assert!(matches!(
                    rebuild(&entries),
                    Err(TransferError::InvalidPacket { .. })
                ));
            }
        });
    }
}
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
    pub(crate) fn preserving_copy(
        &self,
        meanings: usize,
        meter: &crate::admission::RunMeter,
    ) -> Result<Self, crate::admission::RunBound> {
        use crate::admission::{Charges, RunBound};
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
    pub(crate) fn len(&self) -> usize {
        self.read(|store| store.by_meaning.len()).unwrap_or(0)
    }
    pub(crate) fn stamp(&self, index: usize) -> Rc<()> {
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
    pub(crate) fn index(&self, stamp: &Rc<()>) -> Option<usize> {
        self.read(|store| store.by_stamp.get(&Rc::as_ptr(stamp)).copied())
            .flatten()
    }
    pub(crate) fn issued(&self) -> Issued {
        Issued(self.0.borrow().clone())
    }
    pub(crate) fn truncate(&self, length: usize) {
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

/// An owned type forest that always destroys recursive syntax iteratively.
#[derive(Default)]
pub(crate) struct Forest(pub(crate) Vec<Type>);
impl Forest {
    pub(crate) fn drain(ty: &mut Type) {
        drop(Self(alloc::vec![core::mem::replace(ty, Type::Unit)]));
    }
}
impl fmt::Debug for Forest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TypeForest")
    }
}
impl Drop for Forest {
    fn drop(&mut self) {
        while let Some(ty) = self.0.pop() {
            drain(ty, &mut self.0);
        }
    }
}
fn drain(ty: Type, work: &mut Vec<Type>) {
    match ty {
        Type::Meaning { arguments, .. }
        | Type::Tuple(arguments)
        | Type::Packed(arguments)
        | Type::All(arguments)
        | Type::Sum(arguments) => work.extend(arguments),
        Type::Array { element, length } => {
            work.push(*element);
            work.push(*length);
        }
        Type::Function { parameter, result } => {
            work.push(*parameter);
            work.push(*result);
        }
        Type::Not(inner) => work.push(*inner),
        Type::Unit
        | Type::Parameter(_)
        | Type::Session(_)
        | Type::Number(_) => {}
    }
}
pub(crate) struct Descriptor {
    pub(crate) root: Forest,
    pub(crate) stamps: Vec<Rc<()>>,
}
impl ResourceType {
    /// Find an already materialized, marked, zero-parameter checked type.
    ///
    /// # Errors
    /// Returns a located lookup/classification error; unused declarations may not
    /// yet have a materialized meaning and return `NotFound`.
    pub fn registered(
        tables: &ir::Tables,
        namespace: &str,
        name: &str,
    ) -> Result<Self, ResourceError> {
        let mut found =
            tables.meanings.iter().enumerate().filter(|(_, meaning)| {
                meaning.label == name
                    && tables
                        .namespaces
                        .get(meaning.namespace)
                        .is_some_and(|known| known == namespace)
            });
        let Some((index, meaning)) = found.next() else {
            return Err(ResourceError::NotFound);
        };
        if found.next().is_some() {
            return Err(ResourceError::Ambiguous);
        }
        if !meaning.resource {
            return Err(ResourceError::NotResource);
        }
        if !meaning.parameters.is_empty() {
            return Err(ResourceError::NotMonomorphic);
        }
        Ok(Self(Rc::new(Descriptor {
            root: Forest(alloc::vec![Type::Meaning {
                index: 0,
                arguments: Vec::new()
            }]),
            stamps: alloc::vec![tables.resource_cache.stamp(index)],
        })))
    }
}
impl PartialEq for ResourceType {
    fn eq(&self, other: &Self) -> bool {
        let left_descriptor = &self.0;
        let right_descriptor = &other.0;
        let mut work = alloc::vec![(
            &left_descriptor.root.0[0],
            &right_descriptor.root.0[0]
        )];
        while let Some((left, right)) = work.pop() {
            match (left, right) {
                (
                    Type::Meaning {
                        index: left_index,
                        arguments: left,
                    },
                    Type::Meaning {
                        index: right_index,
                        arguments: right,
                    },
                ) => {
                    if !Rc::ptr_eq(
                        &left_descriptor.stamps[*left_index],
                        &right_descriptor.stamps[*right_index],
                    ) || left.len() != right.len()
                    {
                        return false;
                    }
                    work.extend(left.iter().zip(right));
                }
                (Type::Tuple(left), Type::Tuple(right))
                | (Type::Packed(left), Type::Packed(right))
                | (Type::All(left), Type::All(right))
                | (Type::Sum(left), Type::Sum(right)) => {
                    if left.len() != right.len() {
                        return false;
                    }
                    work.extend(left.iter().zip(right));
                }
                (
                    Type::Array {
                        element: left,
                        length: left_tail,
                    },
                    Type::Array {
                        element: right,
                        length: right_tail,
                    },
                )
                | (
                    Type::Function {
                        parameter: left,
                        result: left_tail,
                    },
                    Type::Function {
                        parameter: right,
                        result: right_tail,
                    },
                ) => {
                    work.push((left, right));
                    work.push((left_tail, right_tail));
                }
                (Type::Not(left), Type::Not(right)) => work.push((left, right)),
                (Type::Unit, Type::Unit) => {}
                (Type::Number(left), Type::Number(right)) if left == right => {}
                _ => return false,
            }
        }
        true
    }
}
impl Eq for ResourceType {}

/// Descriptive equality of type syntax, independent of any private authority.
pub(crate) fn type_equal(a: &Type, b: &Type) -> bool {
    let mut pending = alloc::vec![(a, b)];
    while let Some((a, b)) = pending.pop() {
        match (a, b) {
            (
                Type::Meaning {
                    index: a,
                    arguments: x,
                },
                Type::Meaning {
                    index: b,
                    arguments: y,
                },
            ) => {
                if a != b || x.len() != y.len() {
                    return false;
                }
                pending.extend(x.iter().zip(y));
            }
            (Type::Tuple(x), Type::Tuple(y))
            | (Type::Packed(x), Type::Packed(y))
            | (Type::All(x), Type::All(y))
            | (Type::Sum(x), Type::Sum(y)) => {
                if x.len() != y.len() {
                    return false;
                }
                pending.extend(x.iter().zip(y));
            }
            (
                Type::Array {
                    element: a,
                    length: x,
                },
                Type::Array {
                    element: b,
                    length: y,
                },
            )
            | (
                Type::Function {
                    parameter: a,
                    result: x,
                },
                Type::Function {
                    parameter: b,
                    result: y,
                },
            ) => {
                pending.push((a, b));
                pending.push((x, y));
            }
            (Type::Not(a), Type::Not(b)) => pending.push((a, b)),
            (Type::Unit, Type::Unit) => {}
            (Type::Parameter(a), Type::Parameter(b))
            | (Type::Session(a), Type::Session(b))
                if a == b => {}
            (Type::Number(a), Type::Number(b)) if a == b => {}
            _ => return false,
        }
    }
    true
}

/// Borrowed memo traversal, shared by trusted data construction and VM admission.
pub(crate) fn data_only<E>(
    value: &Value,
    pay: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    scan_data(value, pay, false)
}

/// Logical Host data-admission work does not depend on private Pack evidence.
pub(crate) fn logical_data_only<E>(
    value: &Value,
    pay: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    scan_data(value, pay, true)
}

#[derive(Clone, Copy)]
pub(crate) enum DataCharge {
    Visit,
    Allocation,
    Edges,
    Search,
    PackedEdge,
}

fn scan_data<E>(
    value: &Value,
    pay: &mut impl FnMut(u64) -> Result<(), E>,
    logical: bool,
) -> Result<bool, E> {
    scan_data_mode(
        value,
        &mut |kind, amount| match kind {
            DataCharge::Visit | DataCharge::Edges => pay(amount),
            DataCharge::Allocation
            | DataCharge::Search
            | DataCharge::PackedEdge => Ok(()),
        },
        logical,
        false,
    )
}

/// The same structural scan with explicit accounting before visited/queue growth.
/// Bounded visits use scalar allocation keys and paid lookups, never Value Eq.
pub(crate) fn bounded_data_only<E>(
    value: &Value,
    charge: &mut impl FnMut(DataCharge, u64) -> Result<(), E>,
    logical: bool,
) -> Result<bool, E> {
    scan_data_mode(value, charge, logical, true)
}

fn scan_data_mode<E>(
    value: &Value,
    charge: &mut impl FnMut(DataCharge, u64) -> Result<(), E>,
    logical: bool,
    bounded: bool,
) -> Result<bool, E> {
    scan_values(value, charge, logical, bounded, &mut |value| {
        Ok(!matches!(value, Value::Resource(_)))
    })
}

/// Visit transparent Core values, including Packed payloads and closure fields.
/// Native resource payloads remain opaque. This shares the data-domain worklist.
pub(crate) fn bounded_values<'a, E>(
    value: &'a Value,
    charge: &mut impl FnMut(DataCharge, u64) -> Result<(), E>,
    visit: &mut impl FnMut(&'a Value) -> Result<(), E>,
) -> Result<(), E> {
    scan_values(value, charge, true, true, &mut |value| {
        visit(value)?;
        Ok(true)
    })
    .map(|_| ())
}

fn scan_values<'a, E>(
    value: &'a Value,
    charge: &mut impl FnMut(DataCharge, u64) -> Result<(), E>,
    logical: bool,
    bounded: bool,
    visit: &mut impl FnMut(&'a Value) -> Result<bool, E>,
) -> Result<bool, E> {
    if bounded {
        charge(DataCharge::Edges, 1)?;
    }
    let mut pending = alloc::vec![value];
    let mut seen = alloc::collections::BTreeSet::new();
    while let Some(value) = pending.pop() {
        charge(DataCharge::Visit, 1)?;
        let identity = match value {
            Value::Seq(x) => Some((0, Rc::as_ptr(x) as usize)),
            Value::Tuple(x) => Some((1, Rc::as_ptr(x) as usize)),
            Value::Record(x) => Some((2, Rc::as_ptr(x) as usize)),
            Value::Packed(x) => Some((3, Rc::as_ptr(x) as usize)),
            Value::Function(x) => Some((4, Rc::as_ptr(x) as usize)),
            _ => None,
        };
        if let Some(identity) = identity {
            if bounded {
                charge(DataCharge::Search, 1)?;
                if seen.contains(&identity) {
                    continue;
                }
                charge(DataCharge::Allocation, 1)?;
            }
            if !seen.insert(identity) {
                continue;
            }
        }
        if !visit(value)? {
            return Ok(false);
        }
        match value {
            Value::Seq(x) | Value::Tuple(x) => {
                charge(
                    DataCharge::Edges,
                    u64::try_from(x.len()).unwrap_or(u64::MAX),
                )?;
                pending.extend(x.iter());
            }
            Value::Record(x) => {
                charge(
                    DataCharge::Edges,
                    u64::try_from(x.fields.len()).unwrap_or(u64::MAX),
                )?;
                pending.extend(&x.fields);
            }
            Value::Packed(x) if logical || x.association().is_some() => {
                charge(DataCharge::PackedEdge, 1)?;
                pending.push(x.value());
            }
            Value::Function(x) => {
                charge(
                    DataCharge::Edges,
                    u64::try_from(
                        x.captures.len().saturating_add(x.filled.len()),
                    )
                    .unwrap_or(u64::MAX),
                )?;
                pending.extend(&x.captures);
                pending.extend(&x.filled);
            }
            _ => {}
        }
    }
    Ok(true)
}

#[cfg(test)]
mod logical_data_tests {
    use super::*;
    use crate::{ir::Type, value::Packed};

    fn counted(value: &Value, logical: bool) -> u64 {
        let mut count = 0;
        let mut pay = |units| {
            count += units;
            Ok::<(), core::convert::Infallible>(())
        };
        assert!(scan_data(value, &mut pay, logical).unwrap());
        count
    }

    #[test]
    fn logical_scan_ignores_pack_evidence_but_construction_keeps_its_fast_path()
    {
        let payload = Value::Tuple(Rc::new(alloc::vec![Value::Int(7)]));
        let checked = Value::Packed(Rc::new(Packed::checked(
            Type::Unit,
            Type::Unit,
            payload.clone(),
            alloc::vec![],
        )));
        let descriptive = Value::Packed(Rc::new(
            Packed::from_data(Type::Unit, Type::Unit, &payload).unwrap(),
        ));
        assert_eq!(checked, descriptive);
        assert_eq!(counted(&checked, true), 4);
        assert_eq!(counted(&descriptive, true), 4);
        assert_eq!(counted(&descriptive, false), 1);
        let mut nested = descriptive;
        for _ in 0..96 {
            nested = Value::Packed(Rc::new(
                Packed::from_data(Type::Unit, Type::Unit, &nested).unwrap(),
            ));
        }
        assert_eq!(counted(&nested, false), 1);
        assert_eq!(counted(&nested, true), 100);
    }

    #[test]
    fn logical_scan_keeps_shared_dags_bounded_and_pays_before_pushing() {
        let mut value = Value::Int(7);
        for _ in 0..48 {
            value = Value::Tuple(Rc::new(alloc::vec![value.clone(), value]));
        }
        let whole = counted(&value, true);
        assert_eq!(whole, 193);
        for allowance in [0, whole - 1, whole] {
            let mut left = allowance;
            let result = logical_data_only(&value, &mut |units| {
                if left < units {
                    left = 0;
                    return Err(());
                }
                left -= units;
                Ok(())
            });
            assert_eq!(
                result,
                if allowance == whole {
                    Ok(true)
                } else {
                    Err(())
                }
            );
            assert_eq!(left, 0);
        }
    }

    /// Search and Allocation units of one bounded scan.
    fn searched(value: &Value) -> (u64, u64) {
        let (mut search, mut allocation) = (0, 0);
        assert!(bounded_data_only(
            value,
            &mut |kind, units| {
                match kind {
                    DataCharge::Search => search += units,
                    DataCharge::Allocation => allocation += units,
                    _ => (),
                }
                Ok::<(), core::convert::Infallible>(())
            },
            true,
        )
        .unwrap());
        (search, allocation)
    }

    #[test]
    fn bounded_scan_pays_one_search_per_lookup_not_per_comparison() {
        for n in [1_u64, 64, 4096] {
            let distinct = Value::Seq(Rc::new(
                (0..n)
                    .map(|i| {
                        Value::Tuple(Rc::new(alloc::vec![Value::Int(
                            i64::try_from(i).unwrap()
                        )]))
                    })
                    .collect(),
            ));
            // The root Seq is one more allocation and one more lookup.
            assert_eq!(searched(&distinct), (n + 1, n + 1));
            let shared = Value::Tuple(Rc::new(alloc::vec![Value::Int(7)]));
            let shared =
                Value::Seq(Rc::new((0..n).map(|_| shared.clone()).collect()));
            assert_eq!(searched(&shared), (n + 1, 2));
        }
    }
}

/// Owned predicate syntax, always destroyed without recursive tree drops.
#[derive(Default)]
pub(crate) struct Predicates(pub(crate) Vec<crate::ir::Predicate>);
impl Predicates {
    pub(crate) fn drain(predicate: &mut crate::ir::Predicate) {
        drop(Self(alloc::vec![core::mem::replace(
            predicate,
            crate::ir::Predicate::All(Vec::new())
        )]));
    }
}
impl fmt::Debug for Predicates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PredicateForest")
    }
}
impl Drop for Predicates {
    fn drop(&mut self) {
        use crate::ir::Predicate;
        while let Some(predicate) = self.0.pop() {
            match predicate {
                Predicate::All(parts) | Predicate::Any(parts) => {
                    self.0.extend(parts);
                }
                Predicate::Function { parameter, result } => {
                    self.0.push(*parameter);
                    self.0.push(*result);
                }
                Predicate::Not(inner) => self.0.push(*inner),
                Predicate::Test { meanings, .. } => drop(Forest(meanings)),
                Predicate::Nonzero { .. } => (),
            }
        }
    }
}

#[cfg(test)]
mod value_owner_tests {
    extern crate std;
    use super::*;
    #[test]
    fn original_closure_last_rc_drop_protects_captured_and_filled_aliases() {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                for guarded_first in [true, false] {
                    let leaf = Rc::new(alloc::vec![Value::Int(7)]);
                    let weak_leaf = Rc::downgrade(&leaf);
                    let mut value = Value::Seq(leaf);
                    let mut ty = Type::Unit;
                    for _ in 0..20_000 {
                        value = Value::Tuple(Rc::new(alloc::vec![value]));
                        ty = Type::Not(alloc::boxed::Box::new(ty));
                    }
                    let closure = Rc::new(super::super::Closure {
                        body: 0,
                        captures: alloc::vec![value.clone()],
                        filled: alloc::vec![value],
                        meanings: alloc::vec![ty],
                        guards: Vec::new(),
                    });
                    let weak_closure = Rc::downgrade(&closure);
                    let alias = Value::Function(Rc::clone(&closure));
                    if guarded_first {
                        drop(Values(alloc::vec![alias]));
                        assert_eq!(closure.captures.len(), 1);
                        assert_eq!(closure.filled.len(), 1);
                        assert!(weak_leaf.upgrade().is_some());
                        drop(closure); // The original ordinary final Rc owner.
                    } else {
                        drop(closure);
                        assert!(
                            weak_closure.upgrade().is_some()
                                && weak_leaf.upgrade().is_some()
                        );
                        drop(Values(alloc::vec![alias]));
                    }
                    assert!(
                        weak_closure.upgrade().is_none()
                            && weak_leaf.upgrade().is_none()
                    );
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn deep_container_owners_preserve_both_shared_alias_orders() {
        std::thread::Builder::new().stack_size(64 * 1024).spawn(|| {
            for alias_first in [false, true] {
                let leaf = Rc::new(alloc::vec![Value::Unit]);
                let weak = Rc::downgrade(&leaf);
                let alias = Value::Seq(leaf);
                let mut value = alias.clone();
                let meaning = Rc::new(super::super::Meaning::new(Type::Unit));
                for n in 0..20_000 {
                    value = match n % 5 {
                        0 => Value::Tuple(Rc::new(alloc::vec![value])),
                        1 => Value::Seq(Rc::new(alloc::vec![value])),
                        2 => Value::Record(Rc::new(super::super::Record { meaning: 0, constructor: 0, fields: alloc::vec![value] })),
                        3 => Value::Function(Rc::new(super::super::Closure { body: 0, captures: alloc::vec![value.clone()], filled: alloc::vec![value], meanings: Vec::new(), guards: Vec::new() })),
                        // Cleanup stress only: this value is never admitted or executed.
                        _ => Value::Packed(Rc::new(super::super::Packed { source: Rc::clone(&meaning), target: Rc::clone(&meaning), value, association: None })),
                    };
                }
                if alias_first {
                    drop(Values(alloc::vec![alias]));
                    assert!(weak.upgrade().is_some());
                    drop(Values(alloc::vec![value]));
                } else {
                    drop(Values(alloc::vec![value]));
                    assert!(matches!(&alias, Value::Seq(parts) if parts.len() == 1 && parts[0] == Value::Unit));
                    drop(Values(alloc::vec![alias]));
                }
                assert!(weak.upgrade().is_none());
            }
        }).unwrap().join().unwrap();
    }
}
