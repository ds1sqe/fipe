//! Scope-owned native buffers and views.
use super::{Host, Refusal, Scope};
use crate::work::Buffer;
impl Scope {
    pub fn buffer(&self, host: &Host, bytes: &[u8]) -> Result<Buffer, Refusal> {
        self.host(host)?;
        if !self.caller.is_open() {
            return Err(Refusal::Closed);
        }
        Buffer::new(
            self.state.borrow().budget.as_ref().unwrap(),
            Some(&self.caller.local),
            bytes,
        )
    }
    pub fn register_view(
        &self,
        host: &mut Host,
        name: &str,
        buffer: &Buffer,
        offset: usize,
        len: usize,
    ) -> Result<(), Refusal> {
        self.host(host)?;
        if !self.caller.is_open() {
            return Err(Refusal::Closed);
        }
        host.register_local_view(
            name,
            buffer,
            offset,
            len,
            Some(&self.caller.local),
        )
    }
}
