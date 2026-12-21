//! Revisions, which come only from the earlier interface of the package.
use super::model::Model;
use fipe_base::artifact::{InterfaceArtifact, WriteError};

/// Sets the package revision and each source revision of `model`.
///
/// With no `previous` every revision is 1. When nothing but revisions
/// differs from `previous`, `model` becomes `previous`, so the bytes are
/// equal. Otherwise the package takes the next revision, a new or changed
/// source takes it too, and an unchanged source keeps its own.
pub(super) fn assign(
    model: &mut Model,
    previous: Option<&InterfaceArtifact<'_>>,
) -> Result<(), WriteError> {
    let Some(previous) = previous else {
        model.revision = 1;
        model
            .sources
            .iter_mut()
            .for_each(|source| source.revision = 1);
        return Ok(());
    };
    let before = Model::of(previous);
    if model.same_content(&before) {
        *model = before;
        return Ok(());
    }
    let next = previous
        .revision()
        .checked_add(1)
        .ok_or(WriteError::Exhausted)?;
    model.revision = next;
    for source in &mut model.sources {
        source.revision = before
            .sources
            .iter()
            .find(|old| {
                old.origin == source.origin
                    && old.name == source.name
                    && old.digest == source.digest
                    && old.declarations == source.declarations
            })
            .map_or(next, |old| old.revision);
    }
    Ok(())
}
