//! Shared owner state and optional facet storage.
#[cfg(feature = "data")]
use super::data::DataState;
#[cfg(feature = "native-io")]
use super::native_io::NativeState;
use super::{Book, Drive, Host, Instant, Rc, RefCell, ResourceDomain, Status};
// Independent grant and availability flags, not a state machine.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct State {
    #[cfg(any(feature = "native-io", feature = "data"))]
    pub(super) domain: ResourceDomain,
    pub(super) context: Option<ResourceDomain>,
    pub(super) generation: u64,
    pub(super) alive: bool,
    pub(super) budget: Option<Book>,
    pub(super) cancel_granted: bool,
    pub(super) next_scope: u64,
    pub(super) active_scope: Option<(u64, Book, Option<Instant>)>,
    pub(super) clock: ResourceDomain,
    pub(super) pass_attempts: Option<usize>,
    #[cfg(feature = "native-io")]
    pub(super) native: NativeState,
    #[cfg(feature = "data")]
    pub(super) data: DataState,
}
impl State {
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
        Self {
            state: Rc::new(RefCell::new(State {
                #[cfg(any(feature = "native-io", feature = "data"))]
                domain: ResourceDomain::new(),
                context: None,
                generation: 1,
                alive: true,
                budget: None,
                cancel_granted: false,
                next_scope: 0,
                active_scope: None,
                clock: ResourceDomain::new(),
                pass_attempts: None,
                #[cfg(feature = "native-io")]
                native: NativeState::default(),
                #[cfg(feature = "data")]
                data: DataState::default(),
            })),
        }
    }
}
