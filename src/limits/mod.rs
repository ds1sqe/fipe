//! Static facts and entry checks over the typed tree; never unification.
#[path = "../coverage.rs"]
mod coverage;
mod defaults;
mod entry;
mod entry_inputs;
mod holding;
pub mod known;
mod narrow;
mod operations;
mod phase;
mod places;
mod plan;
mod seed;
mod values;
pub use holding::Holding;
pub use plan::{Check, CheckRole, Frequency, Phase, Place, Reason};

use crate::{
    ast::{
        BinaryOp, Entry, ExprId, ExprKind, ItemKind, Limit, Literal, Module,
        PatternKind, PipeOp, TypeId, TypeKind,
    },
    decl::Declarations,
    frame::Frame,
    infer::{Error, Reason as TypeReason},
    resolve::{Origin, Resolved, Target},
    token::Span,
    typed::Typed,
    types::{Type, TypeName},
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    rc::Rc,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use known::{End, Integer, Known, Range};

type Site = (usize, usize);

/// Where a condition, guard or `&&` left side narrows: the bodies after
/// it, or by its negation the else branch and later arms (07-checks
/// §What is known 4).
#[derive(Clone, Debug)]
enum Narrows {
    Body {
        span: Span,
        holds: bool,
    },
    /// The later arms of an arm list, by a guard's negation at the same
    /// parameter position.
    Later {
        arms: ExprId,
        index: usize,
    },
    /// The arms a bare name is piped into, by their literal patterns.
    Piped {
        arms: ExprId,
    },
}

/// A local, or its `len` when `len` holds, narrowed to a range,
/// for the reads inside `span`.
#[derive(Clone, Debug)]
struct Narrowed {
    span: Span,
    site: Site,
    len: bool,
    range: Range,
}

/// What every static pass reads: the unit, its names, the declarations
/// and files it may reach, and the session frame.
pub(crate) struct Inputs<'a> {
    pub module: &'a Module,
    pub resolved: &'a Resolved,
    pub declarations: &'a Declarations,
    pub files: &'a [(String, Module)],
    pub cache: &'a crate::infer::files::FileCache,
    pub frame: Option<&'a Frame>,
}

/// A module's bindings, found once: by the site of a binding's pattern
/// (the first such binding), and by a top-level line's name (the last).
#[derive(Clone, Debug, Default)]
pub(crate) struct Bindings {
    sites: BTreeMap<Site, ExprId>,
    names: BTreeMap<String, ExprId>,
    /// Whether the module writes an `impl`.
    pub(crate) impls: bool,
    /// Whether the module declares a type.
    pub(crate) types: bool,
}

impl Bindings {
    pub(crate) fn of(module: &Module) -> Self {
        let mut bindings = Self::default();
        for expression in &module.expressions {
            if let ExprKind::Bind { pattern, value, .. } = expression.kind {
                let span = module.patterns[pattern.0].span;
                bindings
                    .sites
                    .entry((span.start, span.end))
                    .or_insert(value);
            }
        }
        bindings.impls = module.entries.iter().any(|entry| {
            matches!(entry, Entry::Item(item) if matches!(item.kind, ItemKind::Impl { .. }))
        });
        bindings.types = module.entries.iter().any(|entry| {
            matches!(entry, Entry::Item(item) if matches!(item.kind, ItemKind::Type { .. }))
        });
        for entry in &module.entries {
            let Entry::Line(id) = entry else { continue };
            let ExprKind::Bind { pattern, value, .. } =
                module.expressions[id.0].kind
            else {
                continue;
            };
            if let PatternKind::Name(name) = &module.patterns[pattern.0].kind {
                if let Some(last) = name.segments.last() {
                    bindings.names.insert(last.clone(), value);
                }
            }
        }
        bindings
    }

    /// The value bound by the pattern at `site`.
    pub(crate) fn site(&self, site: Span) -> Option<ExprId> {
        self.sites.get(&(site.start, site.end)).copied()
    }

    /// The value of the module's last top-level binding of `name`.
    pub(crate) fn name(&self, name: &str) -> Option<ExprId> {
        self.names.get(name).copied()
    }
}

pub(crate) type EntryInput = (ExprId, Type, Span, Place, bool, Option<Span>);

fn annotated_bindings(module: &Module) -> BTreeMap<usize, bool> {
    // A binding without an annotation takes its value as it is.
    module
        .expressions
        .iter()
        .filter_map(|e| match e.kind {
            ExprKind::Bind {
                value, annotation, ..
            } => Some((value.0, annotation.is_some())),
            _ => None,
        })
        .collect()
}

pub(crate) fn check(
    inputs: &Inputs<'_>,
    entries: &[EntryInput],
    instance: Option<ExprId>,
    typed: &mut Typed,
) -> Vec<Error> {
    let module = inputs.module;
    let mut pass = Pass::new(inputs, typed, Place::Result);
    pass.instance = instance;
    pass.typed.known = vec![Known::default(); module.expressions.len()];
    let conditions = conditions(module);
    pass.seed_places();
    pass.check_purity();
    let mut entry_types = vec![None; module.expressions.len()];
    for (id, ty, ..) in entries {
        entry_types[id.0].get_or_insert(ty);
    }
    for (index, entry_type) in entry_types.iter().enumerate() {
        let id = ExprId(index);
        if pass.typed.expr(id).is_none() {
            continue;
        }
        let mut known = pass.fact(id);
        pass.construction_entry(id, &mut known);
        pass.settle_default_divisors(id);
        pass.settle_default_sites(id);
        pass.expression_holding(id, *entry_type);
        pass.typed.known[index] = known.clone();
        pass.binding_facts(id);
        for narrows in conditions.get(&id.0).into_iter().flatten() {
            pass.narrow(id, narrows);
        }
    }
    pass.timing_places();
    pass.holdings();
    pass.demands();
    pass.finish_checks();
    pass.entries(entries);
    pass.keep_facts();
    pass.coverage();
    pass.typed.facts = pass
        .locals
        .into_iter()
        .filter(|(site, _)| site.0 >= module.span.start)
        .collect();
    pass.errors
}

/// Ask the same static entry pass whether a type default is proved.
pub(crate) fn default_proved(
    inputs: &Inputs<'_>,
    ty: &Type,
    known: &Known,
) -> bool {
    let mut typed = Typed::default();
    let pass = Pass::new(inputs, &mut typed, Place::Result);
    pass.evaluate_type(ty, known, 0).boolean == Some(true)
}

/// Whether a function known by its declared type `actual` enters a
/// place of type `expected` (07-checks §What is known 8).
pub(crate) fn function_proved(
    inputs: &Inputs<'_>,
    expected: &Type,
    actual: &Type,
) -> Option<bool> {
    let mut typed = Typed::default();
    let mut pass = Pass::new(inputs, &mut typed, Place::Result);
    let mut known = Known::default();
    pass.place_facts(actual, &mut known);
    pass.function_outcome(
        expected,
        Some(actual),
        &known,
        (&[], 0),
        Span::default(),
    )
}

pub(crate) fn flag_entry(
    inputs: &Inputs<'_>,
    ty: &Type,
    (span, place_kind): (Span, Place),
) -> (Vec<Error>, Vec<Check>) {
    let mut typed = Typed::default();
    let mut pass = Pass::new(inputs, &mut typed, place_kind);
    pass.enter(
        ty,
        &Known {
            boolean: Some(true),
            ..Known::default()
        },
        span,
        pass.frequency(span),
    );
    (pass.errors, core::mem::take(&mut typed.checks))
}

pub(crate) fn default_fact(module: &Module, value: ExprId) -> Known {
    test(module, value, &Known::default())
}

fn declaration_index(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
    frame: Option<&Frame>,
) -> BTreeMap<TypeName, usize> {
    let modules = core::iter::once((module, Origin::This))
        .chain(core::iter::once((
            &declarations.prelude.module,
            Origin::Prelude,
        )))
        .chain(
            declarations
                .commands
                .iter()
                .map(|n| (&n.module, Origin::Commands)),
        )
        .chain(
            declarations
                .modules
                .iter()
                .map(|n| (&n.module, Origin::Host(n.name.clone()))),
        )
        .chain(files.iter().map(|(n, m)| (m, Origin::File(n.clone()))))
        .chain(frame.into_iter().flat_map(|f| {
            f.lines
                .iter()
                .enumerate()
                .filter(|(_, l)| l.bindings.types)
                .map(|(i, l)| (&l.module, Origin::Line(i)))
        }));
    let mut index = BTreeMap::new();
    for (module, origin) in modules {
        for (i, entry) in module.entries.iter().enumerate() {
            if let Entry::Item(item) = entry {
                if let ItemKind::Type { name, .. } = &item.kind {
                    index.insert(
                        TypeName {
                            origin: origin.clone(),
                            name: name
                                .segments
                                .last()
                                .cloned()
                                .unwrap_or_default(),
                        },
                        i,
                    );
                }
            }
        }
    }
    index
}

fn contexts(
    module: &Module,
) -> BTreeMap<usize, (Phase, Frequency, Option<String>)> {
    let mut contexts: BTreeMap<_, _> = module
        .expressions
        .iter()
        .map(|e| e.span.start)
        .chain(module.types.iter().map(|t| t.span.start))
        .map(|start| (start, (Phase::Eval, Frequency::Once, None)))
        .collect();
    for entry in &module.entries {
        let Entry::Item(item) = entry else {
            continue;
        };
        let ItemKind::Impl {
            target, members, ..
        } = &item.kind
        else {
            continue;
        };
        let TypeKind::Named { name: ty, .. } = &module.types[target.0].kind
        else {
            continue;
        };
        for member in members {
            if let crate::ast::ImplMember::Named { name, span, .. } = member {
                let owner = format!(
                    "{}.{}",
                    ty.segments.join("."),
                    name.segments.join(".")
                );
                contexts.entry(name.span.start).or_insert((
                    Phase::Eval,
                    Frequency::PerCall,
                    None,
                ));
                for (_, context) in contexts.range_mut(span.start..span.end) {
                    context.2 = Some(owner.clone());
                }
            }
        }
    }
    for expression in &module.expressions {
        if let ExprKind::Bind { pattern, .. } = expression.kind {
            let owner = match &module.patterns[pattern.0].kind {
                PatternKind::Name(name) => Some(name.segments.join(".")),
                _ => None,
            };
            for (_, context) in
                contexts.range_mut(expression.span.start..expression.span.end)
            {
                context.0 = Phase::Init;
                if context.2.is_none() {
                    context.2.clone_from(&owner);
                }
            }
        }
    }
    for expression in &module.expressions {
        if matches!(expression.kind, ExprKind::Arms(_)) {
            for (_, context) in
                contexts.range_mut(expression.span.start..expression.span.end)
            {
                context.0 = Phase::Eval;
                context.1 = Frequency::PerCall;
            }
        }
    }
    contexts
}

struct Pass<'a> {
    module: &'a Module,
    resolved: &'a Resolved,
    declarations: &'a Declarations,
    files: &'a [(String, Module)],
    cache: &'a crate::infer::files::FileCache,
    frame: Option<&'a Frame>,
    typed: &'a mut Typed,
    locals: BTreeMap<Site, Known>,
    errors: Vec<Error>,
    active: Vec<TypeName>,
    place_kind: Place,
    path: Vec<crate::ir::Projection>,
    entry_phase: Option<Phase>,
    /// Whether the value being entered is ready at compile time, so an
    /// exact fact of it may be evaluated then (07-checks §The plan).
    entry_ready: bool,
    purity: core::cell::RefCell<BTreeMap<Target, bool>>,
    purity_cycles: core::cell::Cell<usize>,
    /// The bindings of each module this pass looked into, by address.
    bindings: core::cell::RefCell<BTreeMap<usize, Rc<Bindings>>>,
    /// Each reachable type declaration's entry, found when first read.
    declarations_by_name: core::cell::OnceCell<BTreeMap<TypeName, usize>>,
    contexts: BTreeMap<usize, (Phase, Frequency, Option<String>)>,
    checks_seen:
        BTreeSet<(Span, Place, Span, Origin, Vec<crate::ir::Projection>)>,
    /// The one declared expression this pass types for a use site, a
    /// default for a call or construction or a limited type's test.
    instance: Option<ExprId>,
    /// The ranges conditions narrowed locals to so far, met by each read
    /// they hold.
    narrowed: Vec<Narrowed>,
    /// What is known at each parameter of a function argument that is a
    /// variable of its callee's scheme, by the argument's index.
    takes: BTreeMap<usize, Vec<Option<Known>>>,
    /// The type of the value entering, as far as it is followed into
    /// its parts.
    value_ty: Option<Type>,
    /// The entering value is of the record place's own type, so its
    /// fields have the place's field types.
    value_is_place: bool,
    /// The open parameters of the function entry being proved.
    opens: Vec<(usize, Type)>,
    /// The arm lists with a signature: an annotated binding's value or
    /// an `impl` member's.
    signed: BTreeSet<usize>,
}
impl<'a> Pass<'a> {
    fn new(
        inputs: &Inputs<'a>,
        typed: &'a mut Typed,
        place_kind: Place,
    ) -> Self {
        Self {
            module: inputs.module,
            resolved: inputs.resolved,
            declarations: inputs.declarations,
            files: inputs.files,
            cache: inputs.cache,
            frame: inputs.frame,
            typed,
            locals: BTreeMap::new(),
            errors: Vec::new(),
            active: Vec::new(),
            place_kind,
            path: Vec::new(),
            entry_phase: None,
            entry_ready: true,
            purity: core::cell::RefCell::new(BTreeMap::new()),
            purity_cycles: core::cell::Cell::new(0),
            bindings: core::cell::RefCell::new(BTreeMap::new()),
            declarations_by_name: core::cell::OnceCell::new(),
            contexts: contexts(inputs.module),
            checks_seen: BTreeSet::new(),
            instance: None,
            narrowed: Vec::new(),
            takes: BTreeMap::new(),
            value_ty: None,
            value_is_place: false,
            opens: Vec::new(),
            signed: signed(inputs.module),
        }
    }
}

/// A `Vec<U8>` place, the bytes of a text.
fn bytes_place(ty: &Type) -> bool {
    let Type::Named { name, arguments } = crate::infer::meaning(ty) else {
        return false;
    };
    let [element] = &arguments[..] else {
        return false;
    };
    let element = match element {
        Type::Limited { name, .. } => &**name,
        other => other,
    };
    name.origin == Origin::Prelude
        && name.name == "Vec"
        && matches!(element, Type::Named { name, .. }
            if name.origin == Origin::Prelude && name.name == "U8")
}

fn integer_type(ty: Option<&Type>) -> bool {
    match ty {
        Some(Type::Limited { meaning, .. }) => integer_type(Some(meaning)),
        Some(Type::Named { name, .. }) => {
            name.origin == Origin::Prelude && name.name == "Integer"
        }
        _ => false,
    }
}
fn exact(n: Integer) -> Known {
    Known {
        range: Some(Range::exact(n)),
        ..Known::default()
    }
}
fn literal_fact(literal: &Literal) -> Known {
    match literal {
        Literal::Int {
            negative,
            magnitude,
            ..
        } => exact(Integer::new(*negative, magnitude.clone())),
        Literal::Str { value, .. } => Known {
            exact: Some(format!("{value:?}")),
            parts: vec![(
                String::from("len"),
                exact(Integer::from(value.len() as u64)),
            )],
            ..Known::default()
        },
        _ => Known::default(),
    }
}
fn test_binary(op: BinaryOp, a: &Known, b: &Known) -> Known {
    if a.failure == Some(known::Failure::Fault)
        || b.failure == Some(known::Failure::Fault)
    {
        return Known {
            failure: Some(known::Failure::Fault),
            ..Known::default()
        };
    }
    if matches!(op, BinaryOp::Divide | BinaryOp::Remainder)
        && b.range.as_ref().is_none_or(Range::contains_zero)
    {
        return Known {
            failure: (b.range == Some(Range::exact(0.into())))
                .then_some(known::Failure::Fault),
            ..Known::default()
        };
    }
    binary(op, a, b)
}
fn binary(op: BinaryOp, a: &Known, b: &Known) -> Known {
    if a.failure == Some(known::Failure::Dependency)
        || b.failure == Some(known::Failure::Dependency)
    {
        return Known {
            failure: Some(known::Failure::Dependency),
            ..Known::default()
        };
    }
    let (a, b) = (
        a.range.clone().unwrap_or_else(Range::unknown),
        b.range.clone().unwrap_or_else(Range::unknown),
    );
    if matches!(
        op,
        BinaryOp::Add
            | BinaryOp::Subtract
            | BinaryOp::Multiply
            | BinaryOp::Divide
            | BinaryOp::Remainder
    ) {
        Known {
            range: Some(a.arithmetic(op, &b)),
            ..Known::default()
        }
    } else {
        Known {
            boolean: a.compare(op, &b),
            ..Known::default()
        }
    }
}
fn bool_op(op: PipeOp, a: &Known, b: &Known) -> Known {
    if a.failure == Some(known::Failure::Fault)
        || (b.failure == Some(known::Failure::Fault)
            && !matches!(
                (op, a.boolean),
                (PipeOp::And, Some(false)) | (PipeOp::Or, Some(true))
            ))
    {
        return Known {
            failure: Some(known::Failure::Fault),
            ..Known::default()
        };
    }
    let boolean = match (op, a.boolean, b.boolean) {
        (PipeOp::And, Some(false), _) | (PipeOp::And, _, Some(false)) => {
            Some(false)
        }
        (PipeOp::Or, Some(true), _) | (PipeOp::Or, _, Some(true)) => Some(true),
        (PipeOp::And | PipeOp::Or, Some(a), Some(b)) => {
            Some(if op == PipeOp::And { a && b } else { a || b })
        }
        _ => None,
    };
    Known {
        boolean,
        ..Known::default()
    }
}
fn test(module: &Module, id: ExprId, value: &Known) -> Known {
    match &module.expressions[id.0].kind {
        ExprKind::Literal(l) => literal_fact(l),
        ExprKind::Name(n)
            if n.segments.first().is_some_and(|s| s == "self") =>
        {
            let mut k = value.clone();
            for part in &n.segments[1..] {
                k = k
                    .parts
                    .iter()
                    .find(|(n, _)| n == part)
                    .map_or_else(Known::default, |(_, k)| k.clone());
            }
            k
        }
        ExprKind::Field { value: v, field } => field
            .segments
            .iter()
            .fold(test(module, *v, value), |known, part| known.part(part)),
        ExprKind::Binary {
            op, left, right, ..
        } => test_binary(
            *op,
            &test(module, *left, value),
            &test(module, *right, value),
        ),
        ExprKind::Pipe {
            op, left, right, ..
        } if matches!(op, PipeOp::And | PipeOp::Or) => bool_op(
            *op,
            &test(module, *left, value),
            &test(module, *right, value),
        ),
        ExprKind::Not { value: v, .. } => {
            let mut result = test(module, *v, value);
            result.boolean = result.boolean.map(|b| !b);
            result
        }
        ExprKind::Group(ids) => ids
            .last()
            .map_or_else(Known::default, |id| test(module, *id, value)),
        // A call, as a test's helper, is unknown here: the body read
        // once at its declared parameters (rule 5) gives a Bool not
        // known but for a constant body, which this reading leaves open.
        _ => Known::default(),
    }
}
/// Evaluate a default's expression with the facts of the spots it may
/// name: an earlier field or parameter by its bare name.
fn spot_test(module: &Module, id: ExprId, spots: &[(String, Known)]) -> Known {
    match &module.expressions[id.0].kind {
        ExprKind::Literal(l) => literal_fact(l),
        ExprKind::Name(n) if n.segments.len() == 1 => spots
            .iter()
            .find(|(name, _)| *name == n.segments[0])
            .map_or_else(Known::default, |(_, k)| k.clone()),
        ExprKind::Field { value, field } => field
            .segments
            .iter()
            .fold(spot_test(module, *value, spots), |known, part| {
                known.part(part)
            }),
        ExprKind::Binary {
            op, left, right, ..
        } => test_binary(
            *op,
            &spot_test(module, *left, spots),
            &spot_test(module, *right, spots),
        ),
        ExprKind::Group(ids) => ids
            .last()
            .map_or_else(Known::default, |id| spot_test(module, *id, spots)),
        _ => Known::default(),
    }
}
impl Pass<'_> {
    fn narrow_test(
        &self,
        module: &Module,
        origin: &Origin,
        id: ExprId,
        known: &mut Known,
    ) {
        if let Some((_, value)) = self.timed_test(module, origin, id) {
            self.narrow_test(module, origin, value, known);
            return;
        }
        if let ExprKind::Pipe {
            op: PipeOp::And,
            left,
            right,
            ..
        } = module.expressions[id.0].kind
        {
            self.narrow_test(module, origin, left, known);
            self.narrow_test(module, origin, right, known);
            return;
        }
        if let ExprKind::Group(ids) = &module.expressions[id.0].kind {
            if let Some(id) = ids.last() {
                self.narrow_test(module, origin, *id, known);
            }
            return;
        }
        let ExprKind::Binary {
            op, left, right, ..
        } = module.expressions[id.0].kind
        else {
            return;
        };
        let path = |id: ExprId| match &module.expressions[id.0].kind {
            ExprKind::Name(n)
                if n.segments.first().is_some_and(|s| s == "self") =>
            {
                Some(n.segments[1..].to_vec())
            }
            _ => None,
        };
        let (op, value, path) = if let Some(path) = path(left) {
            (op, right, path)
        } else if let Some(path) = path(right) {
            (
                match op {
                    BinaryOp::Less => BinaryOp::Greater,
                    BinaryOp::LessEqual => BinaryOp::GreaterEqual,
                    BinaryOp::Greater => BinaryOp::Less,
                    BinaryOp::GreaterEqual => BinaryOp::LessEqual,
                    other => other,
                },
                left,
                path,
            )
        } else {
            return;
        };
        let Some(Range {
            lo: End::Finite(n),
            hi: End::Finite(hi),
        }) = self
            .test_value(module, origin, value, &Known::default())
            .range
        else {
            return;
        };
        if n != hi {
            return;
        }
        let one = Integer::from(1);
        let range = match op {
            BinaryOp::Less => Range {
                lo: End::Negative,
                hi: End::Finite(n.add(&one.negated())),
            },
            BinaryOp::LessEqual => Range {
                lo: End::Negative,
                hi: End::Finite(n),
            },
            BinaryOp::Greater => Range {
                lo: End::Finite(n.add(&one)),
                hi: End::Positive,
            },
            BinaryOp::GreaterEqual => Range {
                lo: End::Finite(n),
                hi: End::Positive,
            },
            BinaryOp::Equal => Range::exact(n),
            _ => return,
        };
        narrow_path(known, path, &range);
    }
}

/// Each condition, guard, `&&` left side and piped name, with where it
/// narrows. Ids are post-order, so each precedes what it narrows.
fn conditions(module: &Module) -> BTreeMap<usize, Vec<Narrows>> {
    let mut conditions: BTreeMap<usize, Vec<Narrows>> = BTreeMap::new();
    let span = |id: ExprId| module.expressions[id.0].span;
    for (index, expression) in module.expressions.iter().enumerate() {
        let mut add = |id: ExprId, narrows| {
            conditions.entry(id.0).or_default().push(narrows);
        };
        match &expression.kind {
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                add(
                    *condition,
                    Narrows::Body {
                        span: span(*then_body),
                        holds: true,
                    },
                );
                if let Some(else_body) = else_body {
                    add(
                        *condition,
                        Narrows::Body {
                            span: span(*else_body),
                            holds: false,
                        },
                    );
                }
            }
            ExprKind::Pipe {
                op: PipeOp::And,
                left,
                right,
                ..
            } => add(
                *left,
                Narrows::Body {
                    span: span(*right),
                    holds: true,
                },
            ),
            ExprKind::Pipe {
                op: PipeOp::Plain,
                left,
                right,
                ..
            } if matches!(
                module.expressions[right.0].kind,
                ExprKind::Arms(_)
            ) =>
            {
                add(*left, Narrows::Piped { arms: *right });
            }
            ExprKind::Arms(arms) => {
                for (i, arm) in arms.iter().enumerate() {
                    let Some(guard) = arm.guard else { continue };
                    add(
                        guard,
                        Narrows::Body {
                            span: span(arm.body),
                            holds: true,
                        },
                    );
                    add(
                        guard,
                        Narrows::Later {
                            arms: ExprId(index),
                            index: i,
                        },
                    );
                }
            }
            _ => (),
        }
    }
    conditions
}

impl Pass<'_> {
    /// Record what `id`, read as a condition, narrows (07-checks §What
    /// is known 4).
    fn narrow(&mut self, id: ExprId, narrows: &Narrows) {
        let arms_of = |arms: ExprId| match &self.module.expressions[arms.0].kind
        {
            ExprKind::Arms(arms) => arms.as_slice(),
            _ => &[],
        };
        match narrows {
            Narrows::Body { span, holds } => {
                for (site, len, range) in self.condition(id, *holds) {
                    self.narrowed.push(Narrowed {
                        span: *span,
                        site,
                        len,
                        range,
                    });
                }
            }
            Narrows::Later { arms, index } => {
                self.later_arms(id, arms_of(*arms), *index);
            }
            Narrows::Piped { arms } => self.piped_arms(id, arms_of(*arms)),
        }
    }

    /// A guard's negation narrows the later arms at the same parameter
    /// position. A later arm is reached past the guard's failure only
    /// when the guarded arm's patterns cannot fail.
    fn later_arms(
        &mut self,
        guard: ExprId,
        arms: &[crate::ast::Arm],
        index: usize,
    ) {
        let module = self.module;
        let name = |pattern: &crate::ast::PatternId| match &module.patterns
            [pattern.0]
            .kind
        {
            PatternKind::Name(name) => Some((name.span.start, name.span.end)),
            _ => None,
        };
        let arm = &arms[index];
        if !arm.patterns.iter().all(|p| {
            matches!(
                module.patterns[p.0].kind,
                PatternKind::Name(_) | PatternKind::Wildcard
            )
        }) {
            return;
        }
        for (site, len, range) in self.condition(guard, false) {
            let Some(position) =
                arm.patterns.iter().position(|p| name(p) == Some(site))
            else {
                continue;
            };
            for later in &arms[index + 1..] {
                if let Some(site) = later.patterns.get(position).and_then(name)
                {
                    self.narrowed.push(Narrowed {
                        span: later.span,
                        site,
                        len,
                        range: range.clone(),
                    });
                }
            }
        }
    }

    /// A literal pattern narrows the piped bare name to itself in its
    /// arm, and by `!=` the later arms past an unguarded one.
    fn piped_arms(&mut self, piped: ExprId, arms: &[crate::ast::Arm]) {
        let Some((site, false)) = self.narrowable(piped) else {
            return;
        };
        let read = self.typed.known[piped.0]
            .range
            .clone()
            .unwrap_or_else(Range::unknown);
        let mut own = read.clone();
        for arm in arms {
            let mut push = |range: Range| {
                self.narrowed.push(Narrowed {
                    span: arm.span,
                    site,
                    len: false,
                    range,
                });
            };
            if own != read {
                push(own.clone());
            }
            let [pattern] = arm.patterns[..] else {
                continue;
            };
            let PatternKind::Literal(literal @ Literal::Int { .. }) =
                &self.module.patterns[pattern.0].kind
            else {
                continue;
            };
            let Some(value) = literal_fact(literal).range else {
                continue;
            };
            push(value.clone());
            if arm.guard.is_none() {
                if let Some(range) =
                    Range::narrowed(BinaryOp::NotEqual, &value, Some(&own))
                {
                    own.intersect(&range);
                }
            }
        }
    }

    /// What holds of each narrowable name when `id` evaluates to
    /// `holds`: one range per local, or per local's `len`.
    fn condition(&self, id: ExprId, holds: bool) -> Vec<(Site, bool, Range)> {
        match &self.module.expressions[id.0].kind {
            ExprKind::Group(lines) => lines
                .last()
                .map_or_else(Vec::new, |id| self.condition(*id, holds)),
            ExprKind::Not { value, .. } => self.condition(*value, !holds),
            ExprKind::Pipe {
                op: PipeOp::And,
                left,
                right,
                ..
            } if holds => {
                let mut both = self.condition(*left, true);
                both.extend(self.condition(*right, true));
                both
            }
            ExprKind::Pipe {
                op: PipeOp::Or,
                left,
                right,
                ..
            } if !holds => {
                let mut both = self.condition(*left, false);
                both.extend(self.condition(*right, false));
                both
            }
            ExprKind::Binary {
                op, left, right, ..
            } => {
                use BinaryOp as B;
                let op = if holds {
                    *op
                } else {
                    match op {
                        B::Less => B::GreaterEqual,
                        B::LessEqual => B::Greater,
                        B::Greater => B::LessEqual,
                        B::GreaterEqual => B::Less,
                        B::Equal => B::NotEqual,
                        B::NotEqual => B::Equal,
                        _ => return Vec::new(),
                    }
                };
                let flipped = match op {
                    B::Less => B::Greater,
                    B::LessEqual => B::GreaterEqual,
                    B::Greater => B::Less,
                    B::GreaterEqual => B::LessEqual,
                    other => other,
                };
                [(*left, *right, op), (*right, *left, flipped)]
                    .into_iter()
                    .filter_map(|(x, e, op)| {
                        let (site, len) = self.narrowable(x)?;
                        let range = Range::narrowed(
                            op,
                            self.typed.known[e.0].range.as_ref()?,
                            self.typed.known[x.0].range.as_ref(),
                        )?;
                        Some((site, len, range))
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// The local an `Integer` read names, by itself or by its `len`.
    fn narrowable(&self, id: ExprId) -> Option<(Site, bool)> {
        if !integer_type(self.typed.expr(id)) {
            return None;
        }
        let local = |id: ExprId| match self.resolved.expr(id) {
            Some(Target::Local { site }) => Some((site.start, site.end)),
            _ => None,
        };
        let len =
            |field: &crate::ast::Name| field.segments.as_slice() == ["len"];
        match (&self.module.expressions[id.0].kind, self.resolved.expr(id)) {
            (ExprKind::Name(_), Some(Target::Local { site })) => {
                Some(((site.start, site.end), false))
            }
            (ExprKind::Name(_), Some(Target::Members { head, members }))
                if members.len() == 1 && members[0] == "len" =>
            {
                match &**head {
                    Target::Local { site } => {
                        Some(((site.start, site.end), true))
                    }
                    _ => None,
                }
            }
            (ExprKind::Field { value, field }, _) if len(field) => {
                Some((local(*value)?, true))
            }
            _ => None,
        }
    }
}

/// The arm lists a signature declares: annotated bindings' values and
/// annotated `impl` members.
fn signed(module: &Module) -> BTreeSet<usize> {
    let mut signed: BTreeSet<_> = module
        .expressions
        .iter()
        .filter_map(|e| match e.kind {
            ExprKind::Bind {
                value,
                annotation: Some(_),
                ..
            } => Some(value.0),
            _ => None,
        })
        .collect();
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        let ItemKind::Impl { members, .. } = &item.kind else {
            continue;
        };
        for member in members {
            if let crate::ast::ImplMember::Named {
                annotation: Some(_),
                value: Some(value),
                ..
            } = member
            {
                signed.insert(value.0);
            }
        }
    }
    signed
}

/// A function type's result past `arity` parameters.
/// The expression whose value a group or block gives, which enters a
/// place for it.
fn last_value(module: &Module, mut id: ExprId) -> ExprId {
    while let ExprKind::Group(lines) | ExprKind::Block(lines) =
        &module.expressions[id.0].kind
    {
        let Some(last) = lines.last() else { break };
        id = *last;
    }
    id
}

/// The parameter limits of a function value, in order across its
/// arrows: by what is known of it, else by its own type.
fn own_limits(known: &Known, ty: Option<&Type>) -> Vec<Option<Type>> {
    if let Some(function) = known.function.as_deref() {
        let mut limits = function.parameters.clone();
        limits.extend(own_limits(&function.result, None));
        return limits;
    }
    let mut limits = Vec::new();
    let mut ty = ty.map(crate::infer::meaning);
    while let Some(Type::Function { parameter, result }) = ty {
        limits.push(has_limits(parameter).then(|| (**parameter).clone()));
        ty = Some(crate::infer::meaning(result));
    }
    limits
}

fn peel(mut ty: &Type, arity: usize) -> Option<&Type> {
    for _ in 0..arity {
        let Type::Function { result, .. } = ty else {
            return None;
        };
        ty = result;
    }
    Some(ty)
}

/// Where the result variable of a scheme over `arity` parameters goes in
/// (07-checks §What is known 6): `None` when the result is no variable
/// of the scheme, or something may produce it unseen: a literal of its
/// type, a limit whose member may return it, a function argument
/// returning it inside another type, or an argument holding it in a
/// part, whose facts are not read one by one.
fn feeds(
    scheme: &crate::types::Scheme,
    arity: usize,
) -> Option<Vec<known::Feed>> {
    let mut ty = &scheme.ty;
    let mut parameters = Vec::new();
    for _ in 0..arity {
        let Type::Function { parameter, result } = ty else {
            return None;
        };
        parameters.push(&**parameter);
        ty = result;
    }
    let Type::Var(var) = ty else {
        return None;
    };
    feeds_at(scheme, &parameters, *var)
}

/// Where a variable of a scheme goes in, over its first parameters.
fn feeds_at(
    scheme: &crate::types::Scheme,
    parameters: &[&Type],
    var: crate::types::Var,
) -> Option<Vec<known::Feed>> {
    let own = Type::Var(var);
    if !scheme.variables.contains(&var)
        || scheme.literals.iter().any(|(ty, ..)| ty.contains(var))
        || scheme.obligations.iter().any(|o| produces(o, var))
    {
        return None;
    }
    let mut feeds = Vec::new();
    for (spot, parameter) in parameters.iter().enumerate() {
        if **parameter == own {
            feeds.push(known::Feed::Value(spot));
            continue;
        }
        if !parameter.contains(var) {
            continue;
        }
        // A function argument: the variable only as one of its
        // parameters, which it takes, or as its result, which it gives.
        let mut arity = 0;
        let mut result = *parameter;
        while let Type::Function {
            parameter,
            result: rest,
        } = result
        {
            if parameter.contains(var) && **parameter != own {
                return None;
            }
            arity += 1;
            result = rest;
        }
        if arity == 0 || (result.contains(var) && *result != own) {
            return None;
        }
        if *result == own {
            feeds.push(known::Feed::Returns(spot, arity));
        }
    }
    Some(feeds)
}

/// Each parameter of a function parameter, among a scheme's first
/// `arity`, that is a variable whose feeds are known (07-checks §What is
/// known 8): what is known at it is what a function value passed there
/// meets.
fn takes(scheme: &crate::types::Scheme, arity: usize) -> Vec<known::Take> {
    let mut parameters = Vec::new();
    let mut ty = &scheme.ty;
    for _ in 0..arity {
        let Type::Function { parameter, result } = ty else {
            break;
        };
        parameters.push(&**parameter);
        ty = result;
    }
    let mut takes = Vec::new();
    for (spot, mut argument) in parameters.iter().copied().enumerate() {
        let mut index = 0;
        while let Type::Function { parameter, result } = argument {
            if let Type::Var(var) = **parameter {
                if let Some(feeds) = feeds_at(scheme, &parameters, var) {
                    takes.push(known::Take {
                        spot,
                        parameter: index,
                        feeds,
                    });
                }
            }
            index += 1;
            argument = result;
        }
    }
    takes
}

/// The takes of a declared scheme's spots (07-checks §What is known 8),
/// its variables written names: a function spot's parameter at a
/// variable `v` is fed by each spot of type `v`, each sequence of `v`,
/// each argument `contents` says holds `v`, and each function spot's
/// declared result when it gives `v`. It is unknown when a spot holds
/// `v` otherwise.
fn declared_takes(
    spots: &[Type],
    contents: &[(String, String)],
) -> Vec<known::Take> {
    let mut takes = Vec::new();
    for (spot, mut argument) in spots.iter().enumerate() {
        let mut index = 0;
        while let Type::Function { parameter, result } = argument {
            if let Some(v) = variable(parameter) {
                if let Some(feeds) = declared_feeds(spots, v, contents) {
                    takes.push(known::Take {
                        spot,
                        parameter: index,
                        feeds,
                    });
                }
            }
            index += 1;
            argument = result;
        }
    }
    takes
}

fn declared_feeds(
    spots: &[Type],
    v: &str,
    contents: &[(String, String)],
) -> Option<Vec<known::Feed>> {
    let mut feeds = Vec::new();
    for (spot, ty) in spots.iter().enumerate() {
        if let Type::Function { .. } = ty {
            // A function spot takes `v` only as a whole parameter and
            // gives it only as its whole result.
            let (mut tail, mut arity) = (ty, 0);
            while let Type::Function { parameter, result } = tail {
                if mentions(parameter, v) && variable(parameter) != Some(v) {
                    return None;
                }
                arity += 1;
                tail = result;
            }
            if variable(tail) == Some(v) {
                feeds.push(known::Feed::Returns(spot, arity));
            } else if mentions(tail, v) {
                return None;
            }
            continue;
        }
        let element = match crate::infer::meaning(ty) {
            Type::Array { element, .. } => Some(&**element),
            Type::Named { name, arguments }
                if name.origin == Origin::Prelude
                    && matches!(name.name.as_str(), "Vec" | "Deque") =>
            {
                arguments.first()
            }
            _ => None,
        };
        match variable(ty) {
            Some(n) if n == v => feeds.push(known::Feed::Value(spot)),
            Some(c) if contents.iter().any(|(a, held)| a == v && held == c) => {
                feeds.push(known::Feed::Element(spot));
            }
            _ if element.and_then(variable) == Some(v) => {
                feeds.push(known::Feed::Element(spot));
            }
            _ if mentions(ty, v) => return None,
            _ => (),
        }
    }
    Some(feeds)
}

/// A declared scheme's type variable by its written name: rigid, or a
/// lowercase name the declaration module does not declare.
fn variable(ty: &Type) -> Option<&str> {
    match ty {
        Type::Rigid(n) => Some(n),
        Type::Named { name, arguments }
            if arguments.is_empty()
                && name.name.starts_with(|c: char| c.is_ascii_lowercase()) =>
        {
            Some(&name.name)
        }
        _ => None,
    }
}

/// Whether a declared type mentions the variable written `v`.
fn mentions(ty: &Type, v: &str) -> bool {
    if let Some(n) = variable(ty) {
        return n == v;
    }
    match ty {
        Type::Function { parameter, result } => {
            mentions(parameter, v) || mentions(result, v)
        }
        Type::Named { arguments, .. } => {
            arguments.iter().any(|a| mentions(a, v))
        }
        Type::Tuple(parts) | Type::Both(parts) | Type::Either(parts) => {
            parts.iter().any(|p| mentions(p, v))
        }
        Type::Array { element, .. } => mentions(element, v),
        Type::Limited { name, meaning } => {
            mentions(name, v) || mentions(meaning, v)
        }
        Type::Not(inner) => mentions(inner, v),
        _ => false,
    }
}

/// Whether a limit of a scheme may produce a value of `var`'s type: a
/// member whose result holds it, or a claim other than one whose
/// members return a fixed type.
fn produces(
    obligation: &crate::types::Obligation,
    var: crate::types::Var,
) -> bool {
    match obligation {
        crate::types::Obligation::Member { ty, .. } => {
            let mut ty = ty;
            while let Type::Function { result, .. } = ty {
                ty = result;
            }
            ty.contains(var)
        }
        crate::types::Obligation::Claim { head, class, .. } => {
            (head.contains(var) || class.contains(var))
                && !matches!(class, Type::Named { name, .. }
                    if name.origin == Origin::Prelude
                        && matches!(name.name.as_str(), "Eq" | "Ord" | "Show" | "Len"))
        }
    }
}

pub(crate) fn has_limits(ty: &Type) -> bool {
    match ty {
        Type::Limited { .. } => true,
        Type::Named { arguments, .. } => arguments.iter().any(has_limits),
        Type::Array { element, .. } => has_limits(element),
        Type::Tuple(parts) | Type::Both(parts) | Type::Either(parts) => {
            parts.iter().any(has_limits)
        }
        Type::Not(inner) => has_limits(inner),
        Type::Function { parameter, result } => {
            has_limits(parameter) || has_limits(result)
        }
        _ => false,
    }
}

fn construction_fields<'a>(
    module: &'a Module,
    ty: &str,
    name: &str,
) -> Vec<&'a crate::ast::Field> {
    module
        .entries
        .iter()
        .find_map(|entry| {
            let Entry::Item(item) = entry else {
                return None;
            };
            let ItemKind::Type {
                name: n,
                members: Some(members),
                ..
            } = &item.kind
            else {
                return None;
            };
            if n.segments.last().is_none_or(|n| n != ty) {
                return None;
            }
            let fields: Vec<_> = if ty == name {
                members
                    .iter()
                    .filter_map(|m| {
                        if let crate::ast::Member::Field(field) = m {
                            Some(field)
                        } else {
                            None
                        }
                    })
                    .collect()
            } else {
                members
                    .iter()
                    .find_map(|m| {
                        if let crate::ast::Member::Constructor {
                            name: n,
                            fields,
                            ..
                        } = m
                        {
                            (n.segments.last().is_some_and(|n| n == name))
                                .then_some(fields.iter().collect())
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default()
            };
            Some(fields)
        })
        .unwrap_or_default()
}

fn call_head(module: &Module, id: ExprId) -> Option<ExprId> {
    match module.expressions[id.0].kind {
        ExprKind::Call { callee, .. } => Some(callee),
        ExprKind::Pipe {
            op: PipeOp::Plain,
            right,
            ..
        } => Some(call_head(module, right).unwrap_or(right)),
        _ => None,
    }
}

fn first_input(module: &Module, id: ExprId) -> Option<ExprId> {
    match &module.expressions[id.0].kind {
        ExprKind::Call { arguments, .. } => {
            arguments.first().and_then(|argument| match argument.kind {
                crate::ast::ArgumentKind::Positional(id) => Some(id),
                crate::ast::ArgumentKind::Flag { .. } => None,
            })
        }
        ExprKind::Pipe {
            op: PipeOp::Plain,
            left,
            ..
        } => Some(*left),
        _ => None,
    }
}

pub(crate) fn frequency(module: &Module, span: Span) -> Frequency {
    if module.expressions.iter().any(|e| {
        matches!(e.kind, ExprKind::Arms(_))
            && e.span.start <= span.start
            && span.end <= e.span.end
    }) {
        Frequency::PerCall
    } else {
        Frequency::Once
    }
}

/// These limits carry no meaning and never participate in unification.
pub(crate) fn modifier(ty: &Type) -> bool {
    matches!(ty, Type::Named { name, .. } if name.origin == Origin::Prelude && matches!(name.name.as_str(), "Bits" | "Size" | "Compile" | "Init"))
}

fn narrow_path(known: &mut Known, path: Vec<String>, range: &Range) {
    let part = path_part(known, path);
    if part
        .meaning
        .as_ref()
        .is_some_and(|n| n.origin == Origin::Prelude && n.name == "Integer")
        || part.range.is_some()
    {
        part.range
            .get_or_insert_with(Range::unknown)
            .intersect(range);
    }
}

/// Meet the part of `known` at `path` with `range`.
fn meet_path(known: &mut Known, path: Vec<String>, range: &Range) {
    path_part(known, path)
        .range
        .get_or_insert_with(Range::unknown)
        .intersect(range);
}

/// The part of `known` at `path`, made when it is missing.
fn path_part(known: &mut Known, path: Vec<String>) -> &mut Known {
    let mut part = known;
    for name in path {
        let index = part
            .parts
            .iter()
            .position(|(n, _)| *n == name)
            .unwrap_or_else(|| {
                part.parts.push((name, Known::default()));
                part.parts.len() - 1
            });
        part = &mut part.parts[index].1;
    }
    part
}

impl Pass<'_> {
    fn declarations_by_name(&self) -> &BTreeMap<TypeName, usize> {
        self.declarations_by_name.get_or_init(|| {
            declaration_index(
                self.module,
                self.declarations,
                self.files,
                self.frame,
            )
        })
    }

    /// `module`'s bindings: an accepted line's are kept by the frame,
    /// any other module's are found once per pass.
    pub(super) fn bindings_of(&self, module: &Module) -> Rc<Bindings> {
        let key = core::ptr::from_ref(module) as usize;
        if let Some(bindings) = self.bindings.borrow().get(&key) {
            return Rc::clone(bindings);
        }
        let bindings =
            self.frame
                .and_then(|frame| {
                    frame.lines.iter().find(|line| {
                        core::ptr::eq(&raw const line.module, module)
                    })
                })
                .map_or_else(
                    || Rc::new(Bindings::of(module)),
                    |line| Rc::clone(&line.bindings),
                );
        self.bindings.borrow_mut().insert(key, Rc::clone(&bindings));
        bindings
    }
}

fn named_arguments<'a>(ty: &'a Type, target: &TypeName) -> Option<&'a [Type]> {
    match ty {
        Type::Named { name, arguments } if name == target => Some(arguments),
        Type::Limited { name, .. } => named_arguments(name, target),
        _ => None,
    }
}
