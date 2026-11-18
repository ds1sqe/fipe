//! Shared owner state and optional facet storage.
#[cfg(feature = "data")]
use super::data::DataState;
#[cfg(feature = "native-io")]
use super::native_io::NativeState;
use super::{
    Book, ClockSource, Deadline, Drive, Duration, Host, Rc, Reading, RefCell,
    Refusal, ResourceDomain, Status, Value,
};
use fipe::value::resource::ResourceType;
// Independent grant and availability flags, not a state machine.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct State {
    pub(super) domain: ResourceDomain,
    pub(super) context: Option<ResourceDomain>,
    pub(super) generation: u64,
    pub(super) alive: bool,
    pub(super) budget: Option<Book>,
    pub(super) cancel_granted: bool,
    pub(super) next_scope: u64,
    pub(super) active_scope: Option<(u64, Book, Option<Deadline>, u64)>,
    pub(super) clock: Rc<RefCell<crate::time::Clock>>,
    pub(super) time_grants: super::TimeGroups,
    pub(super) wall: crate::time::WallSource,
    pub(super) wall_available: bool,
    pub(super) pass_attempts: Option<usize>,
    #[cfg(feature = "native-io")]
    pub(super) native: NativeState,
    #[cfg(feature = "data")]
    pub(super) data: DataState,
}
impl State {
    pub(super) fn replace_clock(&mut self) {
        let source = self.clock.borrow().source.replacement();
        self.clock = Rc::new(RefCell::new(crate::time::Clock::new(source)));
    }
    pub(super) fn deadline_after(
        &self,
        duration: Duration,
    ) -> Result<(Reading, Deadline), Refusal> {
        let nanos =
            u64::try_from(duration.as_nanos()).map_err(|_| Refusal::Clock)?;
        self.clock
            .borrow_mut()
            .due_after(nanos)
            .map_err(|_| Refusal::Clock)
    }
    pub(super) fn identity(
        &self,
        value: &Value,
    ) -> Result<(u64, ResourceType), Refusal> {
        let Value::Resource(r) = value else {
            return Err(Refusal::Type);
        };
        if r.domain() != &self.domain {
            return Err(Refusal::Issuer);
        }
        let key: [u8; 16] = r.key().try_into().map_err(|_| Refusal::Key)?;
        if u64::from_le_bytes(key[..8].try_into().unwrap()) != self.generation {
            return Err(Refusal::Session);
        }
        Ok((
            u64::from_le_bytes(key[8..].try_into().unwrap()),
            r.resource_type().clone(),
        ))
    }
    pub(super) fn scoped_input(&self, value: &Value) -> Result<(), Refusal> {
        let check = |value: &Value| {
            let (id, ty) = self.identity(value)?;
            #[cfg(feature = "native-io")]
            if self
                .native
                .works
                .iter()
                .any(|w| w.status.id == id && w.witness == ty)
            {
                return Ok(());
            }
            let i = usize::try_from(id).map_err(|_| Refusal::Key)?;
            #[cfg(feature = "native-io")]
            if self
                .native
                .views
                .get(i)
                .is_some_and(|v| v.witness.as_ref() == Some(&ty))
            {
                return Ok(());
            }
            let _ = (i, ty);
            Err(Refusal::Type)
        };
        match value {
            Value::Resource(_) => check(value),
            Value::Tuple(values)
                if values.len() == 2
                    && values
                        .iter()
                        .all(|v| matches!(v, Value::Resource(_))) =>
            {
                check(&values[0])?;
                check(&values[1])
            }
            _ => Err(Refusal::Input),
        }
    }
    // Without native jobs the shared query has no physical occupancy to inspect.
    #[cfg_attr(
        not(feature = "native-io"),
        allow(clippy::unused_self, clippy::missing_const_for_fn)
    )]
    pub(super) fn physical(&self) -> usize {
        #[cfg(feature = "native-io")]
        return self.physical_reads();
        #[cfg(not(feature = "native-io"))]
        0
    }
    // The featureless engine has no physical worker to advance yet.
    #[cfg_attr(
        not(feature = "native-io"),
        allow(clippy::unused_self, clippy::needless_pass_by_ref_mut)
    )]
    pub(super) fn drive(&mut self) -> Drive {
        #[cfg(feature = "native-io")]
        return self.drive_reads();
        #[cfg(not(feature = "native-io"))]
        Drive::default()
    }
    pub(super) fn invalidate(&mut self) -> Vec<Status> {
        #[cfg(feature = "data")]
        for cell in self.data.metadata.drain(..) {
            cell.borrow_mut().release();
        }
        #[cfg(feature = "native-io")]
        let abandoned = self.invalidate_reads();
        #[cfg(not(feature = "native-io"))]
        let abandoned = Vec::new();
        self.context = None;
        abandoned
    }
}
impl Default for Host {
    fn default() -> Self {
        Self::from_clock_source(ClockSource::standard())
    }
}
impl Host {
    pub(super) fn from_clock_source(source: ClockSource) -> Self {
        Self {
            state: Rc::new(RefCell::new(State {
                domain: ResourceDomain::new(),
                context: None,
                generation: 1,
                alive: true,
                budget: None,
                cancel_granted: false,
                next_scope: 0,
                active_scope: None,
                clock: Rc::new(RefCell::new(crate::time::Clock::new(source))),
                time_grants: super::TimeGroups::default(),
                wall: crate::time::WallSource::standard(),
                wall_available: true,
                pass_attempts: None,
                #[cfg(feature = "native-io")]
                native: NativeState::default(),
                #[cfg(feature = "data")]
                data: DataState::default(),
            })),
        }
    }
}
