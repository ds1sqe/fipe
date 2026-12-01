//! Bounded source correspondence. A successful comparison grants no execution authority.
use crate::infer::catalog::Interface;
use crate::meter::interface::{Error, Limits};
use crate::{ast, decl::Declarations};
use alloc::string::String;

impl Interface {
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
}
