//! The typed tree: a type per expression and a scheme per binding, over
//! a module and its [`Resolved`](crate::resolve::Resolved) names.

use crate::limits::known::Known;
pub use crate::limits::{
    Check, Frequency, Holding, Phase, Place, Reason as CheckReason,
};
use crate::{
    ast::ExprId,
    infer::Local,
    types::{Obligation, Scheme, SourceTypes, Subst, Type},
};
use alloc::vec::Vec;

/// What inference learned about one module. Types are fully applied:
/// a variable left in them is unsolved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Typed {
    /// Original Host signatures and distinct actual source operations.
    pub host_uses: alloc::collections::BTreeMap<
        crate::admission::UseSite,
        crate::admission::ContractUse,
    >,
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
    pub(crate) weak_before: u32,
    /// Scheme-variable positions needed by receiverless members.
    pub hidden: alloc::collections::BTreeMap<(usize, usize), Vec<usize>>,
    /// Binding schemes before session freezing, keyed by declaration span.
    pub schemes: alloc::collections::BTreeMap<(usize, usize), Scheme>,
    pub(crate) pattern_types: alloc::collections::BTreeMap<usize, Type>,
    /// Generic declaration layouts used by this checked tree.
    pub shapes: Vec<Shape>,
    /// Checked supplied defaults, keyed by receiving call span and spot.
    pub default_instances:
        alloc::collections::BTreeMap<(usize, usize, usize), DeclaredExpression>,
    /// Checked supplied expressions used by defaults or host constants.
    pub declared: Vec<DeclaredExpression>,
    pub(crate) constructors: Vec<DeclaredConstructor>,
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
    pub(crate) expressions: Vec<Option<Type>>,
    pub(crate) bindings: Vec<Option<Scheme>>,
    /// Obligations left on variables, such as `Ord a`.
    pub unsolved: Vec<Obligation>,
    /// Open entries to be tested when evaluation reaches their places.
    pub checks: Vec<Check>,
    pub(crate) known: Vec<Known>,
    pub(crate) supplied: alloc::collections::BTreeMap<
        (usize, usize),
        Vec<(alloc::string::String, crate::infer::Supply)>,
    >,
    pub(crate) facts: Vec<((usize, usize), Known)>,
    /// Every binding and item by its site, for a session's frame.
    pub(crate) frozen: Vec<((usize, usize), Local)>,
    /// The weak variables after this module: those its frozen
    /// monomorphic types share with the lines after it.
    pub(crate) weak: Subst,
}

// Last-owner cleanup shares one worklist across source contracts and checked defaults.
// Raw type subtrees are destroyed immediately, never accumulated in that list.
// `Typed` and `SourceContract` have no `Drop`, so callers may move their public
// fields out; the links (`TypedLink`, `ContractLink`) and the crate's final
// owners (`Requirements`, `Interface`, the lowering `Store` and `FileCache`)
// drain through here.
enum OwnedMetadata {
    Typed(alloc::rc::Rc<Typed>),
    Contract(alloc::rc::Rc<crate::admission::SourceContract>),
    Default(DefaultValue),
    Known(Known),
}
#[derive(Default)]
struct Teardown(Vec<OwnedMetadata>);
/// Releases checked expressions; any `Typed` they last own is drained iteratively.
pub(crate) fn drain_expressions(expressions: &mut Vec<DeclaredExpression>) {
    let mut work = Teardown::default();
    for expression in expressions.drain(..) {
        work.expression(expression);
    }
    work.finish();
}
/// Releases shared checked results; any `Typed` they last own is drained
/// iteratively.
pub(crate) fn drain_typed(
    typed: impl IntoIterator<Item = alloc::rc::Rc<Typed>>,
) {
    let mut work = Teardown::default();
    work.0.extend(typed.into_iter().map(OwnedMetadata::Typed));
    work.finish();
}
/// Releases shared source contracts; any contract they last own is drained
/// iteratively.
pub(crate) fn drain_contracts(
    contracts: impl IntoIterator<
        Item = alloc::rc::Rc<crate::admission::SourceContract>,
    >,
) {
    let mut work = Teardown::default();
    work.0
        .extend(contracts.into_iter().map(OwnedMetadata::Contract));
    work.finish();
}
impl Teardown {
    fn types(types: &mut Vec<Type>) {
        drop(crate::types::SourceTypes(core::mem::take(types)));
    }
    fn obligations(obligations: &mut Vec<Obligation>) {
        for obligation in obligations {
            match obligation {
                Obligation::Claim { head, class, .. } => {
                    SourceTypes::drain(head);
                    SourceTypes::drain(class);
                }
                Obligation::Member { head, ty, .. } => {
                    SourceTypes::drain(head);
                    SourceTypes::drain(ty);
                }
            }
        }
    }
    fn scheme(scheme: &mut Scheme) {
        SourceTypes::drain(&mut scheme.ty);
        Self::obligations(&mut scheme.obligations);
        for (ty, _, _) in &mut scheme.literals {
            SourceTypes::drain(ty);
        }
    }
    fn usage(&mut self, mut usage: crate::admission::ContractUse) {
        SourceTypes::drain(&mut usage.callable);
        Self::types(&mut usage.meanings);
        if let Some(mut receiver) = usage.receiver.take() {
            SourceTypes::drain(&mut receiver);
        }
        if let Some(source) = usage.source.take() {
            self.0.push(OwnedMetadata::Contract(source));
        }
    }
    fn selected(selected: &mut Selected) {
        match selected {
            Selected::Static { head, .. } | Selected::Field { head, .. } => {
                SourceTypes::drain(head);
            }
            Selected::Member { head, argument, .. } => {
                SourceTypes::drain(head);
                if let Some(mut argument) = argument.take() {
                    SourceTypes::drain(&mut argument);
                }
            }
            Selected::Constructor { ty, .. } | Selected::Derived { ty, .. } => {
                SourceTypes::drain(ty);
            }
            Selected::Value { .. } | Selected::Declared { .. } => (),
        }
    }
    fn expression(&mut self, mut expression: DeclaredExpression) {
        self.link(&mut expression.typed);
    }
    /// Empties the link first, so its own `Drop` does not start a nested drain.
    fn link(&mut self, link: &mut TypedLink) {
        if let Some(typed) = link.0.take() {
            self.0.push(OwnedMetadata::Typed(typed));
        }
    }
    fn shape(&mut self, shape: &mut Shape) {
        SourceTypes::drain(&mut shape.ty);
        Self::types(&mut shape.bases);
        for field in shape
            .constructors
            .iter_mut()
            .flat_map(|constructor| &mut constructor.fields)
        {
            SourceTypes::drain(&mut field.ty);
            if let Some(default) = field.default.take() {
                self.0.push(OwnedMetadata::Default(default));
            }
        }
    }
    fn bound(&mut self, bound: &mut Bound) {
        for (_, ty) in &mut bound.spots {
            SourceTypes::drain(ty);
        }
        for (ty, _) in &mut bound.applied {
            SourceTypes::drain(ty);
        }
        for (_, default) in bound.defaults.drain(..) {
            self.0.push(OwnedMetadata::Default(default));
        }
    }
    fn comparison(comparison: &mut Comparison) {
        Self::selected(&mut comparison.selected);
        Self::types(&mut comparison.meanings);
        SourceTypes::drain(&mut comparison.ty);
    }
    fn contract(&mut self, contract: &mut crate::admission::SourceContract) {
        if let Some(mut owner) = contract.member.owner.take() {
            SourceTypes::drain(&mut owner);
        }
        if let Some(mut claim) = contract.member.claim.take() {
            SourceTypes::drain(&mut claim);
        }
        Self::scheme(&mut contract.scheme);
        for place in &mut contract.places {
            SourceTypes::drain(&mut place.ty);
        }
        for named in &mut contract.named {
            self.shape(&mut named.shape);
            for (_, bounds, default) in &mut named.parameters {
                Self::types(bounds);
                if let Some(mut ty) = default.take() {
                    SourceTypes::drain(&mut ty);
                }
            }
            Self::obligations(&mut named.members);
        }
    }
    #[allow(
        clippy::too_many_lines,
        reason = "one teardown that moves every Typed field onto the worklist"
    )]
    fn typed(&mut self, typed: &mut Typed) {
        for usage in core::mem::take(&mut typed.host_uses).into_values() {
            self.usage(usage);
        }
        for contract in typed.member_contracts.values_mut() {
            Self::selected(&mut contract.selected);
            Self::types(&mut contract.meanings);
            SourceTypes::drain(&mut contract.receiver);
            SourceTypes::drain(&mut contract.callable);
        }
        for default in
            core::mem::take(&mut typed.derived_defaults).into_values()
        {
            self.0.push(OwnedMetadata::Default(default));
        }
        for conversion in typed.conversions.values_mut() {
            SourceTypes::drain(&mut conversion.result);
            SourceTypes::drain(&mut conversion.from);
            SourceTypes::drain(&mut conversion.to);
            SourceTypes::drain(&mut conversion.parameter);
        }
        for comparison in typed.pattern_equals.values_mut() {
            Self::comparison(comparison);
        }
        for types in typed
            .body_parameters
            .values_mut()
            .chain(typed.meaning_arguments.values_mut())
        {
            Self::types(types);
        }
        for test in &mut typed.tests {
            SourceTypes::drain(&mut test.owner);
            if let Some(expression) = test.expression.take() {
                self.expression(expression);
            }
        }
        for row in typed
            .dispatch
            .iter_mut()
            .flat_map(|dispatch| &mut dispatch.rows)
        {
            if let Some(usage) = row.host_contract.take() {
                self.usage(usage);
            }
            if let Some(default) = row.default.take() {
                self.0.push(OwnedMetadata::Default(default));
            }
            SourceTypes::drain(&mut row.receiver);
            SourceTypes::drain(&mut row.ty);
            if let Some(mut argument) = row.argument.take() {
                SourceTypes::drain(&mut argument);
            }
            Self::selected(&mut row.selected);
            Self::types(&mut row.meanings);
        }
        for access in typed.accesses.values_mut().flatten() {
            SourceTypes::drain(&mut access.head);
            SourceTypes::drain(&mut access.callee);
            SourceTypes::drain(&mut access.result);
            Self::selected(&mut access.selected);
            Self::types(&mut access.meanings);
            if let Some(bound) = &mut access.bound {
                self.bound(bound);
            }
        }
        for root in typed.roots.values_mut() {
            Self::selected(&mut root.selected);
            Self::types(&mut root.meanings);
            if let Some(bound) = &mut root.bound {
                self.bound(bound);
            }
        }
        for scheme in typed
            .schemes
            .values_mut()
            .chain(typed.bindings.iter_mut().flatten())
        {
            Self::scheme(scheme);
        }
        for shape in &mut typed.shapes {
            self.shape(shape);
        }
        for ty in typed
            .pattern_types
            .values_mut()
            .chain(typed.callee_types.values_mut())
            .chain(typed.rebuild_types.values_mut())
            .chain(typed.expressions.iter_mut().flatten())
        {
            SourceTypes::drain(ty);
        }
        if let Some(mut main) = typed.main.take() {
            SourceTypes::drain(&mut main);
        }
        for expression in core::mem::take(&mut typed.default_instances)
            .into_values()
            .chain(typed.declared.drain(..))
        {
            self.expression(expression);
        }
        for mut constructor in typed.constructors.drain(..) {
            self.link(&mut constructor.typed);
        }
        for selected in typed.selected.values_mut() {
            Self::selected(selected);
        }
        for cast in typed.casts.iter_mut().flatten() {
            SourceTypes::drain(&mut cast.from);
            SourceTypes::drain(&mut cast.to);
            if let Some(comparison) = &mut cast.operation {
                Self::comparison(comparison);
            }
        }
        for bound in typed.bound.values_mut() {
            self.bound(bound);
        }
        Self::obligations(&mut typed.unsolved);
        for check in &mut typed.checks {
            if let Some(mut target) = check.target.take() {
                SourceTypes::drain(&mut target);
            }
            self.0
                .push(OwnedMetadata::Known(core::mem::take(&mut check.known)));
        }
        for (_, local) in &mut typed.frozen {
            if let Some(mut owner) = local.owner.take() {
                SourceTypes::drain(&mut owner);
            }
            Self::scheme(&mut local.scheme);
        }
        for known in typed
            .known
            .drain(..)
            .chain(typed.facts.drain(..).map(|(_, known)| known))
        {
            self.0.push(OwnedMetadata::Known(known));
        }
        for (_, supply) in typed.supplied.values_mut().flatten() {
            match supply {
                crate::infer::Supply::Typed(ty, _) => SourceTypes::drain(ty),
                crate::infer::Supply::Default(known) => {
                    self.0.push(OwnedMetadata::Known(core::mem::take(known)));
                }
                _ => (),
            }
        }
        for issue in typed
            .documentation
            .iter_mut()
            .flat_map(|link| link.issues.drain(..))
        {
            if let DocumentationIssue::Inference(error) = issue {
                Self::error(error.reason);
            }
        }
    }
    fn error(mut reason: crate::infer::Reason) {
        use crate::infer::Reason as R;
        loop {
            match reason {
                R::Default {
                    cause: Some(cause), ..
                } => reason = *cause,
                R::Mismatch {
                    expected, actual, ..
                } => {
                    drop(crate::types::SourceTypes(alloc::vec![
                        expected, actual
                    ]));
                    break;
                }
                R::OutcomeText { family: ty }
                | R::NoField { ty, .. }
                | R::ClaimBlock { claim: ty, .. }
                | R::MissingMember { ty, .. }
                | R::NotExact { ty }
                | R::NoBracketForm { ty }
                | R::MissingPayload { ty, .. } => {
                    drop(crate::types::SourceTypes(alloc::vec![ty]));
                    break;
                }
                R::MissingClaim { ty, claim } => {
                    drop(crate::types::SourceTypes(alloc::vec![ty, claim]));
                    break;
                }
                R::FamilyClash { left, right } => {
                    drop(crate::types::SourceTypes(alloc::vec![left, right]));
                    break;
                }
                R::Conversion {
                    source,
                    target,
                    candidates,
                } => {
                    if let Some(source) = source {
                        drop(crate::types::SourceTypes(alloc::vec![source]));
                    }
                    drop(crate::types::SourceTypes(alloc::vec![target]));
                    drop(crate::types::SourceTypes(candidates));
                    break;
                }
                _ => break,
            }
        }
    }
    fn finish(&mut self) {
        while let Some(owner) = self.0.pop() {
            match owner {
                OwnedMetadata::Typed(typed) => {
                    if let Ok(mut typed) = alloc::rc::Rc::try_unwrap(typed) {
                        self.typed(&mut typed);
                    }
                }
                OwnedMetadata::Contract(contract) => {
                    if let Ok(mut contract) =
                        alloc::rc::Rc::try_unwrap(contract)
                    {
                        self.contract(&mut contract);
                    }
                }
                OwnedMetadata::Default(value) => match value {
                    DefaultValue::Record { mut ty, fields } => {
                        SourceTypes::drain(&mut ty);
                        for (_, mut ty, default) in fields {
                            SourceTypes::drain(&mut ty);
                            self.0.push(OwnedMetadata::Default(default));
                        }
                    }
                    DefaultValue::Array { mut ty, element } => {
                        SourceTypes::drain(&mut ty);
                        self.0.push(OwnedMetadata::Default(*element));
                    }
                    DefaultValue::Expression(expression) => {
                        self.expression(*expression);
                    }
                    DefaultValue::Prepared {
                        contract,
                        mut selected,
                        mut meanings,
                        mut ty,
                    } => {
                        if let Some(usage) = contract {
                            self.usage(usage);
                        }
                        Self::selected(&mut selected);
                        Self::types(&mut meanings);
                        SourceTypes::drain(&mut ty);
                    }
                    DefaultValue::Type(mut ty) => SourceTypes::drain(&mut ty),
                    DefaultValue::Declared { .. } => (),
                },
                OwnedMetadata::Known(mut known) => {
                    for (_, part) in known.parts {
                        self.0.push(OwnedMetadata::Known(part));
                    }
                    if let Some(element) = known.element {
                        self.0.push(OwnedMetadata::Known(*element));
                    }
                    if let Some(function) = known.function.take() {
                        for mut ty in function.parameters.into_iter().flatten()
                        {
                            SourceTypes::drain(&mut ty);
                        }
                        self.0.push(OwnedMetadata::Known(function.result));
                    }
                }
            }
        }
    }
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
    /// The actual written provider, never a displayed-type name match.
    pub destination: Option<(crate::resolve::Origin, crate::token::Span)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentationIssue {
    Inference(crate::infer::Error),
    /// The checked meaning has no unique written provider.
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
    pub fn known(&self, id: ExprId) -> Option<&Known> {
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
        contract: Option<crate::admission::ContractUse>,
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

pub use crate::ir::{Mode, Rebuild};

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
        kind: crate::ir::Derived,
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
pub(crate) struct DeclaredConstructor {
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
    pub(crate) fn derived_body(&self, ty: &Type) -> Option<&DefaultValue> {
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
                    kind: crate::ir::Derived::Default,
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
    pub host_contract: Option<crate::admission::ContractUse>,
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
    pub mode: crate::ir::ConversionMode,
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
#[path = "typed_same_owner_done_tests.rs"]
mod same_owner_done_tests;

/// A `Typed` whose declared expressions nest `depth` levels deep, and a weak
/// handle to the innermost one, for last-owner teardown tests.
#[cfg(test)]
pub(crate) fn deep_typed_chain(
    depth: usize,
) -> (alloc::rc::Rc<Typed>, alloc::rc::Weak<Typed>) {
    use alloc::rc::Rc;
    let module = Rc::new(crate::parse::parse(crate::lex::lex("1")).unwrap());
    let resolved = Rc::new(
        crate::resolve::resolve(
            &module,
            &crate::decl::Declarations::new(),
            &[],
        )
        .unwrap(),
    );
    let mut child = Rc::new(Typed::default());
    let innermost = Rc::downgrade(&child);
    for _ in 0..depth {
        let mut typed = Typed::default();
        typed.declared.push(DeclaredExpression {
            origin: crate::resolve::Origin::This,
            value: ExprId(0),
            resolved: Rc::clone(&resolved),
            typed: child.into(),
        });
        child = Rc::new(typed);
    }
    (child, innermost)
}

#[cfg(test)]
#[path = "typed_teardown_tests.rs"]
mod teardown_tests;
