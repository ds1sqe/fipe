//! A fixed encoded record. Checked resource identities never grant native access.
use crate::buffer::{Accounting, Book, Charge, Dimension, Ledger, Limits};
use fipe_io::AccountingError;
use std::sync::{atomic::AtomicUsize, Arc, Mutex, MutexGuard, Weak};

mod metadata;
mod operation;
mod registry;
pub(crate) use metadata::MetadataSubject;
pub use metadata::{
    MetadataError, MetadataKind, MetadataLimits, SchemaObservation,
};
pub(crate) use operation::Operation;
pub(crate) use registry::Registry;

#[cfg_attr(not(feature = "runner"), expect(dead_code))]
pub(crate) const API: &str = "pub type resource Record\npub type resource Field\npub type resource Schema\npub record: String -> Record\npub field: Record -> String -> Field\npub read: Field -> Integer\npub write: Field -> Integer -> ()\npub schema: Record -> Schema\npub request_schema: Record -> Schema\npub request_field: Field -> Field\npub read_schema: Schema -> String -> Integer\npub get: Record -> Integer\npub set: Record -> Integer -> ()\npub load: Record -> Integer\npub store: Record -> Integer -> ()\npub fetch_add: Record -> Integer -> Integer";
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

#[cfg(feature = "runner")]
#[deny(clippy::wildcard_enum_match_arm)]
impl DataError {
    pub(crate) fn label(self) -> String {
        match self {
            Self::Profile => "Profile",
            Self::Context => "Context",
            Self::Type => "Type",
            Self::Issuer => "Issuer",
            Self::Key => "Key",
            Self::Generation => "Generation",
            Self::Name => "Name",
            Self::Denied => "Denied",
            Self::Closed => "Closed",
            Self::Busy => "Busy",
            Self::Stale => "Stale",
            Self::Bounds => "Bounds",
            Self::DType => "DType",
            Self::Device => "Device",
            Self::Alignment => "Alignment",
            Self::Unsupported => "Unsupported",
            Self::Overflow => "Overflow",
            Self::Exhausted => "Exhausted",
            Self::Budget(dimension) => {
                return AccountingError::Budget(dimension).label()
            }
            Self::Failed => "Failed",
        }
        .into()
    }
}

type Result<T> = std::result::Result<T, DataError>;
#[deny(clippy::wildcard_enum_match_arm)]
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
#[deny(clippy::wildcard_enum_match_arm)]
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
    #[deny(clippy::wildcard_enum_match_arm)]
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
            Dimension::Tasks
            | Dimension::PhysicalJobs
            | Dimension::InputBytes
            | Dimension::OutputBytes
            | Dimension::HandoffBytes
            | Dimension::DeliveryBytes
            | Dimension::InFlightBytes
            | Dimension::NativeWrittenBytes
            | Dimension::Requests => return Err(DataError::Profile),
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

#[cfg(test)]
struct TestGate {
    admitted: std::sync::mpsc::Sender<()>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

#[cfg(test)]
#[cfg(feature = "runner")]
mod tests;

#[cfg(test)]
#[cfg(feature = "runner")]
mod metadata_source_tests;
