//! A fixed encoded record. Checked resource identities never grant native access.
use crate::buffer::{Accounting, Book, Charge, Dimension, Ledger, Limits};
use crate::work::Site;
use fipe_io::AccountingError;
#[cfg(test)]
#[cfg(feature = "runner")]
use fipe_semantic::decl;
use fipe_value::value::{
    resource::{ResourceDomain, ResourceType},
    Value,
};
use std::{
    cell::Cell,
    mem::size_of,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, MutexGuard, Weak,
    },
};

#[cfg_attr(not(feature = "runner"), expect(dead_code))]
pub(crate) const API: &str = "pub type resource Record\npub type resource Field\npub type resource Schema\npub record: String -> Record\npub field: Record -> String -> Field\npub read: Field -> Integer\npub write: Field -> Integer -> ()\npub schema: Record -> Schema\npub request_schema: Record -> Schema\npub request_field: Field -> Field\npub read_schema: Schema -> String -> Integer\npub get: Record -> Integer\npub set: Record -> Integer -> ()\npub load: Record -> Integer\npub store: Record -> Integer -> ()\npub fetch_add: Record -> Integer -> Integer";
use crate::work::DataOp;
const HARD: usize = 4;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataError {
    Profile,
    Context,
    Type,
    Issuer,
    Key,
    Generation,
    Name,
    Denied,
    Closed,
    Busy,
    Stale,
    Bounds,
    DType,
    Device,
    Alignment,
    Unsupported,
    Overflow,
    Exhausted,
    Budget(Dimension),
    Failed,
}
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
fn declared_length(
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
type Result<T> = std::result::Result<T, DataError>;
fn charge(book: &Book, amounts: &[(Dimension, u64)]) -> Result<Charge> {
    Charge::reserve(book, None, amounts).map_err(|e| match e {
        AccountingError::Budget(d) => DataError::Budget(d),
        AccountingError::Exhausted => DataError::Exhausted,
    })
}
// Independent grants, one per right.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataGrants {
    pub schema: bool,
    pub read: bool,
    pub write: bool,
    pub atomic: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldOrder {
    CounterTag,
    TagCounter,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldId {
    Counter,
    Tag,
}
impl FieldId {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    fn named(name: &str) -> Result<Self> {
        match name {
            "counter" => Ok(Self::Counter),
            "tag" => Ok(Self::Tag),
            _ => Err(DataError::Unsupported),
        }
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    const fn name(self) -> &'static str {
        match self {
            Self::Counter => "counter",
            Self::Tag => "tag",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DType {
    I64Le,
    Unsupported(u32),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Host,
    Unsupported(u32),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordLayout {
    pub shape: [usize; 1],
    pub stride: usize,
    pub dtype: DType,
    pub device: Device,
    pub alignment: usize,
}
impl Default for RecordLayout {
    fn default() -> Self {
        Self {
            shape: [2],
            stride: 8,
            dtype: DType::I64Le,
            device: Device::Host,
            alignment: 1,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldSchema {
    pub id: FieldId,
    pub name: &'static str,
    pub offset: usize,
    pub width: usize,
    pub dtype: DType,
    pub nullable: bool,
}
/// Each shared record fixes limits for the five native ledger dimensions.
#[derive(Clone, Debug)]
pub struct DataLimits {
    ledger: Limits,
    attachments: usize,
    bindings: usize,
    fields: usize,
    schemas: usize,
    observations: usize,
    observation_bytes: usize,
}
impl Default for DataLimits {
    fn default() -> Self {
        let mut ledger = Limits::default();
        for d in [
            Dimension::Tasks,
            Dimension::PhysicalJobs,
            Dimension::InputBytes,
            Dimension::OutputBytes,
            Dimension::HandoffBytes,
            Dimension::DeliveryBytes,
            Dimension::InFlightBytes,
            Dimension::NativeWrittenBytes,
            Dimension::Requests,
        ] {
            ledger = ledger.with(d, 0);
        }
        ledger = ledger
            .with(Dimension::Backings, 1)
            .with(Dimension::BackingBytes, 16)
            .with(Dimension::Views, 44)
            .with(Dimension::CopyBytes, 1024)
            .with(Dimension::CopiedBytes, 1024);
        Self {
            ledger,
            attachments: 11,
            bindings: 4,
            fields: 4,
            schemas: 4,
            observations: 4,
            observation_bytes: 256,
        }
    }
}
impl DataLimits {
    pub const fn with(
        mut self,
        dimension: Dimension,
        ceiling: u64,
    ) -> Result<Self> {
        let max = match dimension {
            Dimension::Backings => 1,
            Dimension::BackingBytes => 16,
            Dimension::Views => 44,
            Dimension::CopyBytes | Dimension::CopiedBytes => 1024,
            _ => return Err(DataError::Profile),
        };
        if ceiling > max || ceiling > self.ledger.ceiling(dimension) {
            return Err(DataError::Profile);
        }
        self.ledger = self.ledger.with(dimension, ceiling);
        Ok(self)
    }
    pub const fn attachments(mut self, n: usize) -> Result<Self> {
        if n > self.attachments {
            return Err(DataError::Profile);
        }
        self.attachments = n;
        Ok(self)
    }
    pub const fn bindings(mut self, n: usize) -> Result<Self> {
        if n > self.bindings {
            return Err(DataError::Profile);
        }
        self.bindings = n;
        Ok(self)
    }
    pub const fn fields(mut self, n: usize) -> Result<Self> {
        if n > self.fields {
            return Err(DataError::Profile);
        }
        self.fields = n;
        Ok(self)
    }
    pub const fn schemas(mut self, n: usize) -> Result<Self> {
        if n > self.schemas {
            return Err(DataError::Profile);
        }
        self.schemas = n;
        Ok(self)
    }
    pub const fn observations(mut self, n: usize) -> Result<Self> {
        if n > self.observations {
            return Err(DataError::Profile);
        }
        self.observations = n;
        Ok(self)
    }
    pub const fn observation_bytes(mut self, n: usize) -> Result<Self> {
        if n > self.observation_bytes {
            return Err(DataError::Profile);
        }
        self.observation_bytes = n;
        Ok(self)
    }
}
struct Grant {
    token: Arc<()>,
    active: bool,
    rights: DataGrants,
    epoch: u64,
}
struct RecordState {
    bytes: Box<[u8; 16]>,
    order: FieldOrder,
    source: u64,
    schema: u64,
    data: u64,
    closed: bool,
    leased: bool,
    grants: Vec<Grant>,
    reads: u64,
    writes: u64,
    adds: u64,
}
struct Provider {
    state: Mutex<RecordState>,
    identity: Arc<()>,
    limits: DataLimits,
    book: Book,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    observations: Arc<AtomicUsize>,
    #[cfg(test)]
    gate: Mutex<Option<Arc<TestGate>>>,
    _backing: Charge,
}
/// Shared native ownership only; no VM values, sessions or resource witnesses.
#[derive(Clone)]
pub struct SharedRecord(Arc<Provider>);
pub struct Attachment {
    access: Access,
}
#[derive(Clone)]
pub(crate) struct Access {
    provider: SharedRecord,
    token: Arc<()>,
}
/// A weak control cannot retain the backing or issue another attachment.
#[derive(Clone)]
pub struct GrantControl {
    provider: Weak<Provider>,
    token: Arc<()>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataStatus {
    source_revision: u64,
    schema_revision: u64,
    data_revision: u64,
    closed: bool,
    active_field_lease: bool,
    successful_reads: u64,
    successful_writes: u64,
    successful_fetch_adds: u64,
    lifetime_attachments: usize,
    accounting: Accounting,
}
impl DataStatus {
    #[must_use]
    pub const fn source_revision(&self) -> u64 {
        self.source_revision
    }
    #[must_use]
    pub const fn schema_revision(&self) -> u64 {
        self.schema_revision
    }
    #[must_use]
    pub const fn data_revision(&self) -> u64 {
        self.data_revision
    }
    #[must_use]
    pub const fn closed(&self) -> bool {
        self.closed
    }
    #[must_use]
    pub const fn active_field_lease(&self) -> bool {
        self.active_field_lease
    }
    #[must_use]
    pub const fn successful_reads(&self) -> u64 {
        self.successful_reads
    }
    #[must_use]
    pub const fn successful_writes(&self) -> u64 {
        self.successful_writes
    }
    #[must_use]
    pub const fn successful_fetch_adds(&self) -> u64 {
        self.successful_fetch_adds
    }
    #[must_use]
    pub const fn lifetime_attachments(&self) -> usize {
        self.lifetime_attachments
    }
    #[must_use]
    pub const fn accounting(&self) -> &Accounting {
        &self.accounting
    }
}
fn next(n: u64) -> Result<u64> {
    n.checked_add(1).ok_or(DataError::Exhausted)
}
impl RecordState {
    const fn offset(&self, id: FieldId) -> usize {
        match (self.order, id) {
            (FieldOrder::CounterTag, FieldId::Counter)
            | (FieldOrder::TagCounter, FieldId::Tag) => 0,
            _ => 8,
        }
    }
    fn read(&self, offset: usize) -> i64 {
        i64::from_le_bytes(
            self.bytes[offset..offset + 8]
                .try_into()
                .expect("validated extent"),
        )
    }
    fn write(&mut self, offset: usize, value: i64) {
        self.bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    fn fields(&self) -> [FieldSchema; 2] {
        let ids = match self.order {
            FieldOrder::CounterTag => [FieldId::Counter, FieldId::Tag],
            FieldOrder::TagCounter => [FieldId::Tag, FieldId::Counter],
        };
        ids.map(|id| FieldSchema {
            id,
            name: id.name(),
            offset: self.offset(id),
            width: 8,
            dtype: DType::I64Le,
            nullable: false,
        })
    }
    const fn available(&self) -> Result<()> {
        if self.closed {
            Err(DataError::Closed)
        } else {
            Ok(())
        }
    }
    const fn idle(&self) -> Result<()> {
        if self.leased {
            Err(DataError::Busy)
        } else {
            Ok(())
        }
    }
}
impl SharedRecord {
    pub fn new(values: [i64; 2], limits: DataLimits) -> Result<Self> {
        let book = Ledger::new(limits.ledger.clone());
        let backing = charge(
            &book,
            &[(Dimension::Backings, 1), (Dimension::BackingBytes, 16)],
        )?;
        let mut bytes = Box::new([0; 16]);
        bytes[..8].copy_from_slice(&values[0].to_le_bytes());
        bytes[8..].copy_from_slice(&values[1].to_le_bytes());
        Ok(Self(Arc::new(Provider {
            state: Mutex::new(RecordState {
                bytes,
                order: FieldOrder::CounterTag,
                source: 1,
                schema: 1,
                data: 1,
                closed: false,
                leased: false,
                grants: vec![],
                reads: 0,
                writes: 0,
                adds: 0,
            }),
            identity: Arc::new(()),
            limits,
            book,
            observations: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            gate: Mutex::new(None),
            _backing: backing,
        })))
    }
    fn lock(&self) -> Result<MutexGuard<'_, RecordState>> {
        self.0.state.lock().map_err(|_| DataError::Failed)
    }
    pub fn attach(
        &self,
        grants: DataGrants,
    ) -> Result<(Attachment, GrantControl)> {
        let mut s = self.lock()?;
        s.available()?;
        if s.grants.len() >= self.0.limits.attachments {
            return Err(DataError::Profile);
        }
        let token = Arc::new(());
        s.grants.push(Grant {
            token: token.clone(),
            active: true,
            rights: grants,
            epoch: 1,
        });
        Ok((
            Attachment {
                access: Access {
                    provider: self.clone(),
                    token: token.clone(),
                },
            },
            GrantControl {
                provider: Arc::downgrade(&self.0),
                token,
            },
        ))
    }
    pub fn validate_layout(
        layout: RecordLayout,
        offset: usize,
        len: usize,
    ) -> Result<()> {
        if layout.dtype != DType::I64Le {
            return Err(DataError::DType);
        }
        if layout.device != Device::Host {
            return Err(DataError::Device);
        }
        if layout.alignment != 1 {
            return Err(DataError::Alignment);
        }
        if layout.shape != [2]
            || layout.stride != 8
            || len != 8
            || offset.checked_add(len).is_none_or(|end| end > 16)
            || ![0, 8].contains(&offset)
        {
            return Err(DataError::Bounds);
        }
        Ok(())
    }
    pub fn reorder(&self, order: FieldOrder) -> Result<()> {
        let mut s = self.lock()?;
        s.available()?;
        s.idle()?;
        if s.order == order {
            return Ok(());
        }
        let schema = next(s.schema)?;
        let data = next(s.data)?;
        let counter = s.read(s.offset(FieldId::Counter));
        let tag = s.read(s.offset(FieldId::Tag));
        s.order = order;
        let c = s.offset(FieldId::Counter);
        let t = s.offset(FieldId::Tag);
        s.write(c, counter);
        s.write(t, tag);
        s.schema = schema;
        s.data = data;
        Ok(())
    }
    pub fn replace(&self, values: [i64; 2]) -> Result<()> {
        let mut s = self.lock()?;
        s.available()?;
        s.idle()?;
        let source = next(s.source)?;
        let data = next(s.data)?;
        let c = s.offset(FieldId::Counter);
        let t = s.offset(FieldId::Tag);
        s.write(c, values[0]);
        s.write(t, values[1]);
        s.source = source;
        s.data = data;
        Ok(())
    }
    pub fn close(&self) -> Result<()> {
        self.lock()?.closed = true;
        Ok(())
    }
    pub fn status(&self) -> Result<DataStatus> {
        let s = self.lock()?;
        Ok(DataStatus {
            source_revision: s.source,
            schema_revision: s.schema,
            data_revision: s.data,
            closed: s.closed,
            active_field_lease: s.leased,
            successful_reads: s.reads,
            successful_writes: s.writes,
            successful_fetch_adds: s.adds,
            lifetime_attachments: s.grants.len(),
            accounting: Ledger::accounting(&self.0.book),
        })
    }
}
impl GrantControl {
    pub fn set(&self, grants: DataGrants) -> Result<()> {
        let provider = self.provider.upgrade().ok_or(DataError::Closed)?;
        let mut s = provider.state.lock().map_err(|_| DataError::Failed)?;
        let g = s
            .grants
            .iter_mut()
            .find(|g| Arc::ptr_eq(&g.token, &self.token) && g.active)
            .ok_or(DataError::Closed)?;
        if g.rights != grants {
            let epoch = next(g.epoch)?;
            g.rights = grants;
            g.epoch = epoch;
        }
        Ok(())
    }
}
impl Drop for Attachment {
    fn drop(&mut self) {
        // Retirement is cleanup even after poison; it never makes bytes accessible.
        let mut s = self
            .access
            .provider
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(g) = s
            .grants
            .iter_mut()
            .find(|g| Arc::ptr_eq(&g.token, &self.access.token))
        {
            g.active = false;
        }
    }
}
// Independent rights, one per grant.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy)]
struct Need {
    schema: bool,
    read: bool,
    write: bool,
    atomic: bool,
}
impl Need {
    const SCHEMA: Self = Self {
        schema: true,
        read: false,
        write: false,
        atomic: false,
    };
    const fn row(read: bool, write: bool, atomic: bool) -> Self {
        Self {
            schema: false,
            read,
            write,
            atomic,
        }
    }
}
impl Access {
    fn check(&self, s: &RecordState, need: Need) -> Result<DataGrants> {
        let g = s
            .grants
            .iter()
            .find(|g| Arc::ptr_eq(&g.token, &self.token) && g.active)
            .ok_or(DataError::Closed)?;
        let r = g.rights;
        if (need.schema && !r.schema)
            || (need.read && !r.read)
            || (need.write && !r.write)
            || (need.atomic && !r.atomic)
        {
            return Err(DataError::Denied);
        }
        s.available()?;
        Ok(r)
    }
}
struct SchemaPayload {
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
    provider: Arc<()>,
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
struct Binding {
    name: String,
    attachment: Attachment,
    revision: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    record: Option<(u64, ResourceType)>,
}
pub(crate) struct FieldEntry {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    access: Access,
    binding: usize,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    binding_revision: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    source: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    schema: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    data: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    field: FieldSchema,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    layout: RecordLayout,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    read: bool,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    write: bool,
    _charge: Charge,
}
struct FieldSlot {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    id: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    witness: ResourceType,
    entry: Rc<FieldEntry>,
}
struct SchemaSlot {
    id: u64,
    witness: ResourceType,
    binding: usize,
    observation: SchemaObservation,
}
pub(crate) struct MetadataSubject {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    generation: u64,
    binding: usize,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    revision: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    provider: Arc<()>,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    witness: ResourceType,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    field: Option<(bool, bool)>,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    id: u64,
    reserved: Cell<bool>,
}
impl MetadataSubject {
    pub(crate) fn release(&self) {
        self.reserved.set(false);
    }
}
/// Owner-thread tables; native registrations and checked descriptors have different lifetimes.
pub(crate) struct Registry {
    domain: ResourceDomain,
    generation: u64,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    next: u64,
    bindings: Vec<Binding>,
    fields: Vec<FieldSlot>,
    schemas: Vec<SchemaSlot>,
    reservations: Vec<Rc<MetadataSubject>>,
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
    fn reserved(&self, provider: Option<&Arc<()>>) -> usize {
        self.reservations
            .iter()
            .filter(|r| {
                r.reserved.get()
                    && provider.is_none_or(|p| Arc::ptr_eq(p, &r.provider))
            })
            .count()
    }
    // As in `prepare`, `b`, `p`, `s` and `f` name the binding, data source,
    // state and field. The binding-revision comparison is intended.
    #[allow(
        clippy::many_single_char_names,
        clippy::suspicious_operation_groupings,
        clippy::too_many_lines
    )]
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
            if b.revision != f.binding_revision
                || s.source != f.source
                || s.schema != f.schema
                || s.data != f.data
            {
                return Err(DataError::Stale);
            }
            SharedRecord::validate_layout(
                f.layout,
                f.field.offset,
                f.field.width,
            )?;
            if s.fields().into_iter().find(|v| v.id == f.field.id)
                != Some(f.field)
            {
                return Err(DataError::Stale);
            }
        }
        let schema = kind == MetadataKind::Schema;
        if schema
            && (self.schemas.len() + self.reserved(None) >= HARD
                || self
                    .schemas
                    .iter()
                    .filter(|v| {
                        Arc::ptr_eq(&v.observation.provider, &p.0.identity)
                    })
                    .count()
                    + self.reserved(Some(&p.0.identity))
                    >= p.0.limits.schemas)
        {
            return Err(DataError::Profile);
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
        let mut charge = charge(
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
        charge.commit(Dimension::CopiedBytes, m as u64);
        p.0.observations.fetch_add(1, Ordering::Relaxed);
        let observation = SchemaObservation {
            owner: Arc::new(SchemaPayloadOwner {
                payload,
                _charge: charge,
                count: p.0.observations.clone(),
            }),
            provider: p.0.identity.clone(),
            site,
        };
        drop(s);
        if schema {
            self.next = id;
            self.reservations.push(subject.clone());
        }
        Ok((subject, observation, field.map(|(_, f)| f.field.id)))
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
    fn key(&self, ty: &ResourceType, id: u64, kind: u8) -> Value {
        let mut key = Vec::with_capacity(17);
        key.push(kind);
        key.extend(self.generation.to_le_bytes());
        key.extend(id.to_le_bytes());
        self.domain.issue(ty, key.into())
    }
    fn decode(&self, value: &Value, kind: u8) -> Result<(u64, ResourceType)> {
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
    fn record(&self, value: &Value) -> Result<usize> {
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
    fn field(&self, value: &Value) -> Result<Rc<FieldEntry>> {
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
    // In each arm of the data dispatch, `b`, `p` and `s` name the binding,
    // data source and state.
    #[allow(clippy::many_single_char_names, clippy::too_many_lines)]
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(crate) fn prepare(
        &mut self,
        op: DataOp,
        args: &[Value],
        witness: Option<ResourceType>,
        site: Site,
    ) -> Result<Operation> {
        let text = |i: usize| match &args[i] {
            Value::Text(t) => Ok(t.as_str()),
            _ => Err(DataError::Type),
        };
        match op {
            DataOp::Record => {
                let name = text(0)?;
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
            DataOp::Field => {
                let i = self.record(&args[0])?;
                let b = &self.bindings[i];
                let access = b.attachment.access.clone();
                let p = &access.provider;
                let s = p.lock()?;
                let rights = access.check(&s, Need::SCHEMA)?;
                let id = FieldId::named(text(1)?)?;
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
                let field =
                    s.fields().into_iter().find(|f| f.id == id).unwrap();
                let layout = RecordLayout::default();
                SharedRecord::validate_layout(
                    layout,
                    field.offset,
                    field.width,
                )?;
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
            DataOp::Schema => {
                let i = self.record(&args[0])?;
                let b = &self.bindings[i];
                let access = &b.attachment.access;
                let p = &access.provider;
                let s = p.lock()?;
                access.check(&s, Need::SCHEMA)?;
                let count = self
                    .schemas
                    .iter()
                    .filter(|f| {
                        Arc::ptr_eq(&f.observation.provider, &p.0.identity)
                    })
                    .count();
                let m = size_of::<SchemaPayload>();
                if self.schemas.len() + self.reserved(None) >= HARD
                    || count + self.reserved(Some(&p.0.identity))
                        >= p.0.limits.schemas
                    || p.0.observations.load(Ordering::Relaxed)
                        >= p.0.limits.observations
                    || m > p.0.limits.observation_bytes
                {
                    return Err(DataError::Profile);
                }
                let ty = witness.ok_or(DataError::Type)?;
                let next_id = next(self.next)?;
                let mut reserved = charge(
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
                reserved.commit(Dimension::CopiedBytes, m as u64);
                p.0.observations.fetch_add(1, Ordering::Relaxed);
                let observation = SchemaObservation {
                    owner: Arc::new(SchemaPayloadOwner {
                        payload,
                        _charge: reserved,
                        count: p.0.observations.clone(),
                    }),
                    provider: p.0.identity.clone(),
                    site,
                };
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
                Ok(Operation::SchemaRead(a, o, text(1)?.into()))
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
}
#[cfg_attr(not(feature = "runner"), expect(dead_code))]
fn integer(value: &Value) -> Result<i64> {
    match value {
        Value::Int(n) => Ok(*n),
        Value::Big(b) => {
            match Value::integer(b.negative, b.magnitude.clone()) {
                Value::Int(n) => Ok(n),
                _ => Err(DataError::Overflow),
            }
        }
        _ => Err(DataError::Type),
    }
}
fn schema_check(
    a: &Access,
    s: &RecordState,
    o: &SchemaObservation,
) -> Result<()> {
    if !Arc::ptr_eq(&a.provider.0.identity, &o.provider)
        || s.source != o.source_revision()
        || s.schema != o.schema_revision()
    {
        Err(DataError::Stale)
    } else {
        Ok(())
    }
}
#[derive(Clone, Copy)]
pub(crate) enum Row {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Get,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Set,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Load,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Store,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Add,
}
pub(crate) enum Operation {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Value(Value),
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Field(Rc<FieldEntry>, Option<Value>),
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Row(Access, Row, Option<Value>),
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    SchemaRead(Access, SchemaObservation, String),
    Observe(Access, SchemaObservation),
}
impl Operation {
    pub(crate) fn observe(self) -> Result<SchemaObservation> {
        let Self::Observe(a, o) = self else {
            return Err(DataError::Type);
        };
        {
            let s = a.provider.lock()?;
            a.check(&s, Need::SCHEMA)?;
            schema_check(&a, &s, &o)?;
        }
        Ok(o)
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(crate) fn run(self) -> Result<Value> {
        match self {
            Self::Value(v) => Ok(v),
            Self::Observe(_, _) => Err(DataError::Profile),
            Self::Field(entry, value) => {
                let lease = entry.lease(value.as_ref())?;
                #[cfg(test)]
                lease.gate();
                if let Some(value) = value {
                    lease.write(integer(&value)?)?;
                    Ok(Value::Unit)
                } else {
                    Ok(Value::Int(lease.read()?))
                }
            }
            Self::SchemaRead(a, o, name) => {
                let mut s = a.provider.lock()?;
                a.check(
                    &s,
                    Need {
                        schema: true,
                        ..Need::row(true, false, false)
                    },
                )?;
                schema_check(&a, &s, &o)?;
                s.idle()?;
                let field = FieldId::named(&name)?;
                let reads = next(s.reads)?;
                let n = s.read(s.offset(field));
                s.reads = reads;
                Ok(Value::Int(n))
            }
            Self::Row(a, op, value) => {
                let read = matches!(op, Row::Get | Row::Load | Row::Add);
                let write = matches!(op, Row::Set | Row::Store | Row::Add);
                let atomic = matches!(op, Row::Load | Row::Store | Row::Add);
                let mut s = a.provider.lock()?;
                a.check(&s, Need::row(read, write, atomic))?;
                s.idle()?;
                let numeric = value.as_ref().map(integer).transpose()?;
                let reads = if read { next(s.reads)? } else { s.reads };
                let writes = if write { next(s.writes)? } else { s.writes };
                let adds = if matches!(op, Row::Add) {
                    next(s.adds)?
                } else {
                    s.adds
                };
                let data = if write { next(s.data)? } else { s.data };
                let offset = s.offset(FieldId::Counter);
                let old = if read { s.read(offset) } else { 0 };
                let n = if matches!(op, Row::Add) {
                    old.checked_add(numeric.ok_or(DataError::Type)?)
                        .ok_or(DataError::Overflow)?
                } else {
                    numeric.unwrap_or(old)
                };
                if write {
                    s.write(offset, n);
                }
                s.reads = reads;
                s.writes = writes;
                s.adds = adds;
                s.data = data;
                if read {
                    Ok(Value::Int(old))
                } else {
                    Ok(Value::Unit)
                }
            }
        }
    }
}
struct FieldLease {
    provider: SharedRecord,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    offset: usize,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    write: bool,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    next_revision: Option<u64>,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    next_success: u64,
    attempted: bool,
}
impl FieldEntry {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    fn lease(&self, value: Option<&Value>) -> Result<FieldLease> {
        let write = value.is_some();
        let mut s = self.access.provider.lock()?;
        if (write && !self.write) || (!write && !self.read) {
            return Err(DataError::Denied);
        }
        self.access.check(&s, Need::row(!write, write, false))?;
        if s.source != self.source
            || s.schema != self.schema
            || s.data != self.data
        {
            return Err(DataError::Stale);
        }
        s.idle()?;
        SharedRecord::validate_layout(
            self.layout,
            self.field.offset,
            self.field.width,
        )?;
        if let Some(v) = value {
            integer(v)?;
        }
        let revision = if write { Some(next(s.data)?) } else { None };
        let success = next(if write { s.writes } else { s.reads })?;
        s.leased = true;
        Ok(FieldLease {
            provider: self.access.provider.clone(),
            offset: self.field.offset,
            write,
            next_revision: revision,
            next_success: success,
            attempted: false,
        })
    }
}
impl FieldLease {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    fn read(mut self) -> Result<i64> {
        if self.write {
            return Err(DataError::Type);
        }
        let mut s = self.provider.lock()?;
        let n = s.read(self.offset);
        s.reads = self.next_success;
        s.leased = false;
        self.attempted = true;
        Ok(n)
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    fn write(mut self, n: i64) -> Result<()> {
        if !self.write {
            return Err(DataError::Type);
        }
        let mut s = self.provider.lock()?;
        s.write(self.offset, n);
        s.data = self.next_revision.expect("write permit");
        s.writes = self.next_success;
        s.leased = false;
        self.attempted = true;
        Ok(())
    }
}
impl Drop for FieldLease {
    fn drop(&mut self) {
        if !self.attempted {
            let mut s = self
                .provider
                .0
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            s.leased = false;
        }
    }
}

#[cfg(test)]
struct TestGate {
    admitted: std::sync::mpsc::Sender<()>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}
#[cfg(test)]
impl FieldLease {
    fn gate(&self) {
        let gate = self.provider.0.gate.lock().unwrap().clone();
        if let Some(g) = gate {
            g.admitted.send(()).expect("parent admission observer");
            g.release
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(300))
                .expect("parent release/rescue");
        }
    }
}

// Short names track records, data sources, fields, Contexts and Hosts. Each
// test keeps one complete protocol scenario and its assertions together.
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
#[cfg(test)]
#[cfg(feature = "runner")]
mod tests;

// Short names track Context, checked code, execution and metadata ticket.
// Each test keeps the complete source-association scenario together.
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
#[cfg(test)]
#[cfg(feature = "runner")]
mod metadata_source_tests;
