//! Private owned snapshots; source pointers are never packet contents.
use super::{CheckedMachine, Locator, Profile, RunError, RunLimits};
use crate::ir::owned::Meaning;
use crate::meter::transfer::{
    bounded, invalid, TransferBound, TransferCharges, TransferError,
    TransferLimits, TransferMeter,
};
use crate::meter::RunMeter;
use crate::value::{BigInt, Closure, Packed, Record, Value};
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
    const fn matches_content(&self, meter: &TransferMeter) -> bool {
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

fn canonical_big(negative: bool, magnitude: &crate::token::Magnitude) -> bool {
    !magnitude.to_u64().is_some_and(|number| {
        if negative {
            number <= 1_u64 << 63
        } else {
            i64::try_from(number).is_ok()
        }
    })
}

impl TransferMeter {
    pub(crate) fn new(limits: TransferLimits) -> Result<Self, TransferError> {
        let allocation = core::mem::size_of::<RunMeter>()
            + core::mem::size_of::<crate::meter::TransferAllocations>()
            + 4 * core::mem::size_of::<usize>();
        if allocation > limits.allocations {
            return Err(bounded(TransferBound::Allocations));
        }
        let allocations =
            Rc::new(crate::meter::TransferAllocations::new(limits.allocations));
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
}

#[cfg(test)]
fn freeze(
    value: &Value,
    limits: TransferLimits,
) -> Result<TransferPacket, TransferError> {
    freeze_data(value, TransferMeter::new(limits)?)
}

fn freeze_data(
    value: &Value,
    mut meter: TransferMeter,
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
    let mut meter = TransferMeter::new(limits)?;
    thaw_data(packet, &mut meter)
}

fn thaw_data(
    packet: &mut TransferPacket,
    meter: &mut TransferMeter,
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
        if !crate::admission::machine::transfer_idle(&self.machine) {
            return Err(RunError::RunPaused.into());
        }
        let mut meter = TransferMeter::new(limits)?;
        let mut source = false;
        meter.observe(|meter| {
            Ok(crate::vm::retained::visit_values(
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
                let mut meter = TransferMeter::new(limits)?;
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
            let mut meter = TransferMeter::new(limits)?;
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
        let mut meter = TransferMeter::new(limits)?;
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
        let mut meter = TransferMeter::new(limits)?;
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
