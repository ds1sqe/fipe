//! Bounded source correspondence. A successful comparison grants no execution authority.
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::declarations::{Error, Limits};
use crate::{ast, decl::Declarations};
use alloc::string::String;

/// Check declarations as [`CheckedDeclarations::check`] does, reusing the
/// result in `store` for equal inputs on this build.
///
/// The key includes the check's own limits, so a hit cannot refuse what
/// a cold check accepts. A missing, stale, foreign or corrupt entry
/// triggers a cold check. On success the store keeps the checked
/// declarations.
///
/// A hit is the stored form, which omits what checking never reads:
/// in the members' syntax trees, a module's `doc`, `comments`,
/// `malformed` and `errors`, and the `doc` of items, fields,
/// constructors, impl members and binding lines and the
/// `documentation` of arms, each left empty; in their typed results,
/// `Typed::documentation`, `warnings` and `tests`, left empty.
/// Everything else matches a cold check. Building [`Offers`] from a cache
/// hit gives the same admission decisions, charges and execution as
/// building them from freshly checked declarations.
///
/// [`Offers`]: super::Offers
///
/// # Examples
///
/// ```
/// # use fipe_admit::admit::{self, check_cached};
/// # use fipe_semantic::decl;
/// use std::{cell::RefCell, collections::BTreeMap};
///
/// #[derive(Default)]
/// struct Memory(RefCell<BTreeMap<String, Vec<u8>>>);
/// impl admit::Store for Memory {
///     fn get(&self, name: &str) -> Option<Vec<u8>> {
///         self.0.borrow().get(name).cloned()
///     }
///     fn put(&self, name: &str, bytes: &[u8]) {
///         assert!(self.0.borrow_mut().insert(name.into(), bytes.into()).is_none());
///     }
/// }
///
/// let mut declarations = decl::Declarations::new();
/// declarations.module("io", "pub read: () -> ()").unwrap();
/// let store = Memory::default();
/// let check = || check_cached(&declarations, &[], admit::Limits::default(), &store).unwrap();
/// let cold = check();
/// assert!(!cold.members().is_empty());
/// assert_eq!(store.0.borrow().len(), 1);
/// let hit = check(); // A second put for this key would fail the assertion above.
/// assert_eq!(hit.members(), cold.members());
/// ```
///
/// # Errors
///
/// As for [`CheckedDeclarations::check`].
pub fn check_cached(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    limits: Limits,
    store: &dyn super::Store,
) -> Result<CheckedDeclarations, Error> {
    let key =
        super::cache::CheckedDeclarationsKey::new(declarations, files, limits);
    if let Ok(checked_declarations) = key.load(store) {
        return Ok(checked_declarations);
    }
    let checked_declarations =
        CheckedDeclarations::check(declarations, files, limits)?;
    key.put(store, &checked_declarations);
    Ok(checked_declarations)
}
