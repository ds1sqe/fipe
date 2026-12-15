//! Shared checking diagnostics and policies for files and sessions.
mod catalogue;
mod context;
#[doc(hidden)]
pub mod evaluate;
mod evaluated_description;
pub(crate) mod standalone;
pub use context::{
    check_context, check_context_prepared, Context, ContextError, ContextUnit,
};
pub use standalone::{Execution, NativeRoute, Standalone};

use crate::{
    ast::{syntax, Entry, Module},
    decl::Declarations,
    infer, lowering, resolve,
    token::{within, Span},
    typed::files::FileCache,
};
use alloc::{string::String, vec::Vec};

/// Lower a checked unit and attach its host requirements, which
/// [`compile::compile`](crate::compile::compile) alone leaves as `None`.
///
/// # Examples
///
/// `check::program` records the main body's call to `host.echo` in
/// `Program::host_contracts`.
///
/// ```
/// # use fipe_check::check;
/// # use fipe_compile::compile;
/// # use fipe_semantic::decl;
/// # use fipe_lex::lex;
/// # use fipe_parse::parse;
/// #
/// let mut declarations = decl::Declarations::new();
/// declarations.module("host", "pub echo: Integer -> Integer").unwrap();
/// let module = parse::parse(lex::lex("use host\nhost.echo 7")).unwrap();
/// let unit = check::check(&module, &declarations, &[], check::Options::default()).unwrap();
/// let program = check::program(&unit);
/// let contracts = program.host_contracts.as_deref().unwrap();
/// assert!(!contracts.body_operations(program.main).unwrap().is_empty());
/// assert!(compile::compile(&unit).host_contracts.is_none());
/// ```
///
/// `check::program` records host calls in the program.
/// `compile::compile` alone leaves `host_contracts` empty.
///
/// ```
/// # use fipe_check::check;
/// # use fipe_compile::compile;
/// # use fipe_hir::hir;
/// let unit = hir::Unit::default();
/// assert!(check::program(&unit).host_contracts.is_some());
/// assert!(compile::compile(&unit).host_contracts.is_none());
/// ```
#[must_use]
pub fn program(unit: &crate::hir::Unit) -> crate::mir::Program {
    crate::compile::compile_with(unit, crate::capture::requirements)
}

/// File checking policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Reject open implicit entries; explicit gates remain allowed.
    pub strict: bool,
    /// The checker's steps each compile-time evaluation may spend, set
    /// by the host (`09-host.md` §Budget); exhausted means open.
    pub compile_budget: u64,
}

/// The compile budget when the host names none (`09-host.md` §Budget).
pub const COMPILE_BUDGET: u64 = 1 << 20;

impl Default for Options {
    fn default() -> Self {
        Self {
            strict: false,
            compile_budget: COMPILE_BUDGET,
        }
    }
}

/// What a compile-time evaluation that Faulted was settling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Evaluated {
    /// An entry against the limit named `limit`; `value` is the value
    /// tested, in the language's spelling, when computing it did not
    /// Fault.
    Entry {
        limit: String,
        value: Option<String>,
    },
    /// A literal read by a reader that runs, a program's `literal` or a
    /// read cast, at the meaning labelled `meaning`.
    Literal { meaning: String },
    /// A value demanded at compile time, by a place or `Compile`.
    Demand,
    /// A bracket of exact elements handed to the `sequence` of the
    /// meaning labelled `meaning`.
    Sequence { meaning: String },
}

/// An entry the compile phase proved, with the value it proved it on in
/// the language's spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settled {
    pub check: crate::typed::Check,
    pub value: String,
}

/// A located diagnostic.
///
/// Its span is in the checked source, except for a file module's, which is
/// in that file's text; a span inside a reason, such as a duplicate's
/// first site, stays in the text it was found in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A lexical or syntax error.
    Syntax(syntax::Error),
    Resolve(resolve::Error),
    Type(infer::Error),
    /// A replied file module that does not parse, at a span of its text.
    File {
        stem: String,
        error: syntax::Error,
    },
    /// A resolve error of a supplied file module.
    FileResolve {
        stem: String,
        error: resolve::Error,
    },
    /// A type error of a file module the line loaded, outside any of
    /// its entries that failed to resolve.
    FileType {
        stem: String,
        error: infer::Error,
    },
    /// A compile-time evaluation that refuted its test or Faulted
    /// (`07-checks.md` §What is known 1), at the place it settled.
    Compile {
        /// Actual source owner; byte spans from different sources are unrelated.
        origin: resolve::Origin,
        span: Span,
        what: Evaluated,
        reason: crate::value::Reason,
    },
}

/// The strict-session errors of open entries: before the compile phase
/// those it does not decide, after it (`phase`) those it left open.
#[doc(hidden)]
#[must_use]
pub fn open_errors(
    checks: &[crate::typed::Check],
    strict: bool,
    offset: usize,
    phase: bool,
) -> Vec<Error> {
    let mut diagnostics = Vec::new();
    if strict {
        let mut seen = alloc::collections::BTreeSet::new();
        diagnostics.extend(
            checks
                .iter()
                .filter(|check| {
                    !check.gate
                        && check.name != "nonzero divisor"
                        && phase == compile_phase(check)
                        && seen.insert((
                            check.place_origin.clone(),
                            check.place,
                            check.name.clone(),
                        ))
                })
                .map(|check| match &check.place_origin {
                    resolve::Origin::File(stem) => Error::FileType {
                        stem: stem.clone(),
                        error: strict_error(check, 0),
                    },
                    _ => Error::Type(strict_error(check, offset)),
                }),
        );
    }
    diagnostics
}

/// A loaded file module's own diagnostics. A type error inside an
/// entry that failed to resolve is a consequence and is dropped.
#[doc(hidden)]
pub fn file_errors(
    stem: &str,
    declarations: &Declarations,
    files: &[(String, Module)],
    cache: &FileCache,
) -> Vec<Error> {
    let Some((_, module)) = files.iter().find(|(f, _)| f == stem) else {
        return Vec::new();
    };
    let Some(checked) =
        infer::files::check_file(stem, declarations, files, cache, &[])
    else {
        return Vec::new();
    };
    let errors = checked.resolve_errors;
    let types = checked.type_errors;
    let failed: Vec<Span> = module
        .entries
        .iter()
        .map(|entry| entry_span(module, entry))
        .filter(|span| errors.iter().any(|e| within(e.span, *span)))
        .collect();
    let resolve = errors.into_iter().map(|error| Error::FileResolve {
        stem: String::from(stem),
        error,
    });
    let types = types
        .into_iter()
        .filter(|error| !failed.iter().any(|span| within(error.span, *span)))
        .map(|error| Error::FileType {
            stem: String::from(stem),
            error,
        });
    let mut diagnostics: Vec<_> = resolve.chain(types).collect();
    diagnostics.sort_by_key(|d| match d {
        Error::FileResolve { error, .. } => error.span.start,
        Error::FileType { error, .. } => error.span.start,
        _ => 0,
    });
    diagnostics
}

fn entry_span(module: &Module, entry: &Entry) -> Span {
    match entry {
        Entry::Item(item) => item.span,
        Entry::Line(id) => {
            module.expr(*id).map_or_else(Span::default, |e| e.span)
        }
    }
}

/// A span of the combined text moved into the line's text; one that
/// starts before the line, which only the line can have caused, is
/// placed at its start.
#[doc(hidden)]
#[must_use]
pub const fn local(span: Span, offset: usize) -> Span {
    Span {
        start: span.start.saturating_sub(offset),
        end: span.end.saturating_sub(offset),
    }
}

fn strict_error(check: &crate::typed::Check, offset: usize) -> infer::Error {
    infer::Error {
        span: local(check.place, offset),
        reason: infer::Reason::Limit {
            message: alloc::format!(
                "open entry against {} in strict session: {}",
                check.name,
                check.reason
            ),
        },
    }
}

/// The values a binding's place demands at compile time, by span: the
/// compile phase prepares each.
#[doc(hidden)]
#[must_use]
pub fn demands(module: &Module, typed: &crate::typed::Typed) -> Vec<Span> {
    module
        .expressions
        .iter()
        .filter_map(|expression| match expression.kind {
            crate::ast::ExprKind::Bind {
                annotation: Some(_),
                value,
                ..
            } if typed.known.get(value.0).is_some_and(|k| k.demanded) => {
                Some(module.expressions[value.0].span)
            }
            _ => None,
        })
        .collect()
}

/// The checks the compile phase decided, applied to a line's or a
/// file's typing: a proved entry leaves its checks and is returned
/// settled; an exhausted one stays open with that reason; a prepared
/// value is exact from then on, in its expression and its binding.
#[doc(hidden)]
pub fn settle(
    typed: &mut crate::typed::Typed,
    module: &Module,
    phase: &evaluate::Phase,
    origins: &[resolve::Origin],
) -> Vec<Settled> {
    let same = |check: &crate::typed::Check, entry: &crate::hir::Entry| {
        check.place_origin == origins[entry.namespace]
            && check.place == entry.span
            && check.name == entry.label
            && check.path == entry.path
    };
    let mut settled = Vec::new();
    for proved in &phase.proved {
        let mut index = 0;
        while index < typed.checks.len() {
            if same(&typed.checks[index], &proved.entry) {
                settled.push(Settled {
                    check: typed.checks.remove(index),
                    value: proved.value.clone(),
                });
            } else {
                index += 1;
            }
        }
    }
    for entry in &phase.exhausted {
        for check in &mut typed.checks {
            if same(check, entry) {
                check.reason = crate::typed::CheckReason::CompileBudget;
            }
        }
    }
    for (origin, span, known) in &phase.prepared {
        if *origin == resolve::Origin::This {
            exact_from_now(typed, module, *span, known);
        }
    }
    settled
}

/// What is known of a prepared value, given to the expression that
/// demanded it and to the name a binding gives it.
fn exact_from_now(
    typed: &mut crate::typed::Typed,
    module: &Module,
    span: Span,
    known: &crate::typed::known::Known,
) {
    use crate::ast::{ExprKind, PatternKind};
    let exact = |fact: &mut crate::typed::known::Known| {
        if known.range.is_some() {
            fact.range.clone_from(&known.range);
        }
        if known.boolean.is_some() {
            fact.boolean = known.boolean;
        }
        if known.exact.is_some() {
            fact.exact.clone_from(&known.exact);
        }
    };
    for (index, expression) in module.expressions.iter().enumerate() {
        if expression.span == span {
            if let Some(fact) = typed.known.get_mut(index) {
                exact(fact);
            }
        }
        let ExprKind::Bind { pattern, value, .. } = expression.kind else {
            continue;
        };
        if module.expressions[value.0].span != span {
            continue;
        }
        let PatternKind::Name(name) = &module.patterns[pattern.0].kind else {
            continue;
        };
        let site = (name.span.start, name.span.end);
        for (at, fact) in &mut typed.facts {
            if *at == site {
                exact(fact);
            }
        }
    }
}

/// The entries the compile budget left open whose test is written
/// `Compile (test)`: such a test is settled at compile time, else it is
/// a check error (`07-checks.md` §Modes). `timed` tells whether the
/// test at a limit's span, in its module, is written so.
#[doc(hidden)]
pub fn unsettled(
    typed: &crate::typed::Typed,
    timed: impl Fn(&resolve::Origin, Span) -> bool,
    offset: usize,
) -> Vec<Error> {
    typed
        .checks
        .iter()
        .filter(|check| {
            check.reason == crate::typed::CheckReason::CompileBudget
                && timed(&check.limit_origin, check.limit)
        })
        .map(|check| Error::Compile {
            origin: check.place_origin.clone(),
            span: if check.place_origin == resolve::Origin::This {
                local(check.place, offset)
            } else {
                check.place
            },
            what: Evaluated::Entry {
                limit: check.name.clone(),
                value: None,
            },
            reason: crate::value::Reason::Budget,
        })
        .collect()
}

/// Whether the expression at `span` is written `Compile (…)`.
#[doc(hidden)]
#[must_use]
pub fn timed_compile(
    module: &Module,
    resolved: &resolve::Resolved,
    span: Span,
) -> bool {
    module.expressions.iter().any(|expression| {
        expression.span == span
            && matches!(
                &expression.kind,
                crate::ast::ExprKind::Call { callee, .. }
                    if resolve::timing(resolved.expr(*callee))
                        == Some(crate::typed::Phase::Compile)
            )
    })
}

/// Whether the compile phase decides a check.
const fn compile_phase(check: &crate::typed::Check) -> bool {
    matches!(
        check.reason,
        crate::typed::CheckReason::CompileTimeEvaluation
            | crate::typed::CheckReason::CompileBudget
    )
}

/// Checked source retained for tools; an IR unit is emitted only without errors.
#[doc(hidden)]
pub struct Checked {
    pub resolved: Option<resolve::Resolved>,
    pub typed: Option<crate::typed::Typed>,
    pub diagnostics: Vec<Error>,
}

#[doc(hidden)]
pub fn stages(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
    frame: Option<&crate::frame::Frame>,
    cache: &FileCache,
    options: Options,
    (query, offset, home): (usize, usize, Option<&str>),
) -> Checked {
    let resolution = resolve::resolve_in_sources(
        module,
        declarations,
        cache.sources(files),
        frame.map(|f| &f.accepted),
        home,
    );
    resolved_stages(
        module,
        declarations,
        files,
        frame,
        cache,
        (options, query, offset),
        resolution,
    )
}

fn resolved_stages(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
    frame: Option<&crate::frame::Frame>,
    cache: &FileCache,
    (options, query, offset): (Options, usize, usize),
    (resolved, errors): (resolve::Resolved, Vec<resolve::Error>),
) -> Checked {
    if !errors.is_empty() {
        return Checked {
            resolved: None,
            typed: None,
            diagnostics: errors
                .into_iter()
                .map(|error| {
                    Error::Resolve(resolve::Error {
                        span: local(error.span, offset),
                        ..error
                    })
                })
                .collect(),
        };
    }
    for stem in
        lowering::file_order(&resolved, declarations, cache.sources(files))
    {
        infer::files::check_file(&stem, declarations, files, cache, &[]);
    }
    let (typed, errors) = infer::run(
        module,
        &resolved,
        declarations,
        files,
        frame,
        (&[], cache),
        query,
    );
    let mut diagnostics: Vec<_> = errors
        .into_iter()
        .map(|error| {
            Error::Type(infer::Error {
                span: local(error.span, offset),
                ..error
            })
        })
        .collect();
    let typed = diagnostics.is_empty().then_some(typed);
    if let Some(typed) = &typed {
        diagnostics.extend(open_errors(
            &typed.checks,
            options.strict,
            offset,
            false,
        ));
    }
    Checked {
        resolved: Some(resolved),
        typed,
        diagnostics,
    }
}

/// Check a parsed file and lower all executable choices to indexed tables.
///
/// # Errors
/// Returns resolution, typing, coverage, or entry-policy diagnostics.
///
/// # Panics
/// Panics only if a checker invariant is broken, a crate defect.
///
/// # Examples
///
/// A checked unit indexes its literal.
///
/// ```
/// # use fipe_check::check;
/// # use fipe_semantic::decl;
/// # use fipe_hir::hir;
/// # use fipe_lex::lex;
/// # use fipe_parse::parse;
/// #
/// let module = parse::parse(lex::lex("1")).unwrap();
/// let unit: hir::Unit = check::check(
///     &module,
///     &decl::Declarations::new(),
///     &[],
///     check::Options::default(),
/// ).unwrap();
/// let root = &unit.tables().nodes[unit.main[0]];
/// assert!(matches!(root.kind, hir::Kind::Literal { .. }));
/// ```
pub fn check(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
    options: Options,
) -> Result<crate::hir::Unit, Vec<Error>> {
    check_at(module, declarations, files, options, None)
}

/// Check a file in its Host-supplied module namespace, without performing I/O.
///
/// # Errors
/// Returns resolution, typing, coverage, or entry-policy diagnostics.
///
/// # Panics
/// Panics only if a checker invariant is broken, a crate defect.
pub fn check_at(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
    options: Options,
    home: Option<&str>,
) -> Result<crate::hir::Unit, Vec<Error>> {
    check_with_cache(
        module,
        declarations,
        files,
        options,
        home,
        &FileCache::default(),
    )
}

/// Check an entry against one immutable prepared source context.
/// `home` anchors explicit children only; it does not grant owner-local rows.
///
/// # Errors
/// Located resolution, typing and compile-phase diagnostics.
///
/// # Panics
/// Only if an internal checker invariant is broken.
pub fn check_prepared_at(
    module: &Module,
    prepared: &crate::resolve::sources::Prepared,
    options: Options,
    home: Option<&str>,
) -> Result<crate::hir::Unit, Vec<Error>> {
    check_with_cache(
        module,
        prepared.declarations(),
        prepared.modules(),
        options,
        home,
        &FileCache::with_prepared(prepared.clone()),
    )
}

/// [`check_prepared_at`] with the program's own file modules after the
/// prepared ones, as the guarded producer composes a prepared script.
///
/// # Errors
/// Located resolution, typing and compile-phase diagnostics, or a
/// `Duplicate` at offset 0 of a file whose stem names a prepared source,
/// so that no file of the program shadows a library source.
///
/// # Panics
/// Only if an internal checker invariant is broken.
pub fn check_prepared_files_at(
    module: &Module,
    prepared: &crate::resolve::sources::Prepared,
    files: &[(String, Module)],
    options: Options,
    home: Option<&str>,
) -> Result<crate::hir::Unit, Vec<Error>> {
    check_with_cache(
        module,
        prepared.declarations(),
        &prepared_files(prepared, files)?,
        options,
        home,
        &FileCache::with_prepared(prepared.clone()),
    )
}

/// The prepared modules followed by `files`, or the refusal of the first
/// file whose stem names a prepared source.
fn prepared_files(
    prepared: &crate::resolve::sources::Prepared,
    files: &[(String, Module)],
) -> Result<Vec<(String, Module)>, Vec<Error>> {
    if let Some((stem, _)) = files
        .iter()
        .find(|(stem, _)| prepared.sources().any(|(name, _)| name == stem))
    {
        return Err(alloc::vec![Error::FileResolve {
            stem: stem.clone(),
            error: resolve::Error {
                span: Span::default(),
                reason: resolve::Reason::Duplicate {
                    first: Span::default(),
                },
            },
        }]);
    }
    let mut all = prepared.modules().to_vec();
    all.extend_from_slice(files);
    Ok(all)
}

fn check_with_cache(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
    options: Options,
    home: Option<&str>,
    cache: &FileCache,
) -> Result<crate::hir::Unit, Vec<Error>> {
    let checked = stages(
        module,
        declarations,
        files,
        None,
        cache,
        options,
        (usize::MAX, 0, home),
    );
    finish(
        module,
        declarations,
        files,
        options,
        cache,
        checked,
        None,
        None,
    )
    .map(|context| context.unit)
}

#[doc(hidden)]
pub trait Preparation {
    fn meter(&self) -> &crate::meter::RunMeter;
    fn shared_meter(&self) -> alloc::rc::Rc<crate::meter::RunMeter>;
    fn is_failed(&self) -> bool;
    fn failed(&self, error: crate::meter::PrepareError);
    fn representations(
        &self,
        unit: &crate::hir::Unit,
        declarations: &Declarations,
        sources: crate::resolve::sources::SourceContext<'_>,
    ) -> Result<(), crate::meter::PrepareError>;
    fn install(
        &self,
        machine: &mut crate::vm::Machine,
        program: &crate::mir::Program,
        declarations: &Declarations,
        sources: crate::resolve::sources::SourceContext<'_>,
    ) -> Result<(), crate::meter::PrepareError>;
}

/// [`check_at`] inside the guarded producer's private checking boundary:
/// the compile phase evaluates under `context`, and the unit's lowering
/// pays its meter. Also returns the checked source's warnings.
#[doc(hidden)]
pub fn check_at_checked(
    module: &Module,
    declarations: &Declarations,
    sources: crate::resolve::sources::SourceContext<'_>,
    options: Options,
    home: Option<&str>,
    context: &dyn Preparation,
) -> (
    Result<crate::hir::Unit, Vec<Error>>,
    Vec<crate::typed::Warning>,
) {
    let cache = FileCache::fresh(sources);
    let checked = stages(
        module,
        declarations,
        sources.files,
        None,
        &cache,
        options,
        (usize::MAX, 0, home),
    );
    let warnings = checked
        .typed
        .as_ref()
        .map_or_else(Vec::new, |typed| typed.warnings.clone());
    let unit = finish(
        module,
        declarations,
        sources.files,
        options,
        &cache,
        checked,
        None,
        Some(context),
    )
    .map(|context| context.unit);
    (unit, warnings)
}

/// Lowering writes checked host data into the side installed by its driver.
#[doc(hidden)]
#[must_use]
pub fn host_index() -> lowering::Index {
    let index = lowering::Index::default();
    index.install_host(crate::capture::Host::default().into_slot());
    index
}

#[allow(
    clippy::too_many_arguments,
    reason = "the file, its graph and policy, then which producer finishes it"
)]
fn finish(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
    options: Options,
    cache: &FileCache,
    mut checked: Checked,
    fragment_start: Option<usize>,
    context: Option<&dyn Preparation>,
) -> Result<ContextUnit, Vec<Error>> {
    let loaded: Vec<_> = cache.files.borrow().keys().cloned().collect();
    for stem in loaded {
        checked.diagnostics.extend(file_errors(
            &stem,
            declarations,
            files,
            cache,
        ));
    }
    // A module the parser could not read whole is no unit: its syntax
    // errors lead, the rest of it is still checked for its diagnostics.
    let syntax = module.errors.iter().cloned().map(Error::Syntax);
    let file_syntax = files.iter().flat_map(|(stem, file)| {
        file.errors.iter().map(|error| Error::File {
            stem: stem.clone(),
            error: error.clone(),
        })
    });
    checked.diagnostics = syntax
        .chain(file_syntax)
        .chain(core::mem::take(&mut checked.diagnostics))
        .collect();
    if !checked.diagnostics.is_empty() {
        return Err(checked.diagnostics);
    }
    let mut typed = checked.typed.expect("successful typing");
    let resolved = checked.resolved.expect("successful resolution");
    let mut index = host_index();
    index.fragment_start = fragment_start;
    let mut unit = match context {
        None => index.emit(
            module,
            resolved.clone(),
            typed.clone(),
            declarations,
            files,
            cache,
        ),
        Some(context) => checked_emit(
            &mut index,
            (module, &resolved, &typed),
            declarations,
            files,
            cache,
            context,
        )?,
    };
    if fragment_start.is_none() {
        standalone_pricing(&mut unit, context)?;
    }
    let origins = index.origins();
    let demands = demands(module, &typed);
    let phase = match context {
        None => evaluate::run(
            &mut unit,
            0,
            options.compile_budget,
            &demands,
            &origins,
        ),
        Some(context) => evaluate::run_checked(
            &mut unit,
            0,
            options.compile_budget,
            &demands,
            &origins,
            evaluate::Checked {
                context,
                declarations,
                sources: cache.sources(files),
            },
        ),
    }?;
    settle(&mut typed, module, &phase, &origins);
    let mut errors = unsettled(
        &typed,
        |origin, span| {
            *origin == resolve::Origin::This
                && timed_compile(module, &resolved, span)
        },
        0,
    );
    errors.extend(open_errors(&typed.checks, options.strict, 0, true));
    if errors.is_empty() {
        Ok(ContextUnit { unit, origins })
    } else {
        Err(errors)
    }
}

fn standalone_pricing(
    unit: &mut crate::hir::Unit,
    context: Option<&dyn Preparation>,
) -> Result<(), Vec<Error>> {
    if unit.tables().has_resources {
        let local = crate::capture::resources::local_meter();
        let checked = crate::capture::resources::assess_unit(
            unit,
            context.map_or(&local, |context| context.meter()),
        );
        match checked {
            Ok(proof) => unit.assessment = Some(proof),
            Err(bound) => {
                if let Some(context) = context {
                    context.failed(crate::meter::PrepareError::LimitExceeded {
                        bound,
                    });
                    return Err(Vec::new());
                }
                // Trusted checking can still execute with the full resource policy.
            }
        }
    }
    Ok(())
}

/// Lower a checked file as the guarded producer's session lines are
/// lowered: shape roles and instantiation evidence pay `context`'s meter.
/// A limit refusal is retained in `context`; its diagnostics are empty.
fn checked_emit(
    index: &mut lowering::Index,
    (module, resolved, typed): (
        &Module,
        &resolve::Resolved,
        &crate::typed::Typed,
    ),
    declarations: &Declarations,
    files: &[(String, Module)],
    cache: &FileCache,
    context: &dyn Preparation,
) -> Result<crate::hir::Unit, Vec<Error>> {
    let refuse = |bound| {
        context.failed(crate::meter::PrepareError::LimitExceeded { bound });
        Vec::new()
    };
    for shape in &typed.shapes {
        context.meter().work(1).map_err(refuse)?;
        context
            .meter()
            .edges(shape.parameter_kinds.len())
            .map_err(refuse)?;
    }
    let prepared = index
        .prepare(
            (module, resolve::Origin::This),
            resolved.clone(),
            typed.clone(),
            declarations,
            files,
            cache,
        )
        .expect("checked source runtime dependencies");
    lowering::Index::precharge_shape_roles(&prepared, context.meter())
        .map_err(refuse)?;
    index.capture_instantiations(Some(context.shared_meter()));
    Ok(index.emit_prepared(prepared))
}

#[cfg(test)]
mod capture_copier_table_tests;
#[cfg(test)]
mod compile_admission_invocation_tests;
#[cfg(test)]
mod compile_admission_lowering_quota_tests;
#[cfg(test)]
mod compile_admission_prepared_constant_tests;
#[cfg(test)]
mod compile_admission_selector_quota_tests;
#[cfg(test)]
mod compile_admission_tests;
#[cfg(test)]
mod infer_test_tests;
#[cfg(test)]
mod lowering_calls_tests;
#[cfg(test)]
mod lowering_source_binding_tests;
#[cfg(test)]
mod typed_same_owner_done_tests;
#[cfg(test)]
mod vm_fits_tests;
#[cfg(test)]
mod vm_natives_tests;
#[cfg(test)]
pub(crate) mod vm_resource_capture_tests;
#[cfg(test)]
mod vm_resource_metering_tests;
#[cfg(test)]
mod vm_resource_ownership_tests;
