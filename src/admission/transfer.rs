//! Private owned snapshots; source pointers are never packet contents.
use super::{CheckedMachine, Locator, Profile, RunError, RunLimits, RunMeter};
use crate::value::{BigInt, Closure, Meaning, Packed, Record, Value};
use alloc::{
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
/// Measured with Rust 1.98.1, 64-bit debug builds, including checked
/// Prelude evidence. Independent fresh export/import meters were checked
/// against external cumulative allocator requests including reallocations;
/// import excludes profile construction.
/// Import is the minimum successful allowance from exact/one-less binary
/// boundary search. Packet bytes count structured content, not wire length.
///
/// | Program | Packet bytes | Export | Import |
/// | --- | ---: | ---: | ---: |
/// | Captured Text closure | 5,155,709 | 144,881,434 | 170,742,419 |
/// | Integer identity | 5,150,813 | 144,006,757 | 145,593,868 |
/// | Standard `wc.fipe` | 6,193,848 | 166,207,110 | 373,473,965 |
/// | Prelude map/filter/sort | 5,178,070 | 164,260,654 | 252,801,091 |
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
    /// Callable packets retain checked type and catalog evidence used by the
    /// destination gate and VM, including Prelude.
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
    contents: Contents,
    charges: TransferCharges,
}

#[expect(
    clippy::large_enum_variant,
    reason = "keep the metered, move-only source graph inline in its packet"
)]
enum Contents {
    Source(source::Snapshot),
    Data(source::Data),
}
#[cfg(test)]
impl Contents {
    const fn source_mut(&mut self) -> &mut source::Snapshot {
        let Self::Source(snapshot) = self else {
            panic!("source packet")
        };
        snapshot
    }
    const fn data_mut(&mut self) -> &mut source::Data {
        let Self::Data(data) = self else {
            panic!("data packet")
        };
        data
    }
}
impl TransferPacket {
    const fn matches_content(&self, meter: &Meter) -> bool {
        self.charges.bytes == meter.used.bytes
            && self.charges.payload == meter.used.payload
            && self.charges.depth == meter.used.depth
    }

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

fn invalid() -> TransferError {
    TransferError::InvalidPacket {
        at: Locator::default(),
    }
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
    // Data accounts for each backing once and each root/child occurrence once.
    // A scalar field or typed ordinal is part of that prepaid occurrence.
    data_only: bool,
    // A cache meter charges nothing: the store is trusted like the binary.
    // It still bounds depth, so whatever freezes also thaws.
    trusted: bool,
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
            data_only: false,
            trusted: false,
            allocations,
        };
        meter.add(TransferBound::Allocations, allocation)?;
        // Iterative root/failure guards start with a Value worklist.
        meter.allocation::<Value>(4)?;
        meter.add(TransferBound::Roots, 1)?;
        meter.add(TransferBound::Bytes, HEADER)?;
        Ok(meter)
    }
    /// This meter, charging no transfer quota from now on.
    pub(crate) const fn trusted(mut self) -> Self {
        self.trusted = true;
        self
    }
    pub(crate) fn add(
        &mut self,
        bound: TransferBound,
        count: usize,
    ) -> Result<(), TransferError> {
        if self.trusted {
            return Ok(());
        }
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
        if self.trusted {
            return Ok(());
        }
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
        if self.trusted {
            values.reserve(additional);
            return Ok(());
        }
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
        if self.trusted {
            return Ok(());
        }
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
        if self.trusted {
            return Ok(());
        }
        self.run.transfer_charge(super::Charges {
            nodes: 1,
            work: 1,
            ..super::Charges::default()
        })?;
        Ok(())
    }

    pub(crate) fn edges(&self, count: usize) -> Result<(), TransferError> {
        if self.trusted {
            return Ok(());
        }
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

#[cfg(test)]
fn freeze(
    value: &Value,
    limits: TransferLimits,
) -> Result<TransferPacket, TransferError> {
    freeze_data(value, Meter::new(limits)?)
}

fn freeze_data(
    value: &Value,
    mut meter: Meter,
) -> Result<TransferPacket, TransferError> {
    let contents =
        Contents::Data(source::Data::freeze_data(value, &mut meter)?);
    Ok(TransferPacket {
        schema: SCHEMA,
        build: core::any::TypeId::of::<TransferBuild>(),
        contents,
        charges: meter.finish(),
    })
}

#[cfg(test)]
fn thaw(
    packet: &mut TransferPacket,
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
    packet: &mut TransferPacket,
    meter: &mut Meter,
) -> Result<Value, TransferError> {
    let Contents::Data(data) = &mut packet.contents else {
        return Err(invalid());
    };
    let mut value = source::Owner::new(data.thaw_data(meter)?);
    if !packet.matches_content(meter) {
        return Err(invalid());
    }
    Ok(value.take())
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
            return freeze_data(&root.value, meter);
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
            contents: Contents::Source(source),
            charges: meter.finish(),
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
        mut packet: TransferPacket,
        profile: Rc<Profile<'p, H, R>>,
        fuel: Option<u64>,
        limits: TransferLimits,
    ) -> Result<(Self, TransferRoot), ImportFailure> {
        if matches!(packet.contents, Contents::Source(_)) {
            let staged = (|| {
                if packet.schema != SCHEMA
                    || packet.build != core::any::TypeId::of::<TransferBuild>()
                {
                    return Err(invalid());
                }
                let Contents::Source(snapshot) = &mut packet.contents else {
                    return Err(invalid());
                };
                let mut meter = Meter::new(limits)?;
                let run = source::Owner::new(snapshot.thaw(&mut meter)?);
                if !packet.matches_content(&meter) {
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
                        None,
                        run.get().code.program.tables.borrow().has_resources,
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
            let value = source::Owner::new(thaw_data(&mut packet, &mut meter)?);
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

/// A whole machine environment, captured in memory: every prepared global
/// and the code it runs, bound to the producer that checked that code.
///
/// The weak reference keeps only the producer's allocation, so no other
/// producer can take its address while the capture lives.
pub struct Capture {
    snapshot: source::Snapshot,
    producer: Weak<super::producer::Producer>,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the checkpoint container builds on these")
)]
impl<'p, H, R> CheckedMachine<'p, H, R> {
    /// Capture this idle machine's whole environment, without effects.
    ///
    /// # Errors
    /// `RunPaused` unless idle; `InvalidCall` without a full installed
    /// environment; `StaleContext` for a global whose definition or code
    /// is unset, withdrawn or regenerated in its producer; `Affinity` for a
    /// resource-valued global; transfer quota refusals.
    pub(crate) fn capture(
        &self,
        limits: TransferLimits,
    ) -> Result<Capture, TransferError> {
        let mut meter = Meter::new(limits)?;
        let run = source::Owner::new(
            meter.observe(|meter| self.capture_using(meter))?,
        );
        let snapshot = source::Snapshot::freeze(run.get(), &mut meter)?;
        Ok(Capture {
            snapshot,
            producer: Rc::downgrade(&run.get().code.owner),
        })
    }

    /// Rebuild a captured environment as a fresh idle machine over
    /// `profile`. `code` is an executable of the captured producer, which
    /// later lines of the same session then join.
    ///
    /// # Errors
    /// `StaleContext` for another producer's `code`, or for a global whose
    /// definition or code that producer has since withdrawn or
    /// regenerated; proof refusals of `profile`; transfer quota refusals.
    /// Each precedes any effect, and the capture stays intact.
    pub(crate) fn restore(
        capture: &mut Capture,
        code: &super::Executable,
        profile: Rc<Profile<'p, H, R>>,
        fuel: Option<u64>,
        limits: TransferLimits,
    ) -> Result<Self, TransferError> {
        if capture.producer.as_ptr() != Rc::as_ptr(&code.0.owner) {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            }
            .into());
        }
        let mut meter = Meter::new(limits)?;
        let run = source::Owner::new(capture.snapshot.thaw(&mut meter)?);
        meter.inspect(|meter| {
            meter.observe(|meter| {
                Self::restore_using(run.get(), code, profile, fuel, meter)
            })
        })
    }
}

#[cfg(test)]
mod tests;
