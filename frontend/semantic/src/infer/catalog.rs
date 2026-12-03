use crate::meter::interface::{Error, Limits};
use crate::typed::contract::SourceContract;
use crate::{ast, decl::Declarations};
use alloc::{rc::Rc, string::String, vec::Vec};

/// An owned checked source catalog. Catalog indices are local selectors, never
/// portable identities, provider membership, transport support or permission.
#[derive(Clone, Debug)]
pub struct Interface {
    #[doc(hidden)]
    pub members: Rc<crate::typed::contract::Contracts>,
    #[doc(hidden)]
    pub projections: Rc<Vec<crate::infer::interface::Projection>>,
    #[doc(hidden)]
    pub checked: Rc<Vec<crate::typed::DeclaredExpression>>,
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
    /// The member at `selector` as a [`ProviderMember`] an
    /// `admission::Entry` can be built for, or `None` when it is out of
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
/// an `admission::Entry` built for it records exactly the member it
/// serves.
#[derive(Clone, Debug)]
pub struct ProviderMember {
    selector: usize,
    /// A one-member catalog of this member's projection, compared with
    /// `infer::interface::corresponding`, the checker's own comparison.
    #[doc(hidden)]
    pub contract: Interface,
}
impl ProviderMember {
    /// The member's index in the `members()` of the interface it came from.
    #[must_use]
    pub const fn selector(&self) -> usize {
        self.selector
    }
}
