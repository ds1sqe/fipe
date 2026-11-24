//! Bounded source correspondence. A successful comparison grants no execution authority.
use super::SourceContract;
use crate::{ast, decl::Declarations, token::Span};
use alloc::{rc::Rc, string::String, vec::Vec};

/// Inclusive logical limits, independent of allocator and wall-clock behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Explicit Host/commands/file contexts; implicit Prelude nodes/work still count.
    pub modules: usize,
    /// Original catalog entries and transitive code-contract/instance visits.
    pub members: usize,
    pub nodes: usize,
    pub work: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            modules: 1024,
            members: 65536,
            nodes: 1_000_000,
            work: 100_000_000,
        }
    }
}
/// The exhausted logical budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    Modules,
    Members,
    Nodes,
    Work,
}
/// Refusals retain bounded locators rather than source dumps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidContract { module: usize, site: Span },
    MissingMember { required: usize },
    IncompatibleInterface { required: usize },
    InvalidMember { required: usize },
    LimitExceeded { bound: Bound },
}

/// An owned checked source catalog. Catalog indices are local selectors, never
/// portable identities, provider membership, transport support or permission.
#[derive(Clone, Debug)]
pub struct Interface {
    pub(crate) members: Rc<super::Contracts>,
    pub(crate) projections: Rc<Vec<crate::infer::interface::Projection>>,
    pub(crate) checked: Rc<Vec<crate::typed::DeclaredExpression>>,
}
impl Interface {
    /// Check original source signatures without invoking any Fipe or Host code.
    /// Supplied files provide ordinary in-memory name/type context.
    ///
    /// # Errors
    ///
    /// Returns an `Error` when a signature is invalid or exceeds `limits`.
    pub fn check(
        declarations: &Declarations,
        files: &[(String, ast::Module)],
        limits: Limits,
    ) -> Result<Self, Error> {
        crate::infer::interface::check(declarations, files, limits)
    }
    /// As [`Self::check`], reusing the interface `store` keeps for equal
    /// inputs on this build. The check charges only its own limits, which
    /// are part of the entry's key, so a hit cannot refuse what a cold
    /// check accepts. A missing, stale, foreign or corrupt entry checks
    /// cold; a successful cold check stores its interface.
    ///
    /// A hit is the stored form, which omits what checking never reads:
    /// in the members' syntax trees, a module's `doc`, `comments`,
    /// `malformed` and `errors`, and the `doc` of items, fields,
    /// constructors, impl members and binding lines and the
    /// `documentation` of arms, each left empty; in their typed results,
    /// `Typed::documentation`, `warnings` and `tests`, left empty.
    /// Everything else is equal to a cold check, so the [`Profile`] built
    /// from a hit admits, charges and runs exactly as one built from the
    /// cold interface.
    ///
    /// [`Profile`]: super::Profile
    ///
    /// # Errors
    ///
    /// As for [`Self::check`].
    pub fn check_cached(
        declarations: &Declarations,
        files: &[(String, ast::Module)],
        limits: Limits,
        store: &dyn super::Store,
    ) -> Result<Self, Error> {
        let key = super::cache::InterfaceKey::new(declarations, files, limits);
        if let Ok(interface) = key.load(store) {
            return Ok(interface);
        }
        let interface = Self::check(declarations, files, limits)?;
        key.put(store, &interface);
        Ok(interface)
    }
    #[must_use]
    pub fn members(&self) -> &[Rc<SourceContract>] {
        &self.members
    }
    /// The member at `selector` as a [`ProviderMember`] an
    /// [`Entry`](super::Entry) can be built for, or `None` when it is out of
    /// range, written Fipe code, or not from a Host or `commands` module.
    #[must_use]
    pub fn provider(&self, selector: usize) -> Option<ProviderMember> {
        let source = self.members.get(selector)?;
        let projection = self.projections.get(selector)?;
        let bindable = source.member.provider
            && matches!(
                source.member.origin,
                crate::resolve::Origin::Host(_)
                    | crate::resolve::Origin::Commands
            );
        bindable.then(|| ProviderMember {
            selector,
            contract: Self {
                members: Rc::new(super::Contracts(alloc::vec![Rc::clone(
                    source
                )])),
                projections: Rc::new(alloc::vec![projection.clone()]),
                checked: Rc::new(Vec::new()),
            },
        })
    }
    /// Compare exactly the selected required catalog entries and their contract
    /// dependencies. Written implementation bodies matter only when referenced
    /// by contract code. This does not inspect a program or authorize execution.
    ///
    /// # Errors
    ///
    /// Returns an `Error` when a selected entry is missing or incompatible, or
    /// when the comparison exceeds `limits`.
    pub fn compatible(
        &self,
        required: &Self,
        required_members: &[usize],
        limits: Limits,
    ) -> Result<(), Error> {
        crate::infer::interface::compatible(
            self,
            required,
            required_members,
            limits,
        )
    }
}

/// One provider member of the [`Interface`] it came from.
///
/// It holds its selector there and its full declared contract, ranges and
/// `where` refinements included. Only [`Interface::provider`] makes one, so
/// an [`Entry`](super::Entry) built for it records exactly the member it
/// serves.
#[derive(Clone, Debug)]
pub struct ProviderMember {
    selector: usize,
    /// A one-member catalog of this member's projection, compared with
    /// `infer::interface::corresponding`, the checker's own comparison.
    pub(crate) contract: Interface,
}
impl ProviderMember {
    /// The member's index in the `members()` of the interface it came from.
    #[must_use]
    pub const fn selector(&self) -> usize {
        self.selector
    }
}

pub struct Meter {
    limits: Limits,
    modules: usize,
    members: usize,
    nodes: usize,
    work: u64,
    run: Option<Rc<super::RunMeter>>,
}
impl Meter {
    #[cfg(test)]
    pub(crate) const fn usage(&self) -> Limits {
        Limits {
            modules: self.modules,
            members: self.members,
            nodes: self.nodes,
            work: self.work,
        }
    }
    pub(crate) const fn new(limits: Limits) -> Self {
        Self {
            limits,
            modules: 0,
            members: 0,
            nodes: 0,
            work: 0,
            run: None,
        }
    }
    pub(crate) fn with_run(limits: Limits, run: Rc<super::RunMeter>) -> Self {
        Self {
            run: Some(run),
            ..Self::new(limits)
        }
    }
    fn charge_run(&self, amount: super::Charges) -> Result<(), Error> {
        if let Some(run) = &self.run {
            run.reserve(amount).map_err(|bound| Error::LimitExceeded {
                bound: match bound {
                    super::RunBound::Nodes | super::RunBound::Edges => {
                        Bound::Nodes
                    }
                    super::RunBound::Members => Bound::Members,
                    super::RunBound::Work => Bound::Work,
                },
            })?;
        }
        Ok(())
    }
    fn count(
        current: &mut usize,
        amount: usize,
        maximum: usize,
        bound: Bound,
    ) -> Result<(), Error> {
        *current = current
            .checked_add(amount)
            .filter(|n| *n <= maximum)
            .ok_or(Error::LimitExceeded { bound })?;
        Ok(())
    }
    pub(crate) fn modules(&mut self, n: usize) -> Result<(), Error> {
        self.charge_run(super::Charges {
            nodes: n,
            edges: n,
            work: u64::try_from(n).unwrap_or(u64::MAX),
            ..super::Charges::default()
        })?;
        Self::count(&mut self.modules, n, self.limits.modules, Bound::Modules)
    }
    pub(crate) fn members(&mut self, n: usize) -> Result<(), Error> {
        self.charge_run(super::Charges {
            members: n,
            ..super::Charges::default()
        })?;
        Self::count(&mut self.members, n, self.limits.members, Bound::Members)
    }
    pub(crate) fn nodes(&mut self, n: usize) -> Result<(), Error> {
        self.charge_run(super::Charges {
            nodes: n,
            edges: n,
            ..super::Charges::default()
        })?;
        Self::count(&mut self.nodes, n, self.limits.nodes, Bound::Nodes)?;
        self.work(n as u64)
    }
    pub(crate) fn work(&mut self, n: u64) -> Result<(), Error> {
        self.charge_run(super::Charges {
            work: n,
            ..super::Charges::default()
        })?;
        self.work = self
            .work
            .checked_add(n)
            .filter(|n| *n <= self.limits.work)
            .ok_or(Error::LimitExceeded { bound: Bound::Work })?;
        Ok(())
    }
}
