#![deny(clippy::wildcard_enum_match_arm)]

use crate::error::{adm, Entry, Kind};
use crate::token::Span;
use alloc::rc::Rc;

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

impl Error {
    /// The catalogue entry for this error.
    ///
    /// ```
    /// use fipe_base::meter::interface::Error;
    /// let error = Error::InvalidMember { required: 3 };
    /// assert_eq!(error.entry().code, "admission.invalid-member");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::InvalidContract { .. } => &adm::INVALID_DECLARATION,
            Self::MissingMember { .. } => &adm::MISSING_DECLARATION,
            Self::IncompatibleInterface { .. } => {
                &adm::INCOMPATIBLE_DECLARATION
            }
            Self::InvalidMember { .. } => &adm::INVALID_MEMBER,
            Self::LimitExceeded { .. } => &adm::DECLARATION_LIMIT,
        }
    }

    /// The diagnostic kind of this error.
    ///
    /// ```
    /// use fipe_base::meter::interface::Error;
    /// use fipe_base::error::Kind;
    /// let error = Error::InvalidMember { required: 3 };
    /// assert_eq!(error.kind(), Kind::Usage);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

/// Tracks the cost of checking declarations, optionally against a shared run quota.
pub struct InterfaceMeter {
    limits: Limits,
    modules: usize,
    members: usize,
    nodes: usize,
    work: u64,
    run: Option<Rc<super::RunMeter>>,
}
impl InterfaceMeter {
    /// Returns the charges accumulated while checking declarations.
    #[doc(hidden)]
    pub const fn usage(&self) -> Limits {
        Limits {
            modules: self.modules,
            members: self.members,
            nodes: self.nodes,
            work: self.work,
        }
    }
    /// Starts checking declarations with fresh counters.
    pub const fn new(limits: Limits) -> Self {
        Self {
            limits,
            modules: 0,
            members: 0,
            nodes: 0,
            work: 0,
            run: None,
        }
    }
    /// Starts checking declarations and also charges the supplied run meter.
    pub fn with_run(limits: Limits, run: Rc<super::RunMeter>) -> Self {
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
    /// Charges explicit module contexts and their cost on the shared run meter.
    pub fn modules(&mut self, n: usize) -> Result<(), Error> {
        self.charge_run(super::Charges {
            nodes: n,
            edges: n,
            work: u64::try_from(n).unwrap_or(u64::MAX),
            ..super::Charges::default()
        })?;
        Self::count(&mut self.modules, n, self.limits.modules, Bound::Modules)
    }
    /// Charges catalog member visits.
    pub fn members(&mut self, n: usize) -> Result<(), Error> {
        self.charge_run(super::Charges {
            members: n,
            ..super::Charges::default()
        })?;
        Self::count(&mut self.members, n, self.limits.members, Bound::Members)
    }
    /// Charges for visiting nodes while checking declarations.
    pub fn nodes(&mut self, n: usize) -> Result<(), Error> {
        self.charge_run(super::Charges {
            nodes: n,
            edges: n,
            ..super::Charges::default()
        })?;
        Self::count(&mut self.nodes, n, self.limits.nodes, Bound::Nodes)?;
        self.work(n as u64)
    }
    /// Charges this check and any shared run meter for the work.
    pub fn work(&mut self, n: u64) -> Result<(), Error> {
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
