//! A fixed encoded record. Checked resource identities never grant native access.
use crate::buffer::{Accounting, Book, Charge, Dimension, Ledger, Limits};
use crate::work::Site;
use fipe::value::{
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

pub(crate) const API: &str = "pub type resource Record\npub type resource Field\npub type resource Schema\npub record: String -> Record\npub field: Record -> String -> Field\npub read: Field -> Integer\npub write: Field -> Integer -> ()\npub schema: Record -> Schema\npub request_schema: Record -> Schema\npub request_field: Field -> Field\npub read_schema: Schema -> String -> Integer\npub get: Record -> Integer\npub set: Record -> Integer -> ()\npub load: Record -> Integer\npub store: Record -> Integer -> ()\npub fetch_add: Record -> Integer -> Integer";
use crate::work::interface::DataOp;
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
/// Native protocol refusals are distinct from checked provider failures.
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
fn declared_length(
    namespace: &fipe::decl::Namespace,
    name: &str,
) -> std::result::Result<usize, MetadataError> {
    match namespace.ty(name) {
        Some(decl)
            if matches!(
                decl.kind,
                fipe::decl::Kind::Type { opaque: true, .. }
            ) =>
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
        fipe_io::AccountingError::Budget(d) => DataError::Budget(d),
        fipe_io::AccountingError::Exhausted => DataError::Exhausted,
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
    fn named(name: &str) -> Result<Self> {
        match name {
            "counter" => Ok(Self::Counter),
            "tag" => Ok(Self::Tag),
            _ => Err(DataError::Unsupported),
        }
    }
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
/// Immutable provider ceilings. Only the five native ledger dimensions apply.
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
/// The exact backing a checkpoint was taken over: owner identity,
/// revisions and field order. The same schema is not the same data.
#[cfg(feature = "checkpoint")]
#[derive(Clone, Debug)]
pub struct RecordPin {
    // Holding the Arc keeps the owner address unique while the pin lives.
    identity: Arc<()>,
    source: u64,
    schema: u64,
    data: u64,
    order: FieldOrder,
}
#[cfg(feature = "checkpoint")]
impl SharedRecord {
    /// Pins the current backing. `Closed` if closed, `Busy` if a field
    /// lease is active.
    pub fn pin(&self) -> Result<RecordPin> {
        let s = self.lock()?;
        s.available()?;
        s.idle()?;
        Ok(RecordPin {
            identity: self.0.identity.clone(),
            source: s.source,
            schema: s.schema,
            data: s.data,
            order: s.order,
        })
    }
    /// Checks every pin under all record locks, then runs `publish`.
    ///
    /// Before locking: a pin of another owner is `Stale`, a
    /// `GrantControl` of another record is `Issuer` (`Closed` if its
    /// record is gone) and a repeated owner is `Busy`. Locks are taken
    /// in owner-identity order, never slice order. Under all locks a
    /// changed revision or field order is `Stale`, then `Closed`, an
    /// active lease `Busy`, and a grant that is inactive or lacks read
    /// rights `Denied`. `publish` must only move preallocated state; its
    /// result is returned after every lock is released, so a displaced
    /// value drops outside the locks.
    pub fn revalidate<T>(
        pins: &[(&Self, &GrantControl, &RecordPin)],
        publish: impl FnOnce() -> T,
    ) -> Result<T> {
        for (record, control, pin) in pins {
            if !Arc::ptr_eq(&pin.identity, &record.0.identity) {
                return Err(DataError::Stale);
            }
            let issuer = control.provider.upgrade().ok_or(DataError::Closed)?;
            if !Arc::ptr_eq(&issuer, &record.0) {
                return Err(DataError::Issuer);
            }
        }
        let mut order: Vec<usize> = (0..pins.len()).collect();
        order.sort_unstable_by_key(|&i| Arc::as_ptr(&pins[i].0 .0.identity));
        if order.windows(2).any(|w| {
            Arc::ptr_eq(&pins[w[0]].0 .0.identity, &pins[w[1]].0 .0.identity)
        }) {
            return Err(DataError::Busy);
        }
        let mut guards: Vec<Option<MutexGuard<'_, RecordState>>> =
            pins.iter().map(|_| None).collect();
        for i in order {
            guards[i] = Some(pins[i].0.lock()?);
        }
        for ((_, control, pin), guard) in pins.iter().zip(&guards) {
            let s = guard.as_ref().expect("every pin is locked");
            if s.source != pin.source
                || s.schema != pin.schema
                || s.data != pin.data
                || s.order != pin.order
            {
                return Err(DataError::Stale);
            }
            s.available()?;
            s.idle()?;
            if !s.grants.iter().any(|g| {
                Arc::ptr_eq(&g.token, &control.token)
                    && g.active
                    && g.rights.read
            }) {
                return Err(DataError::Denied);
            }
        }
        let published = publish();
        drop(guards);
        Ok(published)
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
/// Descriptive ownership only. This contains no provider or backing owner.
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
    record: Option<(u64, ResourceType)>,
}
pub(crate) struct FieldEntry {
    access: Access,
    binding: usize,
    binding_revision: u64,
    source: u64,
    schema: u64,
    data: u64,
    field: FieldSchema,
    layout: RecordLayout,
    read: bool,
    write: bool,
    _charge: Charge,
}
struct FieldSlot {
    id: u64,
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
    generation: u64,
    binding: usize,
    revision: u64,
    provider: Arc<()>,
    witness: ResourceType,
    field: Option<(bool, bool)>,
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
    fn reserved(&self, provider: Option<&Arc<()>>) -> usize {
        self.reservations
            .iter()
            .filter(|r| {
                r.reserved.get()
                    && provider.is_none_or(|p| Arc::ptr_eq(p, &r.provider))
            })
            .count()
    }
    // `b`/`p`/`s`/`f` name binding, provider, state and field as in
    // `prepare`; the binding-revision comparison is intended.
    #[allow(
        clippy::many_single_char_names,
        clippy::suspicious_operation_groupings,
        clippy::too_many_lines
    )]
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
    #[cfg(all(test, feature = "native-io"))]
    pub(crate) const fn exhaust_generation_for_test(&mut self) {
        self.generation = u64::MAX;
    }
    pub(crate) fn preflight_reset(&self) -> Result<()> {
        next(self.generation)?;
        for b in &self.bindings {
            next(b.revision)?;
        }
        Ok(())
    }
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
    fn issue(&mut self) -> Result<u64> {
        let id = next(self.next)?;
        self.next = id;
        Ok(id)
    }
    // One dispatch over the data members; `b`/`p`/`s` name binding,
    // provider and state in every arm.
    #[allow(clippy::many_single_char_names, clippy::too_many_lines)]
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
    Get,
    Set,
    Load,
    Store,
    Add,
}
pub(crate) enum Operation {
    Value(Value),
    Field(Rc<FieldEntry>, Option<Value>),
    Row(Access, Row, Option<Value>),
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
    offset: usize,
    write: bool,
    next_revision: Option<u64>,
    next_success: u64,
    attempted: bool,
}
impl FieldEntry {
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

// Short names track records, providers, fields, Contexts and Hosts. Each
// test keeps one complete protocol scenario and its assertions together.
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::{Context, Host, Progress};
    use std::{
        sync::{
            atomic::AtomicBool,
            mpsc::{self, Receiver, Sender},
        },
        thread::{self, JoinHandle},
        time::Duration,
    };
    // Each checked session line costs seconds in a debug build (worker
    // threads check their own lines), so the rescue bound is generous.
    const WAIT: Duration = Duration::from_secs(300);
    fn full() -> DataGrants {
        DataGrants {
            schema: true,
            read: true,
            write: true,
            atomic: true,
        }
    }
    fn value(p: Progress) -> Value {
        match p {
            Progress::Done(Ok(v)) => v,
            _ => panic!("expected checked value"),
        }
    }
    fn run(c: &mut Context, h: &mut Host, source: &str) -> Value {
        let p = c.prepare(source).unwrap();
        value(c.execute(h, &p, None).unwrap().1)
    }
    fn apply(
        c: &mut Context,
        h: &mut Host,
        source: &str,
        input: Value,
    ) -> Progress {
        let p = c.prepare(source).unwrap();
        c.execute(h, &p, Some(input)).unwrap().1
    }
    fn refusal(p: Progress, name: &str) {
        let Progress::Done(Err(f)) = p else {
            panic!("expected {name}")
        };
        assert_eq!(f.reason, fipe::value::Reason::Host(name.into()));
    }
    fn setup(
        limits: DataLimits,
    ) -> (SharedRecord, GrantControl, Context, Host) {
        let p = SharedRecord::new([2, 7], limits).unwrap();
        let (a, g) = p.attach(full()).unwrap();
        let mut h = Host::default();
        h.register_data("r", a).unwrap();
        (p, g, Context::default(), h)
    }
    fn physical(p: &SharedRecord) -> ([u8; 16], [i64; 2]) {
        let s = p.lock().unwrap();
        (
            *s.bytes,
            [
                s.read(s.offset(FieldId::Counter)),
                s.read(s.offset(FieldId::Tag)),
            ],
        )
    }
    fn native_tid() -> String {
        std::fs::read_link("/proc/thread-self")
            .unwrap()
            .display()
            .to_string()
    }

    #[test]
    fn get_uses_read_rights_without_atomic_authority() {
        let (provider, grant, mut context, mut host) =
            setup(DataLimits::default());
        grant
            .set(DataGrants {
                atomic: false,
                ..full()
            })
            .unwrap();
        assert_eq!(
            run(&mut context, &mut host, "data.get (data.record \"r\")"),
            Value::Int(2)
        );
        let checked = context.prepare("data.load (data.record \"r\")").unwrap();
        refusal(
            context.execute(&mut host, &checked, None).unwrap().1,
            "Denied",
        );
        assert_eq!(provider.status().unwrap().successful_reads(), 1);
    }

    #[test]
    fn encoded_bytes_reorder_write_and_numeric_admission_are_real() {
        use fipe::{token::Magnitude, value::BigInt};
        let (p, _, mut c, mut h) = setup(DataLimits::default());
        let initial = physical(&p);
        assert_eq!(&initial.0[..8], &2i64.to_le_bytes());
        assert_eq!(&initial.0[8..], &7i64.to_le_bytes());
        let field =
            run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
        assert_eq!(
            value(apply(&mut c, &mut h, "f => data.write f -5", field.clone())),
            Value::Unit
        );
        let changed = physical(&p);
        assert_eq!(&changed.0[..8], &(-5i64).to_le_bytes());
        assert_eq!(&changed.0[8..], &7i64.to_le_bytes());
        refusal(apply(&mut c, &mut h, "data.read", field), "Stale");
        p.reorder(FieldOrder::TagCounter).unwrap();
        let reordered = physical(&p);
        assert_eq!(reordered.1, [-5, 7]);
        assert_eq!(&reordered.0[..8], &7i64.to_le_bytes());
        assert_eq!(&reordered.0[8..], &(-5i64).to_le_bytes());
        for (negative, magnitude, want) in
            [(false, 7u64, 7), (true, 0, 0), (true, 1u64 << 63, i64::MIN)]
        {
            let noncanonical = Value::Big(Rc::new(BigInt {
                negative,
                magnitude: Magnitude::from(magnitude),
            }));
            assert_eq!(integer(&noncanonical), Ok(want));
            assert_eq!(
                value(apply(
                    &mut c,
                    &mut h,
                    "x => data.set (data.record \"r\") x",
                    noncanonical
                )),
                Value::Unit
            );
            assert_eq!(physical(&p).1[0], want);
        }
        assert_eq!(integer(&Value::text("7")), Err(DataError::Type));
        assert_eq!(
            integer(&Value::Big(Rc::new(BigInt {
                negative: false,
                magnitude: Magnitude::from(u64::MAX)
            }))),
            Err(DataError::Overflow)
        );
        println!(
            "actual encoded16 before={:?} after={:?}; reordered={:?}",
            initial.0, changed.0, reordered.0
        );
    }

    struct GateRescue {
        release: Sender<()>,
        worker: Option<JoinHandle<(i64, String)>>,
    }
    impl Drop for GateRescue {
        fn drop(&mut self) {
            let _ = self.release.send(());
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
    fn gated_checked_use(write: bool) {
        let (p, parent_control, mut c, mut h) = setup(DataLimits::default());
        let book = p.0.book.clone();
        let weak = Arc::downgrade(&p.0);
        let before = physical(&p).0;
        let schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
        let observation = h.data_schema(&schema).unwrap();
        let alias = observation.clone();
        let m = size_of::<SchemaPayload>() as u64;
        assert!(m <= 256);
        assert_eq!(Ledger::accounting(&book).live(Dimension::CopyBytes), m);
        let (attachment, control) = p.attach(full()).unwrap();
        let (admitted_tx, admitted) = mpsc::channel();
        let (release_tx, release) = mpsc::channel();
        *p.0.gate.lock().unwrap() = Some(Arc::new(TestGate {
            admitted: admitted_tx,
            release: Mutex::new(release),
        }));
        let weak_worker = weak.clone();
        let mut rescue = GateRescue {
            release: release_tx,
            worker: None,
        };
        rescue.worker = Some(
            thread::Builder::new()
                .name("checked-field-owner".into())
                .spawn(move || {
                    let mut c = Context::default();
                    let mut h = Host::default();
                    h.register_data("r", attachment).unwrap();
                    let f = run(
                        &mut c,
                        &mut h,
                        "data.field (data.record \"r\") \"counter\"",
                    );
                    let source = if write {
                        "f => data.write f 9"
                    } else {
                        "data.read"
                    };
                    let result =
                        value(apply(&mut c, &mut h, source, f.clone()));
                    assert_eq!(
                        result,
                        if write { Value::Unit } else { Value::Int(2) }
                    );
                    refusal(apply(&mut c, &mut h, "data.read", f), "Denied");
                    let provider = SharedRecord(weak_worker.upgrade().unwrap());
                    let n = physical(&provider).1[0];
                    drop(provider);
                    drop(h);
                    drop(c);
                    (n, native_tid())
                })
                .unwrap(),
        );
        admitted.recv_timeout(WAIT).unwrap();
        assert!(p.status().unwrap().active_field_lease());
        assert_eq!(p.reorder(FieldOrder::TagCounter), Err(DataError::Busy));
        assert_eq!(p.replace([99, 88]), Err(DataError::Busy));
        refusal(
            {
                let checked =
                    c.prepare("data.get (data.record \"r\")").unwrap();
                c.execute(&mut h, &checked, None).unwrap().1
            },
            "Busy",
        );
        control.set(DataGrants::default()).unwrap();
        p.close().unwrap();
        drop(h);
        drop(c);
        drop(p);
        assert_eq!(parent_control.set(full()), Err(DataError::Closed));
        assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 1);
        rescue.release.send(()).unwrap();
        let (n, tid) = rescue.worker.take().unwrap().join().unwrap();
        assert_eq!(n, if write { 9 } else { 2 });
        assert!(weak.upgrade().is_none());
        assert_eq!(control.set(full()), Err(DataError::Closed));
        let accounting = Ledger::accounting(&book);
        assert_eq!(accounting.live(Dimension::Backings), 0);
        assert_eq!(accounting.live(Dimension::BackingBytes), 0);
        assert_eq!(accounting.live(Dimension::Views), 0);
        assert_eq!(accounting.live(Dimension::CopyBytes), m);
        assert_eq!(accounting.committed(Dimension::CopiedBytes), m);
        drop(observation);
        assert_eq!(Ledger::accounting(&book).live(Dimension::CopyBytes), m);
        drop(alias);
        assert_eq!(Ledger::accounting(&book).live(Dimension::CopyBytes), 0);
        assert_eq!(
            Ledger::accounting(&book).committed(Dimension::CopiedBytes),
            m
        );
        println!("checked gated {} pid={} worker={tid} original16={before:?} accepted completion={n}; joined/backing0/views0, descriptive payload={m} until final alias",if write{"write"}else{"read"},std::process::id());
    }
    #[test]
    fn checked_read_lease_retains_original_storage_through_revoke_close_and_join(
    ) {
        gated_checked_use(false);
    }
    #[test]
    fn checked_write_lease_retains_original_storage_through_revoke_close_and_join(
    ) {
        gated_checked_use(true);
    }

    #[test]
    fn unattempted_lease_and_poison_refuse_without_leaking_unrelated_charges() {
        let (p, _, mut c, mut h) = setup(DataLimits::default());
        let f =
            run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
        let (a, _) = p.attach(full()).unwrap();
        let entry = FieldEntry {
            access: a.access.clone(),
            binding: 0,
            binding_revision: 1,
            source: 1,
            schema: 1,
            data: 1,
            field: p.lock().unwrap().fields()[0],
            layout: RecordLayout::default(),
            read: true,
            write: true,
            _charge: charge(&p.0.book, &[(Dimension::Views, 1)]).unwrap(),
        };
        let before = physical(&p);
        let old = p.status().unwrap();
        let lease = entry.lease(Some(&Value::Int(4))).unwrap();
        assert!(p.status().unwrap().active_field_lease());
        drop(lease);
        assert_eq!(physical(&p), before);
        assert_eq!(p.status().unwrap(), old);
        drop(entry);
        drop(a);
        let book = p.0.book.clone();
        let provider = p.clone();
        let failed = thread::spawn(move || {
            let _guard = provider.0.state.lock().unwrap();
            panic!("test-only record poison")
        })
        .join();
        assert!(failed.is_err());
        refusal(apply(&mut c, &mut h, "data.read", f), "Failed");
        assert_eq!(p.status().err(), Some(DataError::Failed));
        assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 1);
        drop(h);
        drop(p);
        assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 0);
        assert_eq!(Ledger::accounting(&book).live(Dimension::Views), 0);
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Injection {
        None,
        Spawn,
        Prepare,
        Provider,
        Panic,
        MissingRead,
        Parent,
        ParentPanic,
    }
    enum Command {
        Go,
        Read,
        Store(i64),
        Abort,
    }
    enum Report {
        Ready,
        Read(i64),
        Stored,
        Done { calls: usize, sum: i128 },
        Failed(String),
    }
    #[derive(Default, Debug)]
    struct Census {
        started: usize,
        exited: usize,
        joined: usize,
        failures: usize,
        tids: Vec<String>,
        contexts: Vec<usize>,
        sources: Vec<String>,
    }
    struct Exit(Arc<Mutex<Census>>);
    impl Drop for Exit {
        fn drop(&mut self) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .exited += 1;
        }
    }
    struct Worker {
        command: Option<Sender<Command>>,
        report: Receiver<Report>,
        join: Option<JoinHandle<std::result::Result<(), String>>>,
    }
    struct Rescue {
        workers: Vec<Worker>,
        abort: Arc<AtomicBool>,
        census: Arc<Mutex<Census>>,
    }
    impl Rescue {
        fn new(census: Arc<Mutex<Census>>) -> Self {
            Self {
                workers: vec![],
                abort: Arc::new(AtomicBool::new(false)),
                census,
            }
        }
        fn finish(&mut self) -> std::result::Result<(), String> {
            self.abort.store(true, Ordering::Release);
            for w in &mut self.workers {
                if let Some(tx) = w.command.take() {
                    let _ = tx.send(Command::Abort);
                }
            }
            let mut failure = None;
            for w in &mut self.workers {
                if let Some(join) = w.join.take() {
                    let result = join.join();
                    let mut census = self
                        .census
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    census.joined += 1;
                    match result {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => {
                            census.failures += 1;
                            failure.get_or_insert(e);
                        }
                        Err(_) => {
                            census.failures += 1;
                            failure
                                .get_or_insert_with(|| "worker panic".into());
                        }
                    }
                }
            }
            failure.map_or(Ok(()), Err)
        }
        fn send(
            &self,
            index: usize,
            command: Command,
        ) -> std::result::Result<(), String> {
            self.workers[index]
                .command
                .as_ref()
                .ok_or("retired sender")?
                .send(command)
                .map_err(|_| "worker command disconnected".into())
        }
        fn recv(
            &self,
            index: usize,
            wait: Duration,
        ) -> std::result::Result<Report, String> {
            match self.workers[index].report.recv_timeout(wait) {
                Ok(Report::Failed(e)) => Err(e),
                Ok(r) => Ok(r),
                Err(e) => Err(format!("worker{index} report {e}")),
            }
        }
    }
    impl Drop for Rescue {
        fn drop(&mut self) {
            let _ = self.finish();
        }
    }
    fn expected(n: usize) -> std::result::Result<i64, String> {
        if n == 0 {
            return Err("zero rounds".into());
        }
        n.checked_mul(10)
            .and_then(|n| i64::try_from(n).ok())
            .ok_or_else(|| "10*N overflow before spawn".into())
    }
    fn checked_value(
        c: &mut Context,
        h: &mut Host,
        p: &crate::work::Checked,
        input: Option<Value>,
    ) -> std::result::Result<Value, String> {
        match c
            .execute(h, p, input)
            .map_err(|e| format!("execute {e:?}"))?
            .1
        {
            Progress::Done(Ok(v)) => Ok(v),
            Progress::Done(Err(f)) => Err(format!(
                "provider {:?} source={:?}",
                f.reason,
                &c.source()[f.span.start..f.span.end]
            )),
            Progress::Metadata(_) => panic!("unexpected metadata request"),
            Progress::Pending(_) => Err("unexpected asynchronous data".into()),
        }
    }
    fn worker_body(
        settings: (usize, usize, bool, Injection),
        attachment: Attachment,
        commands: &Receiver<Command>,
        reports: &Sender<Report>,
        abort: &AtomicBool,
        census: &Arc<Mutex<Census>>,
    ) -> std::result::Result<(), String> {
        let (index, n, negative, injection) = settings;
        let _exit = Exit(census.clone());
        let mut c = Context::default();
        let mut h = Host::with_limits(Limits::default())
            .map_err(|e| format!("bounded Host {e:?}"))?;
        h.register_data("shared", attachment)
            .map_err(|e| format!("registration {e:?}"))?;
        let source = if negative {
            "data.get (data.record \"shared\")"
        } else {
            "data.fetch_add (data.record \"shared\") 1"
        };
        {
            let mut v = census.lock().unwrap();
            v.tids.push(native_tid());
            v.contexts.push(&raw const c as usize);
            v.sources.push(source.into());
        }
        let p = c
            .prepare(if injection == Injection::Prepare && index == 3 {
                "data.not_a_member"
            } else {
                source
            })
            .map_err(|e| format!("prepare {e:?}"))?;
        let setter = if negative {
            Some(
                c.prepare("x => data.set (data.record \"shared\") x")
                    .map_err(|e| format!("prepare setter {e:?}"))?,
            )
        } else {
            None
        };
        reports
            .send(Report::Ready)
            .map_err(|_| "parent disconnected")?;
        let command = commands
            .recv_timeout(WAIT)
            .map_err(|e| format!("wait Go {e}"))?;
        if abort.load(Ordering::Acquire) || matches!(command, Command::Abort) {
            return Ok(());
        }
        if !matches!(command, Command::Go) {
            return Err("expected Go".into());
        }
        let mut sum = 0i128;
        for round in 0..n {
            if abort.load(Ordering::Acquire) {
                return Ok(());
            }
            if negative {
                match commands
                    .recv_timeout(WAIT)
                    .map_err(|e| format!("wait read {e}"))?
                {
                    Command::Read => {}
                    Command::Abort => return Ok(()),
                    _ => return Err("expected read command".into()),
                }
                if abort.load(Ordering::Acquire) {
                    return Ok(());
                }
                assert!(
                    !(index == 3
                        && round == 0
                        && injection == Injection::Panic),
                    "injected worker panic before checked read"
                );
                let Value::Int(observed) =
                    checked_value(&mut c, &mut h, &p, None)?
                else {
                    return Err("noninteger read".into());
                };
                if !(index == 3
                    && round == 0
                    && injection == Injection::MissingRead)
                {
                    reports
                        .send(Report::Read(observed))
                        .map_err(|_| "parent disconnected")?;
                }
                match commands
                    .recv_timeout(WAIT)
                    .map_err(|e| format!("wait store {e}"))?
                {
                    Command::Store(n) => {
                        if abort.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        if n != observed
                            .checked_add(1)
                            .ok_or("negative control overflow")?
                        {
                            return Err(
                                "parent changed checked observation".into()
                            );
                        }
                        assert_eq!(
                            checked_value(
                                &mut c,
                                &mut h,
                                setter.as_ref().unwrap(),
                                Some(Value::Int(n))
                            )?,
                            Value::Unit
                        );
                    }
                    Command::Abort => return Ok(()),
                    _ => return Err("expected store command".into()),
                }
                reports
                    .send(Report::Stored)
                    .map_err(|_| "parent disconnected")?;
            } else {
                let Value::Int(old) = checked_value(&mut c, &mut h, &p, None)?
                else {
                    return Err("noninteger atomic result".into());
                };
                sum += i128::from(old);
            }
        }
        let work = h.accounting().map_err(|e| format!("{e:?}"))?;
        for dimension in [
            Dimension::Tasks,
            Dimension::PhysicalJobs,
            Dimension::Backings,
            Dimension::BackingBytes,
            Dimension::Views,
            Dimension::CopyBytes,
            Dimension::InputBytes,
            Dimension::OutputBytes,
            Dimension::HandoffBytes,
            Dimension::DeliveryBytes,
            Dimension::CopiedBytes,
            Dimension::InFlightBytes,
            Dimension::NativeWrittenBytes,
            Dimension::Requests,
        ] {
            if work.used(dimension) != 0 {
                return Err(format!(
                    "data operation charged unrelated Work {dimension:?}"
                ));
            }
        }
        reports
            .send(Report::Done { calls: n, sum })
            .map_err(|_| "parent disconnected")?;
        Ok(())
    }
    fn cohort(
        p: &SharedRecord,
        n: usize,
        negative: bool,
        reorder: bool,
        injection: Injection,
        census: Arc<Mutex<Census>>,
    ) -> std::result::Result<(i128, usize), String> {
        let total = expected(n)?;
        // Installed before the first fallible attachment/spawn; all returns rescue every started worker.
        let mut rescue = Rescue::new(census);
        let mut controls = vec![];
        for index in 0..10 {
            if index == 3 && injection == Injection::Spawn {
                return Err("injected partial-spawn refusal".into());
            }
            let (attachment, control) = p
                .attach(DataGrants::default())
                .map_err(|e| format!("attach {e:?}"))?;
            controls.push(control);
            let (tx, commands) = mpsc::channel();
            let (reports, rx) = mpsc::channel();
            let abort = rescue.abort.clone();
            let count = rescue.census.clone();
            let join = thread::Builder::new()
                .name(format!("checked-data-{index}"))
                .spawn(move || {
                    let result = worker_body(
                        (index, n, negative, injection),
                        attachment,
                        &commands,
                        &reports,
                        &abort,
                        &count,
                    );
                    drop(commands);
                    if let Err(e) = &result {
                        let _ = reports.send(Report::Failed(e.clone()));
                    }
                    result
                })
                .map_err(|e| format!("spawn {e}"))?;
            rescue.workers.push(Worker {
                command: Some(tx),
                report: rx,
                join: Some(join),
            });
            rescue.census.lock().unwrap().started += 1;
        }
        for i in 0..10 {
            if !matches!(rescue.recv(i, WAIT)?, Report::Ready) {
                return Err("expected readiness".into());
            }
        }
        for (i, control) in controls.iter().enumerate() {
            control
                .set(if injection == Injection::Provider && i == 3 {
                    DataGrants {
                        read: true,
                        write: true,
                        schema: true,
                        atomic: false,
                    }
                } else {
                    full()
                })
                .map_err(|e| format!("enable {e:?}"))?;
        }
        for i in 0..10 {
            rescue.send(i, Command::Go)?;
        }
        if negative {
            for round in 0..n {
                for i in 0..10 {
                    rescue.send(i, Command::Read)?;
                }
                let mut observed = [0; 10];
                for (i, slot) in observed.iter_mut().enumerate() {
                    let wait = if injection == Injection::MissingRead && i == 3
                    {
                        Duration::from_millis(200)
                    } else {
                        WAIT
                    };
                    let Report::Read(value) = rescue.recv(i, wait)? else {
                        return Err("expected checked read".into());
                    };
                    if usize::try_from(value).ok() != Some(round) {
                        return Err(format!(
                            "round{round} worker{i} read{value}"
                        ));
                    }
                    *slot = value;
                }
                assert!(
                    injection != Injection::ParentPanic,
                    "injected parent panic before store release"
                );
                if injection == Injection::Parent {
                    return Err(
                        "injected parent failure before store release".into()
                    );
                }
                for (i, value) in observed.iter().enumerate() {
                    rescue.send(
                        i,
                        Command::Store(
                            value
                                .checked_add(1)
                                .ok_or("parent add overflow")?,
                        ),
                    )?;
                }
                for i in 0..10 {
                    if !matches!(rescue.recv(i, WAIT)?, Report::Stored) {
                        return Err("expected checked store".into());
                    }
                }
            }
        }
        let mut done = [false; 10];
        let mut sum = 0i128;
        let mut middle_reorders = 0;
        let start = std::time::Instant::now();
        let mut order = false;
        while done.iter().any(|x| !x) {
            if start.elapsed() > WAIT {
                return Err("completion timeout requests rescue".into());
            }
            if reorder {
                let adds = p
                    .status()
                    .map_err(|e| format!("status {e:?}"))?
                    .successful_fetch_adds();
                order = !order;
                p.reorder(if order {
                    FieldOrder::TagCounter
                } else {
                    FieldOrder::CounterTag
                })
                .map_err(|e| format!("reorder {e:?}"))?;
                if adds > 0 && adds < total.cast_unsigned() {
                    middle_reorders += 1;
                }
            }
            for (i, finished) in done.iter_mut().enumerate() {
                if !*finished {
                    match rescue.workers[i].report.try_recv() {
                        Ok(Report::Done {
                            calls,
                            sum: checksum,
                        }) => {
                            if calls != n {
                                return Err("wrong invocation count".into());
                            }
                            sum += checksum;
                            *finished = true;
                        }
                        Ok(Report::Failed(e)) => return Err(e),
                        Ok(_) => {
                            return Err("unexpected completion report".into())
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            return Err(format!("worker{i} disconnected"))
                        }
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                }
            }
            thread::yield_now();
        }
        rescue.finish()?;
        Ok((sum, middle_reorders))
    }
    fn successful_cohort(n: usize, negative: bool, reorder: bool) {
        let p = SharedRecord::new([0, 7], DataLimits::default()).unwrap();
        let book = p.0.book.clone();
        let (a, _) = p.attach(full()).unwrap();
        let mut c = Context::default();
        let mut h = Host::default();
        h.register_data("r", a).unwrap();
        let old_field =
            run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
        let old_schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
        let census = Arc::new(Mutex::new(Census::default()));
        let (checksum, middle) =
            cohort(&p, n, negative, reorder, Injection::None, census.clone())
                .unwrap();
        let want = if negative {
            i64::try_from(n).unwrap()
        } else {
            expected(n).unwrap()
        };
        let physical = physical(&p);
        assert_eq!(physical.1, [want, 7]);
        let status = p.status().unwrap();
        assert_eq!(status.successful_reads(), (10 * n) as u64);
        assert_eq!(status.successful_writes(), (10 * n) as u64);
        assert_eq!(
            status.successful_fetch_adds(),
            if negative { 0 } else { (10 * n) as u64 }
        );
        assert_eq!(status.lifetime_attachments(), 11);
        if !negative {
            let total = i128::from(want);
            assert_eq!(checksum, total * (total - 1) / 2);
        }
        if reorder {
            assert!(middle > 0);
        }
        refusal(apply(&mut c, &mut h, "data.read", old_field), "Stale");
        if reorder {
            assert_eq!(
                h.data_schema(&old_schema).err(),
                Some(DataError::Stale)
            );
        }
        let count = census.lock().unwrap();
        assert_eq!(
            (count.started, count.exited, count.joined, count.failures),
            (10, 10, 10, 0)
        );
        let tids: std::collections::BTreeSet<_> = count.tids.iter().collect();
        assert_eq!(tids.len(), 10);
        let contexts: std::collections::BTreeSet<_> =
            count.contexts.iter().collect();
        assert_eq!(contexts.len(), 10);
        assert_eq!(count.sources.len(), 10);
        println!("ten actual owner-thread VMs pid={} n={n} negative={negative} counter={want} tag7 checksum={checksum} interleaved_reorders={middle} bytes={:?} native={count:?}",std::process::id(),physical.0);
        drop(count);
        drop(h);
        drop(c);
        drop(p);
        assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 0);
        assert_eq!(Ledger::accounting(&book).live(Dimension::Views), 0);
        assert_eq!(Ledger::accounting(&book).live(Dimension::CopyBytes), 0);
    }
    #[test]
    fn ten_checked_atomic_owner_threads_reach_10000() {
        successful_cohort(1000, false, false);
    }
    #[test]
    fn ten_checked_get_set_owner_threads_deterministically_reach_1000() {
        successful_cohort(1000, true, false);
    }
    #[test]
    fn ten_checked_atomic_threads_with_physical_schema_reorder_reach_10000() {
        successful_cohort(1000, false, true);
    }
    #[test]
    fn one_round_and_overflow_configuration_are_checked_before_spawn() {
        successful_cohort(1, false, false);
        let p = SharedRecord::new([0, 7], DataLimits::default()).unwrap();
        let census = Arc::new(Mutex::new(Census::default()));
        assert!(cohort(
            &p,
            usize::MAX,
            false,
            false,
            Injection::None,
            census.clone()
        )
        .is_err());
        assert!(cohort(&p, 0, false, false, Injection::None, census.clone())
            .is_err());
        assert_eq!(census.lock().unwrap().started, 0);
        assert_eq!(p.status().unwrap().lifetime_attachments(), 0);
        assert_eq!(physical(&p).1, [0, 7]);
    }
    #[test]
    fn every_injected_coordination_failure_aborts_wakes_and_joins_all_started_workers(
    ) {
        for injection in [
            Injection::Spawn,
            Injection::Prepare,
            Injection::Provider,
            Injection::Panic,
            Injection::MissingRead,
            Injection::Parent,
        ] {
            let p = SharedRecord::new([0, 7], DataLimits::default()).unwrap();
            let book = p.0.book.clone();
            let census = Arc::new(Mutex::new(Census::default()));
            let result = cohort(
                &p,
                3,
                matches!(
                    injection,
                    Injection::Panic
                        | Injection::MissingRead
                        | Injection::Parent
                ),
                false,
                injection,
                census.clone(),
            );
            assert!(result.is_err(), "{injection:?}");
            let count = census.lock().unwrap();
            assert_eq!(
                count.started,
                if injection == Injection::Spawn { 3 } else { 10 }
            );
            assert_eq!(count.started, count.exited);
            assert_eq!(count.started, count.joined);
            println!("rescue {injection:?} result={result:?} native={count:?}");
            drop(count);
            drop(p);
            assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 0);
        }
    }
    #[test]
    fn every_provider_dimension_and_ancillary_ceiling_has_exact_and_refused_admission(
    ) {
        for (dimension, max) in [
            (Dimension::Backings, 1),
            (Dimension::BackingBytes, 16),
            (Dimension::Views, 44),
            (Dimension::CopyBytes, 1024),
            (Dimension::CopiedBytes, 1024),
        ] {
            assert!(DataLimits::default().with(dimension, max).is_ok());
            assert!(DataLimits::default().with(dimension, 0).is_ok());
            assert_eq!(
                DataLimits::default()
                    .with(dimension, max + 1)
                    .err()
                    .map(|_| DataError::Profile),
                Some(DataError::Profile)
            );
            assert!(DataLimits::default()
                .with(dimension, 0)
                .unwrap()
                .with(dimension, 1)
                .is_err());
        }
        for dimension in [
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
            assert!(DataLimits::default().with(dimension, 0).is_err());
        }
        assert!(DataLimits::default().attachments(12).is_err());
        assert!(DataLimits::default().bindings(5).is_err());
        assert!(DataLimits::default().fields(5).is_err());
        assert!(DataLimits::default().schemas(5).is_err());
        assert!(DataLimits::default().observations(5).is_err());
        assert!(DataLimits::default().observation_bytes(257).is_err());
        for (dimension, cap) in [
            (Dimension::Backings, 0),
            (Dimension::BackingBytes, 0),
            (Dimension::BackingBytes, 15),
        ] {
            assert_eq!(
                SharedRecord::new(
                    [0, 7],
                    DataLimits::default().with(dimension, cap).unwrap()
                )
                .err(),
                Some(DataError::Budget(dimension))
            );
        }
        for max in [0, 1, 10, 11] {
            let p = SharedRecord::new(
                [0, 7],
                DataLimits::default().attachments(max).unwrap(),
            )
            .unwrap();
            for _ in 0..max {
                drop(p.attach(DataGrants::default()).unwrap());
            }
            assert_eq!(
                p.attach(full()).err().map(|_| DataError::Profile),
                Some(DataError::Profile)
            );
            assert_eq!(p.status().unwrap().lifetime_attachments(), max);
        }
        for limits in [
            DataLimits::default().fields(0).unwrap(),
            DataLimits::default().with(Dimension::Views, 0).unwrap(),
        ] {
            let (p, _, mut c, mut h) = setup(limits);
            let before = p.status().unwrap();
            refusal(
                {
                    let q = c
                        .prepare("data.field (data.record \"r\") \"counter\"")
                        .unwrap();
                    c.execute(&mut h, &q, None).unwrap().1
                },
                "Budget(Views)",
            );
            assert_eq!(p.status().unwrap(), before);
        }
        for cap in [1, 3, 4] {
            let (p, _, mut c, mut h) =
                setup(DataLimits::default().fields(cap).unwrap());
            for _ in 0..cap {
                run(
                    &mut c,
                    &mut h,
                    "data.field (data.record \"r\") \"counter\"",
                );
            }
            let before = p.status().unwrap();
            refusal(
                {
                    let q = c
                        .prepare("data.field (data.record \"r\") \"counter\"")
                        .unwrap();
                    c.execute(&mut h, &q, None).unwrap().1
                },
                "Budget(Views)",
            );
            assert_eq!(p.status().unwrap(), before);
            c.reset(&mut h).unwrap();
            assert_eq!(
                p.status().unwrap().accounting().live(Dimension::Views),
                0
            );
            run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
        }
        let p = SharedRecord::new(
            [0, 7],
            DataLimits::default().bindings(0).unwrap(),
        )
        .unwrap();
        let (a, _) = p.attach(full()).unwrap();
        let mut h = Host::default();
        assert_eq!(h.register_data("r", a), Err(DataError::Profile));
        assert_eq!(p.status().unwrap().lifetime_attachments(), 1);
        println!("native applicable dimensions exact/zero/one-less; immutable ancillary maxima; lifetime attachments never refunded");
    }
    #[test]
    fn host_hard_tables_and_per_provider_tightenings_do_not_restrict_other_providers(
    ) {
        let a = SharedRecord::new(
            [2, 7],
            DataLimits::default()
                .bindings(1)
                .unwrap()
                .fields(1)
                .unwrap()
                .schemas(1)
                .unwrap(),
        )
        .unwrap();
        let b = SharedRecord::new([5, 9], DataLimits::default()).unwrap();
        let mut h = Host::default();
        let mut c = Context::default();
        h.register_data("a", a.attach(full()).unwrap().0).unwrap();
        assert_eq!(
            h.register_data("a2", a.attach(full()).unwrap().0),
            Err(DataError::Profile)
        );
        for name in ["b", "b2", "b3"] {
            h.register_data(name, b.attach(full()).unwrap().0).unwrap();
        }
        assert_eq!(
            h.register_data("b4", b.attach(full()).unwrap().0),
            Err(DataError::Profile)
        );
        run(&mut c, &mut h, "data.field (data.record \"a\") \"counter\"");
        refusal(
            {
                let q = c
                    .prepare("data.field (data.record \"a\") \"tag\"")
                    .unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Budget(Views)",
        );
        for _ in 0..3 {
            run(&mut c, &mut h, "data.field (data.record \"b\") \"counter\"");
        }
        refusal(
            {
                let q = c
                    .prepare("data.field (data.record \"b\") \"tag\"")
                    .unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Budget(Views)",
        );
        run(&mut c, &mut h, "data.schema (data.record \"a\")");
        refusal(
            {
                let q = c.prepare("data.schema (data.record \"a\")").unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Profile",
        );
        for _ in 0..3 {
            run(&mut c, &mut h, "data.schema (data.record \"b\")");
        }
        refusal(
            {
                let q = c.prepare("data.schema (data.record \"b\")").unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Profile",
        );
        assert_eq!(a.status().unwrap().accounting().live(Dimension::Views), 1);
        assert_eq!(b.status().unwrap().accounting().live(Dimension::Views), 3);
        let (replacement, _) = b.attach(full()).unwrap();
        assert_eq!(h.replace_data("a", replacement), Ok(()));
        assert_eq!(a.status().unwrap().accounting().live(Dimension::Views), 0);
        assert_eq!(b.status().unwrap().accounting().live(Dimension::Views), 3);
        c.reset(&mut h).unwrap();
        assert_eq!(b.status().unwrap().accounting().live(Dimension::Views), 0);
    }
    #[test]
    fn aggregate_views44_is_real_across_eleven_hosts_not_a_fifth_local_slot() {
        for cap in [43, 44] {
            let p = SharedRecord::new(
                [0, 7],
                DataLimits::default().with(Dimension::Views, cap).unwrap(),
            )
            .unwrap();
            let mut hosts = vec![];
            for i in 0..11 {
                let mut c = Context::default();
                let mut h = Host::default();
                h.register_data("r", p.attach(full()).unwrap().0).unwrap();
                for j in 0..4 {
                    let checked = c
                        .prepare("data.field (data.record \"r\") \"counter\"")
                        .unwrap();
                    let progress = c.execute(&mut h, &checked, None).unwrap().1;
                    if i == 10 && j == 3 && cap == 43 {
                        refusal(progress, "Budget(Views)");
                    } else {
                        value(progress);
                    }
                }
                hosts.push((c, h));
            }
            assert_eq!(
                p.status().unwrap().accounting().live(Dimension::Views),
                cap
            );
            drop(hosts);
            assert_eq!(
                p.status().unwrap().accounting().live(Dimension::Views),
                0
            );
        }
    }
    #[test]
    fn schema_payload_exact_live_cumulative_count_and_clone_admission() {
        let m = size_of::<SchemaPayload>();
        assert!(m <= 256);
        for limits in [
            DataLimits::default().schemas(0).unwrap(),
            DataLimits::default().observations(0).unwrap(),
            DataLimits::default().observation_bytes(0).unwrap(),
            DataLimits::default().observation_bytes(m - 1).unwrap(),
        ] {
            let (p, _, mut c, mut h) = setup(limits);
            let before = p.status().unwrap();
            refusal(
                {
                    let q =
                        c.prepare("data.schema (data.record \"r\")").unwrap();
                    c.execute(&mut h, &q, None).unwrap().1
                },
                "Profile",
            );
            assert_eq!(p.status().unwrap(), before);
        }
        for dimension in [Dimension::CopyBytes, Dimension::CopiedBytes] {
            for cap in [0, m - 1] {
                let (p, _, mut c, mut h) = setup(
                    DataLimits::default().with(dimension, cap as u64).unwrap(),
                );
                let before = p.status().unwrap();
                refusal(
                    {
                        let q = c
                            .prepare("data.schema (data.record \"r\")")
                            .unwrap();
                        c.execute(&mut h, &q, None).unwrap().1
                    },
                    &format!("Budget({dimension:?})"),
                );
                assert_eq!(p.status().unwrap(), before);
                assert_eq!(p.0.observations.load(Ordering::Relaxed), 0);
            }
        }
        let (p, _, mut c, mut h) = setup(
            DataLimits::default()
                .observation_bytes(m)
                .unwrap()
                .observations(1)
                .unwrap()
                .with(Dimension::CopyBytes, m as u64)
                .unwrap(),
        );
        let schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
        let observation = h.data_schema(&schema).unwrap();
        let clone = observation.clone();
        let before = p.status().unwrap();
        assert!(h.data_schema(&schema).is_ok());
        assert_eq!(p.status().unwrap(), before);
        c.reset(&mut h).unwrap();
        refusal(
            {
                let q = c.prepare("data.schema (data.record \"r\")").unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Profile",
        );
        drop(observation);
        assert_eq!(
            p.status().unwrap().accounting().live(Dimension::CopyBytes),
            m as u64
        );
        drop(clone);
        let _ = run(&mut c, &mut h, "data.schema (data.record \"r\")");
        assert_eq!(
            p.status()
                .unwrap()
                .accounting()
                .committed(Dimension::CopiedBytes),
            2 * m as u64
        );
        let (p, _, mut c, mut h) = setup(
            DataLimits::default()
                .with(Dimension::CopiedBytes, m as u64)
                .unwrap(),
        );
        run(&mut c, &mut h, "data.schema (data.record \"r\")");
        c.reset(&mut h).unwrap();
        assert_eq!(
            p.status().unwrap().accounting().live(Dimension::CopyBytes),
            0
        );
        let before = p.status().unwrap();
        refusal(
            {
                let q = c.prepare("data.schema (data.record \"r\")").unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Budget(CopiedBytes)",
        );
        assert_eq!(p.status().unwrap(), before);
        let (p, _, mut c, mut h) = setup(
            DataLimits::default()
                .with(Dimension::CopyBytes, m as u64)
                .unwrap(),
        );
        let schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
        let observation = h.data_schema(&schema).unwrap();
        c.reset(&mut h).unwrap();
        let before = p.status().unwrap();
        refusal(
            {
                let q = c.prepare("data.schema (data.record \"r\")").unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Budget(CopyBytes)",
        );
        assert_eq!(p.status().unwrap(), before);
        drop(observation);
        let (p, _, mut c, mut h) = setup(DataLimits::default());
        let mut observations = vec![];
        for _ in 0..4 {
            let schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
            observations.push(h.data_schema(&schema).unwrap());
            c.reset(&mut h).unwrap();
        }
        assert_eq!(
            p.status().unwrap().accounting().live(Dimension::CopyBytes),
            4 * m as u64
        );
        refusal(
            {
                let q = c.prepare("data.schema (data.record \"r\")").unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Profile",
        );
        drop(observations);
        assert_eq!(
            p.status().unwrap().accounting().live(Dimension::CopyBytes),
            0
        );
        assert_eq!(
            p.status()
                .unwrap()
                .accounting()
                .committed(Dimension::CopiedBytes),
            4 * m as u64
        );
        println!("actual schema payload M={m}, exact/one-less/zero, four actual owners; clones/reset do not recopy/refund cumulative bytes");
    }
    #[test]
    fn every_native_revision_success_counter_and_grant_epoch_refuses_exhaustion_before_effect(
    ) {
        for kind in 0..6 {
            let (p, _, mut c, mut h) = setup(DataLimits::default());
            {
                let mut s = p.lock().unwrap();
                match kind {
                    0 => s.source = u64::MAX,
                    1 => s.schema = u64::MAX,
                    2 => s.data = u64::MAX,
                    3 => s.reads = u64::MAX,
                    4 => s.writes = u64::MAX,
                    _ => s.adds = u64::MAX,
                }
            }
            let bytes = physical(&p);
            let before = p.status().unwrap();
            match kind {
                0 => assert_eq!(p.replace([9, 8]), Err(DataError::Exhausted)),
                1 => assert_eq!(
                    p.reorder(FieldOrder::TagCounter),
                    Err(DataError::Exhausted)
                ),
                _ => {
                    let source = match kind {
                        2 | 4 => "data.set (data.record \"r\") 9",
                        3 => "data.get (data.record \"r\")",
                        _ => "data.fetch_add (data.record \"r\") 1",
                    };
                    let checked = c.prepare(source).unwrap();
                    refusal(
                        c.execute(&mut h, &checked, None).unwrap().1,
                        "Exhausted",
                    );
                }
            }
            assert_eq!(physical(&p), bytes);
            assert_eq!(p.status().unwrap(), before);
        }
        let (p, control, _c, _h) = setup(DataLimits::default());
        p.lock().unwrap().grants[0].epoch = u64::MAX;
        assert_eq!(control.set(full()), Ok(()));
        assert_eq!(
            control.set(DataGrants::default()),
            Err(DataError::Exhausted)
        );
        assert_eq!(p.lock().unwrap().grants[0].rights, full());
        let registry = Registry {
            generation: u64::MAX,
            ..Registry::default()
        };
        assert_eq!(registry.preflight_reset(), Err(DataError::Exhausted));
        assert_eq!(registry.generation, u64::MAX);
        let p = SharedRecord::new([0, 7], DataLimits::default()).unwrap();
        let mut registry = Registry::default();
        registry
            .register("r", p.attach(full()).unwrap().0, false)
            .unwrap();
        registry.bindings[0].revision = u64::MAX;
        assert_eq!(registry.preflight_reset(), Err(DataError::Exhausted));
        assert_eq!(registry.bindings[0].revision, u64::MAX);
    }

    #[test]
    fn parent_panic_before_store_unwinds_guard_and_joins_every_worker() {
        let p = SharedRecord::new([0, 7], DataLimits::default()).unwrap();
        let book = p.0.book.clone();
        let census = Arc::new(Mutex::new(Census::default()));
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                cohort(
                    &p,
                    3,
                    true,
                    false,
                    Injection::ParentPanic,
                    census.clone(),
                )
            }));
        assert!(result.is_err());
        let count = census.lock().unwrap();
        assert_eq!((count.started, count.exited, count.joined), (10, 10, 10));
        println!("parent panic rescued all native={count:?}");
        drop(count);
        drop(p);
        assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 0);
    }

    #[test]
    fn ancillary_tables_and_payload_counts_admit_exact_zero_and_one_less() {
        for cap in [0, 3, 4] {
            let p = SharedRecord::new(
                [0, 7],
                DataLimits::default().bindings(cap).unwrap(),
            )
            .unwrap();
            let mut h = Host::default();
            for index in 0..cap {
                h.register_data(
                    &format!("r{index}"),
                    p.attach(full()).unwrap().0,
                )
                .unwrap();
            }
            assert_eq!(
                h.register_data("extra", p.attach(full()).unwrap().0),
                Err(DataError::Profile)
            );
            for observations in [false, true] {
                let limits = if observations {
                    DataLimits::default().observations(cap).unwrap()
                } else {
                    DataLimits::default().schemas(cap).unwrap()
                };
                let (p, _, mut c, mut h) = setup(limits);
                let mut held = vec![];
                for _ in 0..cap {
                    let schema =
                        run(&mut c, &mut h, "data.schema (data.record \"r\")");
                    held.push(h.data_schema(&schema).unwrap());
                    if observations {
                        c.reset(&mut h).unwrap();
                    }
                }
                let before = p.status().unwrap();
                let checked =
                    c.prepare("data.schema (data.record \"r\")").unwrap();
                refusal(
                    c.execute(&mut h, &checked, None).unwrap().1,
                    "Profile",
                );
                assert_eq!(p.status().unwrap(), before);
                assert_eq!(
                    p.status().unwrap().accounting().live(Dimension::CopyBytes),
                    (cap * size_of::<SchemaPayload>()) as u64
                );
                c.reset(&mut h).unwrap();
                drop(held);
                assert_eq!(
                    p.status().unwrap().accounting().live(Dimension::CopyBytes),
                    0
                );
            }
        }
    }
}

// Short names track Context, checked code, execution and metadata ticket.
// Each test keeps the complete source-association scenario together.
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
#[cfg(test)]
mod metadata_source_tests {
    use super::*;
    use crate::work::{Context, Host, Progress};
    use fipe::{
        admission::{
            CheckedMachine, CheckedSession, Entry, Interface, Limits,
            ProducerLimits, Profile, ProfileLimits, RunLimits, Transport,
        },
        analysis, check,
        decl::{Declarations, Kind},
        embed::{Outcome, Reply},
        lex::lex,
        parse::parse_partial,
        resolve::Origin,
    };
    use std::rc::Rc;

    #[test]
    fn delayed_reorder_bytes_and_matching_poison_leave_no_result_entry() {
        for poison in [false, true] {
            let record =
                SharedRecord::new([2, 7], DataLimits::default()).unwrap();
            let mut host = Host::default();
            host.register_data(
                "r",
                record
                    .attach(DataGrants {
                        schema: true,
                        read: true,
                        write: true,
                        atomic: true,
                    })
                    .unwrap()
                    .0,
            )
            .unwrap();
            let mut c = Context::default();
            let p = c
                .prepare("data.request_schema (data.record \"r\")")
                .unwrap();
            let (mut e, p) = c.execute(&mut host, &p, None).unwrap();
            let Progress::Metadata(t) = p else {
                panic!("pending")
            };
            let reply = e.take_metadata_reply(&host, &t).unwrap();
            let history = reply.snapshot().clone();
            if poison {
                let r = record.clone();
                assert!(std::thread::spawn(move || {
                    let _guard = r.0.state.lock().unwrap();
                    panic!("metadata poison");
                })
                .join()
                .is_err());
            } else {
                record.reorder(FieldOrder::TagCounter).unwrap();
                let state = record.lock().unwrap();
                assert_eq!(state.read(0), 7);
                assert_eq!(state.read(8), 2);
                println!("metadata reorder physical bytes {:?}, original offset0 is tag7, counter offset8",state.bytes);
            }
            let Progress::Done(Err(f)) =
                e.publish_metadata(&mut host, reply).ok().unwrap()
            else {
                panic!("fault")
            };
            assert_eq!(
                f.reason,
                fipe::value::Reason::Host(
                    if poison { "Failed" } else { "Stale" }.into()
                )
            );
            assert_eq!(f.span, history.site().span);
            let p = c.prepare("data.schema (data.record \"r\")").unwrap();
            if !poison {
                for _ in 0..3 {
                    assert!(matches!(
                        c.execute(&mut host, &p, None).unwrap().1,
                        Progress::Done(Ok(_))
                    ));
                }
            }
        }
    }
    #[test]
    fn source_queries_use_actual_syntax_and_never_dispatch_external_effects() {
        let record = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
        let mut host = Host::default();
        host.register_data(
            "r",
            record
                .attach(DataGrants {
                    schema: true,
                    read: true,
                    write: true,
                    atomic: true,
                })
                .unwrap()
                .0,
        )
        .unwrap();
        let sentinel = "pub getter: () -> Integer\npub default_value: () -> Integer\npub predicate: () -> Integer\npub formatter: () -> Integer\npub defaulted: (value: Integer = 2) -> Integer";
        let mut declarations = Declarations::new();
        declarations.module("app.data", API).unwrap();
        declarations.module("sentinel", sentinel).unwrap();
        let labels = ["getter", "default_value", "predicate", "formatter"];
        // One counting entry per sentinel, from the same declarations as the
        // session's interface.
        let interface =
            Interface::check(&declarations, &[], Limits::default()).unwrap();
        let entries = labels
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let selector = interface
                    .members()
                    .iter()
                    .position(|source| source.member.name == *label)
                    .unwrap();
                Entry::new(
                    interface.provider(selector).unwrap(),
                    Transport::Scalar,
                    move |counters: &mut [usize; 4], call| {
                        assert_eq!(call.arguments(), [Value::Unit]);
                        counters[index] += 1;
                        Value::Int(2)
                    },
                )
            })
            .collect();
        let profile = Rc::new(
            Profile::new(interface, entries, ProfileLimits::default()).unwrap(),
        );
        let mut counters = [0usize; 4];
        let mut session = CheckedSession::new(
            declarations.clone(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        assert!(matches!(session.line("use sentinel"), Outcome::Done(Ok(_))));
        let limits = RunLimits::default();
        for label in labels {
            let Outcome::Done(report) =
                session.line(&format!("sentinel.{label} ()"))
            else {
                panic!("checked source")
            };
            let code = report.unwrap().into_executable().unwrap();
            let mut machine = CheckedMachine::new(profile.clone(), Some(1000));
            assert!(matches!(
                machine.run(&code, limits).unwrap(),
                Outcome::Request(_)
            ));
            let (call, value) = machine
                .dispatch(&mut counters, limits)
                .unwrap()
                .into_parts();
            assert!(matches!(
                machine
                    .reply(&call, Reply::Value(Ok(value)), limits)
                    .unwrap(),
                Outcome::Done(Ok(Value::Int(2)))
            ));
        }
        assert_eq!(counters, [1; 4]);
        let old = counters;
        let before = record.status().unwrap();
        let text="use app.data\nuse sentinel\ntype Point { pub counter: Integer, pub tag: Integer = 7 }\np = Point 2\np.counter";
        let snapshot = analysis::analyze(
            &parse_partial(lex(text)),
            &declarations,
            &[],
            analysis::Sources {
                texts: &[text, API, sentinel],
                current: 0,
                origins: &[
                    (Origin::Host("app.data".into()), 1),
                    (Origin::Host("sentinel".into()), 2),
                ],
                current_file: None,
            },
            analysis::Options::default(),
        )
        .unwrap();
        assert!(
            snapshot.diagnostics.is_empty(),
            "{:?}",
            snapshot.diagnostics
        );
        let namespace = declarations
            .modules
            .iter()
            .find(|ns| ns.name == "app.data")
            .unwrap();
        let sentinel_namespace = declarations
            .modules
            .iter()
            .find(|ns| ns.name == "sentinel")
            .unwrap();
        assert!(matches!(
            namespace.ty("Record").unwrap().kind,
            Kind::Type {
                resource: true,
                opaque: true,
                ..
            }
        ));
        assert!(namespace.value("request_schema").is_some());
        assert!(namespace.signature("request_schema").is_some());
        assert_eq!(
            declared_length(namespace, "Record"),
            Err(MetadataError::Unknown)
        );
        assert_eq!(
            declared_length(namespace, "absent"),
            Err(DataError::Name.into())
        );
        assert_eq!(
            declared_length(namespace, "record"),
            Err(DataError::Unsupported.into())
        );
        let Kind::Function { spots, .. } =
            sentinel_namespace.signature("defaulted").unwrap()
        else {
            panic!("signature")
        };
        let default = spots[0].default.unwrap();
        assert_eq!(
            sentinel[sentinel_namespace.module.expr(default).unwrap().span.start
                ..sentinel_namespace.module.expr(default).unwrap().span.end],
            *"2"
        );
        assert!(snapshot.typed.bindings().next().is_some());
        let shape = snapshot
            .typed
            .shapes
            .iter()
            .find(|s| s.constructors.iter().any(|c| c.name == "Point"))
            .unwrap();
        assert_eq!(shape.constructors[0].fields[0].name, "counter");
        assert!(shape.constructors[0].fields[1].default.is_some());
        assert_eq!(counters, old);
        assert_eq!(record.status().unwrap(), before);
        let mut context = Context::default();
        let checked = context
            .prepare("data.request_schema (data.record \"r\")")
            .unwrap();
        let (mut e, p) = context.execute(&mut host, &checked, None).unwrap();
        let Progress::Metadata(ticket) = p else {
            panic!("metadata")
        };
        let reply = e.take_metadata_reply(&host, &ticket).unwrap();
        let copied = record.status().unwrap();
        assert_eq!(copied.successful_reads(), 0);
        assert_eq!(
            copied.accounting().committed(Dimension::CopiedBytes),
            size_of::<SchemaPayload>() as u64
        );
        assert_eq!(reply.universal_positive(), Err(MetadataError::Unknown));
        assert_eq!(record.status().unwrap(), copied);
        let Progress::Done(Ok(schema)) =
            e.publish_metadata(&mut host, reply).ok().unwrap()
        else {
            panic!("schema")
        };
        let checked = context
            .prepare("s => data.read_schema s \"counter\"")
            .unwrap();
        let (_, p) =
            context.execute(&mut host, &checked, Some(schema)).unwrap();
        assert!(matches!(p, Progress::Done(Ok(Value::Int(2)))));
        assert_eq!(record.status().unwrap().successful_reads(), 1);
    }
}

// S5's rows a/b/c/d: four records, each with a fresh Host's grant.
#[cfg(all(test, feature = "checkpoint"))]
mod pin_tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Duration};
    type Rows = Vec<(SharedRecord, Attachment, GrantControl, RecordPin)>;
    type Pins<'a> = Vec<(&'a SharedRecord, &'a GrantControl, &'a RecordPin)>;
    type Snapshot = (DataStatus, [u8; 16], Vec<(bool, u64)>);
    type Change = fn(&Rows);
    fn read_only() -> DataGrants {
        DataGrants {
            read: true,
            ..DataGrants::default()
        }
    }
    fn four() -> Rows {
        (0..4)
            .map(|i| {
                let r =
                    SharedRecord::new([i, 7], DataLimits::default()).unwrap();
                let (a, g) = r.attach(read_only()).unwrap();
                let p = r.pin().unwrap();
                (r, a, g, p)
            })
            .collect()
    }
    fn view(rows: &Rows) -> Pins<'_> {
        rows.iter().map(|(r, _, g, p)| (r, g, p)).collect()
    }
    fn snapshot(rows: &Rows) -> Vec<Snapshot> {
        rows.iter()
            .map(|(r, ..)| {
                let s = r.lock().unwrap();
                let grants =
                    s.grants.iter().map(|g| (g.active, g.epoch)).collect();
                let bytes = *s.bytes;
                drop(s);
                (r.status().unwrap(), bytes, grants)
            })
            .collect()
    }
    fn refused(rows: &Rows, pins: &Pins<'_>, want: DataError) {
        let before = snapshot(rows);
        let ran = Cell::new(false);
        assert_eq!(SharedRecord::revalidate(pins, || ran.set(true)), Err(want));
        assert!(!ran.get(), "publish ran despite {want:?}");
        assert_eq!(snapshot(rows), before);
    }

    #[test]
    fn four_pinned_records_publish_once() {
        let rows = four();
        let runs = Cell::new(0);
        let out = SharedRecord::revalidate(&view(&rows), || {
            runs.set(runs.get() + 1);
            7
        });
        assert_eq!(out, Ok(7));
        assert_eq!(runs.get(), 1);
    }

    #[test]
    fn pin_refuses_a_leased_or_closed_record() {
        let r = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
        r.lock().unwrap().leased = true;
        assert_eq!(r.pin().err(), Some(DataError::Busy));
        r.lock().unwrap().leased = false;
        r.close().unwrap();
        assert_eq!(r.pin().err(), Some(DataError::Closed));
    }

    #[test]
    fn each_refusal_runs_no_publish_and_changes_nothing() {
        let rows = four();
        let mut pins = view(&rows);
        pins.push(pins[0]);
        refused(&rows, &pins, DataError::Busy);

        let rows = four();
        let mut pins = view(&rows);
        pins[1].1 = &rows[2].2;
        refused(&rows, &pins, DataError::Issuer);

        let rows = four();
        let mut pins = view(&rows);
        pins[1].2 = &rows[2].3;
        refused(&rows, &pins, DataError::Stale);

        let rows = four();
        let gone = SharedRecord::new([0, 0], DataLimits::default())
            .unwrap()
            .attach(read_only())
            .unwrap()
            .1;
        let mut pins = view(&rows);
        pins[1].1 = &gone;
        refused(&rows, &pins, DataError::Closed);

        let cases: [(Change, DataError); 5] = [
            (
                |r| r[3].2.set(DataGrants::default()).unwrap(),
                DataError::Denied,
            ),
            (|r| r[1].0.replace([9, 9]).unwrap(), DataError::Stale),
            (
                |r| r[2].0.reorder(FieldOrder::TagCounter).unwrap(),
                DataError::Stale,
            ),
            (|r| r[0].0.close().unwrap(), DataError::Closed),
            (|r| r[3].0.lock().unwrap().leased = true, DataError::Busy),
        ];
        for (change, want) in cases {
            let rows = four();
            change(&rows);
            refused(&rows, &view(&rows), want);
        }
    }

    #[test]
    fn opposite_slice_orders_never_deadlock() {
        let rows = four();
        let owned: Vec<_> = rows
            .iter()
            .map(|(r, _, g, p)| (r.clone(), g.clone(), p.clone()))
            .collect();
        let (done_tx, done) = mpsc::channel();
        for reverse in [false, true] {
            let mut mine = owned.clone();
            if reverse {
                mine.reverse();
            }
            let done_tx = done_tx.clone();
            thread::spawn(move || {
                let pins: Vec<_> =
                    mine.iter().map(|(r, g, p)| (r, g, p)).collect();
                for _ in 0..1000 {
                    SharedRecord::revalidate(&pins, thread::yield_now).unwrap();
                }
                done_tx.send(()).unwrap();
            });
        }
        let finished =
            (0..2).all(|_| done.recv_timeout(Duration::from_secs(60)).is_ok());
        if !finished {
            // Deadlocked workers keep the locks that Attachment's drop
            // would wait on, so leak the rows and fail at once.
            std::mem::forget(rows);
            panic!("revalidation deadlocked");
        }
    }

    struct Probe(SharedRecord, Rc<Cell<Option<bool>>>);
    impl Drop for Probe {
        fn drop(&mut self) {
            self.1.set(Some(self.0 .0.state.try_lock().is_ok()));
        }
    }

    #[test]
    fn the_displaced_value_drops_after_the_unlock() {
        let rows = four();
        let seen = Rc::new(Cell::new(None));
        let mut slot = Probe(rows[2].0.clone(), seen.clone());
        let staged = Probe(rows[2].0.clone(), Rc::new(Cell::new(None)));
        let displaced = SharedRecord::revalidate(&view(&rows), || {
            std::mem::replace(&mut slot, staged)
        })
        .unwrap();
        assert_eq!(seen.get(), None);
        drop(displaced);
        assert_eq!(seen.get(), Some(true));
    }
}
