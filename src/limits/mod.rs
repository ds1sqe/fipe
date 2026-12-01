//! Static facts and entry checks over the typed tree; never unification.
mod conditions;
#[path = "../coverage.rs"]
mod coverage;
mod defaults;
mod entry;
mod entry_inputs;
mod feeds;
mod holding;
pub mod known;
mod members;
mod narrow;
mod operations;
mod phase;
mod places;
mod plan;
mod purity;
mod seed;
mod syntax;
mod values;
use conditions::{
    binary, bool_op, bytes_place, conditions, exact, integer_type,
    literal_fact, spot_test, test, test_binary,
};
use feeds::{
    call_head, construction_fields, declared_takes, feeds, first_input,
    last_value, meet_path, named_arguments, narrow_path, own_limits, peel,
    signed, takes, variable,
};
pub(crate) use feeds::{frequency, has_limits, modifier};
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
