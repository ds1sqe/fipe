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

use crate::{
    ast::{Entry, Module},
    check::{local, within},
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    frame::Frame,
    infer,
    lex::{lex, Lexed},
    parse::{self, parse},
    resolve::{self, Resolved},
    token::Span,
    typed::Typed,
    types::Subst,
};
use alloc::{string::String, vec::Vec};

type Lowered = (
    crate::ir::Unit,
    Vec<crate::check::Settled>,
    Option<crate::check::lower::Journal>,
);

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

/// Accepted lines are joined by a blank line in the session's source,
/// the text their spans are in.
mod docs;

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
    index: Option<crate::check::lower::Index>,
    /// The entries the compile phase proved, by accepted line.
    settled: Vec<Vec<crate::check::Settled>>,
    /// The declared expressions and values typed so far, shared by
    /// every later line: a declaration module, an accepted line or a
    /// loaded file never changes within a session.
    declared: infer::files::FileCache,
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

/// What a withdrawn line had added to the tables: the values and module
/// inits a machine forgets with [`crate::vm::Machine::withdraw`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Withdrawn {
    pub(crate) definitions: usize,
    pub(crate) modules: usize,
    pub(crate) tests: usize,
}

/// The last accepted line's undo.
#[derive(Clone, Debug)]
pub(crate) struct Last {
    serial: u64,
    frame: crate::frame::Undo,
    /// The index's journal; `None` when the line had no unit.
    journal: Option<crate::check::lower::Journal>,
    /// The files the line loaded.
    loaded: Vec<String>,
    /// Restore sharing if this line was the first to append a raw file.
    prepared: Option<crate::library::Prepared>,
    /// The absent stems before the line.
    absent: Vec<String>,
}

impl Clone for Session {
    fn clone(&self) -> Self {
        let index = self.index.as_ref().map(crate::check::lower::Index::fork);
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
    pub unit: Option<crate::ir::Unit>,
    /// Present when the line was accepted.
    pub accepted: Option<Accepted>,
}

impl Report {
    fn syntax(errors: Vec<parse::Error>, offset: usize) -> Self {
        let diagnostics = errors
            .into_iter()
            .map(|error| {
                Diagnostic::Syntax(parse::Error {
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

pub use crate::check::Error as Diagnostic;

impl Session {
    #[must_use]
    pub const fn new(declarations: Declarations) -> Self {
        Self {
            declarations,
            source: String::new(),
            lines: Vec::new(),
            frame: Frame {
                lines: Vec::new(),
                values: alloc::collections::BTreeMap::new(),
                types: alloc::collections::BTreeMap::new(),
                locals: alloc::collections::BTreeMap::new(),
                facts: alloc::collections::BTreeMap::new(),
                impls: alloc::collections::BTreeMap::new(),
                members: alloc::collections::BTreeMap::new(),
                constructors: alloc::collections::BTreeMap::new(),
                weak: Subst::from_bindings(Vec::new()),
            },
            files: Files::Owned(Vec::new()),
            absent: Vec::new(),
            pending: None,
            strict: false,
            compile_budget: crate::check::COMPILE_BUDGET,
            index: None,
            settled: Vec::new(),
            declared: infer::files::FileCache::new(),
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
        session.declared = infer::files::FileCache::with_prepared(prepared);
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
        self.select(name, |line| &self.frame.lines[line].typed.checks, |c| c)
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
            .and_then(|name| self.frame.values.get(name))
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
                self.frame.values.get(head)?
            else {
                return None;
            };
            let (_, module) = self.files.iter().find(|(n, _)| n == stem)?;
            module.entries.iter().find_map(|entry| {
                let Entry::Line(id) = entry else { return None };
                let expr = module.expr(*id)?;
                let crate::ast::ExprKind::Bind { pattern, .. } = expr.kind
                else {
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
            .lines
            .iter()
            .enumerate()
            .flat_map(|(index, line)| {
                let span = local_site.and_then(|site| {
                    line.module.entries.iter().find_map(|entry| {
                        let Entry::Line(id) = entry else { return None };
                        let expr = line.module.expr(*id)?;
                        let crate::ast::ExprKind::Bind { pattern, .. } =
                            expr.kind
                        else {
                            return None;
                        };
                        (line.module.pattern(pattern)?.span == site)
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

    /// Private access for the source-owning checked boundary. A public Report or
    /// checked diagnostic view must never expose this session's indexed alias.
    pub(crate) fn admission_tables(
        &self,
    ) -> Option<core::cell::Ref<'_, crate::ir::Tables>> {
        self.index.as_ref().map(crate::check::lower::Index::tables)
    }

    pub(crate) fn admission_sources(
        &self,
    ) -> crate::library::SourceContext<'_> {
        self.declared.sources(&self.files)
    }

    #[cfg(test)]
    pub(crate) fn admission_files(&self) -> &[(String, Module)] {
        &self.files
    }

    pub(crate) const fn admission_declarations(&self) -> &Declarations {
        &self.declarations
    }

    pub(crate) fn admission_waiting(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.waiting.is_some())
    }

    pub(crate) const fn admission_take_last(&mut self) -> Option<Last> {
        self.last.take()
    }
    pub(crate) fn admission_restore_last(&mut self, last: Option<Last>) {
        self.last = last;
    }

    pub(crate) fn admission_abandon(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.withdraw_files(&pending.loaded, pending.prepared);
            self.absent = pending.absent_before;
            self.declared.end_unit();
        }
    }

    /// Build the exact immutable post-Journal catalog without consuming Last.
    /// The caller has already checked its private producer-bound accepted ticket.
    pub(crate) fn admission_withdraw_preview(
        &self,
        line: Accepted,
        checkpoint: Option<&Last>,
        limits: crate::admission::Limits,
        meter: &alloc::rc::Rc<crate::admission::RunMeter>,
    ) -> Result<
        Option<crate::admission::producer::WithdrawalPreview>,
        crate::admission::PrepareError,
    > {
        use crate::admission::{
            producer::{prepare_error, Copier, TableCopy, WithdrawalPreview},
            PrepareError,
        };
        let Some(last) = checkpoint
            .or(self.last.as_ref())
            .filter(|last| last.serial == line.serial)
        else {
            return Ok(None);
        };
        let copier = Copier {
            meter: alloc::rc::Rc::clone(meter),
        };
        let tables = match (self.index.as_ref(), last.journal.as_ref()) {
            (Some(index), Some(journal)) => {
                index.admission_preview(journal, &copier)
            }
            (Some(index), None) => {
                copier.tables(&index.tables()).map(TableCopy)
            }
            (None, _) => {
                copier.tables(&crate::ir::Tables::default()).map(TableCopy)
            }
        }
        .map_err(|bound| PrepareError::LimitExceeded { bound })?;
        let mut loaded = last.loaded.clone();
        if let Some(pending) = &self.pending {
            loaded.extend_from_slice(&pending.loaded);
        }
        let files = crate::infer::interface::copy_files_without(
            &self.files,
            &loaded,
            limits,
            alloc::rc::Rc::clone(meter),
        )
        .map_err(|error| prepare_error(error, meter))?;
        let end = self
            .lines
            .last()
            .map_or(self.source.len(), |(_, start)| *start);
        let source = &self.source[..end];
        meter
            .work(u64::try_from(source.len()).unwrap_or(u64::MAX))
            .map_err(|bound| PrepareError::LimitExceeded { bound })?;
        Ok(Some(WithdrawalPreview {
            tables,
            files,
            source: String::from(source),
        }))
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
    /// Lines may be checked ahead of their runs.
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

    pub(crate) fn admission_line(
        &mut self,
        text: &str,
        context: &crate::admission::producer::CompileContext,
    ) -> Outcome<Report> {
        self.start(text, true, Some(context))
    }
    pub(crate) fn admission_query(
        &mut self,
        text: &str,
        context: &crate::admission::producer::CompileContext,
    ) -> Outcome<Report> {
        self.start(text, false, Some(context))
    }
    /// What [`Clone`] duplicates, for the query that copies the session to
    /// pay for: `(bytes, entries)`, each held once.
    ///
    /// Bytes are the text the session holds: the source and its lines,
    /// each declaration module's and loaded file's text, the absent and
    /// withdrawn names, and a waiting line's text, stems and file errors'
    /// stems. A line's module adds no bytes: its text is already counted
    /// once in the lines, and its spans are offsets into the whole source.
    ///
    /// Entries are the parsed nodes of every line, file and declaration
    /// module, the frame's bindings, the declared cache, the settled
    /// entries, the table nodes and a waiting line's file errors.
    ///
    /// Types are unshared trees, which `Clone` copies node by node, and a
    /// line's types can be far larger than its parse: `(a, a)` doubles
    /// the type of `a`. So entries also count the type nodes of each
    /// line's expressions and bindings, of the frame's bindings and of
    /// the weak variables. The other types a line's typing holds (its
    /// calls' instantiations, its schemes before freezing) are copies of
    /// or parts of those, and its resolution grows with its parse. The
    /// last line's undo holds what that line replaced in the frame.
    pub(crate) fn admission_copy_size(&self) -> (usize, usize) {
        let nodes = |m: &Module| {
            m.entries.len()
                + m.expressions.len()
                + m.patterns.len()
                + m.types.len()
        };
        let declarations = &self.declarations;
        // Declaration modules and files are parsed from their own text, so
        // a span end is the module's size.
        let own = core::iter::once(&declarations.prelude)
            .chain(&declarations.commands)
            .chain(&declarations.modules)
            .map(|n| &n.module)
            .chain(self.files.iter().map(|(_, m)| m));
        let (mut bytes, mut entries) = (self.source.len(), 0usize);
        for m in own {
            bytes = bytes.saturating_add(m.span.end);
            entries = entries.saturating_add(nodes(m));
        }
        let scheme = |s: &crate::types::Scheme| type_nodes(&s.ty);
        for line in &self.frame.lines {
            let expressions = line.typed.expressions.iter().flatten();
            let bindings = line.typed.bindings.iter().flatten().map(scheme);
            entries = expressions.map(type_nodes).chain(bindings).fold(
                entries.saturating_add(nodes(&line.module)),
                usize::saturating_add,
            );
        }
        let locals = self.frame.locals.values().map(|local| {
            scheme(&local.scheme) + local.owner.as_ref().map_or(0, type_nodes)
        });
        let weak = self.frame.weak.bindings().iter().flatten().map(type_nodes);
        entries = locals.chain(weak).fold(entries, usize::saturating_add);
        let mut held = |text: &String| bytes = bytes.saturating_add(text.len());
        self.absent
            .iter()
            .chain(&self.withdrawn)
            .for_each(&mut held);
        self.lines.iter().map(|(text, _)| text).for_each(&mut held);
        if let Some(p) = &self.pending {
            held(&p.text);
            p.waiting.iter().chain(&p.absent).for_each(&mut held);
            p.loaded.iter().chain(&p.absent_before).for_each(&mut held);
            for error in &p.errors {
                if let Diagnostic::File { stem, .. } = error {
                    held(stem);
                }
            }
            entries = entries.saturating_add(p.errors.len());
        }
        let frame = &self.frame;
        let declared = &self.declared;
        let counts = [
            frame.values.len(),
            frame.types.len(),
            frame.locals.len(),
            frame.facts.len(),
            frame.impls.len(),
            frame.members.len(),
            frame.constructors.len(),
            declared.expressions.borrow().len(),
            declared.values.borrow().len(),
            self.settled.iter().map(Vec::len).sum(),
            self.admission_tables().map_or(0, |t| t.nodes.len()),
        ];
        let entries = counts.iter().fold(entries, |n, c| n.saturating_add(*c));
        (bytes, entries)
    }
    pub(crate) fn admission_reply(
        &mut self,
        reply: Reply,
        context: &crate::admission::producer::CompileContext,
    ) -> Outcome<Report> {
        self.reply_with_context(reply, Some(context))
    }
    fn reply_with_context(
        &mut self,
        reply: Reply,
        context: Option<&crate::admission::producer::CompileContext>,
    ) -> Outcome<Report> {
        let mut pending = self.pending.take().expect("no line awaits a reply");
        let stem = pending.waiting.take().expect("no request is pending");
        match reply {
            Reply::File(Some(text)) => match parse(lex(&text)) {
                Ok(module) => {
                    self.absent.retain(|name| *name != stem);
                    self.files.push((stem.clone(), module));
                    pending.loaded.push(stem);
                }
                Err(errors) => {
                    pending.errors.extend(errors.into_iter().map(|error| {
                        Diagnostic::File {
                            stem: stem.clone(),
                            error,
                        }
                    }));
                    pending.absent.push(stem);
                }
            },
            Reply::File(None) => pending.absent.push(stem),
            Reply::Value(_) => panic!("a file request takes a file reply"),
        }
        for stem in &pending.absent {
            if !self.absent.contains(stem) {
                self.absent.push(stem.clone());
            }
        }
        self.step(pending, context)
    }

    fn start(
        &mut self,
        text: &str,
        accept: bool,
        context: Option<&crate::admission::producer::CompileContext>,
    ) -> Outcome<Report> {
        if context.is_some() {
            self.admission_abandon();
        } else {
            self.pending = None;
        }
        self.step(
            Pending {
                text: String::from(text),
                accept,
                waiting: None,
                absent: Vec::new(),
                errors: Vec::new(),
                loaded: Vec::new(),
                prepared: match &self.files {
                    Files::Prepared(prepared) => Some(prepared.clone()),
                    Files::Owned(_) => None,
                },
                absent_before: self.absent.clone(),
            },
            context,
        )
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one session line's ordered stages share the pending state"
    )]
    fn step(
        &mut self,
        mut pending: Pending,
        context: Option<&crate::admission::producer::CompileContext>,
    ) -> Outcome<Report> {
        let offset = self.source.len();
        let module =
            match parse::parse_line(shifted(lex(&pending.text), offset)) {
                Ok(module) => module,
                Err(errors) => {
                    return Outcome::Done(Report::syntax(errors, offset))
                }
            };
        if let Some(stem) = self.missing(&module, &pending.absent) {
            pending.waiting = Some(stem.clone());
            self.pending = Some(pending);
            return Outcome::Request(Request::File { stem });
        }
        self.declared.end_unit();
        let cache = &self.declared;
        let mut diagnostics = core::mem::take(&mut pending.errors);
        for stem in &pending.loaded {
            diagnostics.extend(crate::check::file_errors(
                stem,
                &self.declarations,
                &self.files,
                cache,
            ));
        }
        let files = diagnostics.len();
        let checked = crate::check::stages(
            &module,
            &self.declarations,
            &self.files,
            Some(&self.frame),
            cache,
            crate::check::Options {
                strict: self.strict,
                compile_budget: self.compile_budget,
            },
            (
                if pending.accept { usize::MAX } else { offset },
                offset,
                None,
            ),
        );
        diagnostics.extend(checked.diagnostics);
        let resolved = checked.resolved;
        let mut typed = checked.typed;
        let files_valid = cache.files.borrow().values().all(|file| {
            file.resolve_errors.is_empty() && file.type_errors.is_empty()
        });
        let mut settled = Vec::new();
        let mut journal = None;
        let unit = if diagnostics.is_empty() && files_valid {
            if let (Some(resolved), Some(typed)) = (&resolved, &mut typed) {
                match self.lower(
                    &module,
                    resolved,
                    typed,
                    offset,
                    pending.accept,
                    context,
                ) {
                    Ok(Some((unit, proved, kept))) => {
                        settled = proved;
                        journal = kept;
                        Some(unit)
                    }
                    Ok(None) => None,
                    Err(errors) => {
                        diagnostics.extend(errors);
                        None
                    }
                }
            } else {
                None
            }
        } else {
            None
        };
        let checks = typed
            .as_ref()
            .map_or_else(Vec::new, |typed| typed.checks.clone());
        let accepted = match (&resolved, &typed) {
            (Some(resolved), Some(typed))
                if pending.accept
                    && diagnostics.len() == files
                    && (context.is_none() || files == 0)
                    && context.is_none_or(|context| !context.is_failed()) =>
            {
                let checked = (&module, resolved, typed);
                Some(self.accept(pending, checked, settled.clone(), journal))
            }
            _ => {
                // InvalidDeclarations: undo; invalid loaded context.
                // InvalidSource: undo; the attempt cannot be published.
                // LimitExceeded: undo here; initial charges keep requests.
                // RevisionExhausted: undo; publication cannot advance.
                // InvalidState: keep; the reply was not consumed.
                // InvalidTicket: keep; withdrawal has not started.
                // File errors undo the graph; valid line errors retain it.
                if context
                    .is_some_and(|context| files != 0 || context.is_failed())
                {
                    self.withdraw_files(&pending.loaded, pending.prepared);
                    self.absent = pending.absent_before;
                }
                None
            }
        };
        self.declared.end_unit();
        Outcome::Done(Report {
            warnings: report_warnings(typed.as_ref(), offset),
            module: Some(module),
            offset,
            diagnostics,
            resolved,
            typed,
            checks,
            settled,
            unit,
            accepted,
        })
    }

    /// Lower a checked line and run the compile phase over it.
    fn lower(
        &mut self,
        module: &Module,
        resolved: &Resolved,
        typed: &mut Typed,
        offset: usize,
        accept: bool,
        context: Option<&crate::admission::producer::CompileContext>,
    ) -> Result<Option<Lowered>, Vec<Diagnostic>> {
        // An accepted line is emitted into the session's index, journaled
        // so a refusal by the compile phase undoes it; a query owns a copy.
        let lines = self.frame.lines.len();
        let empty = crate::check::lower::Index::default();
        let reader = self.index.as_ref().unwrap_or(&empty);
        if let Some(context) = context {
            let charged = (|| {
                for shape in &typed.shapes {
                    context.meter().work(1)?;
                    context.meter().edges(shape.parameter_kinds.len())?;
                }
                Ok::<_, crate::admission::RunBound>(())
            })();
            if let Err(bound) = charged {
                context.failed(crate::admission::PrepareError::LimitExceeded {
                    bound,
                });
                return Err(Vec::new());
            }
        }
        let Some(prepared) = reader.prepare(
            (module, resolve::Origin::Line(lines)),
            resolved.clone(),
            typed.clone(),
            &self.declarations,
            &self.files,
            &self.declared,
        ) else {
            return Ok(None);
        };
        if let Some(context) = context {
            if let Err(bound) =
                crate::check::lower::Index::precharge_shape_roles(
                    &prepared,
                    context.meter(),
                )
            {
                context.failed(crate::admission::PrepareError::LimitExceeded {
                    bound,
                });
                return Err(Vec::new());
            }
        }
        let index = self.index.get_or_insert_with(Default::default);
        index.capture_instantiations(
            context
                .map(crate::admission::producer::CompileContext::shared_meter),
        );
        let mut query;
        let index = if accept {
            index.begin();
            index
        } else {
            query = index.fork();
            &mut query
        };
        index.session(lines, typed);
        let first = index.tables().nodes.len();
        let mut unit = index.emit_prepared(prepared);
        let written_members = index.take_written_members();
        let origins: Vec<_> = index
            .origins()
            .into_iter()
            .map(|origin| {
                if origin == resolve::Origin::Line(lines) {
                    resolve::Origin::This
                } else {
                    origin
                }
            })
            .collect();
        let judged = self.judge(
            &mut unit,
            first,
            (module, resolved),
            typed,
            (offset, &origins),
            context,
        );
        unit.written_members = (!written_members.is_empty())
            .then(|| alloc::rc::Rc::new(written_members));
        let mut journal = None;
        if accept {
            let index = self.index.as_mut().expect("the session's index");
            if judged.is_ok()
                && context.is_none_or(|context| !context.is_failed())
            {
                journal = Some(index.commit());
            } else {
                index.rollback();
            }
        }
        judged.map(|settled| Some((unit, settled, journal)))
    }

    /// Run the compile phase over an emitted line and apply what it
    /// decided to the line's typing; its check errors refuse the line.
    fn judge(
        &self,
        unit: &mut crate::ir::Unit,
        first: usize,
        (module, resolved): (&Module, &Resolved),
        typed: &mut Typed,
        (offset, origins): (usize, &[resolve::Origin]),
        context: Option<&crate::admission::producer::CompileContext>,
    ) -> Result<Vec<crate::check::Settled>, Vec<Diagnostic>> {
        let demands = crate::check::demands(module, typed);
        let phase = match context {
            Some(context) => crate::check::evaluate::run_checked(
                unit,
                first,
                self.compile_budget,
                &demands,
                origins,
                crate::check::evaluate::Checked {
                    context,
                    declarations: &self.declarations,
                    sources: self.admission_sources(),
                },
            ),
            None => crate::check::evaluate::run(
                unit,
                first,
                self.compile_budget,
                &demands,
                origins,
            ),
        }
        .map_err(|errors| {
            errors
                .into_iter()
                .map(|error| relocated(error, offset))
                .collect::<Vec<_>>()
        })?;
        let settled = crate::check::settle(typed, module, &phase, origins);
        let frame = &self.frame;
        let mut errors = crate::check::unsettled(
            typed,
            |origin, span| match origin {
                resolve::Origin::This => {
                    crate::check::timed_compile(module, resolved, span)
                }
                resolve::Origin::Line(line) => {
                    frame.lines.get(*line).is_some_and(|line| {
                        crate::check::timed_compile(
                            &line.module,
                            &line.resolved,
                            span,
                        )
                    })
                }
                _ => false,
            },
            offset,
        );
        errors.extend(crate::check::open_errors(
            &typed.checks,
            self.strict,
            offset,
            true,
        ));
        if errors.is_empty() {
            Ok(settled)
        } else {
            Err(errors)
        }
    }

    /// Keep a checked line, with what undoes it until the next one.
    fn accept(
        &mut self,
        pending: Pending,
        (module, resolved, typed): (&Module, &Resolved, &Typed),
        settled: Vec<crate::check::Settled>,
        journal: Option<crate::check::lower::Journal>,
    ) -> Accepted {
        let frame = self.frame.accept(module.clone(), resolved.clone(), typed);
        self.lines.push((pending.text.clone(), self.source.len()));
        self.source.push_str(&pending.text);
        self.source.push_str(SEPARATOR);
        self.settled.push(settled);
        let serial = self.accepted;
        self.accepted += 1;
        self.last = Some(Last {
            serial,
            frame,
            journal,
            loaded: pending.loaded,
            prepared: pending.prepared,
            absent: pending.absent_before,
        });
        Accepted { serial }
    }

    /// The first `use`d module that is neither a host module, nor loaded,
    /// nor answered absent. A use written in this line retries its imports.
    fn missing(&self, module: &Module, absent: &[String]) -> Option<String> {
        let retry = self.imports(module);
        let scopes = core::iter::once((None, module, Some(&self.frame))).chain(
            self.files
                .iter()
                .map(|(key, file)| (Some(key.as_str()), file, None)),
        );
        for (home, module, frame) in scopes {
            for key in self.source_imports(module, home, frame) {
                if self.files.iter().any(|(file, _)| file == &key)
                    || absent.contains(&key)
                    || (self.absent.contains(&key) && !retry.contains(&key))
                {
                    continue;
                }
                return Some(key);
            }
        }
        None
    }
    fn source_imports(
        &self,
        module: &Module,
        home: Option<&str>,
        frame: Option<&Frame>,
    ) -> Vec<String> {
        resolve::imported_modules_sources(
            module,
            &self.declarations,
            self.declared.sources(&self.files),
            home,
            frame,
        )
        .into_iter()
        .filter_map(|(root, _)| {
            if !root.starts_with("self.")
                && self.declarations.get_module(&root).is_some()
            {
                None
            } else {
                resolve::module_key(home, &root)
            }
        })
        .collect()
    }

    fn imports(&self, module: &Module) -> alloc::collections::BTreeSet<String> {
        let mut stems = alloc::collections::BTreeSet::new();
        let mut pending = alloc::vec![(None, module, Some(&self.frame))];
        while let Some((home, module, frame)) = pending.pop() {
            for key in self.source_imports(module, home, frame) {
                if !stems.insert(key.clone()) {
                    continue;
                }
                if let Some((key, file)) =
                    self.files.iter().find(|(name, _)| name == &key)
                {
                    pending.push((Some(key.as_str()), file, None));
                }
            }
        }
        stems
    }
}

/// A compile-phase diagnostic moved into the line's text.
fn relocated(error: crate::check::Error, offset: usize) -> Diagnostic {
    match error {
        Diagnostic::Compile {
            origin,
            span,
            what,
            reason,
        } => Diagnostic::Compile {
            span: if origin == resolve::Origin::This {
                local(span, offset)
            } else {
                span
            },
            origin,
            what,
            reason,
        },
        other => other,
    }
}

/// Tokens of a line placed at `offset` in the session's text, so every
/// site in the session is distinct.
fn shifted(mut lexed: Lexed, offset: usize) -> Lexed {
    let shift = |span: &mut Span| {
        span.start += offset;
        span.end += offset;
    };
    for comment in &mut lexed.comments {
        shift(comment);
    }
    for line in &mut lexed.doc_lines {
        shift(&mut line.source);
    }
    for token in &mut lexed.tokens {
        shift(&mut token.span);
    }
    for error in &mut lexed.errors {
        shift(&mut error.span);
    }
    lexed
}

fn report_warnings(
    typed: Option<&Typed>,
    offset: usize,
) -> Vec<crate::typed::Warning> {
    typed.map_or_else(Vec::new, |typed| {
        typed
            .warnings
            .iter()
            .map(|warning| crate::typed::Warning {
                span: local(warning.span, offset),
                style: warning.style,
            })
            .collect()
    })
}

#[cfg(test)]
mod shared_files_tests {
    use super::*;
    use crate::{
        library::{self, Binding, Limits, Prepared, Source},
        value::Value,
        vm::Machine,
    };

    fn prepared() -> Prepared {
        library::prepare_bound(
            &[
                Source {
                    name: "owner",
                    text: "pub use leaf.value",
                    dependencies: &["target"],
                },
                Source {
                    name: "target",
                    text: "pub value = 7",
                    dependencies: &[],
                },
            ],
            &["owner"],
            &Declarations::new(),
            Limits {
                modules: 4,
                source_bytes: 1024,
            },
            &[Binding {
                owner: "owner",
                local: "leaf",
                target: "target",
            }],
        )
        .unwrap()
    }

    fn done(outcome: Outcome<Report>) -> Report {
        let Outcome::Done(report) = outcome else {
            panic!("unexpected request: {outcome:?}");
        };
        report
    }

    fn load(session: &mut Session, text: &str) -> Report {
        assert_eq!(
            session.line("use raw\nraw.value + owner.value"),
            Outcome::Request(Request::File { stem: "raw".into() })
        );
        done(session.reply(Reply::File(Some(text.into()))))
    }

    fn run(machine: &mut Machine, report: &Report, expected: Value) {
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(
            machine
                .run(&crate::compile::compile(report.unit.as_ref().unwrap())),
            Outcome::Done(Ok(expected))
        );
    }

    #[test]
    fn prepared_sessions_and_clones_share_the_original_module_allocation() {
        let prepared = prepared();
        let mut session = Session::with_prepared(prepared.clone());
        let cloned = session.clone();
        assert_eq!(session.files.as_ptr(), prepared.modules().as_ptr());
        assert_eq!(cloned.files.as_ptr(), prepared.modules().as_ptr());
        let line = done(session.line("use owner"));
        assert!(session.withdraw(line.accepted.unwrap()).is_some());
        assert_eq!(session.files.as_ptr(), prepared.modules().as_ptr());
    }

    #[test]
    fn raw_append_copies_the_prepared_prefix_and_isolates_other_sessions() {
        let prepared = prepared();
        let original = prepared.modules().to_vec();
        let mut session = Session::with_prepared(prepared.clone());
        assert!(done(session.line("use owner")).diagnostics.is_empty());
        let other = Session::with_prepared(prepared.clone());
        let cloned = session.clone();
        let report = load(&mut session, "pub value = 11");
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_ne!(session.files.as_ptr(), prepared.modules().as_ptr());
        assert_eq!(&session.files[..original.len()], original);
        assert_eq!(session.files.last().unwrap().0, "raw");
        assert_eq!(prepared.modules(), original);
        for untouched in [other, cloned] {
            assert_eq!(untouched.files.as_ptr(), prepared.modules().as_ptr());
            assert_eq!(&*untouched.files, original);
        }
    }

    #[test]
    fn missing_and_unparsable_replies_keep_prepared_bodies_shared() {
        let prepared = prepared();
        for reply in [None, Some("pub value = |".into())] {
            let mut session = Session::with_prepared(prepared.clone());
            assert!(matches!(session.line("use raw"), Outcome::Request(_)));
            assert!(!done(session.reply(Reply::File(reply)))
                .diagnostics
                .is_empty());
            assert_eq!(session.files.as_ptr(), prepared.modules().as_ptr());
        }
    }

    #[test]
    fn raw_withdrawal_and_reload_preserve_rows_values_and_file_order() {
        let prepared = prepared();
        let mut session = Session::with_prepared(prepared.clone());
        let mut machine = Machine::new(Some(100_000));
        run(&mut machine, &done(session.line("use owner")), Value::Unit);
        run(
            &mut machine,
            &done(session.line("owner.value")),
            Value::Int(7),
        );
        let report = load(&mut session, "pub value = 11");
        run(&mut machine, &report, Value::Int(18));
        machine.withdraw(&session.withdraw(report.accepted.unwrap()).unwrap());
        assert_eq!(&*session.files, prepared.modules());
        let missing = done(session.query("raw.value"));
        assert_eq!(
            missing.diagnostics,
            [Diagnostic::Resolve(resolve::Error {
                span: Span { start: 0, end: 9 },
                reason: resolve::Reason::UnknownName,
            })]
        );
        let report = load(&mut session, "pub value = 23");
        run(&mut machine, &report, Value::Int(30));
        assert_eq!(
            &session.files[..prepared.modules().len()],
            prepared.modules()
        );
        assert_eq!(session.files.last().unwrap().0, "raw");
    }
}

#[cfg(test)]
mod publication_materialization_proof {
    use super::*;
    use crate::ast::ItemKind;
    use crate::{
        infer::publication_proof::{self, Checked, Failure, Refusal},
        value::{
            resource::{ResourceDomain, ResourceType},
            Value,
        },
        vm::Machine,
    };
    use alloc::{
        collections::{BTreeMap, BTreeSet},
        format,
        rc::Rc,
    };

    const STRING_VIEW: &str =
        "pub type resource View\nimpl View {\n name: (self: Self) -> String\n}";
    const INTEGER_VIEW: &str = "pub type resource View\nimpl View {\n name: (self: Self) -> Integer\n}";
    const UNMARKED: &str =
        "pub type View\nimpl View { name: (self: Self) -> String }";
    const GENERIC: &str = "pub type resource View<T>\nimpl View<T> { name: (self: Self) -> String }";
    const INVALID: &str = "pub type resource View\nimpl View { name: (self: Self) -> MissingType }";

    #[derive(Debug)]
    enum StageError {
        Duplicate,
        Declaration(Vec<crate::decl::Error>),
        Checked(Failure),
    }

    struct Candidate {
        declarations: Declarations,
        cache: infer::files::FileCache,
        checked: Checked,
    }

    struct Receipt {
        journal: crate::check::lower::Journal,
        declarations: Declarations,
        cache: infer::files::FileCache,
    }

    struct Fixture {
        session: Session,
        machine: Machine,
        tables: Rc<core::cell::RefCell<crate::ir::Tables>>,
        original: Value,
        witness: ResourceType,
    }

    type CachedExpressions =
        BTreeMap<(resolve::Origin, usize), crate::typed::DeclaredExpression>;

    struct Snapshot {
        source: String,
        lines: usize,
        frame: String,
        serial: u64,
        last: String,
        tables: crate::ir::Tables,
        globals: Vec<(usize, Value)>,
        origins: BTreeSet<resolve::Origin>,
        expressions: CachedExpressions,
        values: Vec<CacheEntry>,
    }

    #[derive(Debug, PartialEq, Eq)]
    enum CacheValue {
        Checking,
        Failed,
        Typed(crate::types::Scheme),
    }

    #[derive(Debug, PartialEq, Eq)]
    struct CacheEntry {
        origin: resolve::Origin,
        name: String,
        value: CacheValue,
    }

    fn cache_values(
        session: &Session,
        origins: &BTreeSet<resolve::Origin>,
    ) -> Vec<CacheEntry> {
        session
            .declared
            .values
            .borrow()
            .iter()
            .filter(|((origin, _), _)| origins.contains(origin))
            .map(|((origin, name), value)| {
                let value = match value {
                    infer::files::DeclaredValue::Checking => {
                        CacheValue::Checking
                    }
                    infer::files::DeclaredValue::Failed => CacheValue::Failed,
                    infer::files::DeclaredValue::Typed(scheme) => {
                        CacheValue::Typed(scheme.clone())
                    }
                };
                CacheEntry {
                    origin: origin.clone(),
                    name: name.clone(),
                    value,
                }
            })
            .collect()
    }

    fn cache_expressions(
        session: &Session,
        origins: &BTreeSet<resolve::Origin>,
    ) -> CachedExpressions {
        session
            .declared
            .expressions
            .borrow()
            .iter()
            .filter(|((origin, _), _)| origins.contains(origin))
            .map(|(key, expression)| (key.clone(), expression.clone()))
            .collect()
    }

    fn fixture() -> Fixture {
        let mut declarations = Declarations::new();
        declarations
            .module(
                "base",
                "pub type resource BaseJson\npub load: () -> BaseJson",
            )
            .unwrap();
        declarations
            .module("old", "pub identity: Integer -> Integer = value => value")
            .unwrap();
        let mut session = Session::new(declarations);
        let Outcome::Done(report) =
            session.line("use base old\nj = base.load ()\nold.identity 7")
        else {
            panic!("no file requests");
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert!(report.accepted.is_some());
        let unit = report.unit.unwrap();
        let tables = Rc::clone(&unit.tables);
        assert!(tables.borrow().has_resources);
        let program = crate::compile::compile(&unit);
        let mut machine = Machine::new(Some(100_000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("actual load");
        };
        assert_eq!(arguments, [Value::Unit]);
        {
            let tables = machine.program().unwrap().tables.borrow();
            let called = &tables.declarations[declaration];
            assert_eq!(called.label, "load");
            assert_eq!(tables.namespaces[called.namespace], "base");
        }
        let witness = machine.pending_resource_type().unwrap();
        let original = ResourceDomain::new()
            .issue(&witness, Rc::from(&b"publication-base-entry"[..]));
        assert_eq!(
            machine.reply(&program, Reply::Value(Ok(original.clone()))),
            Outcome::Done(Ok(Value::Int(7))),
        );
        assert!(machine.globals().any(|(_, value)| value == &original));
        let old = resolve::Origin::Host("old".into());
        assert!(session.declared.expressions.borrow().iter().any(
            |((origin, _), expression)| {
                origin == &old && expression.origin == old
            },
        ));
        assert!(matches!(
            session
                .declared
                .values
                .borrow()
                .get(&(old, "identity".into())),
            Some(infer::files::DeclaredValue::Typed(_)),
        ));
        Fixture {
            session,
            machine,
            tables,
            original,
            witness,
        }
    }

    fn snapshot(fixture: &Fixture) -> Snapshot {
        let session = &fixture.session;
        let origins = ["old", "base"]
            .into_iter()
            .map(|name| resolve::Origin::Host(name.into()))
            .collect();
        Snapshot {
            source: session.source.clone(),
            lines: session.lines.len(),
            frame: format!("{:?}", session.frame),
            serial: session.accepted,
            last: format!("{:?}", session.last),
            tables: fixture.tables.borrow().clone(),
            globals: fixture
                .machine
                .globals()
                .map(|(index, value)| (index, value.clone()))
                .collect(),
            expressions: cache_expressions(session, &origins),
            values: cache_values(session, &origins),
            origins,
        }
    }

    fn original_unchanged(fixture: &Fixture, before: &Snapshot) {
        let session = &fixture.session;
        assert_eq!(
            cache_expressions(session, &before.origins),
            before.expressions
        );
        assert_eq!(cache_values(session, &before.origins), before.values);
        assert_eq!(session.source, before.source);
        assert_eq!(session.lines.len(), before.lines);
        assert_eq!(format!("{:?}", session.frame), before.frame);
        assert_eq!(session.accepted, before.serial);
        assert_eq!(format!("{:?}", session.last), before.last);
        let index = session.index.as_ref().unwrap();
        assert!(core::ptr::eq(
            &raw const *index.tables(),
            &raw const *fixture.tables.borrow(),
        ));
        assert!(fixture.tables.borrow().has_resources);
        let globals: Vec<_> = fixture
            .machine
            .globals()
            .map(|(index, value)| (index, value.clone()))
            .collect();
        assert_eq!(globals, before.globals);
        let Value::Resource(original) = &fixture.original else {
            panic!("actual original resource");
        };
        let (_, stored) = fixture
            .machine
            .globals()
            .find(|(_, value)| *value == &fixture.original)
            .unwrap();
        let Value::Resource(stored) = stored else {
            panic!("resource global");
        };
        assert!(Rc::ptr_eq(original, stored));
        assert_eq!(original.resource_type(), &fixture.witness);
        assert_eq!(
            ResourceType::registered(
                &fixture.tables.borrow(),
                "base",
                "BaseJson",
            )
            .unwrap(),
            fixture.witness,
        );
        let tables = fixture.tables.borrow();
        let old = &before.tables;
        assert_eq!(tables.meanings[..old.meanings.len()], old.meanings);
        assert_eq!(
            tables.definitions[..old.definitions.len()],
            old.definitions,
        );
        assert_eq!(
            tables.declarations[..old.declarations.len()],
            old.declarations,
        );
    }

    fn prepare(
        session: &Session,
        name: &str,
        source: &str,
    ) -> Result<Candidate, StageError> {
        if session.declarations.get_module(name).is_some() {
            return Err(StageError::Duplicate);
        }
        let mut declarations = session.declarations.clone();
        declarations
            .module(name, source)
            .map_err(StageError::Declaration)?;
        let cache = session.declared.inherit();
        let checked = publication_proof::check(&declarations, name, &cache)
            .map_err(StageError::Checked)?;
        Ok(Candidate {
            declarations,
            cache,
            checked,
        })
    }

    fn materialize(session: &mut Session, checked: &Checked) -> ResourceType {
        let index = session.index.as_mut().unwrap();
        assert!(index.tables().has_resources);
        index.begin();
        index.shapes(&checked.origin, &checked.shapes);
        let ty = index.ty(&checked.origin, &checked.owner);
        let crate::ir::Type::Meaning {
            index: meaning,
            arguments,
        } = ty
        else {
            panic!("checked nominal publication");
        };
        assert!(arguments.is_empty());
        let tables = index.tables();
        let actual = &tables.meanings[meaning];
        assert!(actual.resource && actual.parameters.is_empty());
        assert_eq!(actual.label, "View");
        let resolve::Origin::Host(name) = &checked.origin else {
            panic!("immutable Host origin");
        };
        assert_eq!(tables.namespaces[actual.namespace], *name);
        ResourceType::registered(&tables, name, "View").unwrap()
    }

    fn contract(candidate: &Candidate, expected: &str) {
        let [(site, whole)] = candidate.checked.members.as_slice() else {
            panic!("one actual getter");
        };
        let resolve::Origin::Host(name) = &candidate.checked.origin else {
            panic!("Host publication");
        };
        let namespace = candidate.declarations.get_module(name).unwrap();
        assert_eq!(namespace.module.span.start, 0);
        assert!(site.start < site.end && site.end <= namespace.module.span.end);
        let crate::types::Type::Function { parameter, result } = whole else {
            panic!("ordinary checked getter");
        };
        assert_eq!(**parameter, candidate.checked.owner);
        assert!(matches!(&**result,
            crate::types::Type::Named { name, arguments }
            if name.origin == resolve::Origin::Prelude
                && name.name == expected && arguments.is_empty()));
    }

    fn commit(session: &mut Session, candidate: Candidate) -> Receipt {
        let journal = session.index.as_mut().unwrap().commit();
        Receipt {
            journal,
            declarations: core::mem::replace(
                &mut session.declarations,
                candidate.declarations,
            ),
            cache: core::mem::replace(&mut session.declared, candidate.cache),
        }
    }

    fn undo(session: &mut Session, receipt: Receipt) {
        session.index.as_mut().unwrap().withdraw(receipt.journal);
        session.declarations = receipt.declarations;
        session.declared = receipt.cache;
    }

    fn absent(fixture: &Fixture, name: &str) {
        assert!(matches!(
            ResourceType::registered(&fixture.tables.borrow(), name, "View",),
            Err(crate::value::resource::ResourceError::NotFound)
        ));
        assert!(fixture.session.declarations.get_module(name).is_none());
    }

    #[test]
    fn checked_publication_trial_rolls_back_without_changing_live_load() {
        let mut fixture = fixture();
        let before = snapshot(&fixture);
        let trial =
            prepare(&fixture.session, "publicationtrial", STRING_VIEW).unwrap();
        contract(&trial, "String");
        let _trial_witness = materialize(&mut fixture.session, &trial.checked);
        original_unchanged(&fixture, &before);
        fixture.session.index.as_mut().unwrap().rollback();
        drop(trial);
        absent(&fixture, "publicationtrial");
        assert_eq!(*fixture.tables.borrow(), before.tables);
        assert_eq!(
            cache_expressions(&fixture.session, &before.origins),
            before.expressions
        );
        assert_eq!(
            cache_values(&fixture.session, &before.origins),
            before.values
        );
        original_unchanged(&fixture, &before);
    }

    #[test]
    fn checked_publication_distinct_views_keep_string_and_integer() {
        let mut fixture = fixture();
        let before = snapshot(&fixture);
        let a = prepare(&fixture.session, "publicationa", STRING_VIEW).unwrap();
        contract(&a, "String");
        let witness_a = materialize(&mut fixture.session, &a.checked);
        let receipt_a = commit(&mut fixture.session, a);
        original_unchanged(&fixture, &before);
        let after_a = fixture.tables.borrow().clone();
        let b =
            prepare(&fixture.session, "publicationb", INTEGER_VIEW).unwrap();
        contract(&b, "Integer");
        let witness_b = materialize(&mut fixture.session, &b.checked);
        let receipt_b = commit(&mut fixture.session, b);
        assert_ne!(witness_a, witness_b);
        assert_eq!(
            fixture.tables.borrow().meanings[..after_a.meanings.len()],
            after_a.meanings
        );
        assert_eq!(
            ResourceType::registered(
                &fixture.tables.borrow(),
                "publicationa",
                "View",
            )
            .unwrap(),
            witness_a
        );
        original_unchanged(&fixture, &before);
        assert!(matches!(
            prepare(&fixture.session, "publicationa", INTEGER_VIEW),
            Err(StageError::Duplicate),
        ));
        assert_eq!(
            ResourceType::registered(
                &fixture.tables.borrow(),
                "publicationa",
                "View",
            )
            .unwrap(),
            witness_a
        );
        assert_eq!(
            fixture
                .session
                .declarations
                .get_module("publicationa")
                .unwrap()
                .module,
            receipt_b
                .declarations
                .get_module("publicationa")
                .unwrap()
                .module
        );
        original_unchanged(&fixture, &before);
        undo(&mut fixture.session, receipt_b);
        original_unchanged(&fixture, &before);
        absent(&fixture, "publicationb");
        undo(&mut fixture.session, receipt_a);
        original_unchanged(&fixture, &before);
        absent(&fixture, "publicationa");
        assert_eq!(*fixture.tables.borrow(), before.tables);
        original_unchanged(&fixture, &before);
    }

    fn refusal(
        fixture: &Fixture,
        name: &str,
        source: &str,
        expected: &Refusal,
    ) {
        match prepare(&fixture.session, name, source) {
            Err(StageError::Checked(Failure::Scope(actual))) => {
                assert_eq!(&actual, expected);
            }
            Err(StageError::Declaration(errors)) => {
                panic!("earlier declaration failure: {errors:?}");
            }
            Err(StageError::Checked(Failure::Resolve(errors))) => {
                panic!("ordinary resolve diagnostics retained: {errors:?}");
            }
            Err(StageError::Checked(Failure::Type(errors))) => {
                panic!("ordinary type diagnostics retained: {errors:?}");
            }
            _ => panic!("expected exact bounded publication refusal"),
        }
        absent(fixture, name);
    }

    #[test]
    fn checked_publication_refusals_and_late_abort_preserve_original_context() {
        let mut fixture = fixture();
        let original = snapshot(&fixture);
        let a = prepare(&fixture.session, "publicationa", STRING_VIEW).unwrap();
        let witness_a = materialize(&mut fixture.session, &a.checked);
        let receipt_a = commit(&mut fixture.session, a);
        original_unchanged(&fixture, &original);
        let b =
            prepare(&fixture.session, "publicationb", INTEGER_VIEW).unwrap();
        let witness_b = materialize(&mut fixture.session, &b.checked);
        let receipt_b = commit(&mut fixture.session, b);
        original_unchanged(&fixture, &original);
        let before = snapshot(&fixture);
        refusal(&fixture, "publicationunmarked", UNMARKED, &Refusal::Owner);
        refusal(&fixture, "publicationgeneric", GENERIC, &Refusal::Owner);
        let mut declarations = fixture.session.declarations.clone();
        declarations.module("publicationinvalid", INVALID).unwrap();
        let module = &declarations
            .get_module("publicationinvalid")
            .unwrap()
            .module;
        let site = module
            .entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Item(crate::ast::Item {
                    kind: ItemKind::Impl { members, .. },
                    ..
                }) => members.iter().find_map(|member| match member {
                    crate::ast::ImplMember::Named { name, .. } => {
                        Some(name.span)
                    }
                    crate::ast::ImplMember::Constructor { .. } => None,
                }),
                _ => None,
            })
            .unwrap();
        refusal(
            &fixture,
            "publicationinvalid",
            INVALID,
            &Refusal::NonConcrete(site),
        );
        let candidate =
            prepare(&fixture.session, "publicationrollback", STRING_VIEW)
                .unwrap();
        let _private_witness =
            materialize(&mut fixture.session, &candidate.checked);
        // Abort at the real staged boundary, before any catalog/cache commit.
        fixture.session.index.as_mut().unwrap().rollback();
        drop(candidate);
        absent(&fixture, "publicationrollback");
        assert_eq!(*fixture.tables.borrow(), before.tables);
        assert_eq!(
            cache_expressions(&fixture.session, &before.origins),
            before.expressions
        );
        assert_eq!(
            cache_values(&fixture.session, &before.origins),
            before.values
        );
        original_unchanged(&fixture, &before);
        assert_eq!(
            ResourceType::registered(
                &fixture.tables.borrow(),
                "publicationa",
                "View",
            )
            .unwrap(),
            witness_a
        );
        assert_eq!(
            ResourceType::registered(
                &fixture.tables.borrow(),
                "publicationb",
                "View",
            )
            .unwrap(),
            witness_b
        );
        undo(&mut fixture.session, receipt_b);
        original_unchanged(&fixture, &original);
        undo(&mut fixture.session, receipt_a);
        original_unchanged(&fixture, &original);
    }
}

/// Each part of [`Session::admission_copy_size`], removed alone, lowers
/// the size by exactly what it held, worked out from what the test fed.
#[cfg(test)]
mod admission_copy_size_tests {
    use super::*;
    use alloc::{format, string::ToString};

    const HELPER: &str = "pub double = n => n * 2";
    const EXTRA: &str = "pub z = 1";
    const LINES: [&str; 11] = [
        "trial = n d => if d * d > n { True } else { if n % d == 0 { False } else { trial n (d + 1) } }",
        "is_prime = n => n > 1 && trial n 2",
        "type Prime: Integer where is_prime self",
        "p: Prime = 7",
        "type A: Add { v: F64 }",
        "impl A: Add { add = other self => Self (self.v + other.v) }",
        "impl A { get = self => self.v }",
        "type C { n: Integer }",
        "impl C { n => Self { n: n } }",
        "x = extra.z",
        "use helper\nh = helper.double 2",
    ];
    /// The waiting line: `fresh` loads, `bad` does not parse, and it
    /// waits for `other`.
    const WAITING: &str = "use fresh\nuse bad\nuse other\nfresh.double 1";

    fn nodes(m: &Module) -> usize {
        m.entries.len() + m.expressions.len() + m.patterns.len() + m.types.len()
    }

    fn reply(s: &mut Session, stem: &str, junk: &str) -> Outcome<Report> {
        s.reply(Reply::File(match stem {
            "helper" | "fresh" => Some(HELPER.to_string()),
            "bad" => Some(junk.to_string()),
            _ => None,
        }))
    }

    struct Fixture {
        s: Session,
        /// The nodes of every accepted line's module.
        line_nodes: usize,
        /// The syntax errors of the unparsable reply.
        errors: usize,
    }

    /// A session holding every part: accepted lines, a loaded file, a
    /// host module, absent and withdrawn names, settled entries, and a
    /// line waiting with a loaded file, file errors and an absent stem.
    fn fixture() -> Fixture {
        let mut declarations = Declarations::new();
        declarations
            .modules
            .push(crate::decl::Namespace::parse("extra", EXTRA).unwrap());
        let mut s = Session::new(declarations);
        let junk = "\u{1} ".repeat(50);
        let mut line_nodes = 0;
        let finish = |s: &mut Session, text: &str| {
            let mut outcome = s.line(text);
            loop {
                match outcome {
                    Outcome::Done(report) => return report,
                    Outcome::Request(Request::File { stem }) => {
                        outcome = reply(s, &stem, &junk);
                    }
                    Outcome::Request(Request::Call { .. }) => unreachable!(),
                }
            }
        };
        let withdrawn = finish(&mut s, "w = 1").accepted.unwrap();
        assert!(s.withdraw(withdrawn).is_some());
        // A refused line leaves `gone` absent before the waiting line.
        assert!(finish(&mut s, "use gone\ngone.y").accepted.is_none());
        for text in LINES {
            let report = finish(&mut s, text);
            assert!(
                report.accepted.is_some(),
                "{text}: {:?}",
                report.diagnostics
            );
            line_nodes += nodes(report.module.as_ref().unwrap());
        }
        let errors = parse(lex(&junk)).unwrap_err().len();
        let mut outcome = s.line(WAITING);
        while let Outcome::Request(Request::File { stem }) = outcome {
            if stem == "other" {
                return Fixture {
                    s,
                    line_nodes,
                    errors,
                };
            }
            outcome = reply(&mut s, &stem, &junk);
        }
        panic!("the line did not wait for `other`");
    }

    /// `(bytes, entries)` the change removed; it must remove something.
    fn removed(
        name: &str,
        change: impl FnOnce(&mut Fixture) -> (usize, usize),
    ) {
        let mut f = fixture();
        let before = f.s.admission_copy_size();
        let expected = change(&mut f);
        let after = f.s.admission_copy_size();
        assert_ne!(expected, (0, 0), "{name} is empty in the fixture");
        assert_eq!(
            (before.0 - after.0, before.1 - after.1),
            expected,
            "{name}"
        );
    }

    fn typing_nodes(typed: &Typed) -> usize {
        let expressions = typed.expressions.iter().flatten().map(type_nodes);
        let bindings = typed.bindings.iter().flatten();
        expressions.chain(bindings.map(|s| type_nodes(&s.ty))).sum()
    }

    /// A tuple doubling the one before it: `a{k}` has a type of
    /// `2^(k+1) - 1` nodes, the leaves its integer type. The copy charge
    /// grows with those types, not only with the lines' parses.
    #[test]
    fn a_doubling_type_counts_its_nodes() {
        let mut s = Session::new(Declarations::new());
        let accept = |s: &mut Session, text: &str| match s.line(text) {
            Outcome::Done(report) => assert!(
                report.accepted.is_some(),
                "{text}: {:?}",
                report.diagnostics
            ),
            Outcome::Request(_) => unreachable!(),
        };
        accept(&mut s, "a0 = 1");
        let mut last = s.admission_copy_size().1;
        for k in 0..10 {
            accept(&mut s, &format!("a{} = (a{k}, a{k})", k + 1));
            let entries = s.admission_copy_size().1;
            // At least the new binding's type, held once by the frame's
            // bindings and once by the line's own binding.
            let size = (1 << (k + 2)) - 1;
            assert!(
                entries - last >= 2 * size,
                "a{}: {} < {}",
                k + 1,
                entries - last,
                2 * size
            );
            last = entries;
        }
        assert!(last > 4 << 11, "{last}");
        // A later line solving a weak variable puts its type in the frame.
        accept(&mut s, "[empty] = [[]]");
        accept(&mut s, "fixed: [Integer; 0] = empty");
        let before = s.admission_copy_size().1;
        let weak = core::mem::take(&mut s.frame.weak);
        let types: usize =
            weak.bindings().iter().flatten().map(type_nodes).sum();
        assert!(types > 0);
        assert_eq!(before - s.admission_copy_size().1, types);
    }

    fn len(texts: &[String]) -> usize {
        texts.iter().map(String::len).sum()
    }

    #[test]
    fn each_part_of_the_session_counts_once() {
        removed("source", |f| (core::mem::take(&mut f.s.source).len(), 0));
        removed("lines", |f| {
            f.s.lines.clear();
            (LINES.iter().map(|text| text.len()).sum(), 0)
        });
        // A line's module adds its nodes and no bytes, and its typing the
        // nodes of its expressions' and bindings' types.
        removed("frame lines", |f| {
            let types: usize = core::mem::take(&mut f.s.frame.lines)
                .iter()
                .map(|line| typing_nodes(&line.typed))
                .sum();
            assert!(types > 0);
            (0, f.line_nodes + types)
        });
        removed("files", |f| {
            assert_eq!(f.s.files.len(), 2);
            f.s.files = Files::Owned(Vec::new());
            (2 * HELPER.len(), 2 * nodes(&parse(lex(HELPER)).unwrap()))
        });
        removed("declaration module", |f| {
            f.s.declarations.modules.clear();
            (EXTRA.len(), nodes(&parse(lex(EXTRA)).unwrap()))
        });
        removed("absent", |f| {
            assert_eq!(f.s.absent, ["gone", "bad"]);
            f.s.absent.clear();
            ("gonebad".len(), 0)
        });
        removed("withdrawn", |f| {
            assert!(f.s.withdrawn.contains("w"));
            (
                len(&core::mem::take(&mut f.s.withdrawn)
                    .into_iter()
                    .collect::<Vec<_>>()),
                0,
            )
        });
    }

    #[test]
    fn each_entry_count_counts_once() {
        type Take = fn(&mut Frame) -> usize;
        let frame: [(&str, Take); 7] = [
            ("values", |f| core::mem::take(&mut f.values).len()),
            ("types", |f| core::mem::take(&mut f.types).len()),
            ("locals", |f| {
                let locals = core::mem::take(&mut f.locals);
                locals.len()
                    + locals
                        .values()
                        .map(|l| {
                            type_nodes(&l.scheme.ty)
                                + l.owner.as_ref().map_or(0, type_nodes)
                        })
                        .sum::<usize>()
            }),
            ("facts", |f| core::mem::take(&mut f.facts).len()),
            ("impls", |f| core::mem::take(&mut f.impls).len()),
            ("members", |f| core::mem::take(&mut f.members).len()),
            ("constructors", |f| {
                core::mem::take(&mut f.constructors).len()
            }),
        ];
        for (name, take) in frame {
            removed(name, |f| (0, take(&mut f.s.frame)));
        }
        removed("declared expressions", |f| {
            (0, f.s.declared.expressions.take().len())
        });
        // The declared cache's checked files are not counted: a unit
        // clears them when it ends, and `inherit` does not copy them.
        removed("declared values", |f| (0, f.s.declared.values.take().len()));
        removed("settled", |f| {
            let settled = f.s.settled(None).len();
            f.s.settled.clear();
            (0, settled)
        });
        removed("table nodes", |f| {
            let nodes = f.s.admission_tables().unwrap().nodes.len();
            f.s.index = None;
            (0, nodes)
        });
    }

    #[test]
    fn each_part_of_a_waiting_line_counts_once() {
        fn pending(f: &mut Fixture) -> &mut Pending {
            f.s.pending.as_mut().unwrap()
        }
        removed("waiting text", |f| {
            assert_eq!(pending(f).text, WAITING);
            (core::mem::take(&mut pending(f).text).len(), 0)
        });
        removed("waiting stem", |f| {
            (pending(f).waiting.take().unwrap().len(), 0)
        });
        removed("waiting absent", |f| {
            assert_eq!(pending(f).absent, ["bad"]);
            (len(&core::mem::take(&mut pending(f).absent)), 0)
        });
        removed("waiting loaded", |f| {
            assert_eq!(pending(f).loaded, ["fresh"]);
            (len(&core::mem::take(&mut pending(f).loaded)), 0)
        });
        removed("absent before", |f| {
            assert_eq!(pending(f).absent_before, ["gone"]);
            (len(&core::mem::take(&mut pending(f).absent_before)), 0)
        });
        // Each file error is an entry holding its file's stem.
        removed("waiting errors", |f| {
            let errors = core::mem::take(&mut pending(f).errors);
            assert_eq!(errors.len(), f.errors);
            ("bad".len() * f.errors, f.errors)
        });
    }
}

#[cfg(test)]
mod nonowner_discovery {
    use super::*;
    use crate::library::{self, Binding, Limits, Source};

    #[test]
    fn owner_rows_keep_raw_file_requests() {
        let prepared = library::prepare_bound(
            &[
                Source {
                    name: "owner",
                    text: "pub value = 1",
                    dependencies: &[],
                },
                Source {
                    name: "target",
                    text: "pub value = 2",
                    dependencies: &[],
                },
            ],
            &["owner"],
            &Declarations::new(),
            Limits {
                modules: 8,
                source_bytes: 1024,
            },
            &[Binding {
                owner: "owner",
                local: "zq",
                target: "target",
            }],
        )
        .unwrap();
        let session = Session::with_prepared(prepared);
        let module =
            crate::parse::parse(crate::lex::lex("use map.value")).unwrap();
        assert_eq!(
            session.source_imports(&module, Some("owner"), None),
            ["map"]
        );
    }

    #[test]
    fn unrelated_rows_keep_raw_file_requests() {
        let prepared = library::prepare_bound(
            &[
                Source {
                    name: "authority",
                    text: "pub value = 1",
                    dependencies: &[],
                },
                Source {
                    name: "target",
                    text: "pub value = 2",
                    dependencies: &[],
                },
            ],
            &["authority"],
            &Declarations::new(),
            Limits {
                modules: 8,
                source_bytes: 1024,
            },
            &[Binding {
                owner: "authority",
                local: "leaf",
                target: "target",
            }],
        )
        .unwrap();
        let session = Session::with_prepared(prepared);
        let module =
            crate::parse::parse(crate::lex::lex("use map.value")).unwrap();
        for home in [None, Some("client")] {
            assert_eq!(session.source_imports(&module, home, None), ["map"]);
        }
    }
}

#[cfg(test)]
mod written_member_tests {
    use super::*;
    use crate::admission::{RunLimits, RunMeter};
    use alloc::rc::Rc;

    fn unit(session: &mut Session, text: &str) -> crate::ir::Unit {
        let Outcome::Done(report) = session.line(text) else {
            panic!("no files")
        };
        assert!(
            report.diagnostics.is_empty(),
            "{text}: {:?}",
            report.diagnostics
        );
        report.unit.unwrap()
    }

    #[test]
    fn every_definition_row_is_delivered_by_both_compilers() {
        for (declaration, stored, implementation, label) in [
            ("type P: Default { n: Integer = 5 }", "g = u => (P 1).default", "impl P: Default { default = P 7 }", "default"),
            ("type P: Show { n: Integer }", "g = u => (P 1).show", "impl P: Show { show = self => \"p\" }", "show"),
            ("type P: Eq { n: Integer }", "g = u => (P 1) == (P 2)", "impl P: Eq { eq = self other => True }", "eq"),
            ("type P: Ord { n: Integer }", "g = u => (P 1).cmp (P 2)", "impl P: Ord { cmp = self other => Equal }", "cmp"),
            ("type P: Read { n: Integer }", "g: Read a => String -> Result<a, ParseError> = s => read s", "impl P: Read { read = s => Ok (P 7) }", "read"),
            ("type P: Len { n: Integer }", "g: Len a => a -> Natural = x => len x", "impl P: Len { len = self => 7 }", "len"),
            ("type P: Add { n: Integer }", "g: Add a => a -> a -> a = x y => x + y", "impl P: Add { add = self other => P (self.n + other.n) }", "add"),
            ("type P: Add & Zero { n: Integer }\nimpl P: Add { add = self other => P (self.n + other.n) }", "g: Add a, Zero a => Vec<a> -> a = xs => sum xs", "impl P: Zero { zero = P 0 }", "zero"),
            ("type Get where self.get: Integer\ntype P: Get { n: Integer }", "g: Get a => a -> Integer = x => x.get", "impl P: Get { get = self => self.n }", "get"),
        ] {
            let mut session = Session::new(Declarations::new());
            unit(&mut session, declaration);
            unit(&mut session, stored);
            let delivered = unit(&mut session, implementation);
            let tables = delivered.tables();
            let member = tables.dispatch.iter().find(|member| member.label == label).unwrap();
            let row = member.rows.iter().rev().find(|row| {
                matches!(&row.receiver, crate::ir::Type::Meaning { index, .. }
                    if tables.meanings[*index].label == "P")
            }).expect("P receiver");
            let crate::ir::Implementation::Definition { index, .. } = &row.target else {
                panic!("written definition for {label}")
            };
            assert!(delivered.written_members.as_ref().unwrap().contains(index), "{label}: {:?}", delivered.written_members);
            let ordinary = crate::compile::compile(&delivered);
            let checked = crate::compile::admission::compile(&delivered, Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            for program in [&ordinary, &checked.program] {
                assert!(program.definitions[*index].is_some() || program.globals[*index].is_some(), "{label}");
            }
        }
    }

    #[test]
    fn scripts_and_following_lines_have_no_written_delivery() {
        let text = "type P: Show { n: Integer }\nimpl P: Show { show = self => \"p\" }\n(P 1).show";
        let module = crate::parse::parse(crate::lex::lex(text)).unwrap();
        let script = crate::check::check(
            &module,
            &Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        assert!(script.written_members.is_none());
        let mut session = Session::new(Declarations::new());
        unit(&mut session, "type P: Show { n: Integer }");
        unit(&mut session, "g = u => (P 1).show");
        assert!(unit(&mut session, "impl P: Show { show = self => \"p\" }")
            .written_members
            .is_some());
        assert!(unit(&mut session, "0").written_members.is_none());
        let Outcome::Done(report) =
            session.line("impl P: Show { show = self => 1 }")
        else {
            panic!("no files")
        };
        assert!(!report.diagnostics.is_empty());
        assert!(unit(&mut session, "0").written_members.is_none());
    }
}
