use crate::Charge;
use alloc::{rc::Rc, vec::Vec};

struct Payload {
    bytes: Vec<u8>,
    _charge: Option<Charge>,
}
/// Shared controlled copy: every clone retains the payload's charge until its last owner drops.
#[derive(Clone)]
pub struct Snapshot(Rc<Payload>);
impl Snapshot {
    /// Retain returned native bytes and their charge on the owner thread.
    #[must_use]
    pub fn owned(bytes: Vec<u8>, charge: Option<Charge>) -> Self {
        Self(Rc::new(Payload {
            bytes,
            _charge: charge,
        }))
    }
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.0.bytes
    }
}
impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.bytes.fmt(f)
    }
}
impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl Eq for Snapshot {}
impl std::ops::Deref for Snapshot {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}
