//! Data registry and delayed metadata routing.
use super::interface::DataOp;
use super::{
    Call, Execution, Host, Limits, Pending, Progress, Rc, RefCell, Refusal,
    ResourceDomain, Route, Running, Site, Value,
};
use crate::data::{
    FieldId, FieldSchema, MetadataError, MetadataKind, MetadataLimits,
    MetadataSubject, SchemaObservation,
};
use fipe::admission::CallId;
#[derive(Clone, PartialEq, Eq)]
pub(super) struct MetadataAssociation {
    pub(super) execution: ResourceDomain,
    pub(super) context: ResourceDomain,
    pub(super) host: ResourceDomain,
    pub(super) generation: u64,
    pub(super) call: CallId,
}
/// Authentic owner-thread association; retains no payload or provider.
#[derive(Clone)]
pub struct MetadataTicket(pub(super) MetadataAssociation);
/// Copied historical metadata. It cannot authorize later native access.
pub struct MetadataReply {
    pub(super) association: MetadataAssociation,
    pub(super) snapshot: SchemaObservation,
    pub(super) field: Option<FieldId>,
}
impl MetadataReply {
    #[must_use]
    pub const fn snapshot(&self) -> &SchemaObservation {
        &self.snapshot
    }
    #[must_use]
    pub const fn site(&self) -> &Site {
        self.snapshot.site()
    }
    #[must_use]
    pub const fn kind(&self) -> MetadataKind {
        if self.field.is_some() {
            MetadataKind::Field
        } else {
            MetadataKind::Schema
        }
    }
    #[must_use]
    pub fn field(&self) -> Option<&FieldSchema> {
        self.field
            .and_then(|id| self.snapshot.fields().iter().find(|f| f.id == id))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub const fn universal_positive(&self) -> Result<bool, MetadataError> {
        Err(MetadataError::Unknown)
    }
}
/// A native protocol refusal preserves the submitted reply for its rightful owner.
pub struct MetadataPublishError {
    pub(super) error: MetadataError,
    pub(super) reply: Box<MetadataReply>,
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
pub(super) struct MetadataCell {
    pub(super) association: MetadataAssociation,
    pub(super) subject: Rc<MetadataSubject>,
    pub(super) prepared: Option<MetadataReply>,
    pub(super) queued: Option<MetadataReply>,
    pub(super) active: bool,
}
impl MetadataCell {
    pub(super) fn release(&mut self) {
        self.active = false;
        self.subject.release();
        self.prepared = None;
        self.queued = None;
    }
}
pub(super) struct MetadataPending(pub(super) Rc<RefCell<MetadataCell>>);
impl Drop for MetadataPending {
    fn drop(&mut self) {
        self.0.borrow_mut().release();
    }
}
pub(super) fn metadata_message(error: MetadataError) -> String {
    match error {
        MetadataError::Data(error) => format!("{error:?}"),
        error => format!("{error:?}"),
    }
}

pub(super) struct DataState {
    pub(super) metadata: Vec<Rc<RefCell<MetadataCell>>>,
    pub(super) metadata_limits: MetadataLimits,
    pub(super) metadata_available: bool,
    pub(super) registry: Rc<RefCell<crate::data::Registry>>,
}
impl Default for DataState {
    fn default() -> Self {
        Self {
            metadata: vec![],
            metadata_limits: MetadataLimits::default(),
            metadata_available: true,
            registry: Rc::new(RefCell::new(crate::data::Registry::default())),
        }
    }
}
impl Host {
    pub fn register_data(
        &mut self,
        name: &str,
        attachment: crate::data::Attachment,
    ) -> Result<(), crate::data::DataError> {
        let registry = self.state.borrow().data.registry.clone();
        let result = registry.borrow_mut().register(name, attachment, false);
        result
    }
    pub fn replace_data(
        &mut self,
        name: &str,
        attachment: crate::data::Attachment,
    ) -> Result<(), crate::data::DataError> {
        let registry = self.state.borrow().data.registry.clone();
        let result = registry.borrow_mut().register(name, attachment, true);
        result
    }
    pub fn data_schema(
        &self,
        value: &Value,
    ) -> Result<crate::data::SchemaObservation, crate::data::DataError> {
        let registry = self.state.borrow().data.registry.clone();
        let operation = registry.borrow().observation(value)?;
        operation.observe()
    }
    pub fn data_status(
        &self,
        name: &str,
    ) -> Result<crate::data::DataStatus, crate::data::DataError> {
        let registry = self.state.borrow().data.registry.clone();
        let provider = registry.borrow().status_access(name)?;
        provider.status()
    }
    pub fn with_metadata_limits(
        global: Limits,
        metadata: MetadataLimits,
    ) -> Result<Self, Refusal> {
        let host = Self::with_limits(global)?;
        host.state.borrow_mut().data.metadata_limits = metadata;
        Ok(host)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_metadata_available(&mut self, available: bool) {
        self.state.borrow_mut().data.metadata_available = available;
    }
}
impl Running {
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
                return Err(crate::data::DataError::Profile.into());
            }
            let witness = call
                .witness
                .clone()
                .ok_or(MetadataError::Data(crate::data::DataError::Type))?;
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
            Err(error) => Route::Encoded(Err(metadata_message(error))),
        }
    }
    pub(super) fn metadata_cell(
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
    pub(super) fn take_metadata_reply(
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
    pub(super) fn validate_submission(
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
    pub(super) fn finish_metadata(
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
        result.map_err(metadata_message)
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
                .map_err(|e| format!("{e:?}")),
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
        drop(reply);
        let outcome = running.reply(result);
        Ok(running.pump(host, outcome))
    }
    pub fn cancel_metadata(
        &mut self,
        host: &mut Host,
        ticket: &MetadataTicket,
    ) -> Result<Progress, MetadataError> {
        let mut running = self.0.borrow_mut();
        running.metadata_cell(host, &ticket.0)?;
        running.pending = None;
        let outcome = running.reply(Err("Cancelled".into()));
        Ok(running.pump(host, outcome))
    }
}
