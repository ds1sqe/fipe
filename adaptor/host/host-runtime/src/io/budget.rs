//! One caller's io allowance: the Host's global Book and the caller's Book.
use super::Kind;
use crate::buffer::{Book, Charge, Dimension, Ledger, Limits};
use crate::work::{Host, Refusal};
use fipe_value::value::resource::ResourceDomain;
use std::{cell::Cell, rc::Rc};

/// A caller's local accounting owner: a Scope, or a Host's standalone caller.
pub struct Caller {
    pub(crate) local: Book,
    open: Cell<bool>,
}
impl Caller {
    pub(crate) fn new(local: Limits) -> Rc<Self> {
        Rc::new(Self {
            local: Ledger::new(local),
            open: Cell::new(true),
        })
    }
    /// Refuse new starts; accepted charges keep the Book alive.
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(crate) fn close(&self) {
        self.open.set(false);
    }
    pub(crate) const fn is_open(&self) -> bool {
        self.open.get()
    }
}

/// An io allowance bound to its Host, session generation and caller.
///
/// Clones and reacquisitions share the caller's two Books; nothing refills
/// them, and a reset does not either. Use [`Host::budget`] for the
/// standalone caller. With the `runner` feature, scopes use
/// `Scope::budget`.
#[derive(Clone)]
pub struct Budget {
    host: ResourceDomain,
    generation: u64,
    global: Book,
    caller: Rc<Caller>,
}
impl Budget {
    /// Bind an open caller to the global Book; without both, `Unavailable`.
    pub(crate) fn acquire(
        host: &ResourceDomain,
        generation: u64,
        global: Option<&Book>,
        caller: Option<&Rc<Caller>>,
    ) -> Result<Self, Kind> {
        let (Some(global), Some(caller)) = (global, caller) else {
            return Err(Kind::Unavailable);
        };
        if !caller.is_open() {
            return Err(Kind::Closed);
        }
        Ok(Self {
            host: host.clone(),
            generation,
            global: global.clone(),
            caller: Rc::clone(caller),
        })
    }

    /// Reserve for the `active` caller of `host` before any effect.
    ///
    /// A foreign Host, an older session or another caller is refused before
    /// either Book is touched; so is a caller that no longer starts work.
    // The engine will use this for its io handlers outside the tests.
    #[cfg_attr(not(all(test, feature = "runner")), expect(dead_code))]
    pub(crate) fn reserve(
        &self,
        host: &Host,
        active: &Rc<Caller>,
        amounts: &[(Dimension, u64)],
    ) -> Result<Charge, Refusal> {
        let (domain, generation) = host.session();
        if self.host != domain {
            return Err(Refusal::Issuer);
        }
        if self.generation != generation {
            return Err(Refusal::Session);
        }
        if !Rc::ptr_eq(&self.caller, active) {
            return Err(Refusal::Association);
        }
        if !self.caller.is_open() {
            return Err(Refusal::Closed);
        }
        Ok(Charge::reserve(
            &self.global,
            Some(&self.caller.local),
            amounts,
        )?)
    }
}

#[cfg(test)]
#[cfg(feature = "runner")]
#[path = "budget_tests.rs"]
mod tests;
