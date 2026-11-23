//! The byte layer of the compilation cache: frozen transfer graphs written
//! as bytes and read back over the nodes of earlier entries.
//!
//! An entry is the narrowed graph a transfer would freeze, plus a [`Side`]
//! record of what a cached report returns that the graph omits. An entry
//! encoded over a [`Base`] (the producer's, then the source context's)
//! refers to the base's nodes by ordinal, so a script entry does not copy
//! the Prelude and a decoded script shares its producer and interface.
//! Headers, checksums, keys and the build id belong to the store, not here.
pub mod codec;
pub use super::transfer::source::Base;
pub use codec::{Codec, DecodeError, Reader, Writer};

use super::transfer::{
    source::{self, Graph, Product},
    Meter, TransferError, TransferLimits,
};
use alloc::vec::Vec;

/// What a cached report returns beside its graph: the phase's meter totals
/// and, for a script, its warnings and written members.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Side {
    pub totals: super::Charges,
    pub warnings: Vec<crate::typed::Warning>,
    pub written: Option<Vec<usize>>,
}
codec::codec_struct!(Side {
    totals,
    warnings,
    written
});

// The cache is not a transfer quota: an entry is as large as its cold build,
// and the store is trusted like the binary, so nothing is charged. The run
// limits stay unbounded for the encode-side copiers that charge the run
// meter directly. The depth bound stays the transfer's.
fn meter() -> Result<Meter, TransferError> {
    Meter::new(TransferLimits {
        run: super::RunLimits {
            nodes: usize::MAX,
            edges: usize::MAX,
            members: usize::MAX,
            work: u64::MAX,
        },
        bytes: usize::MAX,
        payload: usize::MAX,
        allocations: usize::MAX,
        roots: usize::MAX,
        ..TransferLimits::default()
    })
    .map(Meter::trusted)
}

/// Encode `value` with its side record over `base`, and the base that a
/// later entry over this one uses. `None` when the graph does not freeze or
/// is too deep to encode; such an entry is simply not stored.
pub fn encode<T: Product>(
    value: &T,
    side: &Side,
    base: Option<&Base>,
) -> Option<(Vec<u8>, Base)> {
    let mut meter = meter().ok()?;
    let (graph, next) = source::freeze_entry(value, base, &mut meter).ok()?;
    Some((graph.encode(base.map_or(0, Base::len), side)?, next))
}

/// Decode an entry that `encode` wrote over an equal `base`.
///
/// # Errors
///
/// Every malformed, truncated, foreign-version or wrong-base input, and a
/// graph the transfer reconstruction refuses.
pub fn decode<T: Product>(
    bytes: &[u8],
    base: Option<&Base>,
) -> Result<(T, Side, Base), DecodeError> {
    let (graph, side) =
        Graph::<T::Owned>::decode::<Side>(bytes, base.map_or(0, Base::len))?;
    let mut meter = meter().map_err(DecodeError::Thaw)?;
    let (value, next) = source::thaw_entry::<T>(graph, base, &mut meter)
        .map_err(DecodeError::Thaw)?;
    Ok((value, side, next))
}

#[cfg(test)]
mod tests;
