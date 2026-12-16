//! Last-owner cleanup on one worklist keeps the stack bounded for deeply
//! linked checked trees.
use super::{
    binding::{Local, SpotSupply},
    contract::{ContractUse, SourceContract, UseSite},
    diagnostic, known, Access, Bound, Cast, Check, Comparison, Conversion,
    DeclaredConstructor, DeclaredExpression, DefaultValue, Dispatch,
    DocumentationIssue, DocumentationLink, MemberContract, MemberContractUse,
    Root, Selected, Shape, Test, Typed, TypedLink,
};
use crate::types::{Obligation, Scheme, SourceTypes, Type};
use alloc::{boxed::Box, collections::BTreeMap, string::String, vec::Vec};

// Last-owner cleanup shares one worklist across source contracts and checked defaults.
// Raw type subtrees are destroyed immediately, never accumulated in that list.
// `Typed` and `SourceContract` have no `Drop`, so callers may move their public
// fields out. The links (`TypedLink`, `ContractLink`) and final owners
// (`Requirements`, `CheckedDeclarations`, the lowering `Store` and `FileCache`)
// drain through here.
enum OwnedMetadata {
    Typed(alloc::rc::Rc<Typed>),
    Contract(alloc::rc::Rc<SourceContract>),
    Default(DefaultValue),
    Known(known::Known),
}
#[derive(Default)]
struct Teardown(Vec<OwnedMetadata>);
/// Releases checked expressions; any `Typed` they last own is drained iteratively.
#[doc(hidden)]
pub fn drain_expressions(expressions: &mut Vec<DeclaredExpression>) {
    let mut work = Teardown::default();
    for expression in expressions.drain(..) {
        work.expression(expression);
    }
    work.finish();
}
/// Releases shared checked results; any `Typed` they last own is drained
/// iteratively.
#[doc(hidden)]
pub fn drain_typed(typed: impl IntoIterator<Item = alloc::rc::Rc<Typed>>) {
    let mut work = Teardown::default();
    work.0.extend(typed.into_iter().map(OwnedMetadata::Typed));
    work.finish();
}
/// Releases shared source contracts; any contract they last own is drained
/// iteratively.
pub(super) fn drain_contracts(
    contracts: impl IntoIterator<Item = alloc::rc::Rc<SourceContract>>,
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
    fn usage(&mut self, mut usage: ContractUse) {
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
    fn contract(&mut self, contract: &mut SourceContract) {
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
    fn typed(&mut self, typed: &mut Typed) {
        self.host_uses(&mut typed.host_uses);
        Self::member_contracts(&mut typed.member_contracts);
        self.derived_defaults(&mut typed.derived_defaults);
        Self::conversions(&mut typed.conversions);
        Self::pattern_equals(&mut typed.pattern_equals);
        Self::type_arguments(typed);
        self.tests(&mut typed.tests);
        self.dispatch(&mut typed.dispatch);
        self.accesses(&mut typed.accesses);
        self.roots(&mut typed.roots);
        Self::schemes(typed);
        self.shapes(&mut typed.shapes);
        Self::inferred_types(typed);
        self.declared_expressions(typed);
        self.constructors(&mut typed.constructors);
        Self::selections(&mut typed.selected);
        Self::casts(&mut typed.casts);
        self.bounds(&mut typed.bound);
        Self::obligations(&mut typed.unsolved);
        self.checks(&mut typed.checks);
        Self::frozen(&mut typed.frozen);
        self.known_values(typed);
        self.supplies(&mut typed.supplied);
        Self::documentation(&mut typed.documentation);
    }
    /// Release the host contracts used by this module.
    fn host_uses(&mut self, host_uses: &mut BTreeMap<UseSite, ContractUse>) {
        for usage in core::mem::take(host_uses).into_values() {
            self.usage(usage);
        }
    }
    /// Drain the selected implementation and types of each member contract.
    fn member_contracts(
        member_contracts: &mut BTreeMap<MemberContractUse, MemberContract>,
    ) {
        for contract in member_contracts.values_mut() {
            Self::selected(&mut contract.selected);
            Self::types(&mut contract.meanings);
            SourceTypes::drain(&mut contract.receiver);
            SourceTypes::drain(&mut contract.callable);
        }
    }
    /// Queue derived defaults for iterative cleanup.
    fn derived_defaults(
        &mut self,
        derived_defaults: &mut BTreeMap<(usize, usize), DefaultValue>,
    ) {
        for default in core::mem::take(derived_defaults).into_values() {
            self.0.push(OwnedMetadata::Default(default));
        }
    }
    /// Drain all types involved in each conversion.
    fn conversions(conversions: &mut BTreeMap<(usize, usize), Conversion>) {
        for conversion in conversions.values_mut() {
            SourceTypes::drain(&mut conversion.result);
            SourceTypes::drain(&mut conversion.from);
            SourceTypes::drain(&mut conversion.to);
            SourceTypes::drain(&mut conversion.parameter);
        }
    }
    /// Drain equality comparisons for literal patterns.
    fn pattern_equals(pattern_equals: &mut BTreeMap<usize, Comparison>) {
        for comparison in pattern_equals.values_mut() {
            Self::comparison(comparison);
        }
    }
    /// Drain generic body parameters and instantiated meaning arguments.
    fn type_arguments(typed: &mut Typed) {
        for types in typed
            .body_parameters
            .values_mut()
            .chain(typed.meaning_arguments.values_mut())
        {
            Self::types(types);
        }
    }
    /// Release the owner and checked expression of each limit test.
    fn tests(&mut self, tests: &mut [Test]) {
        for test in tests {
            SourceTypes::drain(&mut test.owner);
            if let Some(expression) = test.expression.take() {
                self.expression(expression);
            }
        }
    }
    /// Release the contracts, defaults and types held by dispatch rows.
    fn dispatch(&mut self, dispatches: &mut [Dispatch]) {
        for row in dispatches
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
    }
    /// Drain each step of a member access chain.
    fn accesses(
        &mut self,
        accesses: &mut BTreeMap<(usize, usize), Vec<Access>>,
    ) {
        for access in accesses.values_mut().flatten() {
            SourceTypes::drain(&mut access.head);
            SourceTypes::drain(&mut access.callee);
            SourceTypes::drain(&mut access.result);
            Self::selected(&mut access.selected);
            Self::types(&mut access.meanings);
            if let Some(bound) = &mut access.bound {
                self.bound(bound);
            }
        }
    }
    /// Drain the selections, meanings and bindings at member chain roots.
    fn roots(&mut self, roots: &mut BTreeMap<(usize, usize), Root>) {
        for root in roots.values_mut() {
            Self::selected(&mut root.selected);
            Self::types(&mut root.meanings);
            if let Some(bound) = &mut root.bound {
                self.bound(bound);
            }
        }
    }
    /// Drain schemes from declarations and expression bindings.
    fn schemes(typed: &mut Typed) {
        for scheme in typed
            .schemes
            .values_mut()
            .chain(typed.bindings.iter_mut().flatten())
        {
            Self::scheme(scheme);
        }
    }
    /// Release each generic declaration layout and its field defaults.
    fn shapes(&mut self, shapes: &mut [Shape]) {
        for shape in shapes {
            self.shape(shape);
        }
    }
    /// Drain inferred types through the implicit main expression.
    fn inferred_types(typed: &mut Typed) {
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
    }
    /// Release default instances and checked declarations.
    fn declared_expressions(&mut self, typed: &mut Typed) {
        for expression in core::mem::take(&mut typed.default_instances)
            .into_values()
            .chain(typed.declared.drain(..))
        {
            self.expression(expression);
        }
    }
    /// Detach each checked constructor from its typed tree.
    fn constructors(&mut self, constructors: &mut Vec<DeclaredConstructor>) {
        for mut constructor in constructors.drain(..) {
            self.link(&mut constructor.typed);
        }
    }
    /// Drain types retained by selected implementations.
    fn selections(selections: &mut BTreeMap<(usize, usize), Selected>) {
        for selected in selections.values_mut() {
            Self::selected(selected);
        }
    }
    /// Drain both sides of each cast and its optional comparison.
    fn casts(casts: &mut [Option<Box<Cast>>]) {
        for cast in casts.iter_mut().flatten() {
            SourceTypes::drain(&mut cast.from);
            SourceTypes::drain(&mut cast.to);
            if let Some(comparison) = &mut cast.operation {
                Self::comparison(comparison);
            }
        }
    }
    /// Release types and defaults held by call bindings.
    fn bounds(&mut self, bounds: &mut BTreeMap<(usize, usize), Bound>) {
        for bound in bounds.values_mut() {
            self.bound(bound);
        }
    }
    /// Drain check targets and queue their known values.
    fn checks(&mut self, checks: &mut [Check]) {
        for check in checks {
            if let Some(mut target) = check.target.take() {
                SourceTypes::drain(&mut target);
            }
            self.0
                .push(OwnedMetadata::Known(core::mem::take(&mut check.known)));
        }
    }
    /// Drain the owners and schemes of frozen locals.
    fn frozen(frozen: &mut [((usize, usize), Local)]) {
        for (_, local) in frozen {
            if let Some(mut owner) = local.owner.take() {
                SourceTypes::drain(&mut owner);
            }
            Self::scheme(&mut local.scheme);
        }
    }
    /// Queue known values from expressions and facts.
    fn known_values(&mut self, typed: &mut Typed) {
        for known in typed
            .known
            .drain(..)
            .chain(typed.facts.drain(..).map(|(_, known)| known))
        {
            self.0.push(OwnedMetadata::Known(known));
        }
    }
    /// Drain supplied types and queue known defaults.
    fn supplies(
        &mut self,
        supplied: &mut BTreeMap<(usize, usize), Vec<(String, SpotSupply)>>,
    ) {
        for (_, supply) in supplied.values_mut().flatten() {
            match supply {
                SpotSupply::Typed(ty, _) => SourceTypes::drain(ty),
                SpotSupply::Default(known) => {
                    self.0.push(OwnedMetadata::Known(core::mem::take(known)));
                }
                _ => (),
            }
        }
    }
    /// Release inference errors kept in documentation links.
    fn documentation(documentation: &mut [DocumentationLink]) {
        for issue in documentation
            .iter_mut()
            .flat_map(|link| link.issues.drain(..))
        {
            if let DocumentationIssue::Inference(error) = issue {
                Self::error(error.reason);
            }
        }
    }
    fn error(mut reason: diagnostic::Reason) {
        loop {
            match reason {
                diagnostic::Reason::Default {
                    cause: Some(cause), ..
                } => reason = *cause,
                diagnostic::Reason::Mismatch {
                    expected, actual, ..
                } => {
                    drop(crate::types::SourceTypes(alloc::vec![
                        expected, actual
                    ]));
                    break;
                }
                diagnostic::Reason::OutcomeText { family: ty }
                | diagnostic::Reason::NoField { ty, .. }
                | diagnostic::Reason::TooManyTypeArguments { ty }
                | diagnostic::Reason::ClaimBlock { claim: ty, .. }
                | diagnostic::Reason::MissingMember { ty, .. }
                | diagnostic::Reason::NotExact { ty }
                | diagnostic::Reason::NoBracketForm { ty }
                | diagnostic::Reason::MissingPayload { ty, .. } => {
                    drop(crate::types::SourceTypes(alloc::vec![ty]));
                    break;
                }
                diagnostic::Reason::MissingClaim { ty, claim } => {
                    drop(crate::types::SourceTypes(alloc::vec![ty, claim]));
                    break;
                }
                diagnostic::Reason::FamilyClash { left, right } => {
                    drop(crate::types::SourceTypes(alloc::vec![left, right]));
                    break;
                }
                diagnostic::Reason::Conversion {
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
