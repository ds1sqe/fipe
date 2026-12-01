use crate::{
    ast, ir,
    resolve::Origin,
    token::Span,
    typed,
    types::{Scheme, Subst, Type},
};
use alloc::{rc::Rc, string::String, vec::Vec};

/// Original provider identity. Source sites distinguish overloads within one owner;
/// sites are provenance, never portable compatibility identities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub origin: Origin,
    pub owner: Option<Type>,
    pub name: String,
    pub declaration: Span,
    pub claim: Option<Type>,
    /// False for written Fipe code, whose body is a code dependency.
    pub provider: bool,
}

/// A parsed source expression retained with its immutable original arena.
/// This alone does not establish that the expression was checked or executed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceExpression {
    pub origin: Origin,
    pub module: Rc<ast::Module>,
    pub value: ast::ExprId,
}

/// One original callable place, before its generic signature is instantiated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub place: typed::Place,
    pub ty: Type,
    pub default: Option<SourceExpression>,
}

/// A generic named schema, including the limits that indexed types erase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// Original arena for parsed field defaults in shape.
    pub module: Rc<ast::Module>,
    pub shape: typed::Shape,
    /// Source parameter kind, bound and omitted-argument default, in binder order.
    pub parameters: Vec<(bool, Vec<Type>, Option<Type>)>,
    pub members: Vec<crate::types::Obligation>,
    pub predicates: Vec<SourceExpression>,
}

/// Detached original generic source contract. Raw source-expression equality is
/// deliberately not exposed as cross-profile semantic compatibility.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceContract {
    pub member: Member,
    pub scheme: Scheme,
    pub places: Vec<Place>,
    pub self_spot: Option<usize>,
    pub body: Option<SourceExpression>,
    pub named: Vec<Named>,
}

/// An actual selected use; its types belong to the caller, not source binders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContractUse {
    pub source: ContractLink,
    pub callable: Type,
    pub meanings: Vec<Type>,
    pub receiver: Option<Type>,
}
impl ContractUse {
    pub(crate) fn applied(&self, subst: &Subst) -> Self {
        Self {
            source: self.source.clone(),
            callable: subst.apply(&self.callable),
            meanings: self.meanings.iter().map(|ty| subst.apply(ty)).collect(),
            receiver: self.receiver.as_ref().map(|ty| subst.apply(ty)),
        }
    }
}

/// The checked source contracts a catalog or capture owns last; private to
/// those owners, it drains them iteratively.
#[derive(Clone, Default)]
pub struct Contracts(pub(crate) Vec<Rc<SourceContract>>);

impl core::ops::Deref for Contracts {
    type Target = Vec<Rc<SourceContract>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl core::ops::DerefMut for Contracts {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl core::fmt::Debug for Contracts {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&self.0, f)
    }
}

impl Drop for Contracts {
    fn drop(&mut self) {
        typed::drain_contracts(core::mem::take(&mut self.0));
    }
}

/// A source contract held by a use.
///
/// A contract's defaults may hold uses of other contracts, so these links
/// chain across declarations. The last owner releases the contract
/// through the shared teardown worklist, so dropping any owner of the
/// chain uses constant stack. `SourceContract` itself keeps no `Drop`, so
/// its public fields can still be moved out.
#[derive(Clone, PartialEq, Eq)]
pub struct ContractLink(Option<Rc<SourceContract>>);

impl From<Rc<SourceContract>> for ContractLink {
    fn from(source: Rc<SourceContract>) -> Self {
        Self(Some(source))
    }
}

impl core::ops::Deref for ContractLink {
    type Target = SourceContract;
    fn deref(&self) -> &Self::Target {
        self.rc()
    }
}

impl ContractLink {
    /// The shared contract.
    ///
    /// # Panics
    ///
    /// Never: only teardown empties a link, and it drops the link at once.
    #[must_use]
    pub const fn rc(&self) -> &Rc<SourceContract> {
        self.0.as_ref().expect("only teardown empties a link")
    }

    /// Empties the link for teardown, so its own `Drop` does nothing.
    pub(crate) const fn take(&mut self) -> Option<Rc<SourceContract>> {
        self.0.take()
    }
}

impl core::fmt::Debug for ContractLink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&**self, f)
    }
}

impl Drop for ContractLink {
    fn drop(&mut self) {
        if let Some(source) = self.0.take() {
            if Rc::strong_count(&source) == 1 {
                typed::drain_contracts([source]);
            }
        }
    }
}

/// A checked source operation's location, including non-expression operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UseSite {
    Callee(Span),
    Access(Span, usize),
    Pattern(Span),
    Cast(Span),
    Member(Span, usize),
    Default(Span, usize),
}
impl UseSite {
    pub(crate) const fn span(self) -> Span {
        match self {
            Self::Callee(s)
            | Self::Access(s, _)
            | Self::Pattern(s)
            | Self::Cast(s)
            | Self::Member(s, _)
            | Self::Default(s, _) => s,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedUse {
    pub node: usize,
    pub origin: Origin,
    pub site: UseSite,
    pub usage: ContractUse,
    pub callable: ir::Type,
    pub meanings: Vec<ir::Type>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedTarget {
    pub origin: Origin,
    pub site: Span,
    pub target: ir::Implementation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedRow {
    pub dispatch: usize,
    pub row: usize,
    pub usage: ContractUse,
    pub callable: ir::Type,
    pub meanings: Vec<ir::Type>,
}
