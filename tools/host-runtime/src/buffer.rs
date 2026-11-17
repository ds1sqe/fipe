//! Controlled native byte storage and its retained accounting ownership.
use crate::work::Refusal;
pub use fipe_io::{Accounting, Dimension, Limits, Snapshot};
pub(crate) use fipe_io::{Book, Charge, Ledger};
use std::{
    io::{self, Read},
    sync::{Arc, Mutex, TryLockError},
};

struct Bytes {
    data: Box<[u8]>,
    revision: u64,
    leased: bool,
}
struct Storage {
    bytes: Mutex<Bytes>,
    charge: Charge,
}
/// Fixed byte allocation. Snapshot/access refuses Busy while an accepted native writer owns it.
#[derive(Clone)]
pub struct Buffer {
    storage: Arc<Storage>,
    pub(crate) domain: Book,
}
impl Buffer {
    pub(crate) fn new(
        global: &Book,
        local: Option<&Book>,
        bytes: &[u8],
    ) -> Result<Self, Refusal> {
        let charge = Charge::reserve(
            global,
            local,
            &[
                (Dimension::Backings, 1),
                (Dimension::BackingBytes, bytes.len() as u64),
            ],
        )?;
        Ok(Self {
            storage: Arc::new(Storage {
                bytes: Mutex::new(Bytes {
                    data: bytes.into(),
                    revision: 0,
                    leased: false,
                }),
                charge,
            }),
            domain: global.clone(),
        })
    }
    pub fn address(&self) -> Result<usize, Refusal> {
        self.access(|b| b.data.as_ptr() as usize)
    }
    pub fn revision(&self) -> Result<u64, Refusal> {
        self.access(|b| b.revision)
    }
    pub fn snapshot(&self) -> Result<Snapshot, Refusal> {
        self.access(|b| {
            let charge = Charge::reserve(
                &self.domain,
                self.storage.charge.local(),
                &[
                    (Dimension::CopyBytes, b.data.len() as u64),
                    (Dimension::CopiedBytes, b.data.len() as u64),
                ],
            )?;
            let mut charge = charge;
            charge.commit(Dimension::CopiedBytes, b.data.len() as u64);
            Ok(Snapshot::owned(b.data.to_vec(), Some(charge)))
        })?
    }
    fn access<T>(&self, f: impl FnOnce(&Bytes) -> T) -> Result<T, Refusal> {
        let b = match self.storage.bytes.try_lock() {
            Ok(b) => b,
            Err(TryLockError::WouldBlock) => return Err(Refusal::Busy),
            Err(TryLockError::Poisoned(_)) => return Err(Refusal::Setup),
        };
        if b.leased {
            return Err(Refusal::Busy);
        }
        Ok(f(&b))
    }
    pub(crate) fn view(
        &self,
        global: &Book,
        local: Option<&Book>,
        offset: usize,
        len: usize,
    ) -> Result<View, Refusal> {
        if !global.ptr_eq(&self.domain) {
            return Err(Refusal::Issuer);
        }
        self.access(|b| {
            if !(1..=3).contains(&len)
                || offset.checked_add(len).is_none_or(|end| end > b.data.len())
            {
                return Err(Refusal::Range);
            }
            let charge =
                Charge::reserve(global, local, &[(Dimension::Views, 1)])?;
            Ok(View {
                buffer: self.clone(),
                offset,
                len,
                revision: b.revision,
                _charge: charge,
            })
        })?
    }
}
pub(crate) struct View {
    pub buffer: Buffer,
    pub offset: usize,
    pub len: usize,
    revision: u64,
    _charge: Charge,
}
impl View {
    pub fn lease(&self) -> Result<Lease, Refusal> {
        let mut b = match self.buffer.storage.bytes.try_lock() {
            Ok(b) => b,
            Err(TryLockError::WouldBlock) => return Err(Refusal::Busy),
            Err(TryLockError::Poisoned(_)) => return Err(Refusal::Setup),
        };
        if b.leased {
            return Err(Refusal::Busy);
        }
        if b.revision != self.revision {
            return Err(Refusal::Stale);
        }
        let revision = b.revision.checked_add(1).ok_or(Refusal::Exhausted)?;
        b.leased = true;
        Ok(Lease {
            buffer: self.buffer.clone(),
            offset: self.offset,
            len: self.len,
            revision,
            attempted: false,
        })
    }
}
pub(crate) struct Lease {
    buffer: Buffer,
    offset: usize,
    len: usize,
    revision: u64,
    attempted: bool,
}
impl Lease {
    pub fn read(&mut self, reader: &mut impl Read) -> io::Result<Vec<u8>> {
        let mut b = self.buffer.storage.bytes.lock().unwrap();
        self.attempted = true;
        reader
            .read(&mut b.data[self.offset..self.offset + self.len])
            .map(|n| b.data[self.offset..self.offset + n].to_vec())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut b = self
            .buffer
            .storage
            .bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.attempted {
            b.revision = self.revision;
        }
        b.leased = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn poisoned_storage_releases_lease_and_accounting() {
        let book = Ledger::new(Limits::default());
        let buffer = Buffer::new(&book, None, b"abc").unwrap();
        let view = buffer.view(&book, None, 0, 3).unwrap();
        let mut lease = view.lease().unwrap();
        lease.attempted = true;
        assert!(std::panic::catch_unwind(|| {
            let _guard = buffer.storage.bytes.lock().unwrap();
            panic!("poison native buffer");
        })
        .is_err());
        drop(lease);
        {
            let bytes = buffer
                .storage
                .bytes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert!(!bytes.leased);
            assert_eq!(bytes.revision, 1);
        }
        assert_eq!(buffer.snapshot(), Err(Refusal::Setup));
        drop(view);
        drop(buffer);
        assert_eq!(Ledger::accounting(&book), Accounting::default());
    }

    #[test]
    fn revision_overflow_and_failed_admission_leave_original_storage_unleased()
    {
        let book = Ledger::new(Limits::default());
        let buffer = Buffer::new(&book, None, b"abc").unwrap();
        buffer.storage.bytes.lock().unwrap().revision = u64::MAX;
        let view = buffer.view(&book, None, 0, 3).unwrap();
        assert_eq!(view.lease().err(), Some(Refusal::Exhausted));
        assert_eq!(buffer.revision(), Ok(u64::MAX));
        assert_eq!(&*buffer.snapshot().unwrap(), b"abc");
        let before = Ledger::accounting(&book);
        assert_eq!(
            Charge::reserve(
                &book,
                None,
                &[
                    (Dimension::InputBytes, u64::MAX),
                    (Dimension::InputBytes, 1)
                ]
            )
            .map_err(Refusal::from)
            .err(),
            Some(Refusal::Exhausted)
        );
        assert_eq!(Ledger::accounting(&book), before);
    }
}
