use crate::meter::declarations::{Error, Limits};
use crate::typed::contract::SourceContract;
use crate::{ast, decl::Declarations};
use alloc::{rc::Rc, string::String, vec::Vec};

/// Checked source declarations and their local selectors. A selector
/// alone establishes no portable identity, handler, transport or permission.
#[derive(Clone, Debug)]
pub struct CheckedDeclarations {
    #[doc(hidden)]
    pub members: Rc<crate::typed::contract::Contracts>,
    #[doc(hidden)]
    pub projections: Rc<Vec<crate::infer::declarations::Projection>>,
    #[doc(hidden)]
    pub checked: Rc<Vec<crate::typed::DeclaredExpression>>,
}
impl CheckedDeclarations {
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
        crate::infer::declarations::check(declarations, files, limits)
    }
    #[must_use]
    pub fn members(&self) -> &[Rc<SourceContract>] {
        &self.members
    }
    /// Select the external declaration for an `admit::Offer`. Returns
    /// `None` for an out-of-range selector, a written Fipe body or a
    /// member outside a host or `commands` module.
    #[must_use]
    pub fn declaration(&self, selector: usize) -> Option<CheckedDeclaration> {
        let source = self.members.get(selector)?;
        let projection = self.projections.get(selector)?;
        let bindable = source.member.provider
            && matches!(
                source.member.origin,
                crate::resolve::Origin::Host(_)
                    | crate::resolve::Origin::Commands
            );
        bindable.then(|| CheckedDeclaration {
            selector,
            contract: Self {
                members: Rc::new(crate::typed::contract::Contracts(
                    alloc::vec![Rc::clone(source)],
                )),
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
        crate::infer::declarations::compatible(
            self,
            required,
            required_members,
            limits,
        )
    }
}

/// One external declaration selected from [`CheckedDeclarations`].
///
/// Only [`CheckedDeclarations::declaration`] constructs this value.
/// It keeps the original selector and the full declared contract,
/// including ranges and `where` refinements, so an `admit::Offer`
/// records exactly which declaration it serves.
#[derive(Clone, Debug)]
pub struct CheckedDeclaration {
    selector: usize,
    /// A one-member catalog of this member's projection, compared with
    /// `infer::declarations::corresponding`, the checker's own comparison.
    #[doc(hidden)]
    pub contract: CheckedDeclarations,
}
impl CheckedDeclaration {
    /// The selector indexes `members()` in the original checked declarations.
    #[must_use]
    pub const fn selector(&self) -> usize {
        self.selector
    }
}
