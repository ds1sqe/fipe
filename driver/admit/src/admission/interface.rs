//! Bounded source correspondence. A successful comparison grants no execution authority.
use crate::infer::catalog::Interface;
use crate::meter::interface::{Error, Limits};
use crate::{ast, decl::Declarations};
use alloc::string::String;

/// As [`Interface::check`], reusing the interface `store` keeps for equal
/// inputs on this build.
///
/// The check charges only its own limits, which are part of the entry's
/// key, so a hit cannot refuse what a cold check accepts. A missing,
/// stale, foreign or corrupt entry checks cold; a successful cold check
/// stores its interface.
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
/// # Examples
///
/// ```
/// use fipe_admit::admission::{check_cached, Limits, Store};
/// use fipe_semantic::decl::Declarations;
/// use std::{cell::RefCell, collections::BTreeMap};
///
/// #[derive(Default)]
/// struct Memory(RefCell<BTreeMap<String, Vec<u8>>>);
/// impl Store for Memory {
///     fn get(&self, name: &str) -> Option<Vec<u8>> {
///         self.0.borrow().get(name).cloned()
///     }
///     fn put(&self, name: &str, bytes: &[u8]) {
///         assert!(self.0.borrow_mut().insert(name.into(), bytes.into()).is_none());
///     }
/// }
///
/// let mut declarations = Declarations::new();
/// declarations.module("io", "pub read: () -> ()").unwrap();
/// let store = Memory::default();
/// let check = || check_cached(&declarations, &[], Limits::default(), &store).unwrap();
/// let cold = check();
/// assert!(!cold.members().is_empty());
/// assert_eq!(store.0.borrow().len(), 1);
/// let hit = check(); // A second put for this key would fail the assertion above.
/// assert_eq!(hit.members(), cold.members());
/// ```
///
/// # Errors
///
/// As for [`Interface::check`].
pub fn check_cached(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    limits: Limits,
    store: &dyn super::Store,
) -> Result<Interface, Error> {
    let key = super::cache::InterfaceKey::new(declarations, files, limits);
    if let Ok(interface) = key.load(store) {
        return Ok(interface);
    }
    let interface = Interface::check(declarations, files, limits)?;
    key.put(store, &interface);
    Ok(interface)
}
