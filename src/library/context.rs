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

impl Binding<'_> {
    pub(super) fn error(self, reason: BindingError) -> Error {
        Error::Binding {
            owner: self.owner.into(),
            local: self.local.into(),
            target: self.target.into(),
            reason,
        }
    }
    pub(super) fn bytes(self) -> Option<usize> {
        self.owner
            .len()
            .checked_add(self.local.len())?
            .checked_add(self.target.len())
    }
}
