//! Data registry and retained metadata replies.
use super::{Host, Limits, Rc, RefCell, Refusal, ResourceDomain, Site, Value};
#[cfg(any(test, feature = "test-support"))]
use crate::data::MetadataError;
use crate::data::{
    FieldId, FieldSchema, MetadataKind, MetadataLimits, MetadataSubject,
    SchemaObservation,
};
use fipe_host_contract::profile::CallId;
#[derive(Clone, PartialEq, Eq)]
pub(super) struct MetadataAssociation {
    pub(super) execution: ResourceDomain,
    pub(super) context: ResourceDomain,
    pub(super) host: ResourceDomain,
    pub(super) generation: u64,
    pub(super) call: CallId,
}
/// Copied historical metadata. It cannot authorize later native access.
pub struct MetadataReply {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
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
pub(super) struct MetadataCell {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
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

pub(super) struct DataState {
    pub(super) metadata: Vec<Rc<RefCell<MetadataCell>>>,
    pub(super) metadata_limits: MetadataLimits,
    #[cfg_attr(
        not(any(feature = "runner", feature = "test-support", test)),
        expect(dead_code)
    )]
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
