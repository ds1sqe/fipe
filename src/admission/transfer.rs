//! Private owned snapshots; source pointers are never packet contents.
use super::{CheckedMachine, Locator, Profile, RunError, RunLimits, RunMeter};
use crate::value::{BigInt, Closure, Meaning, Packed, Record, Value};
use alloc::{
    collections::BTreeMap,
    rc::{Rc, Weak},
    string::String,
    vec::Vec,
};

const SCHEMA: u64 = 1;
const HEADER: usize = 9 + core::mem::size_of::<core::any::TypeId>();
struct TransferBuild;
mod copy;
pub mod source;

/// Independent logical transfer quotas. These confer no execution authority
/// and do not bound allocator overhead, RSS, CPU time or latency.
///
/// The 512 MiB allocation default covers the measured checked callable builds.
/// Larger builds need an explicitly larger allowance. Other transfer defaults
/// are 64 MiB each for packet bytes and decoded payload, depth 256, and 65,536
/// roots; ordinary graph/work quotas apply independently.
///
/// Controlled buffers prepay capacities and element layouts, including type
/// copy/fit buffers, boxes and limbs. Appended vectors prepay four slots per
/// element (minimum four, or eight for bytes) for cumulative reallocations.
/// Prepaid copier/index/traversal counter reservations bypass the observer;
/// opaque proof callbacks retain its conservative 512-byte slots (eight per
/// node/member, four per edge) and 64 bytes per work unit. Both methods share
/// the same ledger and reserve before allocation. Ordinary admission has no
/// transfer observer.
///
/// Non-finite floats, non-canonical Big integers and malformed creation
/// generation/revision counters refuse [`TransferError::InvalidPacket`].
///
/// Measured with Rust 1.98.1, 64-bit release builds, including full checked
/// Prelude evidence. Independent fresh export/import meters were checked
/// against external cumulative allocator requests including reallocations;
/// import excludes profile construction.
/// Import is the minimum successful allowance from exact/one-less binary
/// boundary search. Packet bytes count structured content, not wire length.
///
/// | Program | Packet bytes | Export | Import |
/// | --- | ---: | ---: | ---: |
/// | Captured Text closure | 5,181,979 | 144,409,785 | 157,333,338 |
/// | Integer identity | 5,179,167 | 144,112,560 | 145,641,855 |
/// | Standard `wc.fipe` | 6,277,386 | 166,930,736 | 374,064,871 |
/// | Prelude map/filter/sort | 5,206,585 | 165,356,674 | 253,330,503 |
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferLimits {
    /// Ordinary graph, comparison and work quotas for this attempt.
    pub run: RunLimits,
    /// Logical structured packet bytes, including its source evidence.
    pub bytes: usize,
    /// Logical reconstructed payload bytes, excluding reference headers.
    pub payload: usize,
    /// Conservative logical cumulative allowance, reserved before allocation,
    /// including temporary storage; not allocator bytes or resident memory.
    /// Even a small callable costs about 144 MB (138 MiB) because it retains
    /// complete checked source, type and catalog evidence, including Prelude.
    pub allocations: usize,
    /// Maximum value, type or predicate path depth, including aliased paths.
    pub depth: usize,
    /// Number of retained roots, including selected constants and globals.
    pub roots: usize,
}
impl Default for TransferLimits {
    fn default() -> Self {
        Self {
            run: RunLimits::default(),
            bytes: 64 * 1024 * 1024,
            payload: 64 * 1024 * 1024,
            allocations: 512 * 1024 * 1024,
            depth: 256,
            roots: 65_536,
        }
    }
}

/// The independent transfer quota that refused an attempt; never a permit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferBound {
    /// Logical structured snapshot bytes.
    Bytes,
    /// Logical decoded content bytes.
    Payload,
    /// Conservative allocation-request charge.
    Allocations,
    /// Deepest value/type/predicate path.
    Depth,
    /// Retained value, constant and global roots.
    Roots,
}

/// Logical charges of a successful export. Counts describe the owned graph,
/// not physical memory copies or execution authority on another machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransferCharges {
    /// Graph and work charges; these are not VM fuel.
    pub run: super::Charges,
    /// Logical structured snapshot bytes.
    pub bytes: usize,
    /// Logical decoded content bytes.
    pub payload: usize,
    /// Conservative allocation-request charge.
    pub allocations: usize,
    /// Deepest encountered path, including aliases.
    pub depth: usize,
    /// Retained roots.
    pub roots: usize,
}

/// A pure transfer refusal. Successful source admission never substitutes for
/// the destination's checked execution gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferError {
    /// An existing checked-state, provenance or admission refusal.
    Run(RunError),
    /// Private structure, build or immutable graph correspondence is invalid.
    InvalidPacket { at: Locator },
    /// A real owner-affine resource occurs in the selected graph.
    Affinity { at: Locator },
    /// An independent transfer quota was exceeded before the refused work.
    LimitExceeded { bound: TransferBound, at: Locator },
}
impl From<RunError> for TransferError {
    fn from(error: RunError) -> Self {
        Self::Run(error)
    }
}
impl From<super::RunBound> for TransferError {
    fn from(bound: super::RunBound) -> Self {
        Self::Run(bound.into())
    }
}

/// An explicitly retained, immutable successful result, bound to one checked
/// machine. It cannot authenticate an arbitrary public Value or Program.
pub struct TransferRoot {
    owner: Rc<()>,
    value: Value,
    origin: Option<super::Executable>,
}
impl Drop for TransferRoot {
    fn drop(&mut self) {
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.value,
            Value::Unit,
        ));
    }
}

/// A move-only private same-build snapshot.
///
/// Only authenticated checked ownership can create it; it contains no Machine,
/// handler or Rc allocation.
/// Sending a packet does not admit a destination run or grant host resources.
///
/// ```
/// fn requires_send<T: Send>() {}
/// requires_send::<fipe::admission::TransferPacket>();
/// ```
///
/// A checked machine remains local to its owner thread:
/// ```compile_fail
/// fn requires_send<T: Send>() {}
/// requires_send::<fipe::admission::CheckedMachine<'static, (), ()>>();
/// ```
///
/// Values backed by Rc are not a transport substitute:
/// ```compile_fail
/// fn requires_send<T: Send>() {}
/// requires_send::<std::rc::Rc<fipe::value::Value>>();
/// ```
pub struct TransferPacket {
    schema: u64,
    build: core::any::TypeId,
    root: Atom,
    nodes: Vec<Node>,
    charges: TransferCharges,
    source: Option<source::Snapshot>,
}
impl TransferPacket {
    /// Inspect logical export costs without exposing mutable snapshot data or
    /// granting authority to invoke its code.
    #[must_use]
    pub const fn charges(&self) -> TransferCharges {
        self.charges
    }
}

/// A failed transaction owns the unchanged original packet. No destination
/// machine or host effects are published on failure.
pub struct ImportFailure {
    packet: TransferPacket,
    error: TransferError,
}
impl ImportFailure {
    /// Recover ownership for another attempt; the error carries no run permit.
    #[must_use]
    pub fn into_parts(self) -> (TransferPacket, TransferError) {
        (self.packet, self.error)
    }
}

// A weak receipt authenticates the exact terminal allocation without retaining
// a large result past the lifetime the ordinary VM/caller already gives it.
pub(super) enum Terminal {
    Unit,
    Int(i64),
    F32(f32),
    F64(f64),
    Big(Weak<BigInt>),
    Text(Weak<String>),
    Seq(Weak<Vec<Value>>),
    Tuple(Weak<Vec<Value>>),
    Record(Weak<Record>),
    Function(Weak<Closure>),
    Meaning(Weak<Meaning>),
    Packed(Weak<Packed>),
    Resource(Weak<crate::value::resource::ResourceRef>),
}
impl Terminal {
    pub(super) fn new(value: &Value) -> Self {
        match value {
            Value::Unit => Self::Unit,
            Value::Int(v) => Self::Int(*v),
            Value::F32(v) => Self::F32(*v),
            Value::F64(v) => Self::F64(*v),
            Value::Big(v) => Self::Big(Rc::downgrade(v)),
            Value::Text(v) => Self::Text(Rc::downgrade(v)),
            Value::Seq(v) => Self::Seq(Rc::downgrade(v)),
            Value::Tuple(v) => Self::Tuple(Rc::downgrade(v)),
            Value::Record(v) => Self::Record(Rc::downgrade(v)),
            Value::Function(v) => Self::Function(Rc::downgrade(v)),
            Value::Meaning(v) => Self::Meaning(Rc::downgrade(v)),
            Value::Packed(v) => Self::Packed(Rc::downgrade(v)),
            Value::Resource(v) => Self::Resource(Rc::downgrade(v)),
        }
    }
    fn value(&self) -> Option<Value> {
        Some(match self {
            Self::Unit => Value::Unit,
            Self::Int(v) => Value::Int(*v),
            Self::F32(v) => Value::F32(*v),
            Self::F64(v) => Value::F64(*v),
            Self::Big(v) => Value::Big(v.upgrade()?),
            Self::Text(v) => Value::Text(v.upgrade()?),
            Self::Seq(v) => Value::Seq(v.upgrade()?),
            Self::Tuple(v) => Value::Tuple(v.upgrade()?),
            Self::Record(v) => Value::Record(v.upgrade()?),
            Self::Function(v) => Value::Function(v.upgrade()?),
            Self::Meaning(v) => Value::Meaning(v.upgrade()?),
            Self::Packed(v) => Value::Packed(v.upgrade()?),
            Self::Resource(v) => Value::Resource(v.upgrade()?),
        })
    }
}

#[derive(Clone, Copy)]
enum Atom {
    Unit,
    Int(i64),
    F32(u32),
    F64(u64),
    Big(usize),
    Text(usize),
    Seq(usize),
    Tuple(usize),
}
enum Node {
    Big(BigInt),
    Text(String),
    Values(Vec<Atom>),
}

fn invalid() -> TransferError {
    TransferError::InvalidPacket {
        at: Locator::default(),
    }
}
fn incomplete() -> TransferError {
    RunError::Incomplete {
        at: Locator::default(),
    }
    .into()
}

fn canonical_big(negative: bool, magnitude: &crate::token::Magnitude) -> bool {
    !magnitude.to_u64().is_some_and(|number| {
        if negative {
            number <= 1_u64 << 63
        } else {
            i64::try_from(number).is_ok()
        }
    })
}
fn bounded(bound: TransferBound) -> TransferError {
    TransferError::LimitExceeded {
        bound,
        at: Locator::default(),
    }
}

pub struct Meter {
    pub(super) run: Rc<RunMeter>,
    limits: TransferLimits,
    used: TransferCharges,
    inspecting: bool,
    allocations: Rc<super::limits::TransferAllocations>,
}
impl Meter {
    pub(crate) fn new(limits: TransferLimits) -> Result<Self, TransferError> {
        let allocation = core::mem::size_of::<RunMeter>()
            + core::mem::size_of::<super::limits::TransferAllocations>()
            + 4 * core::mem::size_of::<usize>();
        if allocation > limits.allocations {
            return Err(bounded(TransferBound::Allocations));
        }
        let allocations = Rc::new(super::limits::TransferAllocations::new(
            limits.allocations,
        ));
        let mut meter = Self {
            run: Rc::new(RunMeter::for_transfer(
                limits.run,
                Rc::clone(&allocations),
            )),
            limits,
            used: TransferCharges::default(),
            inspecting: false,
            allocations,
        };
        meter.add(TransferBound::Allocations, allocation)?;
        // Iterative root/failure guards start with a Value worklist.
        meter.allocation::<Value>(4)?;
        meter.add(TransferBound::Roots, 1)?;
        meter.add(TransferBound::Bytes, HEADER)?;
        Ok(meter)
    }
    pub(crate) fn add(
        &mut self,
        bound: TransferBound,
        count: usize,
    ) -> Result<(), TransferError> {
        if bound == TransferBound::Allocations {
            return self
                .allocations
                .reserve(count)
                .map_err(|()| bounded(bound));
        }
        if self.inspecting
            && matches!(bound, TransferBound::Bytes | TransferBound::Payload)
        {
            return Ok(());
        }
        let (used, limit) = match bound {
            TransferBound::Bytes => (&mut self.used.bytes, self.limits.bytes),
            TransferBound::Payload => {
                (&mut self.used.payload, self.limits.payload)
            }
            TransferBound::Allocations => {
                unreachable!("shared allocation ledger")
            }
            TransferBound::Roots => (&mut self.used.roots, self.limits.roots),
            TransferBound::Depth => return Err(invalid()),
        };
        *used = used
            .checked_add(count)
            .filter(|n| *n <= limit)
            .ok_or_else(|| bounded(bound))?;
        Ok(())
    }
    pub(crate) fn depth(&mut self, depth: usize) -> Result<(), TransferError> {
        if depth > self.limits.depth {
            return Err(bounded(TransferBound::Depth));
        }
        self.used.depth = self.used.depth.max(depth);
        Ok(())
    }
    pub(crate) fn allocation<T>(
        &mut self,
        count: usize,
    ) -> Result<(), TransferError> {
        let bytes = core::mem::size_of::<T>()
            .checked_mul(count)
            .ok_or_else(|| bounded(TransferBound::Allocations))?;
        self.add(TransferBound::Allocations, bytes)
    }
    pub(crate) fn payload<T>(
        &mut self,
        count: usize,
    ) -> Result<(), TransferError> {
        self.add(
            TransferBound::Payload,
            core::mem::size_of::<T>()
                .checked_mul(count)
                .ok_or_else(|| bounded(TransferBound::Payload))?,
        )
    }
    pub(crate) fn inspect<T>(
        &mut self,
        inspect: impl FnOnce(&mut Self) -> Result<T, TransferError>,
    ) -> Result<T, TransferError> {
        let previous = self.inspecting;
        self.inspecting = true;
        let result = inspect(self);
        self.inspecting = previous;
        result
    }
    pub(crate) fn observe<T>(
        &mut self,
        operation: impl FnOnce(&mut Self) -> Result<T, TransferError>,
    ) -> Result<T, TransferError> {
        struct Restore(Rc<super::limits::TransferAllocations>, bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                self.0.observing.set(self.1);
            }
        }
        let restore = Restore(
            Rc::clone(&self.allocations),
            self.allocations.observing.replace(true),
        );
        let result = operation(self);
        let exhausted = restore.0.exhausted.get();
        drop(restore);
        if exhausted {
            Err(bounded(TransferBound::Allocations))
        } else {
            result
        }
    }
    pub(crate) fn identity_work(
        &self,
        length: usize,
    ) -> Result<(), TransferError> {
        self.run.transfer_identity_work(length)?;
        Ok(())
    }
    pub(crate) fn identity_insert<K, V>(
        &mut self,
        length: usize,
    ) -> Result<(), TransferError> {
        self.identity_work(length)?;
        // Insert-only B-trees have at most one nonempty node per key. Prepay
        // a full node (keys, values, edges and header) for each new identity.
        self.allocation::<(K, V, usize, usize)>(16)
    }

    pub(crate) fn grow<T>(
        &mut self,
        values: &mut Vec<T>,
        additional: usize,
    ) -> Result<(), TransferError> {
        let needed = values
            .len()
            .checked_add(additional)
            .ok_or_else(|| bounded(TransferBound::Allocations))?;
        if needed > values.capacity() {
            let requested = needed.max(
                values
                    .capacity()
                    .checked_mul(2)
                    .ok_or_else(|| bounded(TransferBound::Allocations))?,
            );
            self.allocation::<T>(requested)?;
            self.work(values.len())?;
            values.reserve_exact(requested - values.len());
        }
        Ok(())
    }
    pub(crate) fn work(&self, amount: usize) -> Result<(), TransferError> {
        self.run.transfer_charge(super::Charges {
            work: u64::try_from(amount).map_err(|_| super::RunBound::Work)?,
            ..super::Charges::default()
        })?;
        Ok(())
    }
    pub(crate) fn finish(mut self) -> TransferCharges {
        self.used.run = self.run.charges();
        self.used.allocations = self.allocations.used.get();
        self.used
    }

    pub(crate) fn node(&self) -> Result<(), TransferError> {
        self.run.transfer_charge(super::Charges {
            nodes: 1,
            work: 1,
            ..super::Charges::default()
        })?;
        Ok(())
    }

    pub(crate) fn edges(&self, count: usize) -> Result<(), TransferError> {
        self.run.transfer_charge(super::Charges {
            edges: count,
            work: u64::try_from(count).unwrap_or(u64::MAX),
            ..super::Charges::default()
        })?;
        Ok(())
    }

    pub(crate) fn scalars<T: Copy>(
        &mut self,
        values: &[T],
    ) -> Result<Vec<T>, TransferError> {
        self.edges(values.len())?;
        self.work(values.len())?;
        self.add(
            TransferBound::Bytes,
            core::mem::size_of::<T>()
                .checked_mul(values.len())
                .and_then(|n| n.checked_add(8))
                .ok_or_else(invalid)?,
        )?;
        self.allocation::<T>(values.len())?;
        Ok(values.to_vec())
    }

    pub(crate) fn text(
        &mut self,
        value: &str,
    ) -> Result<String, TransferError> {
        self.reserve_text(value)?;
        Ok(String::from(value))
    }

    pub(crate) fn reserve_text(
        &mut self,
        value: &str,
    ) -> Result<(), TransferError> {
        self.work(value.len())?;
        self.add(
            TransferBound::Bytes,
            value.len().checked_add(8).ok_or_else(invalid)?,
        )?;
        self.add(TransferBound::Payload, value.len())?;
        self.allocation::<u8>(value.len())?;
        Ok(())
    }

    pub(crate) fn origin(
        &mut self,
        origin: &crate::resolve::Origin,
    ) -> Result<crate::resolve::Origin, TransferError> {
        use crate::resolve::Origin as O;
        self.add(TransferBound::Bytes, 1)?;
        Ok(match origin {
            O::This => O::This,
            O::Prelude => O::Prelude,
            O::Commands => O::Commands,
            O::Host(name) => O::Host(self.text(name)?),
            O::File(name) => O::File(self.text(name)?),
            O::Line(line) => {
                self.add(TransferBound::Bytes, 8)?;
                O::Line(*line)
            }
        })
    }
}

// Seq and Tuple deliberately use the same kind and Rc backing key.
fn key(value: &Value) -> Option<(u8, usize)> {
    match value {
        Value::Big(v) => Some((0, Rc::as_ptr(v) as usize)),
        Value::Text(v) => Some((1, Rc::as_ptr(v) as usize)),
        Value::Seq(v) | Value::Tuple(v) => Some((2, Rc::as_ptr(v) as usize)),
        Value::Unit
        | Value::Int(_)
        | Value::F32(_)
        | Value::F64(_)
        | Value::Record(_)
        | Value::Function(_)
        | Value::Meaning(_)
        | Value::Packed(_)
        | Value::Resource(_) => None,
    }
}
fn atom(value: &Value, index: Option<usize>) -> Result<Atom, TransferError> {
    Ok(match value {
        Value::Unit => Atom::Unit,
        Value::Int(v) => Atom::Int(*v),
        Value::F32(v) if v.is_finite() => Atom::F32(v.to_bits()),
        Value::F64(v) if v.is_finite() => Atom::F64(v.to_bits()),
        Value::Big(_) => Atom::Big(index.ok_or_else(invalid)?),
        Value::Text(_) => Atom::Text(index.ok_or_else(invalid)?),
        Value::Seq(_) => Atom::Seq(index.ok_or_else(invalid)?),
        Value::Tuple(_) => Atom::Tuple(index.ok_or_else(invalid)?),
        Value::Resource(_) => {
            return Err(TransferError::Affinity {
                at: Locator::default(),
            })
        }
        Value::F32(_) | Value::F64(_) => return Err(invalid()),
        Value::Record(_)
        | Value::Function(_)
        | Value::Meaning(_)
        | Value::Packed(_) => return Err(incomplete()),
    })
}

type Identities = BTreeMap<(u8, usize), Option<(usize, usize)>>;
enum Visit<'a> {
    Enter(&'a Value, usize),
    Leave(&'a Value, (u8, usize)),
}
fn lookup(
    value: &Value,
    identities: &Identities,
    meter: &Meter,
) -> Result<Option<(usize, usize)>, TransferError> {
    let Some((kind, address)) = key(value) else {
        return Ok(None);
    };
    meter.identity_work(identities.len())?;
    identities
        .get(&(kind, address))
        .copied()
        .flatten()
        .map(Some)
        .ok_or_else(invalid)
}

#[cfg(test)]
fn freeze(
    value: &Value,
    origin: Option<&super::Executable>,
    limits: TransferLimits,
) -> Result<TransferPacket, TransferError> {
    freeze_using(value, origin, Meter::new(limits)?)
}

#[expect(
    clippy::too_many_lines,
    reason = "one postorder walk reserves every allocation before copying its node"
)]
fn freeze_using(
    value: &Value,
    _origin: Option<&super::Executable>,
    mut meter: Meter,
) -> Result<TransferPacket, TransferError> {
    meter.payload::<Value>(1)?;
    let mut identities = Identities::new();
    let mut nodes = Vec::new();
    let mut pending = Vec::new();
    meter.grow(&mut pending, 1)?;
    pending.push(Visit::Enter(value, 1));
    while let Some(visit) = pending.pop() {
        match visit {
            Visit::Enter(value, depth) => {
                meter.depth(depth)?;
                meter.allocation::<Value>(4)?;
                meter.run.edges(1)?;
                meter.add(TransferBound::Bytes, 9)?;
                let Some((kind, address)) = key(value) else {
                    atom(value, None)?;
                    continue;
                };
                meter.identity_work(identities.len())?;
                if let Some(known) = identities.get(&(kind, address)) {
                    let (_, height) = known.ok_or_else(invalid)?;
                    meter.depth(
                        depth
                            .checked_add(height - 1)
                            .ok_or_else(|| bounded(TransferBound::Depth))?,
                    )?;
                    continue;
                }
                meter.run.nodes(1)?;
                meter.identity_insert::<(u8, usize), Option<(usize, usize)>>(
                    identities.len(),
                )?;
                let identity = (kind, address);
                identities.insert(identity, None);
                meter.grow(&mut pending, 1)?;
                pending.push(Visit::Leave(value, identity));
                if let Value::Seq(parts) | Value::Tuple(parts) = value {
                    meter.work(parts.len())?;
                    meter.grow(&mut pending, parts.len())?;
                    let child_depth = depth
                        .checked_add(1)
                        .ok_or_else(|| bounded(TransferBound::Depth))?;
                    pending.extend(
                        parts
                            .iter()
                            .rev()
                            .map(|v| Visit::Enter(v, child_depth)),
                    );
                }
            }
            Visit::Leave(value, identity) => {
                meter.grow(&mut nodes, 1)?;
                let mut height = 1;
                let node = match value {
                    Value::Big(v) => {
                        if !canonical_big(v.negative, &v.magnitude) {
                            return Err(invalid());
                        }
                        meter.payload::<BigInt>(1)?;
                        let bytes = v
                            .magnitude
                            .bit_length()
                            .div_ceil(64)
                            .checked_mul(8)
                            .ok_or_else(invalid)?;
                        meter.work(bytes)?;
                        meter.add(
                            TransferBound::Bytes,
                            bytes.checked_add(9).ok_or_else(invalid)?,
                        )?;
                        meter.add(TransferBound::Payload, bytes)?;
                        meter.allocation::<BigInt>(1)?;
                        meter.allocation::<u8>(bytes)?;
                        Node::Big((**v).clone())
                    }
                    Value::Text(v) => {
                        meter.payload::<String>(1)?;
                        meter.work(v.len())?;
                        meter.add(
                            TransferBound::Bytes,
                            v.len().checked_add(8).ok_or_else(invalid)?,
                        )?;
                        meter.add(TransferBound::Payload, v.len())?;
                        meter.allocation::<u8>(v.len())?;
                        Node::Text((**v).clone())
                    }
                    Value::Seq(v) | Value::Tuple(v) => {
                        meter.payload::<Vec<Value>>(1)?;
                        meter.add(TransferBound::Bytes, 8)?;
                        meter.allocation::<Atom>(v.len())?;
                        meter.add(
                            TransferBound::Payload,
                            core::mem::size_of::<Value>()
                                .checked_mul(v.len())
                                .ok_or_else(invalid)?,
                        )?;
                        let mut children = Vec::with_capacity(v.len());
                        for value in v.iter() {
                            let reference = lookup(value, &identities, &meter)?;
                            height = height.max(
                                reference.map_or(2, |(_, height)| height + 1),
                            );
                            children.push(atom(
                                value,
                                reference.map(|(index, _)| index),
                            )?);
                        }
                        Node::Values(children)
                    }
                    _ => return Err(invalid()),
                };
                meter.identity_work(identities.len())?;
                *identities.get_mut(&identity).ok_or_else(invalid)? =
                    Some((nodes.len(), height));
                nodes.push(node);
            }
        }
    }
    let reference = lookup(value, &identities, &meter)?;
    let root = atom(value, reference.map(|(index, _)| index))?;
    Ok(TransferPacket {
        schema: SCHEMA,
        build: core::any::TypeId::of::<TransferBuild>(),
        root,
        nodes,
        charges: meter.finish(),
        source: None,
    })
}

enum Local {
    Big(Rc<BigInt>),
    Text(Rc<String>),
    Values(Rc<Vec<Value>>),
}
struct Arena(Vec<Local>);
impl Drop for Arena {
    fn drop(&mut self) {
        // Parents were constructed last; children remain owned until their turn.
        while let Some(node) = self.0.pop() {
            if let Local::Values(v) = node {
                crate::value::resource::Values::drain(Value::Seq(v));
            }
        }
    }
}
fn thaw_atom(atom: Atom, local: &[Local]) -> Result<Value, TransferError> {
    Ok(match atom {
        Atom::Unit => Value::Unit,
        Atom::Int(v) => Value::Int(v),
        Atom::F32(v) if f32::from_bits(v).is_finite() => {
            Value::F32(f32::from_bits(v))
        }
        Atom::F64(v) if f64::from_bits(v).is_finite() => {
            Value::F64(f64::from_bits(v))
        }
        Atom::Big(i) => match local.get(i) {
            Some(Local::Big(v)) => Value::Big(Rc::clone(v)),
            _ => return Err(invalid()),
        },
        Atom::Text(i) => match local.get(i) {
            Some(Local::Text(v)) => Value::Text(Rc::clone(v)),
            _ => return Err(invalid()),
        },
        Atom::Seq(i) | Atom::Tuple(i) => match local.get(i) {
            Some(Local::Values(v)) => {
                if matches!(atom, Atom::Seq(_)) {
                    Value::Seq(Rc::clone(v))
                } else {
                    Value::Tuple(Rc::clone(v))
                }
            }
            _ => return Err(invalid()),
        },
        Atom::F32(_) | Atom::F64(_) => return Err(invalid()),
    })
}

fn data_atom_height(
    atom: Atom,
    nodes: &[Node],
    heights: &[usize],
    meter: &mut Meter,
) -> Result<usize, TransferError> {
    meter.work(1)?;
    meter.add(TransferBound::Bytes, 9)?;
    let index = match atom {
        Atom::Unit | Atom::Int(_) => return Ok(1),
        Atom::F32(bits) if f32::from_bits(bits).is_finite() => return Ok(1),
        Atom::F64(bits) if f64::from_bits(bits).is_finite() => return Ok(1),
        Atom::Big(index) if matches!(nodes.get(index), Some(Node::Big(_))) => {
            index
        }
        Atom::Text(index)
            if matches!(nodes.get(index), Some(Node::Text(_))) =>
        {
            index
        }
        Atom::Seq(index) | Atom::Tuple(index)
            if matches!(nodes.get(index), Some(Node::Values(_))) =>
        {
            index
        }
        _ => return Err(invalid()),
    };
    heights.get(index).copied().ok_or_else(invalid)
}

/// Recompute logical content and aliased heights from the private graph. The
/// exporter's recorded charges never substitute for the destination's meter.
fn validate_data(
    packet: &TransferPacket,
    meter: &mut Meter,
) -> Result<(), TransferError> {
    meter.payload::<Value>(1)?;
    let mut heights = Vec::new();
    meter.grow(&mut heights, packet.nodes.len())?;
    for node in &packet.nodes {
        meter.work(1)?;
        let mut height = 1;
        match node {
            Node::Big(value) => {
                meter.payload::<BigInt>(1)?;
                if !canonical_big(value.negative, &value.magnitude) {
                    return Err(invalid());
                }
                let bytes = value
                    .magnitude
                    .bit_length()
                    .div_ceil(64)
                    .checked_mul(8)
                    .ok_or_else(invalid)?;
                meter.add(
                    TransferBound::Bytes,
                    bytes.checked_add(9).ok_or_else(invalid)?,
                )?;
                meter.add(TransferBound::Payload, bytes)?;
            }
            Node::Text(value) => {
                meter.payload::<String>(1)?;
                meter.add(
                    TransferBound::Bytes,
                    value.len().checked_add(8).ok_or_else(invalid)?,
                )?;
                meter.add(TransferBound::Payload, value.len())?;
            }
            Node::Values(values) => {
                meter.payload::<Vec<Value>>(1)?;
                meter.add(TransferBound::Bytes, 8)?;
                meter.add(
                    TransferBound::Payload,
                    core::mem::size_of::<Value>()
                        .checked_mul(values.len())
                        .ok_or_else(invalid)?,
                )?;
                for atom in values {
                    let child = data_atom_height(
                        *atom,
                        &packet.nodes,
                        &heights,
                        meter,
                    )?;
                    height =
                        height.max(child.checked_add(1).ok_or_else(invalid)?);
                }
            }
        }
        heights.push(height);
    }
    let depth = data_atom_height(packet.root, &packet.nodes, &heights, meter)?;
    meter.depth(depth)?;
    if packet.charges.bytes != meter.used.bytes
        || packet.charges.payload != meter.used.payload
        || packet.charges.depth != depth
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
fn thaw(
    packet: &TransferPacket,
    limits: TransferLimits,
) -> Result<Value, TransferError> {
    if packet.schema != SCHEMA
        || packet.build != core::any::TypeId::of::<TransferBuild>()
    {
        return Err(invalid());
    }
    let mut meter = Meter::new(limits)?;
    thaw_data(packet, &mut meter)
}

fn thaw_data(
    packet: &TransferPacket,
    meter: &mut Meter,
) -> Result<Value, TransferError> {
    validate_data(packet, meter)?;
    meter.allocation::<Local>(packet.nodes.len())?;
    let mut arena = Arena(Vec::with_capacity(packet.nodes.len()));
    for node in &packet.nodes {
        meter.run.nodes(1)?;
        meter.allocation::<Value>(4)?; // arena's iterative failure cleanup
        let local = match node {
            Node::Big(v) => {
                let bytes = v
                    .magnitude
                    .bit_length()
                    .div_ceil(64)
                    .checked_mul(8)
                    .ok_or_else(invalid)?;
                meter.work(bytes)?;
                meter.allocation::<BigInt>(1)?;
                meter.allocation::<u8>(
                    bytes
                        .checked_add(2 * core::mem::size_of::<usize>())
                        .ok_or_else(invalid)?,
                )?;
                Local::Big(Rc::new(v.clone()))
            }
            Node::Text(v) => {
                meter.work(v.len())?;
                meter.allocation::<String>(1)?;
                meter.allocation::<u8>(
                    v.len()
                        .checked_add(2 * core::mem::size_of::<usize>())
                        .ok_or_else(invalid)?,
                )?;
                Local::Text(Rc::new(v.clone()))
            }
            Node::Values(v) => {
                meter.run.edges(v.len())?;
                meter.allocation::<Value>(v.len())?;
                meter.allocation::<Value>(
                    v.len().checked_mul(4).ok_or_else(invalid)?,
                )?;
                meter.allocation::<Vec<Value>>(1)?;
                meter.allocation::<usize>(2)?;
                let mut values =
                    crate::value::resource::Values(Vec::with_capacity(v.len()));
                for atom in v {
                    values.0.push(thaw_atom(*atom, &arena.0)?);
                }
                Local::Values(Rc::new(core::mem::take(&mut values.0)))
            }
        };
        arena.0.push(local);
    }
    meter.run.edges(1)?;
    thaw_atom(packet.root, &arena.0)
}

impl<'p, H, R> CheckedMachine<'p, H, R> {
    /// Begin an authenticated retained result through the current profile's
    /// checked gate. Data takes no input; a callable takes zero or one remaining
    /// spot. This never executes the source main.
    ///
    /// # Errors
    /// Owner, generation, arity, input, coverage and profile refusals precede
    /// effects and leave the old run intact.
    pub fn begin_root(
        &mut self,
        root: &TransferRoot,
        input: Option<Value>,
        limits: RunLimits,
    ) -> Result<(), RunError> {
        self.enter_root(
            &root.owner,
            &root.value,
            root.origin.as_ref(),
            input,
            limits,
        )
    }

    /// Run a retained result to its first ordinary Host request or terminal
    /// result, after the same gate as [`Self::begin_root`].
    ///
    /// # Errors
    /// The refusals of `begin_root`, then those of `next_stop`.
    pub fn run_root(
        &mut self,
        root: &TransferRoot,
        input: Option<Value>,
        limits: RunLimits,
    ) -> Result<crate::embed::Outcome<Result<Value, crate::vm::Fault>>, RunError>
    {
        self.begin_root(root, input, limits)?;
        self.advance(limits)
    }

    /// Explicitly retain the exact latest successful result for this owner.
    /// A weak terminal receipt alone keeps no result payload alive. It expires
    /// if all ordinary owners drop/detach the value, or another run begins.
    /// This does not convert caller-created Values into authenticated roots.
    ///
    /// # Errors
    /// `InvalidCall` without a still-live successful terminal result.
    pub fn retain_result(&self) -> Result<TransferRoot, RunError> {
        let value = self
            .terminal
            .as_ref()
            .and_then(Terminal::value)
            .ok_or(RunError::InvalidCall)?;
        Ok(TransferRoot {
            owner: Rc::clone(&self.identity),
            value,
            origin: self.terminal_code(),
        })
    }

    /// Snapshot a retained result without effects or source mutation. This
    /// captures the required checked source and environment for nominal and
    /// callable values. Resource ownership cannot enter a packet.
    ///
    /// # Errors
    /// `InvalidCall` for another owner's root; `RunPaused` unless quiescent;
    /// affinity, unsupported graph, structure and independent quota refusals.
    pub fn export(
        &self,
        root: &TransferRoot,
        limits: TransferLimits,
    ) -> Result<TransferPacket, TransferError> {
        if !Rc::ptr_eq(&self.identity, &root.owner) {
            return Err(RunError::InvalidCall.into());
        }
        if !crate::vm::admission::transfer_idle(&self.machine) {
            return Err(RunError::RunPaused.into());
        }
        let mut meter = Meter::new(limits)?;
        let mut source = false;
        meter.observe(|meter| {
            Ok(crate::vm::admission::visit_values(
                &root.value,
                &meter.run,
                |value| {
                    source |= matches!(
                        value,
                        Value::Record(_)
                            | Value::Function(_)
                            | Value::Meaning(_)
                            | Value::Packed(_)
                    );
                    Ok(())
                },
            )?)
        })?;
        if !source {
            return freeze_using(&root.value, None, meter);
        }
        let origin = root.origin.as_ref().ok_or(RunError::InvalidCall)?;
        let run = source::Owner::new(self.transfer_export(
            &root.value,
            origin,
            &mut meter,
        )?);
        let source = source::Snapshot::freeze(run.get(), &mut meter)?;
        Ok(TransferPacket {
            schema: SCHEMA,
            build: core::any::TypeId::of::<TransferBuild>(),
            root: Atom::Unit,
            nodes: Vec::new(),
            charges: meter.finish(),
            source: Some(source),
        })
    }

    /// Reconstruct a fresh owner-local data root without executing source,
    /// initializers or host handlers. No source profile or permit is imported.
    /// The original packet is returned intact on every refusal.
    ///
    /// # Errors
    /// Private schema/structure or independent import quota refusal.
    #[expect(
        clippy::result_large_err,
        reason = "return the original packet on failure without another allocation"
    )]
    pub fn import(
        packet: TransferPacket,
        profile: Rc<Profile<'p, H, R>>,
        fuel: Option<u64>,
        limits: TransferLimits,
    ) -> Result<(Self, TransferRoot), ImportFailure> {
        if let Some(snapshot) = &packet.source {
            let staged = (|| {
                if packet.schema != SCHEMA
                    || packet.build != core::any::TypeId::of::<TransferBuild>()
                    || !packet.nodes.is_empty()
                    || !matches!(packet.root, Atom::Unit)
                {
                    return Err(invalid());
                }
                let mut meter = Meter::new(limits)?;
                let run = source::Owner::new(snapshot.thaw(&mut meter)?);
                if meter.used.bytes != packet.charges.bytes
                    || meter.used.payload != packet.charges.payload
                    || meter.used.depth != packet.charges.depth
                {
                    return Err(invalid());
                }
                let machine = meter.inspect(|meter| {
                    Self::transfer_import(run.get(), profile, fuel, meter)
                })?;
                meter.edges(3)?;
                let root = TransferRoot {
                    owner: Rc::clone(&machine.identity),
                    value: run.get().root.clone(),
                    origin: Some(super::Executable(
                        Rc::clone(&run.get().code),
                        None,
                    )),
                };
                Ok((machine, root))
            })();
            return staged.map_err(|error| ImportFailure { packet, error });
        }
        let staged = (|| {
            if packet.schema != SCHEMA
                || packet.build != core::any::TypeId::of::<TransferBuild>()
            {
                return Err(invalid());
            }
            let mut meter = Meter::new(limits)?;
            let value = source::Owner::new(thaw_data(&packet, &mut meter)?);
            meter.allocation::<usize>(2)?;
            let machine = Self::new(profile, fuel);
            meter.edges(2)?;
            let root = TransferRoot {
                owner: Rc::clone(&machine.identity),
                value: value.get().clone(),
                origin: None,
            };
            Ok((machine, root))
        })();
        staged.map_err(|error| ImportFailure { packet, error })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn prepaid_layout_counters_leave_opaque_proof_observation_active() {
        let mut meter = Meter::new(TransferLimits::default()).unwrap();
        meter
            .observe(|meter| {
                let before = meter.allocations.used.get();
                meter.node()?;
                meter.edges(10_000)?;
                meter.work(10_000)?;
                assert_eq!(meter.allocations.used.get(), before);
                assert!(meter.allocations.observing.get());
                let mut values = Vec::<u64>::new();
                meter.grow(&mut values, 10_000)?;
                assert_eq!(
                    meter.allocations.used.get() - before,
                    10_000 * core::mem::size_of::<u64>()
                );
                meter.run.nodes(1)?;
                assert!(
                    meter.allocations.used.get()
                        > before + 10_000 * core::mem::size_of::<u64>()
                );
                Ok(())
            })
            .unwrap();
        assert!(!meter.allocations.observing.get());
    }

    #[test]
    fn distinct_data_identity_work_scales_below_quadratic() {
        let work = |count| {
            let value = Value::seq(
                (0..count)
                    .map(|index| Value::text(&alloc::format!("{index}")))
                    .collect(),
            );
            freeze(&value, None, TransferLimits::default())
                .unwrap()
                .charges()
                .run
                .work
        };
        let small = work(1000);
        assert!(work(2000) < small * 3);
        assert!(work(10_000) < TransferLimits::default().run.work);
    }

    #[test]
    fn numeric_data_exports_and_imports_enforce_value_invariants() {
        let small = Value::Big(Rc::new(BigInt {
            negative: false,
            magnitude: crate::token::Magnitude::parse("3", 10).unwrap(),
        }));
        assert!(matches!(
            freeze(&small, None, TransferLimits::default()),
            Err(TransferError::InvalidPacket { .. })
        ));
        for value in [Value::F32(f32::NAN), Value::F64(f64::INFINITY)] {
            assert!(matches!(
                freeze(&value, None, TransferLimits::default()),
                Err(TransferError::InvalidPacket { .. })
            ));
        }
        for value in [
            Value::F32(-0.0),
            Value::F32(f32::MAX),
            Value::F64(-0.0),
            Value::F64(f64::MAX),
        ] {
            let packet =
                freeze(&value, None, TransferLimits::default()).unwrap();
            let mut meter = Meter::new(TransferLimits::default()).unwrap();
            let restored = thaw_data(&packet, &mut meter).unwrap();
            match (value, restored) {
                (Value::F32(a), Value::F32(b)) => {
                    assert_eq!(a.to_bits(), b.to_bits());
                }
                (Value::F64(a), Value::F64(b)) => {
                    assert_eq!(a.to_bits(), b.to_bits());
                }
                _ => panic!("float width changed"),
            }
        }
        let mut packet =
            freeze(&Value::F64(1.0), None, TransferLimits::default()).unwrap();
        packet.root = Atom::F64(f64::NAN.to_bits());
        let mut meter = Meter::new(TransferLimits::default()).unwrap();
        assert!(matches!(
            thaw_data(&packet, &mut meter),
            Err(TransferError::InvalidPacket { .. })
        ));
    }

    #[test]
    fn transfer_allocation_observer_shares_explicit_layout_charges() {
        use super::*;
        let operation = |meter: &mut Meter| {
            let mut scratch = Vec::<u64>::new();
            meter.grow(&mut scratch, 3)?;
            meter.observe(|meter| {
                meter.run.nodes(2)?;
                meter.run.edges(3)?;
                meter.run.work(5)?;
                Ok(())
            })?;
            assert!(!meter.allocations.observing.get());
            let before = meter.allocations.used.get();
            // An attached but inactive observer leaves the original run charges.
            meter.run.work(7)?;
            assert_eq!(meter.allocations.used.get(), before);
            Ok(())
        };
        let mut measured = Meter::new(TransferLimits::default()).unwrap();
        operation(&mut measured).unwrap();
        let used = measured.finish();
        assert_eq!(used.run.work, 17);
        for less in [false, true] {
            let mut meter = Meter::new(TransferLimits {
                allocations: used.allocations - usize::from(less),
                ..TransferLimits::default()
            })
            .unwrap();
            let result = operation(&mut meter);
            if less {
                assert!(matches!(
                    result,
                    Err(TransferError::LimitExceeded {
                        bound: TransferBound::Allocations,
                        ..
                    })
                ));
            } else {
                result.unwrap();
                assert_eq!(meter.finish(), used);
            }
        }
        let mut overflow = Meter::new(TransferLimits {
            allocations: usize::MAX,
            run: RunLimits {
                work: u64::MAX,
                ..RunLimits::default()
            },
            ..TransferLimits::default()
        })
        .unwrap();
        assert!(matches!(
            overflow.observe(|meter| Ok(meter.run.work(u64::MAX)?)),
            Err(TransferError::LimitExceeded {
                bound: TransferBound::Allocations,
                ..
            })
        ));
    }
    use super::*;

    #[test]
    fn retained_entry_drivers_handle_immediate_failure() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("io", "pub type resource File").unwrap();
        let mut session = super::super::CheckedSession::new(
            declarations.clone(),
            crate::check::Options::default(),
            super::super::Limits::default(),
            super::super::ProducerLimits::default(),
        )
        .unwrap();
        let crate::embed::Outcome::Done(Ok(report)) = session.line(
            "use io\nkeep: io.File -> io.File = x => x\nf = n => n + 1\nf",
        ) else {
            panic!("checked callable")
        };
        let profile = Rc::new(
            Profile::<(), ()>::new(
                super::super::Interface::check(
                    &declarations,
                    &[],
                    super::super::Limits::default(),
                )
                .unwrap(),
                Vec::new(),
                super::super::ProfileLimits::default(),
            )
            .unwrap(),
        );
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let mut machine = CheckedMachine::new(profile, None);
        let _ = machine
            .run(report.executable().unwrap(), RunLimits::default())
            .unwrap();
        let mut root = machine.retain_result().unwrap();
        let Value::Function(function) = &root.value else {
            panic!("function")
        };
        let mut function = (**function).clone();
        function.filled.push(Value::Int(7));
        root.value = Value::Function(Rc::new(function));
        // Resource-bearing tables charge runtime witness-copy fuel. Filling
        // the last spot avoids input admission and faults at entry itself.
        machine.set_budget(Some(0));
        assert!(matches!(
            machine.run_root(&root, None, RunLimits::default()).unwrap(),
            crate::embed::Outcome::Done(Err(_))
        ));
        machine.set_budget(None);
        assert!(matches!(
            machine.run_root(&root, None, RunLimits::default()).unwrap(),
            crate::embed::Outcome::Done(Ok(Value::Int(8)))
        ));
        machine
            .begin_root(&root, None, RunLimits::default())
            .unwrap();
        assert!(matches!(
            crate::vm::admission::run_installed(&mut machine.machine),
            crate::embed::Outcome::Done(Err(crate::vm::Fault {
                reason: crate::value::Reason::Host(_),
                ..
            }))
        ));
        assert!(matches!(
            machine.run_root(&root, None, RunLimits::default()).unwrap(),
            crate::embed::Outcome::Done(Ok(Value::Int(8)))
        ));
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "inclusive boundaries and recoverable retries cover eight independent quotas"
    )]
    fn import_data_quotas_are_inclusive_and_failure_keeps_packet() {
        let profile = Rc::new(
            Profile::<(), ()>::new(
                super::super::Interface::check(
                    &crate::decl::Declarations::new(),
                    &[],
                    super::super::Limits::default(),
                )
                .unwrap(),
                Vec::new(),
                super::super::ProfileLimits::default(),
            )
            .unwrap(),
        );
        let value = Value::seq(alloc::vec![
            Value::text("λ\0"),
            Value::Tuple(Rc::new(alloc::vec![Value::Int(7)]))
        ]);
        let make = || freeze(&value, None, TransferLimits::default()).unwrap();
        let sample = make();
        let mut meter = Meter::new(TransferLimits::default()).unwrap();
        let decoded =
            source::Owner::new(thaw_data(&sample, &mut meter).unwrap());
        meter.allocation::<usize>(2).unwrap(); // destination identity
        meter.edges(2).unwrap(); // returned owner and value roots
        let charges = meter.finish();
        drop(decoded);
        for index in 0..8 {
            let mut exact = TransferLimits::default();
            match index {
                0 => exact.bytes = charges.bytes,
                1 => exact.payload = charges.payload,
                2 => exact.allocations = charges.allocations,
                3 => exact.depth = charges.depth,
                4 => exact.roots = charges.roots,
                5 => exact.run.nodes = charges.run.nodes,
                6 => exact.run.edges = charges.run.edges,
                7 => exact.run.work = charges.run.work,
                _ => unreachable!(),
            }
            let mut less = exact;
            match index {
                0 => less.bytes -= 1,
                1 => less.payload -= 1,
                2 => less.allocations -= 1,
                3 => less.depth -= 1,
                4 => less.roots -= 1,
                5 => less.run.nodes -= 1,
                6 => less.run.edges -= 1,
                7 => less.run.work -= 1,
                _ => unreachable!(),
            }
            let packet = make();
            let original = packet.charges();
            let Err(failure) =
                CheckedMachine::import(packet, Rc::clone(&profile), None, less)
            else {
                panic!("one less {index}")
            };
            let (packet, error) = failure.into_parts();
            assert_eq!(packet.charges(), original);
            match (index, error) {
                (
                    0,
                    TransferError::LimitExceeded {
                        bound: TransferBound::Bytes,
                        ..
                    },
                )
                | (
                    1,
                    TransferError::LimitExceeded {
                        bound: TransferBound::Payload,
                        ..
                    },
                )
                | (
                    2,
                    TransferError::LimitExceeded {
                        bound: TransferBound::Allocations,
                        ..
                    },
                )
                | (
                    3,
                    TransferError::LimitExceeded {
                        bound: TransferBound::Depth,
                        ..
                    },
                )
                | (
                    4,
                    TransferError::LimitExceeded {
                        bound: TransferBound::Roots,
                        ..
                    },
                )
                | (
                    5,
                    TransferError::Run(RunError::LimitExceeded {
                        bound: super::super::RunBound::Nodes,
                        ..
                    }),
                )
                | (
                    6,
                    TransferError::Run(RunError::LimitExceeded {
                        bound: super::super::RunBound::Edges,
                        ..
                    }),
                )
                | (
                    7,
                    TransferError::Run(RunError::LimitExceeded {
                        bound: super::super::RunBound::Work,
                        ..
                    }),
                ) => (),
                (index, error) => panic!("wrong refusal {index}: {error:?}"),
            }
            let (_machine, imported) = CheckedMachine::import(
                packet,
                Rc::clone(&profile),
                None,
                exact,
            )
            .unwrap_or_else(|failure| {
                panic!("exact {index}: {:?}", failure.into_parts().1)
            });
            assert_eq!(imported.value, value);
        }
    }

    #[test]
    fn malformed_data_edges_and_claimed_sizes_are_recomputed() {
        let interface = super::super::Interface::check(
            &crate::decl::Declarations::new(),
            &[],
            super::super::Limits::default(),
        )
        .unwrap();
        let profile = Rc::new(
            Profile::<(), ()>::new(
                interface,
                Vec::new(),
                super::super::ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut packet = freeze(
            &Value::seq(alloc::vec![Value::text("kept")]),
            None,
            TransferLimits::default(),
        )
        .unwrap();
        let charges = packet.charges;
        packet.charges.bytes = 0;
        let Err(failure) = CheckedMachine::import(
            packet,
            Rc::clone(&profile),
            None,
            TransferLimits::default(),
        ) else {
            panic!("forged size")
        };
        let (mut packet, error) = failure.into_parts();
        assert!(matches!(error, TransferError::InvalidPacket { .. }));
        assert_eq!(packet.charges.bytes, 0);
        packet.charges = charges;
        let last = packet.nodes.len() - 1;
        let Node::Values(values) = &mut packet.nodes[last] else {
            panic!("container")
        };
        values.push(Atom::Seq(last));
        let Err(failure) = CheckedMachine::import(
            packet,
            Rc::clone(&profile),
            None,
            TransferLimits::default(),
        ) else {
            panic!("immutable cycle")
        };
        let (mut packet, error) = failure.into_parts();
        assert!(matches!(error, TransferError::InvalidPacket { .. }));
        let Node::Values(values) = &mut packet.nodes[last] else {
            panic!("container")
        };
        assert!(
            matches!(values.pop(), Some(Atom::Seq(index)) if index == last)
        );
        let Ok((_machine, _root)) = CheckedMachine::import(
            packet,
            profile,
            None,
            TransferLimits::default(),
        ) else {
            panic!("original graph still imports")
        };
    }

    #[test]
    fn aliases_cross_tags_and_distinct_equal_allocations_survive() {
        let shared = Rc::new(alloc::vec![Value::text("λ\0")]);
        let original = Value::seq(alloc::vec![
            Value::Seq(Rc::clone(&shared)),
            Value::Tuple(shared),
            Value::text("same"),
            Value::text("same"),
        ]);
        let packet =
            freeze(&original, None, TransferLimits::default()).unwrap();
        let Value::Seq(result) =
            thaw(&packet, TransferLimits::default()).unwrap()
        else {
            panic!("sequence")
        };
        let (Value::Seq(a), Value::Tuple(b), Value::Text(c), Value::Text(d)) =
            (&result[0], &result[1], &result[2], &result[3])
        else {
            panic!("shape")
        };
        assert!(Rc::ptr_eq(a, b));
        assert!(!Rc::ptr_eq(c, d));
        assert_eq!(a[0], Value::text("λ\0"));
    }

    #[test]
    fn real_packet_reconstructs_values_on_another_thread() {
        extern crate std;
        let packet = std::thread::spawn(|| {
            let value = Value::seq(alloc::vec![
                Value::text("hello λ\0"),
                Value::bytes(&[0, 255]),
                Value::F32(-0.0),
                Value::F64(f64::MIN_POSITIVE),
                Value::integer(
                    false,
                    crate::token::Magnitude::parse("18446744073709551616", 10)
                        .unwrap()
                ),
            ]);
            freeze(&value, None, TransferLimits::default()).unwrap()
        })
        .join()
        .unwrap();
        std::thread::spawn(move || {
            let value = thaw(&packet, TransferLimits::default()).unwrap();
            let Value::Seq(parts) = &value else { panic!("sequence") };
            assert_eq!(parts[0], Value::text("hello λ\0"));
            assert_eq!(parts[1], Value::bytes(&[0, 255]));
            let Value::F32(zero) = parts[2] else { panic!("f32") };
            assert_eq!(zero.to_bits(), (-0.0_f32).to_bits());
            assert_eq!(parts[3], Value::F64(f64::MIN_POSITIVE));
            assert!(matches!(&parts[4], Value::Big(big) if big.magnitude.bit_length() == 65));
            crate::value::resource::Values::drain(value);
        }).join().unwrap();
    }
}
