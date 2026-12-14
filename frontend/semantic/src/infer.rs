//! Inference over a resolved module.
//!
//! The judgments of [types.md] with recorded spot binding from
//! [evaluation.md] §Parameter binding. It unifies meanings and records
//! the closed cast table at known places; it
//! evaluates no default and calls no host. Bindings generalize at their
//! boundary; an arm binding and the members of one impl are typed as a
//! group, monomorphic inside.
//!
//! [types.md]: https://github.com/ds1sqe/fipe/blob/develop/Documentation/spec/03-types.md
//! [evaluation.md]: https://github.com/ds1sqe/fipe/blob/develop/Documentation/spec/08-evaluation.md
mod arms;
mod bind;
mod casts;
#[doc(hidden)]
pub mod catalog;
mod claims;
mod containers;
mod contracts;
mod conversions;
mod declare;
mod dispatch;
mod documentation;
mod dot;
mod expr;
#[doc(hidden)]
pub mod files;
mod finish;
mod freeze;
mod groups;
mod hidden;
mod index;
#[doc(hidden)]
pub mod interface;
mod lexical;
mod lower;
mod outcome;
mod phantoms;
mod record;
mod spots;
mod state;
mod test;
mod trial;
pub use crate::typed::diagnostic::{Error, Reason};
pub use documentation::infer_declared_documentation;
#[doc(hidden)]
pub use spots::SourceNodes;
pub use state::State;

use crate::{
    ast::{Arm, Entry, ExprId, ExprKind, ImplMember, ItemKind, Module, Name},
    decl::Declarations,
    frame::Frame,
    limits::meanings::meaning,
    resolve::{Origin, Resolved, Target},
    token::Span,
    typed::files::FileCache,
    typed::{
        binding::{Head, Local},
        contract::SourceContract,
        Typed,
    },
    types::{Lit, Mismatch, Obligation, Scheme, Subst, Type, Var},
};
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec, vec::Vec};
use lexical::{
    same_owner, DefaultOwner, LexicalContext, LexicalFacts, LexicalOwner,
};

/// Type one resolved module. `files` are the file modules its `use`
/// lines may name, as given to [`resolve`](crate::resolve::resolve).
///
/// # Errors
/// Every located type error; the walk continues past each one.
pub fn infer(
    module: &Module,
    resolved: &Resolved,
    declarations: &Declarations,
    files: &[(String, Module)],
) -> Result<Typed, Vec<Error>> {
    let (typed, errors) = infer_partial(module, resolved, declarations, files);
    if errors.is_empty() {
        Ok(typed)
    } else {
        Err(errors)
    }
}

/// [`infer`] keeping what it learned beside its errors: a binding that
/// typed has its scheme even when another line failed.
#[must_use]
pub fn infer_partial(
    module: &Module,
    resolved: &Resolved,
    declarations: &Declarations,
    files: &[(String, Module)],
) -> (Typed, Vec<Error>) {
    run(
        module,
        resolved,
        declarations,
        files,
        None,
        (&[], &FileCache::default()),
        usize::MAX,
    )
}

/// Inference with the file modules already being typed, which a cycle
/// of `use` lines must not enter again; lines from byte `query` on are
/// queried.
#[doc(hidden)]
pub fn run(
    module: &Module,
    resolved: &Resolved,
    declarations: &Declarations,
    files: &[(String, Module)],
    frame: Option<&Frame>,
    (visiting, cache): (&[String], &FileCache),
    query: usize,
) -> (Typed, Vec<Error>) {
    let mut infer = Infer::new(
        module,
        resolved,
        declarations,
        files,
        frame,
        visiting,
        cache,
    );
    for error in crate::decl::spots::check(module) {
        if let crate::decl::Reason::Spots { problem } = error.reason {
            infer.error(error.span, Reason::Spots { problem });
        }
    }
    infer.declare();
    let mut impls = 0;
    for entry in &module.entries {
        match entry {
            Entry::Line(id) => {
                if module.expressions[id.0].span.start >= query {
                    infer.query_line(*id);
                } else {
                    infer.line(*id);
                }
            }
            // An impl is order-free: typed here unless a use typed it
            // first (`groups.rs`).
            Entry::Item(item) if matches!(item.kind, ItemKind::Impl { .. }) => {
                if infer.groups[impls]
                    .members
                    .iter()
                    .any(|m| matches!(infer.state.status[*m], Status::Pending))
                {
                    infer.type_group(impls);
                }
                impls += 1;
            }
            Entry::Item(item) => {
                if let ItemKind::Type { name, members, .. } = &item.kind {
                    // A test reads the bindings above its type, so it is
                    // typed after them, at the type's own entry.
                    infer.check_tests(item);
                    infer.field_defaults(name, members.as_deref());
                }
            }
        }
        // A depth refusal ends this unit: later bindings can otherwise
        // rebuild the refused chain repeatedly during error recovery.
        if infer
            .state
            .errors
            .iter()
            .any(|error| matches!(error.reason, Reason::TypeDepth))
        {
            break;
        }
    }
    infer.check_claim_blocks();
    infer.finish()
}

impl Infer<'_> {
    fn private_owner(&self, origin: &Origin) -> bool {
        matches!(origin, Origin::File(stem)
            if self.resolved.context_owner.as_deref() == Some(stem))
    }
}

/// An obligation, where it arose, and the literal that raised it.
#[derive(Clone)]
struct Owed {
    contract_reads: Vec<crate::typed::MemberContractRead>,
    contract_use: Option<crate::typed::MemberContractUse>,
    contract_ordinal: Option<usize>,
    lexical_owner: LexicalOwner,
    obligation: Obligation,
    span: Span,
    literal: Option<Lit>,
    literal_argument: bool,
    /// The prelude word whose declaration owes this obligation.
    prelude_word: Option<String>,
    /// A member obligation already solved, left in place so that marks
    /// into the list stay valid.
    solved: bool,
    assumed: bool,
}

impl Owed {
    const fn new(obligation: Obligation, span: Span) -> Self {
        Self {
            contract_reads: Vec::new(),
            contract_use: None,
            contract_ordinal: None,
            lexical_owner: None,
            obligation,
            span,
            literal: None,
            literal_argument: false,
            prelude_word: None,
            solved: false,
            assumed: false,
        }
    }
}

#[derive(Clone)]
enum Status {
    Pending,
    Typing,
    Done(alloc::boxed::Box<Generalized>),
}

#[derive(Clone)]
struct Use {
    lexical_owner: LexicalOwner,
    owner: Option<Type>,
    /// This use's monomorphic check ran; errors still invalidate completion.
    checked: bool,
    item: usize,
    ty: Type,
    span: Span,
}

/// One per-invocation default decision snapshot, private until source completion.
#[derive(Clone)]
struct PendingDefault {
    context: Rc<LexicalContext>,
    earlier: Vec<Slot>,
    instance: crate::typed::DeclaredExpression,
    uses: Vec<(usize, Use)>,
    invocation: core::ops::Range<usize>,
    roots: BTreeMap<(usize, usize), SavedRoot>,
}

/// A root snapshot and the exact paired callee it came from.
#[derive(Clone)]
struct SavedRoot {
    root: crate::typed::Root,
    callee: Type,
    owner: Option<Type>,
}

/// A member scheme and its owner share one set of quantified variables.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Generalized {
    scheme: Scheme,
    owner: Option<Type>,
}

/// A value of this module known before its line: an impl member, or
/// a written constructor.
#[derive(Clone)]
struct Item {
    key: Key,
    ty: Type,
    heads: Option<Vec<Head>>,
    /// Its impl's group, and the value it is checked with; a member's
    /// second key has none.
    group: usize,
    body: Option<Body>,
    /// Typed against a written signature, whose names are rigid.
    annotated: bool,
    /// The name, and whether it is `pub`.
    site: Span,
    public: bool,
}

/// What an impl item's type is checked against.
#[derive(Clone)]
enum Body {
    Value(ExprId),
    Arms(Vec<Arm>),
}

/// The items of one impl, typed together, and its `Self`.
#[derive(Clone)]
struct Group {
    members: Vec<usize>,
    self_type: Option<Type>,
    /// The sites of the file-level bindings its members name.
    names: Vec<Span>,
}

impl Item {
    const fn new(
        key: Key,
        ty: Type,
        heads: Option<Vec<Head>>,
        site: Span,
    ) -> Self {
        Self {
            key,
            ty,
            heads,
            group: 0,
            body: None,
            annotated: false,
            site,
            public: false,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Key {
    Binding(String),
    /// A member of a type's namespace: (type, member).
    Member(String, String),
    Constructor(String),
}

/// One spot of a callee.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct Slot {
    place_kind: crate::typed::Place,
    name: Option<String>,
    pub ty: Type,
    default: bool,
    /// A declared default and the spot's name, in the callee's home.
    value: Option<ExprId>,
    site: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ContractBindingUse {
    origin: Origin,
    site: Span,
    at: Span,
}

/// A value about to be applied.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct Callee {
    source_contract: Option<Rc<SourceContract>>,
    contract_binding: Option<ContractBindingUse>,
    owner: Option<Type>,
    pub selected: Option<crate::typed::Selected>,
    meanings: Vec<Type>,
    /// The whole type without a spot list; the result with one.
    pub ty: Type,
    pub spots: Option<Vec<Slot>>,
    /// The slot a dot fills with its head.
    pub self_slot: Option<usize>,
    /// A slot filled before application, by a dot.
    supplied: Option<(usize, Type, Span)>,
    /// Declared type parameters in order, for `name<τ…>`.
    pub parameters: Vec<Type>,
    /// The declaring module of a callee declared elsewhere.
    home: Option<Origin>,
    conversion: Option<(Type, String)>,
    /// A private field with no default of a record declared elsewhere:
    /// its derived constructor does not exist here.
    sealed: Option<String>,
}

impl Callee {
    const fn plain(ty: Type) -> Self {
        Self {
            source_contract: None,
            contract_binding: None,
            owner: None,
            selected: None,
            meanings: Vec::new(),
            ty,
            spots: None,
            self_slot: None,
            supplied: None,
            parameters: Vec::new(),
            home: None,
            conversion: None,
            sealed: None,
        }
    }

    /// The function type of every spot, then the result.
    #[must_use]
    pub fn whole(&self) -> Type {
        self.spots
            .iter()
            .flatten()
            .rev()
            .fold(self.ty.clone(), |ty, slot| {
                Type::function(slot.ty.clone(), ty)
            })
    }
}

/// A type an expression is checked against, and where it came from.
#[derive(Clone)]
struct Expected {
    place_kind: crate::typed::Place,
    ty: Type,
    span: Span,
    /// At a spot, where a word takes the spot's type.
    spot: bool,
    cast: bool,
}

impl Expected {
    fn at(mut self, place_kind: crate::typed::Place) -> Self {
        self.place_kind = place_kind;
        self.cast = true;
        self
    }

    const fn new(ty: Type, span: Span) -> Self {
        Self {
            place_kind: crate::typed::Place::Result,
            ty,
            span,
            spot: false,
            cast: false,
        }
    }
}

#[doc(hidden)]
pub struct Infer<'a> {
    capture_contracts: bool,
    /// Only the private original-context projector captures Prelude contracts.
    capture_intrinsics: bool,
    source_contracts: BTreeMap<(Origin, Span), Rc<SourceContract>>,
    contract_modules: BTreeMap<Origin, Rc<Module>>,
    module: &'a Module,
    resolved: &'a Resolved,
    declarations: &'a Declarations,
    files: &'a [(String, Module)],
    /// A session's accepted lines.
    frame: Option<&'a Frame>,
    visiting: Vec<String>,
    file_cache: &'a FileCache,
    indexes: Rc<Vec<(&'a Module, index::Index)>>,
    expression_ids: Rc<BTreeMap<Span, usize>>,
    /// Each operator's operands, by the operator's span.
    operators:
        Rc<BTreeMap<Span, (crate::ast::ExprId, Option<crate::ast::ExprId>)>>,
    /// The session's weak variables, `Var(0)` up to this: free in every
    /// line after the one that left them.
    weak: u32,
    pub state: State,
    items: Vec<Item>,
    /// The item groups, one per impl in order.
    groups: Vec<Group>,
    /// `Self` inside an impl body.
    self_type: Option<Type>,
    pub declared_home: Option<Origin>,
    /// This expression's module is a completed File, with names local to it.
    checked_file_scope: Option<String>,
    /// A Prelude, command or Host expression typed for its caller: it
    /// names its own declarations absolutely, so a `This` name is the
    /// caller's, not a declaration of `module`.
    caller_this: bool,
}

impl Infer<'_> {
    /// Classification follows the nominal owner, never its display label.
    fn resource(&self, ty: &Type) -> bool {
        let Type::Named { name, .. } = meaning(ty) else {
            return false;
        };
        self.owner(&name.origin).is_some_and(|module| module.entries.iter().any(|entry| {
            matches!(entry, Entry::Item(crate::ast::Item { kind: ItemKind::Type { resource: true, name: declared, .. }, .. }) if last(declared) == name.name)
        }))
    }

    fn fresh(&mut self) -> Type {
        Type::Var(self.state.subst.fresh())
    }

    fn apply(&self, ty: &Type) -> Type {
        self.state.subst.apply(ty)
    }

    fn error(&mut self, span: Span, reason: Reason) {
        self.state.errors.push(Error { span, reason });
    }

    fn span(&self, id: ExprId) -> Span {
        self.module.expressions[id.0].span
    }

    /// Unify, reporting a failure at `span` against `other`.
    fn unify(
        &mut self,
        expected: &Type,
        actual: &Type,
        span: Span,
        other: Span,
    ) {
        if let Err(mismatch) = self.state.subst.unify(expected, actual) {
            let reason = match *mismatch {
                Mismatch::Different { .. } => Reason::Mismatch {
                    expected: self.apply(expected),
                    actual: self.apply(actual),
                    other,
                },
                Mismatch::Occurs { .. } => Reason::Occurs,
                Mismatch::DepthLimit => Reason::TypeDepth,
            };
            self.error(span, reason);
        }
    }

    /// Unify where a later check reports the failure.
    fn hint(&mut self, expected: &Type, actual: &Type) {
        let _ = self.state.subst.unify(expected, actual);
    }

    fn require_member(&mut self, head: Type, name: &str, ty: Type, span: Span) {
        let obligation = Obligation::Member {
            head,
            name: String::from(name),
            ty,
            dot: span,
        };
        self.push_owed(Owed::new(obligation, span));
    }

    fn item_index(&self, key: &Key) -> Option<usize> {
        self.items.iter().position(|item| item.key == *key)
    }

    fn local(&mut self, site: Span, span: Span) -> Callee {
        let key = (site.start, site.end);
        let local =
            self.state.locals.get(&key).or_else(|| {
                self.frame.and_then(|frame| frame.locals.get(&key))
            });
        match local.cloned() {
            Some(mut local) => {
                if !self.state.locals.contains_key(&key) {
                    for obligation in &mut local.scheme.obligations {
                        let (Obligation::Member { dot, .. }
                        | Obligation::Claim { dot, .. }) = obligation;
                        *dot = span;
                    }
                    for (_, _, dot) in &mut local.scheme.literals {
                        *dot = span;
                    }
                }
                let contract_mark = self.state.obligations.len();
                let (ty, meanings, owner) = self.instantiate_member(
                    &local.scheme,
                    local.owner.as_ref(),
                    span,
                );
                let mut callee = self.with_heads(ty, local.heads.as_deref());
                callee.meanings = meanings;
                callee.owner = owner;
                if !self.state.locals.contains_key(&key) {
                    callee.home = self
                        .frame
                        .and_then(|frame| {
                            frame.lines().iter().position(|line| {
                                line.typed
                                    .frozen
                                    .iter()
                                    .any(|(at, _)| *at == key)
                            })
                        })
                        .map(Origin::Line);
                }
                callee.selected = Some(crate::typed::Selected::Value {
                    origin: callee.home.clone().unwrap_or(Origin::This),
                    site,
                });
                let binding = ContractBindingUse {
                    origin: callee.home.clone().unwrap_or(Origin::This),
                    site,
                    at: span,
                };
                self.attach_contract_binding(contract_mark, &binding);
                callee.contract_binding = Some(binding);
                if self.state.locals.contains_key(&key) {
                    self.local_contract_view(site, &mut callee);
                }
                callee
            }
            None => Callee::plain(self.fresh()),
        }
    }

    fn bind_local(&mut self, name: &Name, ty: Type) {
        let local = Local {
            owner: None,
            scheme: Scheme::mono(ty),
            heads: None,
        };

        self.state
            .locals
            .insert((name.span.start, name.span.end), local);
    }

    /// A type skeleton for an arm list: one fresh type per head
    /// position, then the result.
    fn skeleton(&mut self, arms: &[Arm]) -> Type {
        let count = arms.first().map_or(0, |arm| arm.patterns.len());
        let mut ty = self.fresh();
        for _ in 0..count {
            ty = Type::function(self.fresh(), ty);
        }
        ty
    }

    /// The impl members of this module, known before their lines: one
    /// group per impl, in order.
    pub fn declare(&mut self) {
        let module = self.module;
        for entry in &module.entries {
            if let Entry::Item(item) = entry {
                if let ItemKind::Impl {
                    target,
                    claim,
                    members,
                } = &item.kind
                {
                    self.declare_impl(*target, *claim, members);
                    let names = self.outside_names(item.span);
                    if let Some(group) = self.groups.last_mut() {
                        group.names = names;
                    }
                }
            }
        }
    }

    pub fn declare_source_bindings(&mut self) {
        for entry in &self.module.entries {
            let Entry::Line(id) = entry else { continue };
            let ExprKind::Bind {
                pattern,
                annotation,
                value,
                ..
            } = &self.module.expressions[id.0].kind
            else {
                continue;
            };
            let crate::ast::PatternKind::Name(name) =
                &self.module.patterns[pattern.0].kind
            else {
                continue;
            };
            let arms = match &self.module.expressions[value.0].kind {
                ExprKind::Arms(arms) => Some(arms.as_slice()),
                _ => None,
            };
            let ty = match (annotation, arms) {
                (Some(annotation), _) => self.lower_here(*annotation),
                (None, Some(arms)) => self.skeleton(arms),
                (None, None) => self.fresh(),
            };
            let mut item = Item::new(
                Key::Binding(last(name)),
                ty,
                arms.map(|a| self.heads(a)),
                name.span,
            );
            item.body = Some(Body::Value(*value));
            item.annotated = annotation.is_some();
            let group = self.groups.len();
            let first = self.items.len();
            self.push_item(item, group);
            self.groups.push(Group {
                members: vec![first],
                self_type: None,
                names: Vec::new(),
            });
        }
    }

    /// The sites of the bindings named inside `span` but bound outside.
    fn outside_names(&self, span: Span) -> Vec<Span> {
        let inside = |s: Span| span.start <= s.start && s.end <= span.end;
        let mut names = Vec::new();
        for (id, target) in self.resolved.expressions() {
            let mut target = target;
            while let Target::Members { head, .. } = target {
                target = head;
            }
            if let Target::Local { site } = target {
                if inside(self.span(id)) && !inside(*site) {
                    names.push(*site);
                }
            }
        }
        names
    }

    fn declare_impl(
        &mut self,
        target: crate::ast::TypeId,
        claim: Option<crate::ast::TypeId>,
        members: &[ImplMember],
    ) {
        let module = self.module;
        let group = self.groups.len();
        let ty = lower::named(module, target).unwrap_or_default();
        let self_type = self.lower_here(target);
        self.self_type = Some(self_type.clone());
        let class = claim.map(|id| self.lower_here(id));
        let required = class
            .as_ref()
            .map(|class| {
                self.member_limits(
                    class,
                    &self_type,
                    module.types[target.0].span,
                    &mut Vec::new(),
                )
            })
            .unwrap_or_default();
        let first = self.items.len();
        let mut constructor = Vec::new();
        for member in members {
            match member {
                // A program member with no value, which resolve reports.
                ImplMember::Named { value: None, .. } => {}
                ImplMember::Named {
                    public,
                    name,
                    annotation,
                    value: Some(value),
                    ..
                } => {
                    let arms = match &module.expressions[value.0].kind {
                        ExprKind::Arms(arms) => Some(arms.as_slice()),
                        _ => None,
                    };
                    let member_ty = match (annotation, arms) {
                        (Some(annotation), _) => self.lower_here(*annotation),
                        (None, Some(arms)) => self.skeleton(arms),
                        (None, None) => self.fresh(),
                    };
                    let heads = arms.map(|arms| self.heads(arms));
                    if let Some(heads) = &heads {
                        self.self_parameter(&member_ty, heads, name.span);
                    }
                    let key = Key::Member(ty.clone(), last(name));
                    let mut item = Item::new(key, member_ty, heads, name.span);
                    item.public = *public;
                    item.annotated = annotation.is_some();
                    item.body = Some(Body::Value(*value));
                    if let Some(class) = &class {
                        self.constrain_claim_member(
                            class,
                            &self_type,
                            &required,
                            &item,
                            module.types[target.0].span,
                        );
                    }
                    self.push_item(item, group);
                }
                ImplMember::Constructor { arm, .. } => {
                    constructor.push(arm.clone());
                }
            }
        }
        if !constructor.is_empty() {
            let skeleton = self.skeleton(&constructor);
            let heads = Some(self.heads(&constructor));
            let site = item_span(&constructor);
            let mut item =
                Item::new(Key::Constructor(ty), skeleton, heads, site);
            item.body = Some(Body::Arms(constructor));
            self.push_item(item, group);
        }
        self.groups.push(Group {
            members: (first..self.items.len()).collect(),
            self_type: Some(self_type),
            names: Vec::new(),
        });
        self.self_type = None;
    }

    fn push_item(&mut self, mut item: Item, group: usize) {
        item.group = group;
        self.items.push(item);
        self.state.status.push(Status::Pending);
    }

    /// In an impl member the parameter `self` has type `Self`.
    fn self_parameter(&mut self, ty: &Type, heads: &[Head], span: Span) {
        let Some(self_type) = self.self_type.clone() else {
            return;
        };
        let Some((parameters, _)) = self.peel(ty, heads.len()) else {
            return;
        };
        for (head, parameter) in heads.iter().zip(parameters) {
            if head.name.as_deref() == Some("self") {
                self.unify(&parameter, &self_type, span, span);
            }
        }
    }

    fn assume_parameter_claims(&mut self, named: &Type, span: Span) {
        let mut vars = lower::Vars::new(lower::SelfKind::Type(named.clone()));
        self.parameter_claims(named, &mut vars, span);
        for obligation in vars.obligations {
            let mut owed = Owed::new(obligation, span);
            owed.solved = true;
            owed.assumed = true;
            self.push_owed(owed);
        }
    }
}

fn count(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// `ty`'s variables appended to `out` in first-occurrence order, with
/// `seen` holding what `out` holds, so a long list costs no scan.
pub(crate) fn gather(
    ty: &Type,
    seen: &mut alloc::collections::BTreeSet<Var>,
    out: &mut Vec<Var>,
) {
    let mut found = Vec::new();
    ty.variables(&mut found);
    for var in found {
        if seen.insert(var) {
            out.push(var);
        }
    }
}

fn prelude(name: &str) -> Type {
    Type::named(Origin::Prelude, name, Vec::new())
}

fn prelude_of(name: &str, arguments: Vec<Type>) -> Type {
    Type::named(Origin::Prelude, name, arguments)
}

fn is_prelude(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Named { name: n, .. }
        if n.origin == Origin::Prelude && n.name == name)
}

#[doc(hidden)]
#[must_use]
pub fn last(name: &Name) -> String {
    name.segments.last().cloned().unwrap_or_default()
}

fn item_span(arms: &[Arm]) -> Span {
    arms.first().map_or_else(Span::default, |arm| arm.span)
}

impl<'a> Infer<'a> {
    pub fn new(
        module: &'a Module,
        resolved: &'a Resolved,
        declarations: &'a Declarations,
        files: &'a [(String, Module)],
        frame: Option<&'a Frame>,
        visiting: &[String],
        cache: &'a FileCache,
    ) -> Self {
        let indexes = core::iter::once(module)
            .chain(core::iter::once(&declarations.prelude.module))
            .chain(declarations.commands.iter().map(|n| &n.module))
            .chain(declarations.modules.iter().map(|n| &n.module))
            .chain(files.iter().map(|(_, m)| m))
            .map(|m| (m, index::index(m)))
            .collect();
        Self::new_indexed(
            module,
            resolved,
            declarations,
            files,
            frame,
            visiting,
            cache,
            Rc::new(indexes),
            Rc::new(expression_ids(module)),
            Rc::new(operators(module)),
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "fresh state over immutable lookup tables from the same query"
    )]
    fn new_indexed(
        module: &'a Module,
        resolved: &'a Resolved,
        declarations: &'a Declarations,
        files: &'a [(String, Module)],
        frame: Option<&'a Frame>,
        visiting: &[String],
        cache: &'a FileCache,
        indexes: Rc<Vec<(&'a Module, index::Index)>>,
        expression_ids: Rc<BTreeMap<Span, usize>>,
        operators: Rc<BTreeMap<Span, (ExprId, Option<ExprId>)>>,
    ) -> Self {
        let subst = frame.map_or_else(Subst::default, |f| f.weak.clone());
        Self {
            module,
            resolved,
            declarations,
            files,
            frame,
            visiting: visiting.to_vec(),
            file_cache: cache,
            capture_contracts: true,
            capture_intrinsics: false,
            source_contracts: BTreeMap::new(),
            contract_modules: BTreeMap::new(),
            indexes,
            expression_ids,
            operators,
            weak: subst.count(),
            state: State::new(subst, module.expressions.len()),
            items: Vec::new(),
            groups: Vec::new(),
            self_type: None,
            declared_home: None,
            checked_file_scope: None,
            caller_this: false,
        }
    }
}

/// Each binary or `!` operator's operands, by the operator's span.
fn operators(
    module: &Module,
) -> BTreeMap<Span, (crate::ast::ExprId, Option<crate::ast::ExprId>)> {
    let mut operators = BTreeMap::new();
    for expr in &module.expressions {
        let (operator, operands) = match expr.kind {
            crate::ast::ExprKind::Binary {
                operator,
                left,
                right,
                ..
            } => (operator, (left, Some(right))),
            crate::ast::ExprKind::Not { operator, value } => {
                (operator, (value, None))
            }
            _ => continue,
        };
        operators.entry(operator).or_insert(operands);
    }
    operators
}

fn expression_ids(module: &Module) -> BTreeMap<Span, usize> {
    let mut ids = BTreeMap::new();
    for (i, expression) in module.expressions.iter().enumerate() {
        ids.entry(expression.span).or_insert(i);
    }
    ids
}

impl<'a> Infer<'a> {
    pub(crate) const fn limit_inputs(&self) -> crate::limits::Inputs<'a> {
        crate::limits::Inputs {
            module: self.module,
            resolved: self.resolved,
            declarations: self.declarations,
            files: self.files,
            cache: self.file_cache,
            frame: self.frame,
        }
    }
}
