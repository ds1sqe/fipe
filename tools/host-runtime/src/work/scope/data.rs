//! Scope metadata associations and publication.
use super::{Host, Pending, Scope, ScopedProgress, Task};
use crate::data::MetadataError;
use crate::work::{MetadataPublishError, MetadataReply, MetadataTicket};
impl Scope {
    pub fn metadata_ticket(
        &self,
        host: &Host,
        task: &Task,
    ) -> Result<MetadataTicket, MetadataError> {
        self.host(host).map_err(|_| MetadataError::Association)?;
        let i = self.index(task).map_err(|_| MetadataError::Association)?;
        if self.entries[i].end.is_some() {
            return Err(MetadataError::Association);
        }
        let running = self.entries[i].running.borrow();
        let Some(Pending::Metadata(pending)) = &running.pending else {
            return Err(MetadataError::Association);
        };
        let association = pending.0.borrow().association.clone();
        running.metadata_cell(host, &association)?;
        Ok(MetadataTicket(association))
    }
    pub fn take_metadata_reply(
        &mut self,
        host: &Host,
        task: &Task,
        ticket: &MetadataTicket,
    ) -> Result<MetadataReply, MetadataError> {
        self.host(host).map_err(|_| MetadataError::Association)?;
        let i = self.index(task).map_err(|_| MetadataError::Association)?;
        self.checkpoint(i);
        if self.entries[i].end.is_some() {
            return Err(MetadataError::Association);
        }
        self.entries[i]
            .running
            .borrow_mut()
            .take_metadata_reply(host, ticket)
    }
    pub fn publish_metadata(
        &mut self,
        host: &mut Host,
        task: &Task,
        reply: MetadataReply,
    ) -> Result<ScopedProgress, MetadataPublishError> {
        let result = (|| -> Result<(), MetadataError> {
            self.host(host).map_err(|_| MetadataError::Association)?;
            let i = self.index(task).map_err(|_| MetadataError::Association)?;
            self.checkpoint(i);
            if self.entries[i].end.is_some() {
                return Err(MetadataError::Association);
            }
            self.entries[i]
                .running
                .borrow()
                .validate_submission(host, &reply)?;
            Ok(())
        })();
        if let Err(error) = result {
            return Err(MetadataPublishError {
                error,
                reply: Box::new(reply),
            });
        }
        let i = self.index(task).expect("validated task");
        let cell = self.entries[i]
            .running
            .borrow()
            .validate_submission(host, &reply)
            .expect("validated submission");
        cell.borrow_mut().queued = Some(reply);
        Ok(ScopedProgress::Waiting)
    }
}
