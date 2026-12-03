use super::{Binding, Error};

/// Why an explicit source binding was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingError {
    InvalidName,
    Duplicate,
    MissingOwner,
    MissingTarget,
    Collision,
}

pub(super) fn error(row: Binding<'_>, reason: BindingError) -> Error {
    Error::Binding {
        owner: row.owner.into(),
        local: row.local.into(),
        target: row.target.into(),
        reason,
    }
}

pub(super) fn bytes(row: Binding<'_>) -> Option<usize> {
    row.owner
        .len()
        .checked_add(row.local.len())?
        .checked_add(row.target.len())
}
