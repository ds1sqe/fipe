//! Pairing: what is left to say once the interface is written again.
use fipe_base::artifact::{InterfaceArtifact, PairError};

/// Whether `again`, the interface written again from the owner, equals
/// `artifact`. Equal views are equal bytes, because the reader takes only
/// canonical bytes, so equality alone settles the pass; the walk below
/// only names the first record that is not equal.
pub(super) fn compare(
    artifact: &InterfaceArtifact<'_>,
    again: &InterfaceArtifact<'_>,
) -> Result<(), PairError> {
    if artifact == again {
        return Ok(());
    }
    if let Some(index) = first(artifact.sources(), again.sources()) {
        return Err(PairError::Source { index });
    }
    if let Some(index) = first(artifact.members(), again.members()) {
        return Err(PairError::Member { index });
    }
    if let Some(index) = first(artifact.exports(), again.exports()) {
        return Err(PairError::Export { index });
    }
    // Not reached: unequal views mean unequal content (the writer returns
    // the file itself otherwise), so a list above differs. `Revision` is
    // the nearest answer if it ever is.
    Err(PairError::Revision)
}

/// The first position at which the lists differ; the length of the
/// shorter list when one is a prefix of the other.
fn first<T: PartialEq>(artifact: &[T], again: &[T]) -> Option<usize> {
    artifact
        .iter()
        .zip(again)
        .position(|(old, new)| old != new)
        .or_else(|| {
            (artifact.len() != again.len())
                .then(|| artifact.len().min(again.len()))
        })
}
