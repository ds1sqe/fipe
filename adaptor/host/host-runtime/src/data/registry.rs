//! Record bindings, resource keys and preparation of checked data calls.
use super::metadata::{
    charge_payload, finish_observation, MetadataSubject, SchemaObservation,
    SchemaPayload,
};
use super::operation::Row;
use super::{
    charge, next, Access, Attachment, Charge, DataError, Dimension, FieldId,
    FieldSchema, Need, Operation, RecordLayout, Result, SharedRecord, HARD,
};
use crate::work::{DataOp, Site};
use fipe_value::value::{
    resource::{ResourceDomain, ResourceType},
    Value,
};
use std::{
    mem::size_of,
    rc::Rc,
    sync::{atomic::Ordering, Arc},
};

pub(super) struct Binding {
    name: String,
    pub(super) attachment: Attachment,
    pub(super) revision: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    record: Option<(u64, ResourceType)>,
}
pub struct FieldEntry {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) access: Access,
    pub(super) binding: usize,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) binding_revision: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) source: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) schema: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) data: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) field: FieldSchema,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) layout: RecordLayout,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) read: bool,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) write: bool,
    pub(super) _charge: Charge,
}
pub(super) struct FieldSlot {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) id: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) witness: ResourceType,
    pub(super) entry: Rc<FieldEntry>,
}
pub(super) struct SchemaSlot {
    pub(super) id: u64,
    pub(super) witness: ResourceType,
    pub(super) binding: usize,
    pub(super) observation: SchemaObservation,
}
/// Owner-thread tables; native registrations and checked descriptors have different lifetimes.
pub struct Registry {
    pub(super) domain: ResourceDomain,
    pub(super) generation: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) next: u64,
    pub(super) bindings: Vec<Binding>,
    pub(super) fields: Vec<FieldSlot>,
    pub(super) schemas: Vec<SchemaSlot>,
    pub(super) reservations: Vec<Rc<MetadataSubject>>,
}
impl Default for Registry {
    fn default() -> Self {
        Self {
            domain: ResourceDomain::new(),
            generation: 1,
            next: 0,
            bindings: vec![],
            fields: vec![],
            schemas: vec![],
            reservations: vec![],
        }
    }
}
impl Registry {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) fn reserved(&self, provider: Option<&Arc<()>>) -> usize {
        self.reservations
            .iter()
            .filter(|r| {
                r.reserved.get()
                    && provider.is_none_or(|p| Arc::ptr_eq(p, &r.provider))
            })
            .count()
    }
    #[cfg(all(test, feature = "native-io", feature = "runner"))]
    pub(crate) const fn exhaust_generation_for_test(&mut self) {
        self.generation = u64::MAX;
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(crate) fn preflight_reset(&self) -> Result<()> {
        next(self.generation)?;
        for b in &self.bindings {
            next(b.revision)?;
        }
        Ok(())
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(crate) fn reset(&mut self) {
        self.generation += 1;
        self.next = 0;
        for reservation in self.reservations.drain(..) {
            reservation.reserved.set(false);
        }
        self.fields.clear();
        self.schemas.clear();
        for b in &mut self.bindings {
            b.revision += 1;
            b.record = None;
        }
    }
    pub(crate) fn clear(&mut self) {
        for reservation in self.reservations.drain(..) {
            reservation.reserved.set(false);
        }
        self.fields.clear();
        self.schemas.clear();
        self.bindings.clear();
    }
    fn same(a: &SharedRecord, b: &SharedRecord) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }
    pub(crate) fn register(
        &mut self,
        name: &str,
        attachment: Attachment,
        replace: bool,
    ) -> Result<()> {
        let existing = self.bindings.iter().position(|b| b.name == name);
        if replace != existing.is_some() {
            return Err(DataError::Name);
        }
        let p = &attachment.access.provider;
        {
            let s = p.lock()?;
            attachment
                .access
                .check(&s, Need::row(false, false, false))?;
        }
        let count = self
            .bindings
            .iter()
            .enumerate()
            .filter(|(i, b)| {
                Some(*i) != existing
                    && Self::same(&b.attachment.access.provider, p)
            })
            .count();
        if (existing.is_none() && self.bindings.len() >= HARD)
            || count >= p.0.limits.bindings
        {
            return Err(DataError::Profile);
        }
        let revision =
            existing.map_or(Ok(1), |i| next(self.bindings[i].revision))?;
        let b = Binding {
            name: name.into(),
            attachment,
            revision,
            record: None,
        };
        if let Some(i) = existing {
            for r in &self.reservations {
                if r.binding == i {
                    r.reserved.set(false);
                }
            }
            self.reservations.retain(|r| r.reserved.get());
            self.fields.retain(|f| f.entry.binding != i);
            self.schemas.retain(|s| s.binding != i);
            self.bindings[i] = b;
        } else {
            self.bindings.push(b);
        }
        Ok(())
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) fn key(&self, ty: &ResourceType, id: u64, kind: u8) -> Value {
        let mut key = Vec::with_capacity(17);
        key.push(kind);
        key.extend(self.generation.to_le_bytes());
        key.extend(id.to_le_bytes());
        self.domain.issue(ty, key.into())
    }
    pub(super) fn decode(
        &self,
        value: &Value,
        kind: u8,
    ) -> Result<(u64, ResourceType)> {
        let Value::Resource(r) = value else {
            return Err(DataError::Type);
        };
        if r.domain() != &self.domain {
            return Err(DataError::Issuer);
        }
        let key = r.key();
        if key.len() != 17 || key[0] != kind {
            return Err(DataError::Key);
        }
        if u64::from_le_bytes(key[1..9].try_into().unwrap()) != self.generation
        {
            return Err(DataError::Generation);
        }
        Ok((
            u64::from_le_bytes(key[9..].try_into().unwrap()),
            r.resource_type().clone(),
        ))
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) fn record(&self, value: &Value) -> Result<usize> {
        let (id, ty) = self.decode(value, 0)?;
        let i = self
            .bindings
            .iter()
            .position(|b| b.record.as_ref().is_some_and(|(n, _)| *n == id))
            .ok_or(DataError::Key)?;
        if self.bindings[i].record.as_ref().unwrap().1 != ty {
            return Err(DataError::Type);
        }
        Ok(i)
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) fn field(&self, value: &Value) -> Result<Rc<FieldEntry>> {
        let (id, ty) = self.decode(value, 1)?;
        let slot = self
            .fields
            .iter()
            .find(|f| f.id == id)
            .ok_or(DataError::Key)?;
        if slot.witness != ty {
            return Err(DataError::Type);
        }
        Ok(slot.entry.clone())
    }
    fn schema(&self, value: &Value) -> Result<(Access, SchemaObservation)> {
        let (id, ty) = self.decode(value, 2)?;
        let slot = self
            .schemas
            .iter()
            .find(|f| f.id == id)
            .ok_or(DataError::Key)?;
        if slot.witness != ty {
            return Err(DataError::Type);
        }
        let b = &self.bindings[slot.binding];
        if b.revision != slot.observation.binding_revision() {
            return Err(DataError::Stale);
        }
        Ok((b.attachment.access.clone(), slot.observation.clone()))
    }
    pub(crate) fn status_access(&self, name: &str) -> Result<SharedRecord> {
        Ok(self
            .bindings
            .iter()
            .find(|b| b.name == name)
            .ok_or(DataError::Name)?
            .attachment
            .access
            .provider
            .clone())
    }
    pub(crate) fn observation(&self, value: &Value) -> Result<Operation> {
        let (access, obs) = self.schema(value)?;
        Ok(Operation::Observe(access, obs))
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    fn issue(&mut self) -> Result<u64> {
        let id = next(self.next)?;
        self.next = id;
        Ok(id)
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(crate) fn prepare(
        &mut self,
        op: DataOp,
        args: &[Value],
        witness: Option<ResourceType>,
        site: Site,
    ) -> Result<Operation> {
        match op {
            DataOp::Record => self.prepare_record(text(args, 0)?, witness),
            DataOp::Field => self.prepare_field(args, witness),
            DataOp::Schema => self.prepare_schema(args, witness, site),
            DataOp::Read | DataOp::Write => {
                let entry = self.field(&args[0])?;
                if self.bindings[entry.binding].revision
                    != entry.binding_revision
                {
                    return Err(DataError::Stale);
                }
                Ok(Operation::Field(
                    entry,
                    if op == DataOp::Write {
                        Some(args[1].clone())
                    } else {
                        None
                    },
                ))
            }
            DataOp::ReadSchema => {
                let (a, o) = self.schema(&args[0])?;
                Ok(Operation::SchemaRead(a, o, text(args, 1)?.into()))
            }
            DataOp::Get
            | DataOp::Set
            | DataOp::Load
            | DataOp::Store
            | DataOp::FetchAdd => {
                let i = self.record(&args[0])?;
                Ok(Operation::Row(
                    self.bindings[i].attachment.access.clone(),
                    match op {
                        DataOp::Get => Row::Get,
                        DataOp::Set => Row::Set,
                        DataOp::Load => Row::Load,
                        DataOp::Store => Row::Store,
                        DataOp::FetchAdd => Row::Add,
                        _ => unreachable!("row operation"),
                    },
                    args.get(1).cloned(),
                ))
            }
            DataOp::RequestSchema | DataOp::RequestField => {
                Err(DataError::Profile)
            }
        }
    }

    fn prepare_record(
        &mut self,
        name: &str,
        witness: Option<ResourceType>,
    ) -> Result<Operation> {
        let i = self
            .bindings
            .iter()
            .position(|b| b.name == name)
            .ok_or(DataError::Name)?;
        let ty = witness.ok_or(DataError::Type)?;
        {
            let b = &self.bindings[i];
            let state = b.attachment.access.provider.lock()?;
            b.attachment
                .access
                .check(&state, Need::row(false, false, false))?;
        }
        if let Some((id, old)) = &self.bindings[i].record {
            if old != &ty {
                return Err(DataError::Type);
            }
            return Ok(Operation::Value(self.key(&ty, *id, 0)));
        }
        let id = self.issue()?;
        self.bindings[i].record = Some((id, ty.clone()));
        Ok(Operation::Value(self.key(&ty, id, 0)))
    }

    fn prepare_field(
        &mut self,
        args: &[Value],
        witness: Option<ResourceType>,
    ) -> Result<Operation> {
        let i = self.record(&args[0])?;
        let b = &self.bindings[i];
        let access = b.attachment.access.clone();
        let p = &access.provider;
        let s = p.lock()?;
        let rights = access.check(&s, Need::SCHEMA)?;
        let id = FieldId::named(text(args, 1)?)?;
        let count = self
            .fields
            .iter()
            .filter(|f| Self::same(&f.entry.access.provider, p))
            .count();
        if self.fields.len() >= HARD || count >= p.0.limits.fields {
            return Err(DataError::Budget(Dimension::Views));
        }
        let ty = witness.ok_or(DataError::Type)?;
        let next_id = next(self.next)?;
        let field = s.fields().into_iter().find(|f| f.id == id).unwrap();
        let layout = RecordLayout::default();
        SharedRecord::validate_layout(layout, field.offset, field.width)?;
        let reserved = charge(&p.0.book, &[(Dimension::Views, 1)])?;
        let entry = Rc::new(FieldEntry {
            access: access.clone(),
            binding: i,
            binding_revision: b.revision,
            source: s.source,
            schema: s.schema,
            data: s.data,
            field,
            layout,
            read: rights.read,
            write: rights.write,
            _charge: reserved,
        });
        drop(s);
        self.next = next_id;
        self.fields.push(FieldSlot {
            id: next_id,
            witness: ty.clone(),
            entry,
        });
        Ok(Operation::Value(self.key(&ty, next_id, 1)))
    }

    // In each arm of the data dispatch, `b`, `p` and `s` name the binding,
    // data source and state.
    #[allow(clippy::many_single_char_names)]
    fn prepare_schema(
        &mut self,
        args: &[Value],
        witness: Option<ResourceType>,
        site: Site,
    ) -> Result<Operation> {
        let i = self.record(&args[0])?;
        let b = &self.bindings[i];
        let access = &b.attachment.access;
        let p = &access.provider;
        let s = p.lock()?;
        access.check(&s, Need::SCHEMA)?;
        let count = self
            .schemas
            .iter()
            .filter(|f| Arc::ptr_eq(&f.observation.provider, &p.0.identity))
            .count();
        let m = size_of::<SchemaPayload>();
        if self.schemas.len() + self.reserved(None) >= HARD
            || count + self.reserved(Some(&p.0.identity)) >= p.0.limits.schemas
            || p.0.observations.load(Ordering::Relaxed)
                >= p.0.limits.observations
            || m > p.0.limits.observation_bytes
        {
            return Err(DataError::Profile);
        }
        let ty = witness.ok_or(DataError::Type)?;
        let next_id = next(self.next)?;
        let (reserved, payload) = charge_payload(b, p, &s, m)?;
        let observation = finish_observation(p, reserved, m, payload, site);
        drop(s);
        self.next = next_id;
        self.schemas.push(SchemaSlot {
            id: next_id,
            witness: ty.clone(),
            binding: i,
            observation,
        });
        Ok(Operation::Value(self.key(&ty, next_id, 2)))
    }
}

fn text(args: &[Value], i: usize) -> Result<&str> {
    match &args[i] {
        Value::Text(t) => Ok(t.as_str()),
        _ => Err(DataError::Type),
    }
}
