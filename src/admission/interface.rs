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
    pub(crate) members: super::Contracts,
    pub(crate) projections: Vec<crate::infer::interface::Projection>,
    pub(crate) checked: Vec<crate::typed::DeclaredExpression>,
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
    #[must_use]
    pub fn members(&self) -> &[Rc<SourceContract>] {
        &self.members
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

pub struct Meter {
    limits: Limits,
    modules: usize,
    members: usize,
    nodes: usize,
    work: u64,
    run: Option<Rc<super::RunMeter>>,
}
impl Meter {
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
