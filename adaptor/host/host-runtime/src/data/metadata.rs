//! Metadata requests, schema observations and publication.
#![deny(clippy::wildcard_enum_match_arm)]

use super::registry::{Binding, FieldEntry, Registry, SchemaSlot};
use super::{
    charge, next, Charge, DataError, Dimension, FieldId, FieldSchema, Need,
    RecordLayout, RecordState, Result, SharedRecord, HARD,
};
use crate::work::Site;
#[cfg(test)]
#[cfg(feature = "runner")]
use fipe_semantic::decl;
use fipe_value::value::{resource::ResourceType, Value};
use std::{
    cell::Cell,
    mem::size_of,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

/// Native protocol refusals differ from failures of the checked data call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetadataError {
    Association,
    AlreadyTaken,
    Unknown,
    Unavailable,
    Cancelled,
    Data(DataError),
}

#[cfg(feature = "runner")]
impl MetadataError {
    pub(crate) fn label(self) -> String {
        match self {
            Self::Association => "Association",
            Self::AlreadyTaken => "AlreadyTaken",
            Self::Unknown => "Unknown",
            Self::Unavailable => "Unavailable",
            Self::Cancelled => "Cancelled",
            Self::Data(error) => return error.label(),
        }
        .into()
    }
}

impl From<DataError> for MetadataError {
    fn from(error: DataError) -> Self {
        Self::Data(error)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetadataKind {
    Schema,
    Field,
}
#[derive(Clone, Copy)]
pub struct MetadataLimits {
    pub(crate) pending: usize,
}
impl Default for MetadataLimits {
    fn default() -> Self {
        Self { pending: HARD }
    }
}
impl MetadataLimits {
    pub fn pending(self, n: usize) -> std::result::Result<Self, MetadataError> {
        if n > self.pending {
            Err(DataError::Profile.into())
        } else {
            Ok(Self { pending: n })
        }
    }
}
/// Opaque source declarations do not establish a runtime length.
#[cfg(test)]
#[cfg(feature = "runner")]
pub(super) fn declared_length(
    namespace: &decl::Namespace,
    name: &str,
) -> std::result::Result<usize, MetadataError> {
    match namespace.ty(name) {
        Some(decl)
            if matches!(decl.kind, decl::Kind::Type { opaque: true, .. }) =>
        {
            Err(MetadataError::Unknown)
        }
        Some(_) => Err(DataError::Unsupported.into()),
        None if namespace.value(name).is_some() => {
            Err(DataError::Unsupported.into())
        }
        None => Err(DataError::Name.into()),
    }
}
pub(super) struct SchemaPayload {
    source_revision: u64,
    binding_revision: u64,
    schema_revision: u64,
    observed_data_revision: u64,
    fields: [FieldSchema; 2],
    layout: RecordLayout,
}
struct SchemaPayloadOwner {
    payload: SchemaPayload,
    _charge: Charge,
    count: Arc<AtomicUsize>,
}
impl Drop for SchemaPayloadOwner {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::Relaxed);
    }
}
/// Owns only the description. It retains no shared record or backing.
#[derive(Clone)]
pub struct SchemaObservation {
    owner: Arc<SchemaPayloadOwner>,
    pub(super) provider: Arc<()>,
    site: Site,
}
impl SchemaObservation {
    #[must_use]
    pub fn source_revision(&self) -> u64 {
        self.owner.payload.source_revision
    }
    #[must_use]
    pub fn binding_revision(&self) -> u64 {
        self.owner.payload.binding_revision
    }
    #[must_use]
    pub fn schema_revision(&self) -> u64 {
        self.owner.payload.schema_revision
    }
    #[must_use]
    pub fn observed_data_revision(&self) -> u64 {
        self.owner.payload.observed_data_revision
    }
    #[must_use]
    pub fn fields(&self) -> &[FieldSchema; 2] {
        &self.owner.payload.fields
    }
    #[must_use]
    pub fn layout(&self) -> RecordLayout {
        self.owner.payload.layout
    }
    #[must_use]
    pub const fn site(&self) -> &Site {
        &self.site
    }
}
pub struct MetadataSubject {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    generation: u64,
    pub(super) binding: usize,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    revision: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) provider: Arc<()>,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    witness: ResourceType,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    field: Option<(bool, bool)>,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    id: u64,
    pub(super) reserved: Cell<bool>,
}
impl MetadataSubject {
    pub(crate) fn release(&self) {
        self.reserved.set(false);
    }
}

impl Registry {
    #[allow(clippy::many_single_char_names)]
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(crate) fn capture_metadata(
        &mut self,
        kind: MetadataKind,
        value: &Value,
        witness: ResourceType,
        site: Site,
    ) -> Result<(Rc<MetadataSubject>, SchemaObservation, Option<FieldId>)> {
        self.reservations.retain(|r| r.reserved.get());
        let field = if kind == MetadataKind::Field {
            let (id, ty) = self.decode(value, 1)?;
            if ty != witness {
                return Err(DataError::Type);
            }
            Some((id, self.field(value)?))
        } else {
            None
        };
        let i = match &field {
            Some((_, f)) => f.binding,
            None => self.record(value)?,
        };
        let b = &self.bindings[i];
        let access = &b.attachment.access;
        let p = &access.provider;
        let s = p.lock()?;
        access.check(&s, Need::SCHEMA)?;
        if let Some((_, f)) = &field {
            check_field(b, &s, f)?;
        }
        let schema = kind == MetadataKind::Schema;
        if schema {
            self.check_schema_room(p)?;
        }
        let m = size_of::<SchemaPayload>();
        if m > p.0.limits.observation_bytes
            || p.0.observations.load(Ordering::Relaxed)
                >= p.0.limits.observations
        {
            return Err(DataError::Profile);
        }
        let id = if schema {
            next(self.next)?
        } else {
            field.as_ref().unwrap().0
        };
        let (charge, payload) = charge_payload(b, p, &s, m)?;
        let subject = Rc::new(MetadataSubject {
            generation: self.generation,
            binding: i,
            revision: b.revision,
            provider: p.0.identity.clone(),
            witness,
            field: field.as_ref().map(|(_, f)| (f.read, f.write)),
            id,
            reserved: Cell::new(schema),
        });
        let observation = finish_observation(p, charge, m, payload, site);
        drop(s);
        if schema {
            self.next = id;
            self.reservations.push(subject.clone());
        }
        Ok((subject, observation, field.map(|(_, f)| f.field.id)))
    }

    fn check_schema_room(&self, p: &SharedRecord) -> Result<()> {
        if self.schemas.len() + self.reserved(None) >= HARD
            || self
                .schemas
                .iter()
                .filter(|v| Arc::ptr_eq(&v.observation.provider, &p.0.identity))
                .count()
                + self.reserved(Some(&p.0.identity))
                >= p.0.limits.schemas
        {
            return Err(DataError::Profile);
        }
        Ok(())
    }

    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(crate) fn publish_metadata(
        &mut self,
        subject: &MetadataSubject,
        observation: &SchemaObservation,
    ) -> Result<Value> {
        if subject.generation != self.generation {
            return Err(DataError::Generation);
        }
        let b = self
            .bindings
            .get(subject.binding)
            .filter(|b| b.revision == subject.revision)
            .ok_or(DataError::Stale)?;
        let access = &b.attachment.access;
        let p = &access.provider;
        let s = p.lock()?;
        access.check(&s, Need::SCHEMA)?;
        if !Arc::ptr_eq(&p.0.identity, &subject.provider)
            || s.source != observation.source_revision()
            || s.schema != observation.schema_revision()
        {
            return Err(DataError::Stale);
        }
        if let Some((read, write)) = subject.field {
            let slot = self
                .fields
                .iter()
                .find(|f| f.id == subject.id)
                .ok_or(DataError::Stale)?;
            if slot.witness != subject.witness {
                return Err(DataError::Type);
            }
            let f = &slot.entry;
            if f.binding_revision != b.revision
                || f.read != read
                || f.write != write
                || s.data != f.data
                || s.data != observation.observed_data_revision()
                || s.fields().into_iter().find(|v| v.id == f.field.id)
                    != Some(f.field)
            {
                return Err(DataError::Stale);
            }
            SharedRecord::validate_layout(
                f.layout,
                f.field.offset,
                f.field.width,
            )?;
            Ok(self.key(&subject.witness, subject.id, 1))
        } else {
            if !subject.reserved.get() {
                return Err(DataError::Stale);
            }
            self.schemas.push(SchemaSlot {
                id: subject.id,
                witness: subject.witness.clone(),
                binding: subject.binding,
                observation: observation.clone(),
            });
            subject.release();
            Ok(self.key(&subject.witness, subject.id, 2))
        }
    }
}

// As in `prepare`, `b`, `p`, `s` and `f` name the binding, data source,
// state and field. The binding-revision comparison is intended.
#[allow(clippy::suspicious_operation_groupings)]
fn check_field(b: &Binding, s: &RecordState, f: &FieldEntry) -> Result<()> {
    if b.revision != f.binding_revision
        || s.source != f.source
        || s.schema != f.schema
        || s.data != f.data
    {
        return Err(DataError::Stale);
    }
    SharedRecord::validate_layout(f.layout, f.field.offset, f.field.width)?;
    if s.fields().into_iter().find(|v| v.id == f.field.id) != Some(f.field) {
        return Err(DataError::Stale);
    }
    Ok(())
}

pub(super) fn charge_payload(
    b: &Binding,
    p: &SharedRecord,
    s: &RecordState,
    m: usize,
) -> Result<(Charge, SchemaPayload)> {
    let charge = charge(
        &p.0.book,
        &[
            (Dimension::CopyBytes, m as u64),
            (Dimension::CopiedBytes, m as u64),
        ],
    )?;
    let payload = SchemaPayload {
        source_revision: s.source,
        binding_revision: b.revision,
        schema_revision: s.schema,
        observed_data_revision: s.data,
        fields: s.fields(),
        layout: RecordLayout::default(),
    };
    Ok((charge, payload))
}

pub(super) fn finish_observation(
    p: &SharedRecord,
    mut charge: Charge,
    m: usize,
    payload: SchemaPayload,
    site: Site,
) -> SchemaObservation {
    charge.commit(Dimension::CopiedBytes, m as u64);
    p.0.observations.fetch_add(1, Ordering::Relaxed);
    SchemaObservation {
        owner: Arc::new(SchemaPayloadOwner {
            payload,
            _charge: charge,
            count: p.0.observations.clone(),
        }),
        provider: p.0.identity.clone(),
        site,
    }
}
