//! The producer charges prepared sources, remembers checked declarations and comparisons, publishes catalogs and code, and supports ownership transfer.

use super::{
    cache, machine, Charges, Error, Limits, Locator, PrepareError,
    ProducerLimits, RunError, RunLimits, Store, TransferError,
};
use crate::hir;
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::{transfer::TransferMeter, RunBound, RunMeter};
use crate::resolve::sources::SourceContext;
use crate::value::copy::prepare_error;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::{rc::Rc, string::String, vec::Vec};
pub use catalog::{Catalog, Generations, Space};
pub use checked_session::{
    CheckedAccepted, CheckedReport, CheckedSession, CheckedWithdrawal,
    SessionCheckpoint,
};
pub use code::{Code, Executable};
use core::cell::RefCell;
use preparation::{CompileContext, Prepared};
pub use scripts::Scripts;

mod catalog;
mod checked_session;
mod code;
mod preparation;
mod scripts;
mod store;

#[cfg(test)]
extern crate std;
#[cfg(test)]
std::thread_local! {
    /// How many times `Producer::prelude` ran on this thread: the check
    /// of the Prelude alone. The check of host declarations includes the
    /// Prelude module again and is counted by `HOST_CHECKS`.
    static PRELUDE_CHECKS: core::cell::Cell<usize> =
        const { core::cell::Cell::new(0) };
    /// How many times a script checked host declarations afresh on this
    /// thread. Each such check covers the Prelude module as well.
    static HOST_CHECKS: core::cell::Cell<usize> =
        const { core::cell::Cell::new(0) };
    /// How many times a Prelude type was compared on this thread. A kept
    /// comparison, of a session line or of a `Scripts`, is not counted.
    static BUILTIN_COMPARISONS: core::cell::Cell<usize> =
        const { core::cell::Cell::new(0) };
    /// How many times a catalog compared a member with the Prelude's own
    /// declarations or with those of offers on this thread. A kept
    /// comparison is not counted.
    pub(super) static MEMBER_COMPARISONS: core::cell::Cell<usize> =
        const { core::cell::Cell::new(0) };
}

struct Published {
    latest: Option<Rc<Catalog>>,
    next_revision: u64,
    next_generation: u64,
}
/// The checked declarations the producer last committed, their exact
/// inputs and the results of intrinsic comparisons against them.
///
/// A hit requires equal declarations (including the Prelude), file stems
/// and syntax trees, and checking limits. This gives the same result as a
/// fresh check. The producer stores successful checks only when the line
/// or withdrawal commits. It stores definite comparison results and
/// discards errors.
struct Remembered {
    declarations: crate::decl::Declarations,
    files: Vec<(String, crate::ast::Module)>,
    limits: super::Limits,
    checked_declarations: Rc<CheckedDeclarations>,
    compared: Compared,
}
impl Remembered {
    fn matches(
        &self,
        declarations: &crate::decl::Declarations,
        files: &[(String, crate::ast::Module)],
        limits: super::Limits,
    ) -> bool {
        self.limits == limits
            && self.files.as_slice() == files
            && self.declarations == *declarations
    }
}
/// The source declarations and files used to build `CheckedDeclarations`.
type CheckedDeclarationsKey =
    (crate::decl::Declarations, Vec<(String, crate::ast::Module)>);
/// Comparisons against the same checked declarations. Keep the Prelude
/// builtin labels that passed `compatible_builtin_type` and the verdict of
/// `corresponding` for each Prelude declaration index.
#[derive(Default)]
struct Compared {
    builtins: BTreeSet<String>,
    declarations: BTreeMap<usize, bool>,
}
impl Compared {
    fn absorb(&mut self, other: Self) {
        self.builtins.extend(other.builtins);
        self.declarations.extend(other.declarations);
    }
}
pub struct Producer {
    published: RefCell<Published>,
    pub(crate) intrinsics: Rc<CheckedDeclarations>,
    canonical: crate::decl::Declarations,
    remembered: RefCell<Option<Remembered>>,
    transfer_owner: RefCell<Option<Rc<super::transfer::source::SourceOwner>>>,
    /// Tests turn comparison reuse off to measure an attempt that reuses
    /// nothing, as every attempt did before comparisons were kept.
    #[cfg(test)]
    reuse: core::cell::Cell<bool>,
}

pub struct TransferProducerView<'a> {
    pub(crate) latest: Option<Rc<Catalog>>,
    pub(crate) next_revision: u64,
    pub(crate) next_generation: u64,
    pub(crate) intrinsics: &'a Rc<CheckedDeclarations>,
    pub(crate) canonical: &'a crate::decl::Declarations,
}
impl Producer {
    pub(crate) fn transfer_catalog_valid(
        &self,
        catalog: &Catalog,
        meter: &TransferMeter,
    ) -> Result<bool, super::TransferError> {
        let published = self.published.borrow();
        if published.next_generation == 0
            || catalog.revision == 0
            || catalog.revision >= published.next_revision
        {
            return Ok(false);
        }
        for space in catalog
            .generations
            .spaces
            .iter()
            .chain(&catalog.generations.rows)
        {
            meter.work(space.len())?;
            if space
                .iter()
                .any(|generation| *generation >= published.next_generation)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(crate) fn transfer_attach(
        &self,
        owner: Rc<super::transfer::source::SourceOwner>,
    ) {
        *self.transfer_owner.borrow_mut() = Some(owner);
    }
    /// Whether decoded transfer nodes are attached to this producer.
    #[cfg(test)]
    pub(crate) fn transfer_attached(&self) -> bool {
        self.transfer_owner.borrow().is_some()
    }
    /// Private authenticated snapshot inspection; no source history or live
    /// checking/cache state is exported and no authority is granted.
    pub(crate) fn transfer_view(
        &self,
        meter: &TransferMeter,
    ) -> Result<TransferProducerView<'_>, super::TransferError> {
        meter.node()?;
        meter.edges(1)?;
        let published = self.published.borrow();
        Ok(TransferProducerView {
            latest: published.latest.as_ref().map(Rc::clone),
            next_revision: published.next_revision,
            next_generation: published.next_generation,
            intrinsics: &self.intrinsics,
            canonical: &self.canonical,
        })
    }

    /// Rebuild a private owner from a sealed snapshot. Cached comparisons,
    /// the source machine's identity and host handlers stay behind.
    pub(crate) const fn transfer_reconstruct(
        latest: Option<Rc<Catalog>>,
        next_revision: u64,
        next_generation: u64,
        intrinsics: Rc<CheckedDeclarations>,
        canonical: crate::decl::Declarations,
    ) -> Self {
        Self {
            published: RefCell::new(Published {
                latest,
                next_revision,
                next_generation,
            }),
            intrinsics,
            canonical,
            transfer_owner: RefCell::new(None),
            remembered: RefCell::new(None),
            #[cfg(test)]
            reuse: core::cell::Cell::new(true),
        }
    }

    /// A fresh producer over valid `declarations`, with nothing published.
    pub(crate) fn new(
        declarations: &crate::decl::Declarations,
        prepared: Option<&crate::library::Prepared>,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<Rc<Self>, super::PrepareError> {
        Self::charged(declarations, prepared, declaration_limits, limits)
            .map(|(producer, _)| producer)
    }

    /// As [`Self::new`], with the totals its own meter was charged.
    fn charged(
        declarations: &crate::decl::Declarations,
        prepared: Option<&crate::library::Prepared>,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<(Rc<Self>, super::Charges), super::PrepareError> {
        Self::prelude(declarations, prepared, declaration_limits, limits).map(
            |(intrinsics, canonical, charges)| {
                (Self::around(intrinsics, canonical), charges)
            },
        )
    }

    /// Check the host `declarations` for their limits and the Prelude
    /// alone, and return the checked Prelude with the empty declarations
    /// it was checked from (parsed once) and the totals the check
    /// charged its meter. The result is the same for every script of one
    /// host, so a caller with many scripts makes it once and builds each
    /// producer with [`Self::around`].
    pub(crate) fn prelude(
        declarations: &crate::decl::Declarations,
        prepared: Option<&crate::library::Prepared>,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<
        (
            Rc<CheckedDeclarations>,
            crate::decl::Declarations,
            super::Charges,
        ),
        super::PrepareError,
    > {
        let meter = Rc::new(RunMeter::new(limits));
        if let Some(prepared) = prepared {
            charge_prepared(prepared, &meter)?;
        }
        crate::infer::declarations::preflight_declarations(
            declarations,
            declaration_limits,
            Rc::clone(&meter),
        )
        .map_err(|error| prepare_error(error, &meter))?;
        #[cfg(test)]
        PRELUDE_CHECKS.with(|n| n.set(n.get() + 1));
        let canonical = crate::decl::Declarations::new();
        crate::infer::declarations::check_context_bounded(
            &canonical,
            SourceContext::raw(&[]),
            declaration_limits,
            Rc::clone(&meter),
        )
        .map(|intrinsics| (Rc::new(intrinsics), canonical, meter.charges()))
        .map_err(|error| prepare_error(error, &meter))
    }

    /// A fresh producer with nothing published, over a Prelude checked by
    /// [`Self::prelude`], with the empty declarations it was checked from.
    /// Each producer publishes its own catalogs, so producers around one
    /// Prelude never make each other's code stale.
    pub(crate) fn around(
        intrinsics: Rc<CheckedDeclarations>,
        canonical: crate::decl::Declarations,
    ) -> Rc<Self> {
        Rc::new(Self {
            published: RefCell::new(Published {
                latest: None,
                next_revision: 1,
                next_generation: 1,
            }),
            intrinsics,
            canonical,
            remembered: RefCell::new(None),
            transfer_owner: RefCell::new(None),
            #[cfg(test)]
            reuse: core::cell::Cell::new(true),
        })
    }

    /// The checked declarations committed for these exact inputs, if any.
    fn recall(
        &self,
        declarations: &crate::decl::Declarations,
        files: &[(String, crate::ast::Module)],
        limits: super::Limits,
    ) -> Option<Rc<CheckedDeclarations>> {
        self.remembered
            .borrow()
            .as_ref()
            .filter(|entry| entry.matches(declarations, files, limits))
            .map(|entry| Rc::clone(&entry.checked_declarations))
    }
    /// Commit a successful preparation. Freshly checked declarations
    /// replace the cached entry. Comparisons against the cached
    /// declarations extend that entry.
    fn commit(&self, context: &CompileContext) {
        let Some(checked_declarations) = context.checked_declarations.get()
        else {
            return;
        };
        let compared = context.compared.take();
        let mut slot = self.remembered.borrow_mut();
        if let Some((declarations, files)) = context.built.take() {
            *slot = Some(Remembered {
                declarations,
                files,
                limits: context.limits,
                checked_declarations: Rc::clone(checked_declarations),
                compared,
            });
        } else if let Some(entry) = slot.as_mut().filter(|entry| {
            Rc::ptr_eq(&entry.checked_declarations, checked_declarations)
        }) {
            entry.compared.absorb(compared);
        }
    }

    /// Publish a prepared catalog as the latest; its compiled code, if
    /// any, becomes an executable owned by this producer.
    fn publish(
        self: &Rc<Self>,
        (catalog, compiled, roots, next_generation): Prepared,
        unit: Option<&hir::Unit>,
        meter: &RunMeter,
    ) -> Option<Executable> {
        let executable = compiled.map(|mut compiled| {
            // The checked unit's own tables, before the catalog's shared
            // ones replace them.
            let resources = compiled.program.tables.borrow().has_resources;
            compiled.program.tables = Rc::clone(&catalog.tables);
            Executable(
                Rc::new(Code {
                    program: compiled.program,
                    shapes: compiled.shapes,
                    roots,
                    catalog: Rc::clone(&catalog),
                    owner: Rc::clone(self),
                    charges: meter.charges(),
                }),
                unit.and_then(|unit| unit.written_members.clone()),
                None,
                resources,
            )
        });
        self.adopt(catalog, next_generation);
        executable
    }
    fn adopt(&self, catalog: Rc<Catalog>, next_generation: u64) {
        let mut published = self.published.borrow_mut();
        published.next_revision = catalog.revision + 1;
        published.next_generation = next_generation;
        published.latest = Some(catalog);
    }
    /// Adopt a cached script's catalog as its cold publish did: only into
    /// a producer that has published nothing, at the first revision, with
    /// every generation below `next_generation`.
    fn adopt_cached(
        &self,
        catalog: &Rc<Catalog>,
        next_generation: u64,
    ) -> bool {
        let fresh = {
            let published = self.published.borrow();
            published.latest.is_none()
                && published.next_revision == 1
                && published.next_generation == 1
        };
        if !fresh || catalog.revision != 1 || next_generation == 0 {
            return false;
        }
        self.adopt(Rc::clone(catalog), next_generation);
        super::cache::meter()
            .and_then(|meter| self.transfer_catalog_valid(catalog, &meter))
            .unwrap_or(false)
    }

    pub(crate) fn latest(
        &self,
        meter: &RunMeter,
    ) -> Result<Option<Rc<Catalog>>, RunBound> {
        meter.work(1)?;
        meter.edges(1)?;
        Ok(self.published.borrow().latest.as_ref().map(Rc::clone))
    }
}

fn charge_prepared(
    prepared: &crate::library::Prepared,
    meter: &RunMeter,
) -> Result<(), super::PrepareError> {
    for (_, text) in prepared.sources() {
        u64::try_from(text.len())
            .map_err(|_| RunBound::Work)
            .and_then(|bytes| meter.work(bytes))
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "producer_shared_tests.rs"]
mod shared_tests;

#[cfg(test)]
#[path = "producer_scripts_tests.rs"]
mod scripts_tests;

#[cfg(test)]
#[path = "producer_compiled_library_tests.rs"]
mod compiled_library_tests;

#[cfg(test)]
#[path = "producer_session_tests.rs"]
mod session_tests;

#[cfg(test)]
#[path = "producer_source_owner_tests.rs"]
mod source_owner_tests;

#[cfg(test)]
#[path = "producer_immediate_allocation_tests.rs"]
mod immediate_allocation_tests;

#[cfg(test)]
#[path = "producer_frame_allocation_tests.rs"]
mod frame_allocation_tests;

#[cfg(test)]
#[path = "producer_capture_quota_tests.rs"]
mod capture_quota_tests;

#[cfg(test)]
#[path = "producer_compile_policy_tests.rs"]
mod compile_policy_tests;

#[cfg(test)]
#[path = "producer_supplied_shape_tests.rs"]
mod supplied_shape_tests;

#[cfg(test)]
#[path = "producer_binder_identity_tests.rs"]
mod binder_identity_tests;

#[cfg(test)]
#[path = "producer_accounting_tests.rs"]
mod accounting_tests;

#[cfg(test)]
#[path = "producer_nested_shape_tests.rs"]
mod nested_shape_tests;

#[cfg(test)]
#[path = "producer_machine_release_tests.rs"]
mod machine_release_tests;

#[cfg(test)]
#[path = "producer_default_callback_tests.rs"]
mod default_callback_tests;

#[cfg(test)]
#[path = "producer_environment_provenance_tests.rs"]
mod environment_provenance_tests;

#[cfg(test)]
#[path = "producer_erased_witness_tests.rs"]
mod erased_witness_tests;

#[cfg(test)]
#[path = "producer_nominal_role_tests.rs"]
mod nominal_role_tests;

#[cfg(test)]
#[path = "producer_remembered_declarations_tests.rs"]
mod remembered_declarations_tests;

#[cfg(test)]
#[path = "producer_query_charge_tests.rs"]
mod query_charge_tests;
