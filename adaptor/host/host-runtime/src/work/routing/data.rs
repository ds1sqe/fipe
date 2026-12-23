//! Data call routing and the metadata ticket, capture and publication.
use super::{Pending, Route, Running};
use crate::data::{DataError, MetadataError, MetadataKind};
use crate::work::data::{MetadataAssociation, MetadataCell};
use crate::work::interface::Call;
use crate::work::{
    DataOp, Execution, Fault, Host, MetadataReply, Progress, Rc, RefCell, Span,
    Value,
};
use fipe_embed::embed::Outcome;
use fipe_value::value::Reason;

/// Identifies the owner thread without retaining a payload or data source.
#[derive(Clone)]
pub struct MetadataTicket(pub(in crate::work) MetadataAssociation);
/// A native protocol refusal preserves the submitted reply for its rightful owner.
pub struct MetadataPublishError {
    pub(in crate::work) error: MetadataError,
    pub(in crate::work) reply: Box<MetadataReply>,
}
impl MetadataPublishError {
    #[must_use]
    pub const fn error(&self) -> &MetadataError {
        &self.error
    }
    #[must_use]
    pub fn into_reply(self) -> MetadataReply {
        *self.reply
    }
}
pub(in crate::work) struct MetadataPending(
    pub(in crate::work) Rc<RefCell<MetadataCell>>,
);
impl Drop for MetadataPending {
    fn drop(&mut self) {
        self.0.borrow_mut().release();
    }
}

impl Running {
    /// Run on after the owed call took its answer. A later call that
    /// `dispatch` refuses ends the run, since the answer is not given back.
    // ponytail: the Fault has no place in the source; no public way leads here
    // until a Context can set its machine to look calls up as it makes them.
    fn run_on(
        &mut self,
        host: &Host,
        outcome: Outcome<Result<Value, Fault>>,
    ) -> Progress {
        self.pump(host, outcome).unwrap_or_else(|refusal| {
            Progress::Done(Err(Fault {
                span: Span::default(),
                namespace: 0,
                reason: Reason::Host(refusal.label()),
            }))
        })
    }
    pub(super) fn capture_metadata(
        &mut self,
        host: &Host,
        call: &Call,
        kind: MetadataKind,
    ) -> Route {
        let arguments = &call.arguments;
        let result = (|| -> Result<MetadataTicket, MetadataError> {
            let mut state = host.state.borrow_mut();
            if !self.valid
                || !state.alive
                || state.context.as_ref() != Some(&self.context)
            {
                return Err(MetadataError::Association);
            }
            if !state.data.metadata_available {
                return Err(MetadataError::Unavailable);
            }
            state.data.metadata.retain(|cell| cell.borrow().active);
            if state.data.metadata.len() >= state.data.metadata_limits.pending {
                return Err(DataError::Profile.into());
            }
            let witness = call
                .witness
                .clone()
                .ok_or(MetadataError::Data(DataError::Type))?;
            let (subject, snapshot, field) =
                state.data.registry.borrow_mut().capture_metadata(
                    kind,
                    &arguments[0],
                    witness,
                    self.site(call),
                )?;
            let association = MetadataAssociation {
                execution: self.execution.clone(),
                context: self.context.clone(),
                host: state.domain.clone(),
                generation: state.generation,
                call: self.call.clone().expect("dispatched call"),
            };
            let metadata = Rc::new(RefCell::new(MetadataCell {
                subject,
                prepared: Some(MetadataReply {
                    association: association.clone(),
                    snapshot,
                    field,
                }),
                queued: None,
                active: true,
                association: association.clone(),
            }));
            state.data.metadata.push(metadata.clone());
            self.pending = Some(Pending::Metadata(MetadataPending(metadata)));
            Ok(MetadataTicket(association))
        })();
        match result {
            Ok(ticket) => Route::Metadata(ticket),
            Err(error) => Route::Encoded(Err(error.label())),
        }
    }
    pub(in crate::work) fn metadata_cell(
        &self,
        host: &Host,
        association: &MetadataAssociation,
    ) -> Result<Rc<RefCell<MetadataCell>>, MetadataError> {
        let state = host.state.borrow();
        let Some(Pending::Metadata(pending)) = &self.pending else {
            return Err(MetadataError::Association);
        };
        let cell = pending.0.borrow();
        if !self.valid
            || !state.alive
            || !cell.active
            || &cell.association != association
            || association.host != state.domain
            || association.generation != state.generation
            || state.context.as_ref() != Some(&association.context)
        {
            return Err(MetadataError::Association);
        }
        Ok(pending.0.clone())
    }
    pub(in crate::work) fn take_metadata_reply(
        &self,
        host: &Host,
        ticket: &MetadataTicket,
    ) -> Result<MetadataReply, MetadataError> {
        let cell = self.metadata_cell(host, &ticket.0)?;
        let reply = cell
            .borrow_mut()
            .prepared
            .take()
            .ok_or(MetadataError::AlreadyTaken);
        reply
    }
    pub(in crate::work) fn validate_submission(
        &self,
        host: &Host,
        reply: &MetadataReply,
    ) -> Result<Rc<RefCell<MetadataCell>>, MetadataError> {
        let cell = self.metadata_cell(host, &reply.association)?;
        if cell.borrow().prepared.is_some() || cell.borrow().queued.is_some() {
            return Err(MetadataError::Association);
        }
        Ok(cell)
    }
    pub(in crate::work) fn finish_metadata(
        &mut self,
        host: &Host,
        reply: &MetadataReply,
    ) -> Result<Value, String> {
        let Some(Pending::Metadata(pending)) = &self.pending else {
            unreachable!()
        };
        let subject = pending.0.borrow().subject.clone();
        let result = {
            let state = host.state.borrow();
            if state.data.metadata_available {
                state
                    .data
                    .registry
                    .borrow_mut()
                    .publish_metadata(&subject, &reply.snapshot)
                    .map_err(MetadataError::Data)
            } else {
                Err(MetadataError::Unavailable)
            }
        };
        self.pending = None;
        result.map_err(MetadataError::label)
    }
    pub(super) fn route_data(
        &mut self,
        host: &Host,
        call: &Call,
        op: DataOp,
    ) -> Route {
        let arguments = &call.arguments;
        match op {
            DataOp::RequestSchema => {
                return self.capture_metadata(host, call, MetadataKind::Schema)
            }
            DataOp::RequestField => {
                return self.capture_metadata(host, call, MetadataKind::Field)
            }
            _ => {}
        }
        let registry = host.state.borrow().data.registry.clone();
        let operation = registry.borrow_mut().prepare(
            op,
            arguments,
            call.witness.clone(),
            self.site(call),
        );
        Route::Encoded(
            operation
                .and_then(crate::data::Operation::run)
                .map_err(DataError::label),
        )
    }
}
impl Execution {
    pub fn take_metadata_reply(
        &mut self,
        host: &Host,
        ticket: &MetadataTicket,
    ) -> Result<MetadataReply, MetadataError> {
        self.0.borrow_mut().take_metadata_reply(host, ticket)
    }
    pub fn publish_metadata(
        &mut self,
        host: &mut Host,
        reply: MetadataReply,
    ) -> Result<Progress, MetadataPublishError> {
        let mut running = self.0.borrow_mut();
        if let Err(error) = running.validate_submission(host, &reply) {
            return Err(MetadataPublishError {
                error,
                reply: Box::new(reply),
            });
        }
        let result = running.finish_metadata(host, &reply);
        // It counts against the data limits that the rest of the run needs.
        drop(reply);
        let outcome = running.reply(result);
        Ok(running.run_on(host, outcome))
    }
    pub fn cancel_metadata(
        &mut self,
        host: &mut Host,
        ticket: &MetadataTicket,
    ) -> Result<Progress, MetadataError> {
        let mut running = self.0.borrow_mut();
        running.metadata_cell(host, &ticket.0)?;
        running.pending = None;
        let outcome = running.reply(Err(MetadataError::Cancelled.label()));
        Ok(running.run_on(host, outcome))
    }
}
