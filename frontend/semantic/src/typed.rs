//! The typed tree: a type per expression and a scheme per binding, over
//! a module and its [`Resolved`](crate::resolve::Resolved) names.
#[doc(hidden)]
pub mod binding;
pub(crate) mod bindings;
#[doc(hidden)]
pub mod contract;
pub(crate) mod diagnostic;
#[doc(hidden)]
pub mod files;
pub mod known;
#[doc(hidden)]
pub mod plan;
mod teardown;
#[doc(hidden)]
pub mod transfer;
#[doc(no_inline)]
pub use self::plan::{
    Check, Frequency, Holding, Phase, Place, Reason as CheckReason,
};
use crate::hir::{Mode, Rebuild};
use crate::types::{Obligation, Scheme, Subst, Type};
use crate::{ast::ExprId, typed::binding::SpotSupply};
use alloc::{string::String, vec::Vec};
use contract::{ContractUse, UseSite};
pub use teardown::{drain_expressions, drain_typed};

/// What inference learned about one module. Types are fully applied:
/// a variable left in them is unsolved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Typed {
    /// Original Host signatures and distinct actual source operations.
    pub host_uses: alloc::collections::BTreeMap<UseSite, ContractUse>,
    /// Checked value-member documentation, separate from executable decisions.
    pub documentation: Vec<DocumentationLink>,
    /// Declaration contracts at exact instantiated member uses, separate from meanings.
    pub member_contracts:
        alloc::collections::BTreeMap<MemberContractUse, MemberContract>,
    /// Actual source reads carried by each generalized binding obligation.
    pub member_contract_reads: alloc::collections::BTreeMap<
        (usize, usize),
        Vec<Vec<MemberContractRead>>,
    >,

    /// Physical record fields filled by each constructor call slot.
    pub constructor_fields:
        alloc::collections::BTreeMap<(usize, usize), Vec<usize>>,
    /// Explicit derived defaults lowered as checked construction plans.
    pub derived_defaults:
        alloc::collections::BTreeMap<(usize, usize), DefaultValue>,
    /// Adapters selected for explicit neutral conversions.
    pub conversions: alloc::collections::BTreeMap<(usize, usize), Conversion>,
    /// Equality operations for literal patterns, keyed by pattern index.
    pub pattern_equals: alloc::collections::BTreeMap<usize, Comparison>,
    /// Variables as written in a generic body, in scheme-variable order.
    pub body_parameters:
        alloc::collections::BTreeMap<(usize, usize), Vec<Type>>,
    /// Limit-test functions needed by gates and open entries.
    pub tests: Vec<Test>,
    /// Checked targets for tag-dispatched members.
    pub dispatch: Vec<Dispatch>,
    /// Member chains in source order, including intermediate applications.
    pub accesses: alloc::collections::BTreeMap<(usize, usize), Vec<Access>>,
    /// A type's member at the head of a member chain, keyed by the
    /// chain's span; `selected` there is the chain's last step.
    pub roots: alloc::collections::BTreeMap<(usize, usize), Root>,
    /// The line's own variables that became weak, by their weak number;
    /// a variable below `weak_before` is an earlier weak variable with
    /// that number.
    pub session_variables: alloc::collections::BTreeMap<u32, usize>,
    /// How many weak variables the session had before this line.
    #[doc(hidden)]
    pub weak_before: u32,
    /// Scheme-variable positions needed by receiverless members.
    pub hidden: alloc::collections::BTreeMap<(usize, usize), Vec<usize>>,
    /// Binding schemes before session freezing, keyed by declaration span.
    pub schemes: alloc::collections::BTreeMap<(usize, usize), Scheme>,
    #[doc(hidden)]
    pub pattern_types: alloc::collections::BTreeMap<usize, Type>,
    /// Generic declaration layouts used by this checked tree.
    pub shapes: Vec<Shape>,
    /// Checked supplied defaults, keyed by receiving call span and spot.
    pub default_instances:
        alloc::collections::BTreeMap<(usize, usize, usize), DeclaredExpression>,
    /// Checked supplied expressions used by defaults or host constants.
    pub declared: Vec<DeclaredExpression>,
    #[doc(hidden)]
    pub constructors: Vec<DeclaredConstructor>,
    /// Instantiated scheme meanings, in quantified-variable order.
    pub meaning_arguments:
        alloc::collections::BTreeMap<(usize, usize), Vec<Type>>,
    /// Implementations chosen for calls, keyed by stage span.
    pub selected: alloc::collections::BTreeMap<(usize, usize), Selected>,
    /// The implicit main after good-side binding lifts.
    pub main: Option<Type>,
    /// The callee before its recorded supplies and defaults.
    pub callee_types: alloc::collections::BTreeMap<(usize, usize), Type>,
    /// Outcome decisions keyed by the stage or operator span.
    pub rebuild_types: alloc::collections::BTreeMap<(usize, usize), Type>,
    pub rebuilds: alloc::collections::BTreeMap<(usize, usize), Rebuild>,
    pub modes: alloc::collections::BTreeMap<(usize, usize), Mode>,
    /// A conversion at each expression's receiving place, if any; boxed,
    /// since most expressions have none.
    pub casts: Vec<Option<alloc::boxed::Box<Cast>>>,
    /// Non-fatal call-spacing diagnostics, in module source coordinates.
    pub warnings: Vec<Warning>,
    /// Binding decisions keyed by the call or stage span in this module.
    pub bound: alloc::collections::BTreeMap<(usize, usize), Bound>,
    #[doc(hidden)]
    pub expressions: Vec<Option<Type>>,
    #[doc(hidden)]
    pub bindings: Vec<Option<Scheme>>,
    /// Obligations left on variables, such as `Ord a`.
    pub unsolved: Vec<Obligation>,
    /// Open entries to be tested when evaluation reaches their places.
    pub checks: Vec<Check>,
    #[doc(hidden)]
    pub known: Vec<known::Known>,
    #[doc(hidden)]
    pub supplied:
        alloc::collections::BTreeMap<(usize, usize), Vec<(String, SpotSupply)>>,
    #[doc(hidden)]
    pub facts: Vec<((usize, usize), known::Known)>,
    /// Every binding and item by its site, for a session's frame.
    #[doc(hidden)]
    pub frozen: Vec<((usize, usize), crate::typed::binding::Local)>,
    /// The weak variables after this module: those its frozen
    /// monomorphic types share with the lines after it.
    #[doc(hidden)]
    pub weak: Subst,
}

/// A value-member link in original source coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentationLink {
    pub span: crate::token::Span,
    pub members: Vec<DocumentationMember>,
    /// Tooling issues never enter the program's type errors.
    pub issues: Vec<DocumentationIssue>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentationMember {
    pub span: crate::token::Span,
    /// The site of the written implementation selected during checking.
    pub destination: Option<(crate::resolve::Origin, crate::token::Span)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentationIssue {
    Inference(diagnostic::Error),
    /// The checked meaning has no unique written implementation.
    NoWrittenProvider(crate::token::Span),
}

impl Typed {
    /// The checked input of a pattern.
    #[must_use]
    pub fn pattern(&self, id: crate::ast::PatternId) -> Option<&Type> {
        self.pattern_types.get(&id.0)
    }

    /// Facts held of an expression, separate from its type.
    #[must_use]
    pub fn known(&self, id: ExprId) -> Option<&known::Known> {
        self.known.get(id.0)
    }

    /// The type of an expression; `None` for one inference never reached.
    #[must_use]
    pub fn expr(&self, id: ExprId) -> Option<&Type> {
        self.expressions.get(id.0).and_then(Option::as_ref)
    }

    /// The scheme of the binding `pattern = value` at `id`, for a name
    /// pattern.
    #[must_use]
    pub fn binding(&self, id: ExprId) -> Option<&Scheme> {
        self.bindings.get(id.0).and_then(Option::as_ref)
    }

    /// Every binding's scheme, in arena order.
    pub fn bindings(&self) -> impl Iterator<Item = (ExprId, &Scheme)> {
        self.bindings
            .iter()
            .enumerate()
            .filter_map(|(index, scheme)| {
                Some((ExprId(index), scheme.as_ref()?))
            })
    }
}

/// Both tuple and argument-list readings bind this call's spots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    pub span: crate::token::Span,
    pub style: crate::ast::CallStyle,
}

/// The checker binds once; evaluation consumes these decisions in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bound {
    /// Declaration sites and instantiated types of this call's spots.
    pub spots: Vec<(crate::token::Span, Type)>,
    /// Supplies in source order, with their zero-based declaration spot.
    pub supplies: Vec<(usize, Supply)>,
    /// Defaults in declaration order.
    pub defaults: Vec<(usize, DefaultValue)>,
    /// Unfilled spots in declaration order.
    pub open: Vec<usize>,
    /// Operands past the spot list, applied in order to the bound result
    /// when it is a function, each with the parameter it fills.
    pub applied: Vec<(Type, ExprId)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Supply {
    Expression(ExprId),
    Flag(crate::token::Span),
    Pipe(crate::token::Span),
    Head(crate::token::Span),
    /// One operand appended to its collected spot, in source order.
    Element(ExprId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultValue {
    Record {
        ty: Type,
        fields: Vec<(crate::token::Span, Type, Self)>,
    },
    Array {
        ty: Type,
        element: alloc::boxed::Box<Self>,
    },
    Expression(alloc::boxed::Box<DeclaredExpression>),
    Prepared {
        /// Selected source contract kept with the default's lexical decisions.
        contract: Option<ContractUse>,
        selected: alloc::boxed::Box<Selected>,
        meanings: Vec<Type>,
        ty: Type,
    },
    Declared {
        origin: crate::resolve::Origin,
        value: ExprId,
    },
    Type(Type),
}

impl DefaultValue {
    pub(crate) fn has_expression(&self) -> bool {
        let mut pending = alloc::vec![self];
        while let Some(value) = pending.pop() {
            match value {
                Self::Expression(_) | Self::Declared { .. } => return true,
                Self::Record { fields, .. } => {
                    pending.extend(fields.iter().map(|(_, _, value)| value));
                }
                Self::Array { element, .. } => pending.push(element),
                Self::Prepared { .. } | Self::Type(_) => (),
            }
        }
        false
    }
}

/// One row of the closed implicit conversion table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastRow {
    Number,
    Read,
    Show,
    Codec,
    Bytes,
    Pack,
}

/// A cast preserves the source meaning; its limits are entered afterward.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cast {
    pub operation: Option<Comparison>,
    pub row: CastRow,
    pub from: Type,
    pub to: Type,
}

impl CastRow {
    #[must_use]
    pub const fn can_fail(self) -> bool {
        matches!(self, Self::Number | Self::Read | Self::Codec)
    }
}

/// A selected implementation, before source identities become IR indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selected {
    Static {
        head: Type,
        name: alloc::string::String,
    },
    Field {
        head: Type,
        index: usize,
    },
    Member {
        head: Type,
        name: alloc::string::String,
        argument: Option<Type>,
    },
    Value {
        origin: crate::resolve::Origin,
        site: crate::token::Span,
    },
    Declared {
        origin: crate::resolve::Origin,
        site: crate::token::Span,
    },
    Constructor {
        ty: Type,
        name: alloc::string::String,
    },
    Derived {
        ty: Type,
        kind: crate::hir::Derived,
    },
}

/// A supplied expression retains the same checked data as program code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredExpression {
    pub origin: crate::resolve::Origin,
    pub value: ExprId,
    pub resolved: alloc::rc::Rc<crate::resolve::Resolved>,
    pub typed: TypedLink,
}

/// A checked tree held by another one: a supplied expression or constructor.
///
/// Each default or host-constant instance mints a new [`Typed`], so these
/// links chain across declarations as far as the source's defaults reach.
/// The last owner releases the tree through the shared teardown worklist,
/// so dropping any owner of the chain uses constant stack. `Typed` itself
/// keeps no `Drop`, so its public fields can still be moved out.
#[derive(Clone, PartialEq, Eq)]
pub struct TypedLink(Option<alloc::rc::Rc<Typed>>);

impl From<alloc::rc::Rc<Typed>> for TypedLink {
    fn from(typed: alloc::rc::Rc<Typed>) -> Self {
        Self(Some(typed))
    }
}

impl core::ops::Deref for TypedLink {
    type Target = alloc::rc::Rc<Typed>;
    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("only teardown empties a link")
    }
}

impl TypedLink {
    /// The tree to edit, cloned first if another owner shares it.
    ///
    /// # Panics
    ///
    /// Never: only teardown empties a link, and it drops the link at once.
    pub fn make_mut(&mut self) -> &mut Typed {
        alloc::rc::Rc::make_mut(
            self.0.as_mut().expect("only teardown empties a link"),
        )
    }
}

impl core::fmt::Debug for TypedLink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&**self, f)
    }
}

impl Drop for TypedLink {
    fn drop(&mut self) {
        if let Some(typed) = self.0.take() {
            if alloc::rc::Rc::strong_count(&typed) == 1 {
                drain_typed([typed]);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub struct DeclaredConstructor {
    pub dependencies: Vec<(crate::resolve::Origin, crate::token::Span)>,
    pub home: crate::resolve::Origin,
    pub roots: Vec<ExprId>,
    pub resolved: alloc::rc::Rc<crate::resolve::Resolved>,
    pub typed: TypedLink,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    pub resource: bool,
    /// Original declaration binder roles: true for a type, false for a number.
    pub parameter_kinds: Vec<bool>,
    pub ty: Type,
    pub bases: Vec<Type>,
    pub constructors: Vec<ConstructorShape>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstructorShape {
    pub name: alloc::string::String,
    pub fields: Vec<FieldShape>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldShape {
    pub name: alloc::string::String,
    pub ty: Type,
    pub default: Option<DefaultValue>,
    pub public: bool,
}

/// The type's member or the constructor a dotted member chain starts
/// from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub selected: Selected,
    pub meanings: Vec<Type>,
    /// The head applied to no argument, when that fills its defaults:
    /// `A.show` of `A(x: Integer = 1)` reads the member of `A 1`. The
    /// chain's own site keeps the binding of the whole expression.
    pub bound: Option<Bound>,
}

/// One checked step in a dotted member chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    pub head: Type,
    pub callee: Type,
    pub result: Type,
    pub selected: Selected,
    pub meanings: Vec<Type>,
    pub bound: Option<Bound>,
}

impl Selected {
    pub(crate) fn applied(&self, subst: &Subst) -> Self {
        match self {
            Self::Static { head, name } => Self::Static {
                head: subst.apply(head),
                name: name.clone(),
            },
            Self::Field { head, index } => Self::Field {
                head: subst.apply(head),
                index: *index,
            },
            Self::Member {
                head,
                name,
                argument,
            } => Self::Member {
                head: subst.apply(head),
                name: name.clone(),
                argument: argument.as_ref().map(|t| subst.apply(t)),
            },
            Self::Constructor { ty, name } => Self::Constructor {
                ty: subst.apply(ty),
                name: name.clone(),
            },
            Self::Derived { ty, kind } => Self::Derived {
                ty: subst.apply(ty),
                kind: *kind,
            },
            other => other.clone(),
        }
    }
}

impl Typed {
    /// What the derived default of `ty` builds, kept on its dispatch row
    /// when it has field expressions or builds a record with a test;
    /// `None` when a written member, tested in its own body, takes its
    /// place.
    #[doc(hidden)]
    #[must_use]
    pub fn derived_body(&self, ty: &Type) -> Option<&DefaultValue> {
        let mut rows = self
            .dispatch
            .iter()
            .filter(|dispatch| {
                dispatch.name == "default" && dispatch.receiverless
            })
            .flat_map(|dispatch| &dispatch.rows)
            .filter(|row| row.receiver == *ty);
        let derived = |row: &DispatchRow| {
            matches!(
                row.selected,
                Selected::Derived {
                    kind: crate::hir::Derived::Default,
                    ..
                }
            )
        };
        if rows.clone().all(derived) {
            rows.find_map(|row| row.default.as_ref())
        } else {
            None
        }
    }

    /// Recursive uses were checked monomorphically before generalization.
    pub(crate) fn complete_references(&mut self, subst: &Subst) {
        for usage in self.host_uses.values_mut() {
            *usage = usage.applied(subst);
        }
        for row in self
            .dispatch
            .iter_mut()
            .flat_map(|dispatch| &mut dispatch.rows)
        {
            row.host_contract =
                row.host_contract.as_ref().map(|usage| usage.applied(subst));
        }
        for contract in self.member_contracts.values_mut() {
            contract.selected = contract.selected.applied(subst);
            contract.meanings =
                contract.meanings.iter().map(|ty| subst.apply(ty)).collect();
            contract.receiver = subst.apply(&contract.receiver);
            contract.callable = subst.apply(&contract.callable);
        }
        for (span, selected) in &self.selected {
            let Selected::Value {
                origin: crate::resolve::Origin::This,
                site,
            } = selected
            else {
                continue;
            };
            let Some(scheme) = self.schemes.get(&(site.start, site.end)) else {
                continue;
            };
            if self
                .meaning_arguments
                .get(span)
                .is_some_and(|args| args.len() == scheme.variables.len())
            {
                continue;
            }
            let Some(actual) = self.callee_types.get(span) else {
                continue;
            };
            let mut subst = subst.clone();
            let fresh: Vec<_> = scheme
                .variables
                .iter()
                .map(|var| (*var, Type::Var(subst.fresh())))
                .collect();
            let template = crate::types::replace(&scheme.ty, &fresh);
            subst
                .unify(&template, actual)
                .expect("checked reference matches its scheme");
            self.meaning_arguments.insert(
                *span,
                fresh.iter().map(|(_, ty)| subst.apply(ty)).collect(),
            );
        }
    }
}

/// One generic member's checked receiver alternatives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dispatch {
    pub name: alloc::string::String,
    pub receiverless: bool,
    pub rows: Vec<DispatchRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchRow {
    /// Checked execution of a derived default with declared field expressions.
    pub default: Option<DefaultValue>,
    /// Successful row capture, owned before the candidate trial is restored.
    pub host_contract: Option<ContractUse>,
    pub receiver: Type,
    pub receiver_spot: Option<usize>,
    pub argument: Option<Type>,
    pub selected: Selected,
    pub meanings: Vec<Type>,
    pub ty: Type,
}

/// A limit test checked in its declaration's lexical context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Test {
    pub origin: crate::resolve::Origin,
    pub owner: Type,
    pub self_site: crate::token::Span,
    pub value: ExprId,
    /// Supplied tests retain their checked source; local tests use this tree.
    pub expression: Option<DeclaredExpression>,
}

/// A literal pattern's callable equality operation, separate from its reader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub selected: Selected,
    pub meanings: Vec<Type>,
    pub ty: Type,
    pub self_slot: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversion {
    pub result: Type,
    pub mode: crate::hir::ConversionMode,
    pub from: Type,
    pub to: Type,
    pub parameter: Type,
}

/// A member read in its owning checked source, including its chain step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberContractRead {
    pub span: crate::token::Span,
    pub step: usize,
}

/// The exact binding instantiation that selected a declaration contract.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MemberContractUse {
    pub origin: crate::resolve::Origin,
    pub binding: crate::token::Span,
    pub at: crate::token::Span,
    pub obligation: usize,
}

/// Checked callable places; this records no implementation body facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberContract {
    pub selected: Selected,
    pub home: crate::resolve::Origin,
    pub meanings: Vec<Type>,
    pub receiver: Type,
    pub callable: Type,
    pub reads: Vec<MemberContractRead>,
}

#[cfg(test)]
#[path = "typed_tests.rs"]
pub mod tests;

#[cfg(test)]
#[path = "typed_teardown_tests.rs"]
mod teardown_tests;
