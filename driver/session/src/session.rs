//! A session: a sequence of lines, each checked against the lines
//! accepted before it.
//!
//! An accepted line keeps its lexical names and types; a later definition
//! shadows a name for later lines. Claim uses select the current member,
//! including in earlier closure bodies, generated field expressions and
//! written member bodies. A monomorphic written value member shares its first
//! completed result across type-qualified and receiver reads on later lines.
//! The checked path can still refuse some retained
//! collection, repeated-call and generic written-member shapes.

#[doc(no_inline)]
pub use crate::hir::Withdrawn;
use crate::{
    ast::{syntax, Entry, ExprKind, Module},
    check::local,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    frame::Frame,
    resolve::{self, Resolved},
    token::within,
    typed::{files::FileCache, Typed},
};
use alloc::{string::String, vec::Vec};

/// Prepared bodies stay shared until a raw reply needs a contiguous owned list.
#[derive(Clone, Debug)]
enum Files {
    Prepared(crate::library::Prepared),
    Owned(Vec<(String, Module)>),
}

impl core::ops::Deref for Files {
    type Target = [(String, Module)];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Prepared(prepared) => prepared.modules(),
            Self::Owned(files) => files,
        }
    }
}

impl Files {
    fn push(&mut self, file: (String, Module)) {
        if let Self::Prepared(prepared) = self {
            *self = Self::Owned(prepared.modules().to_vec());
        }
        if let Self::Owned(files) = self {
            files.push(file);
        }
    }

    fn withdraw(
        &mut self,
        loaded: &[String],
        prepared: Option<crate::library::Prepared>,
    ) {
        if let Self::Owned(files) = self {
            files.retain(|(stem, _)| !loaded.contains(stem));
            // A later unaccepted line may have cached other valid files.
            if let Some(prepared) = prepared
                .filter(|prepared| files.len() == prepared.modules().len())
            {
                *self = Self::Prepared(prepared);
            }
        }
    }
}

mod admit;
/// Accepted lines are joined by a blank line in the session's source,
/// the text their spans are in.
mod docs;
mod preview;
mod step;
const SEPARATOR: &str = "\n\n";

/// The prelude, the host's declarations, the accepted lines and the file
/// modules loaded through [`Request::File`].
#[derive(Debug)]
pub struct Session {
    declarations: Declarations,
    source: String,
    /// Each accepted line's text and where it starts in `source`.
    lines: Vec<(String, usize)>,
    frame: Frame,
    files: Files,
    absent: Vec<String>,
    pending: Option<Pending>,
    strict: bool,
    compile_budget: u64,
    index: Option<crate::lowering::Index>,
    /// The entries the compile phase proved, by accepted line.
    settled: Vec<Vec<crate::check::Settled>>,
    /// The declared expressions and values typed so far, shared by
    /// every later line: a declaration module, an accepted line or a
    /// loaded file never changes within a session.
    declared: FileCache,
    /// How many lines the session has accepted, withdrawn ones included:
    /// the serial of the next [`Accepted`].
    accepted: u64,
    /// What undoes the last accepted line, until another is accepted or
    /// it is withdrawn.
    last: Option<Last>,
    /// The names withdrawn lines bound, kept only to word a later
    /// "unknown name".
    withdrawn: alloc::collections::BTreeSet<String>,
}

/// A line the session accepted, which the host withdraws with
/// [`Session::withdraw`] when its run Faults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Accepted {
    serial: u64,
}

/// The last accepted line's undo.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct Last {
    serial: u64,
    frame: crate::frame::Undo,
    /// The index's journal; `None` when the line had no unit.
    journal: Option<crate::lowering::Journal>,
    /// The files the line loaded.
    loaded: Vec<String>,
    /// Restore sharing if this line was the first to append a raw file.
    prepared: Option<crate::library::Prepared>,
    /// The absent stems before the line.
    absent: Vec<String>,
}

impl Clone for Session {
    fn clone(&self) -> Self {
        let index = self.index.as_ref().map(crate::lowering::Index::fork);
        Self {
            declarations: self.declarations.clone(),
            source: self.source.clone(),
            lines: self.lines.clone(),
            frame: self.frame.clone(),
            files: self.files.clone(),
            absent: self.absent.clone(),
            pending: self.pending.clone(),
            strict: self.strict,
            compile_budget: self.compile_budget,
            index,
            settled: self.settled.clone(),
            declared: self.declared.inherit(),
            accepted: self.accepted,
            last: self.last.clone(),
            withdrawn: self.withdrawn.clone(),
        }
    }
}

/// The nodes of a type tree, each of which `Clone` copies.
fn type_nodes(ty: &crate::types::Type) -> usize {
    use crate::types::Type as T;
    let (mut pending, mut count) = (alloc::vec![ty], 0usize);
    while let Some(ty) = pending.pop() {
        count += 1;
        match ty {
            T::Named { arguments, .. }
            | T::Sum(arguments)
            | T::Tuple(arguments)
            | T::Either(arguments)
            | T::Both(arguments) => pending.extend(arguments),
            T::Not(inner) => pending.push(inner),
            T::Limited {
                name: first,
                meaning: second,
            }
            | T::Array {
                element: first,
                length: second,
            }
            | T::Function {
                parameter: first,
                result: second,
            } => pending.extend([&**first, &**second]),
            T::Unit | T::Number(_) | T::Var(_) | T::Rigid(_) => {}
        }
    }
    count
}

/// A line waiting for a [`Reply`].
#[derive(Clone, Debug)]
struct Pending {
    text: String,
    accept: bool,
    /// The stem of the outstanding [`Request::File`].
    waiting: Option<String>,
    /// Stems answered as absent or unparsable, for this line only.
    absent: Vec<String>,
    /// Syntax errors of replied files.
    errors: Vec<Diagnostic>,
    /// Stems of the files this line loaded, checked once it resolves.
    loaded: Vec<String>,
    prepared: Option<crate::library::Prepared>,
    /// The session's absent stems when the line began.
    absent_before: Vec<String>,
}

/// What one line produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// Non-fatal diagnostics in the submitted line's source coordinates.
    pub warnings: Vec<crate::typed::Warning>,
    /// The line, parsed; `None` when it does not parse. Its spans are in
    /// the session's source followed by the line.
    pub module: Option<Module>,
    /// Where the line starts in the combined text.
    pub offset: usize,
    /// The diagnostics of the files the line loaded, then the line's
    /// own; the line checks exactly when it has none of its own.
    pub diagnostics: Vec<Diagnostic>,
    /// Present when the combined module resolved.
    pub resolved: Option<Resolved>,
    /// Present when the combined module resolved and typed.
    pub typed: Option<Typed>,
    /// Open entries left by this line.
    pub checks: Vec<crate::typed::Check>,
    /// Entries of this line the compile phase proved, with their values.
    pub settled: Vec<crate::check::Settled>,
    /// Indexed backend input, present only for a diagnostic-free line.
    pub unit: Option<crate::hir::Unit>,
    /// Present when the line was accepted.
    pub accepted: Option<Accepted>,
}

impl Report {
    fn syntax(errors: Vec<syntax::Error>, offset: usize) -> Self {
        let diagnostics = errors
            .into_iter()
            .map(|error| {
                Diagnostic::Syntax(syntax::Error {
                    span: local(error.span, offset),
                    ..error
                })
            })
            .collect();
        Self {
            warnings: Vec::new(),
            module: None,
            offset,
            diagnostics,
            resolved: None,
            typed: None,
            checks: Vec::new(),
            settled: Vec::new(),
            unit: None,
            accepted: None,
        }
    }

    /// The line's own entries of [`Report::module`].
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        let Some(module) = &self.module else {
            return &[];
        };
        let first = module.entries.partition_point(|entry| {
            let start = match entry {
                Entry::Item(item) => item.span.start,
                Entry::Line(id) => module.expr(*id).map_or(0, |e| e.span.start),
            };
            start < self.offset
        });
        &module.entries[first..]
    }
}

#[doc(no_inline)]
pub use crate::check::Error as Diagnostic;

impl Session {
    #[must_use]
    pub const fn new(declarations: Declarations) -> Self {
        Self {
            declarations,
            source: String::new(),
            lines: Vec::new(),
            frame: Frame::EMPTY,
            files: Files::Owned(Vec::new()),
            absent: Vec::new(),
            pending: None,
            strict: false,
            compile_budget: crate::check::COMPILE_BUDGET,
            index: None,
            settled: Vec::new(),
            declared: FileCache::new(),
            accepted: 0,
            last: None,
            withdrawn: alloc::collections::BTreeSet::new(),
        }
    }

    /// Start an empty session with an immutable prepared source context.
    /// Clones and queries retain it; replacing it requires a fresh session.
    #[must_use]
    pub fn with_prepared(prepared: crate::library::Prepared) -> Self {
        let mut session = Self::new(prepared.declarations().clone());
        session.files = Files::Prepared(prepared.clone());
        session.declared = FileCache::with_prepared(prepared);
        session
    }

    /// Reject open implicit entries in subsequent units; explicit gates
    /// remain allowed. Accepted lines retain their earlier checks.
    pub const fn strict(&mut self, enabled: bool) {
        self.strict = enabled;
    }

    /// The charge units each compile-time evaluation of subsequent units
    /// may spend; exhausted means open.
    pub const fn compile_budget(&mut self, units: u64) {
        self.compile_budget = units;
    }

    /// Open checks of accepted lines, or of the latest binding named `name`.
    #[must_use]
    pub fn checks(&self, name: Option<&str>) -> Vec<crate::typed::Check> {
        self.select(name, |line| &self.frame.lines()[line].typed.checks, |c| c)
            .into_iter()
            .cloned()
            .collect()
    }

    /// Entries the compile phase proved in accepted lines, or in the
    /// latest binding named `name`.
    #[must_use]
    pub fn settled(&self, name: Option<&str>) -> Vec<crate::check::Settled> {
        self.select(name, |line| &self.settled[line], |s| &s.check)
            .into_iter()
            .cloned()
            .collect()
    }

    /// The items of accepted lines whose check is of the latest binding
    /// named `name`, or every item, once per place and limit.
    fn select<'a, T>(
        &'a self,
        name: Option<&str>,
        items: impl Fn(usize) -> &'a [T],
        check_of: fn(&T) -> &crate::typed::Check,
    ) -> Vec<&'a T> {
        let local_site = name
            .and_then(|name| self.frame.accepted.values.get(name))
            .and_then(|target| {
                if let resolve::Target::Local { site } = target {
                    Some(*site)
                } else {
                    None
                }
            });
        let file_binding = name.and_then(|name| {
            let (head, member) = name.split_once('.')?;
            let resolve::Target::Module(origin @ resolve::Origin::File(stem)) =
                self.frame.accepted.values.get(head)?
            else {
                return None;
            };
            let (_, module) = self.files.iter().find(|(n, _)| n == stem)?;
            module.entries.iter().find_map(|entry| {
                let Entry::Line(id) = entry else { return None };
                let expr = module.expr(*id)?;
                let ExprKind::Bind { pattern, .. } = expr.kind else {
                    return None;
                };
                let crate::ast::PatternKind::Name(n) =
                    &module.pattern(pattern)?.kind
                else {
                    return None;
                };
                (n.segments.last().is_some_and(|n| n == member))
                    .then_some((origin, expr.span))
            })
        });
        let mut seen = alloc::collections::BTreeSet::new();
        self.frame
            .accepted
            .modules()
            .iter()
            .enumerate()
            .flat_map(|(index, module)| {
                let span = local_site.and_then(|site| {
                    module.entries.iter().find_map(|entry| {
                        let Entry::Line(id) = entry else { return None };
                        let expr = module.expr(*id)?;
                        let ExprKind::Bind { pattern, .. } = expr.kind else {
                            return None;
                        };
                        (module.pattern(pattern)?.span == site)
                            .then_some(expr.span)
                    })
                });
                items(index).iter().filter(move |item| {
                    let check = check_of(item);
                    name.is_none()
                        || (check.place_origin == resolve::Origin::This
                            && span
                                .is_some_and(|span| within(check.place, span)))
                        || file_binding.is_some_and(|(origin, span)| {
                            &check.place_origin == origin
                                && within(check.place, span)
                        })
                })
            })
            .filter(|item| {
                let check = check_of(item);
                seen.insert((
                    check.place_origin.clone(),
                    check.place,
                    check.place_kind.clone(),
                    check.limit_origin.clone(),
                    check.limit,
                ))
            })
            .collect()
    }

    /// The accepted lines, each followed by a blank line: the text
    /// before a new line's [`Report::offset`].
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Accepted compilation units in order, preserving embedded blank lines.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(|(text, _)| text.as_str())
    }

    /// Check a line and accept it when it has no diagnostic. A line still
    /// awaiting a reply is abandoned.
    ///
    /// Run every accepted line in order on the same machine: later lines
    /// rely on values and member bodies delivered by earlier ones.
    /// Run the lines before checking one that writes an `impl`: they
    /// would use its members, or panic.
    pub fn line(&mut self, text: &str) -> Outcome<Report> {
        self.start(text, true, None)
    }

    /// Take back the line accepted last, whether its run completed or
    /// Faulted: the session is then as if the line had not been given.
    /// `None`, and no change, when another line was accepted after it or
    /// it was already withdrawn. What it returns tells a machine which
    /// values to forget.
    pub fn withdraw(&mut self, line: Accepted) -> Option<Withdrawn> {
        let last = self.last.take_if(|last| last.serial == line.serial)?;
        self.pending = None;
        self.withdrawn.extend(last.frame.names().map(String::from));
        self.frame.withdraw(last.frame);
        if let Some((_, start)) = self.lines.pop() {
            self.source.truncate(start);
        }
        self.settled.pop();
        self.withdraw_files(&last.loaded, last.prepared);
        self.absent = last.absent;
        let line = resolve::Origin::Line(self.lines.len());
        self.declared.forget(|origin| *origin == line);
        // A line with no unit was never emitted, so nothing ran.
        let (definitions, modules, tests) =
            match (last.journal, self.index.as_mut()) {
                (Some(journal), Some(index)) => {
                    let (definitions, modules) = journal.before();
                    let tests = journal.tests_before();
                    index.withdraw(journal);
                    (definitions, modules, tests)
                }
                _ => (usize::MAX, usize::MAX, usize::MAX),
            };
        Some(Withdrawn {
            definitions,
            modules,
            tests,
        })
    }

    /// Whether a withdrawn line bound `name`: a later line naming it
    /// gets the ordinary "unknown name" (or "unknown type"), which a
    /// host may word with this.
    #[must_use]
    pub fn withdrawn(&self, name: &str) -> bool {
        self.withdrawn.contains(name)
    }

    fn withdraw_files(
        &mut self,
        loaded: &[String],
        prepared: Option<crate::library::Prepared>,
    ) {
        self.files.withdraw(loaded, prepared);
        self.declared.forget(|origin| {
            matches!(origin, resolve::Origin::File(stem)
                if loaded.contains(stem))
        });
    }

    /// Check a line without accepting it. An expression line is
    /// generalized, not defaulted: its scheme is the line's
    /// [`Typed::binding`].
    pub fn query(&mut self, text: &str) -> Outcome<Report> {
        self.start(text, false, None)
    }

    /// Answer the last request and resume the line that made it.
    ///
    /// # Panics
    /// If no line awaits a reply.
    pub fn reply(&mut self, reply: Reply) -> Outcome<Report> {
        self.reply_with_context(reply, None)
    }
}

/// Each part of [`Session::admission_copy_size`], removed alone, lowers
/// the size by exactly what it held, worked out from what the test fed.
#[cfg(test)]
mod admission_copy_size_tests;
#[cfg(test)]
mod compile_dispatch_tests;
#[cfg(test)]
mod lowering_shape_completion_tests;
#[cfg(test)]
#[path = "session/nonowner_discovery_tests.rs"]
mod nonowner_discovery;
#[cfg(test)]
#[path = "session/publication_materialization_proof_tests.rs"]
mod publication_materialization_proof;
#[cfg(test)]
mod shared_files_tests;
#[cfg(test)]
mod vm_resource_cache_tests;
#[cfg(test)]
mod written_member_tests;
