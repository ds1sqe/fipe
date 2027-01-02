//! Checked session lines, queries and file replies, their reports and withdrawal tickets, and metered execution in tests.

use super::catalog::{Catalog, Generations};
use super::code::Executable;
use super::preparation::{capture_prelude_selectors, prepare, CompileContext};
use super::{Compared, Producer, Remembered};
use crate::check;
use crate::embed::{Outcome, Reply};
use crate::meter::{RunBound, RunMeter};
use crate::resolve::sources::SourceContext;
use crate::session::{self, Session};
use crate::value::copy::prepare_error;
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
use core::cell::RefCell;

#[derive(Clone)]
pub struct CheckedAccepted {
    owner: Rc<Producer>,
    pub(super) revision: u64,
    pub(super) original: session::Accepted,
}
#[derive(Clone)]
pub struct CheckedWithdrawal {
    pub(crate) owner: Rc<Producer>,
    /// The catalog that the withdrawn line published.
    pub(crate) removed: Rc<Catalog>,
    pub(crate) catalog: Rc<Catalog>,
    pub(crate) original: session::Withdrawn,
}

#[derive(Clone, Copy)]
pub(super) struct LastPublished {
    revision: u64,
    original: session::Accepted,
}

/// Selected source results. Neither Unit nor the private table allocation escapes.
pub struct CheckedReport {
    source: String,
    /// The original report with its unit and accepted ticket removed.
    pub(super) report: session::Report,
    pub(super) executable: Option<Executable>,
    accepted: Option<CheckedAccepted>,
    /// The scratch session a query checked against, which documentation
    /// lookups read: it holds the files the query loaded.
    scratch: Option<Box<Session>>,
}
impl CheckedReport {
    pub(super) fn new(
        source: String,
        mut report: session::Report,
        executable: Option<Executable>,
        accepted: Option<CheckedAccepted>,
        scratch: Option<Box<Session>>,
    ) -> Self {
        report.unit = None;
        report.accepted = None;
        Self {
            source,
            report,
            executable,
            accepted,
            scratch,
        }
    }
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.report.offset
    }
    #[must_use]
    pub fn warnings(&self) -> &[crate::typed::Warning] {
        &self.report.warnings
    }
    #[must_use]
    pub fn diagnostics(&self) -> &[session::Diagnostic] {
        &self.report.diagnostics
    }
    /// The line, parsed; `None` when it does not parse or for a script.
    /// Its spans are in the session's source followed by the line.
    #[must_use]
    pub const fn module(&self) -> Option<&crate::ast::Module> {
        self.report.module.as_ref()
    }
    /// The line's own entries of [`Self::module`].
    #[must_use]
    pub fn entries(&self) -> &[crate::ast::Entry] {
        self.report.entries()
    }
    /// Present when the combined module resolved.
    #[must_use]
    pub const fn resolved(&self) -> Option<&crate::resolve::Resolved> {
        self.report.resolved.as_ref()
    }
    /// Present when the combined module resolved and typed.
    #[must_use]
    pub const fn typed(&self) -> Option<&crate::typed::Typed> {
        self.report.typed.as_ref()
    }
    #[must_use]
    pub const fn executable(&self) -> Option<&Executable> {
        self.executable.as_ref()
    }
    #[must_use]
    pub const fn accepted(&self) -> Option<&CheckedAccepted> {
        self.accepted.as_ref()
    }
    #[must_use]
    pub fn into_executable(self) -> Option<Executable> {
        self.executable
    }
}

/// Own the original checking session before any checked unit can be exposed.
pub struct CheckedSession {
    pub(super) source: Session,
    pub(super) owner: Rc<Producer>,
    pub(super) declaration_limits: super::Limits,
    pub(super) limits: super::ProducerLimits,
    pending_source: Option<String>,
    pub(super) previous_last: Option<session::Last>,
    pub(super) last: Option<LastPublished>,
    /// A query waiting for a file reply: its text and the scratch copy of
    /// `source` it checks against. Nothing else reads it.
    pub(super) query: Option<(String, Box<Session>)>,
}

/// A [`CheckedSession`] at one moment, taken with
/// [`CheckedSession::checkpoint`].
///
/// ```
/// use fipe_admit::admit::{
///     CheckedSession, Limits, PrepareError, ProducerLimits,
///     SessionCheckpoint,
/// };
/// use fipe_check::check;
/// use fipe_semantic::decl::Declarations;
///
/// let new = || {
///     CheckedSession::new(
///         Declarations::new(),
///         check::Options::default(),
///         Limits::default(),
///         ProducerLimits::default(),
///     )
///     .unwrap()
/// };
/// let (mut session, mut other) = (new(), new());
/// let kept: SessionCheckpoint = session.checkpoint();
/// assert_eq!(session.go_back(&kept), Ok(()));
/// // It is of no use to another session.
/// assert_eq!(other.go_back(&kept), Err(PrepareError::InvalidTicket));
/// ```
pub struct SessionCheckpoint {
    /// Given no line: going back copies it.
    session: CheckedSession,
    /// What the producer had published last.
    latest: Option<Rc<Catalog>>,
}

impl CheckedSession {
    /// A guarded session over `declarations`.
    ///
    /// # Errors
    ///
    /// `InvalidDeclarations` if the host declarations fail to check, or
    /// `LimitExceeded` if checking them exceeds `limits`.
    ///
    /// # Examples
    ///
    /// The raw session constructor expects declarations in its first argument.
    ///
    /// ```compile_fail,E0308
    /// # use fipe_admit::admit::CheckedSession;
    /// # use fipe_library::library;
    /// fn session(input: library::Prepared) {
    ///     let _ = CheckedSession::new(input, Default::default(),
    ///         Default::default(), Default::default());
    /// }
    /// ```
    pub fn new(
        declarations: crate::decl::Declarations,
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<Self, super::PrepareError> {
        let owner =
            Producer::new(&declarations, None, declaration_limits, limits)?;
        Ok(Self::from_source(
            Session::new(declarations),
            owner,
            options,
            declaration_limits,
            limits,
        ))
    }

    /// Start a guarded session under the prepared declarations and import bindings.
    /// Construction charges each selected source byte once at the file-reply rate.
    ///
    /// # Errors
    ///
    /// As for [`Self::new`], including `LimitExceeded` for prepared source text.
    pub fn with_prepared(
        prepared: crate::library::Prepared,
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<Self, super::PrepareError> {
        let owner = Producer::new(
            prepared.declarations(),
            Some(&prepared),
            declaration_limits,
            limits,
        )?;
        Ok(Self::from_source(
            Session::with_prepared(prepared),
            owner,
            options,
            declaration_limits,
            limits,
        ))
    }

    const fn from_source(
        mut source: Session,
        owner: Rc<Producer>,
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Self {
        source.strict(options.strict);
        source.compile_budget(options.compile_budget);
        Self {
            source,
            owner,
            declaration_limits,
            limits,
            pending_source: None,
            previous_last: None,
            last: None,
            query: None,
        }
    }

    /// The session as it is now, to go back to with [`Self::go_back`].
    ///
    /// It keeps the accepted lines and the files they loaded, the settings
    /// of [`Self::strict`] and [`Self::compile_budget`], the line that
    /// [`Self::withdraw`] would take back, and a line or a query that waits
    /// for a file. Its cost follows the size of these and of the tables
    /// checked so far. No limit bounds it.
    ///
    /// ```
    /// use fipe_admit::admit::{CheckedSession, Limits, ProducerLimits};
    /// use fipe_check::check;
    /// use fipe_semantic::decl::Declarations;
    ///
    /// let mut session = CheckedSession::new(
    ///     Declarations::new(),
    ///     check::Options::default(),
    ///     Limits::default(),
    ///     ProducerLimits::default(),
    /// )
    /// .unwrap();
    /// let empty = session.checkpoint();
    /// let _ = session.line("a = 1");
    /// let _ = session.line("b = a + 1");
    /// let later = session.checkpoint();
    /// session.go_back(&empty).unwrap();
    /// assert_eq!(session.lines().count(), 0);
    /// // Forward again.
    /// session.go_back(&later).unwrap();
    /// assert_eq!(session.lines().collect::<Vec<_>>(), ["a = 1", "b = a + 1"]);
    /// ```
    #[must_use]
    pub fn checkpoint(&self) -> SessionCheckpoint {
        SessionCheckpoint {
            session: self.copy(),
            latest: self.owner.published.borrow().latest.clone(),
        }
    }

    /// Make the session what it was at `to`, a checkpoint of this session.
    ///
    /// It can go to one checkpoint any number of times, to a later one
    /// again, and to one taken before a withdrawal.
    ///
    /// A session and the machine that runs its lines go back together: take
    /// a [`CheckedMachine::checkpoint`] at the same moment, and start a
    /// machine from it. A host must not use a refusal to notice that only one
    /// of the two went back, as later lines can still run:
    ///
    /// - Only the session: the machine either refuses every line with
    ///   `StaleContext` or runs them and gives right values. Which of the
    ///   two is said at [`Self::withdraw`].
    /// - Only the machine: a line runs, unless it needs a value that a line
    ///   missing there stored. Then it is refused, or ends with a Fault. A
    ///   file that a missing line loaded runs again with the next line.
    ///
    /// Whatever lines come in its place, the ticket of an undone line is
    /// refused with `InvalidTicket`. Its code is refused with `StaleContext`,
    /// or with `MissingProducer` where the session went back to before its
    /// first line.
    ///
    /// ```
    /// use fipe_admit::admit::{
    ///     CheckedDeclarations, CheckedMachine, CheckedSession, Limits,
    ///     OfferLimits, Offers, ProducerLimits, RunLimits,
    /// };
    /// use fipe_check::check;
    /// use fipe_embed::embed::Outcome;
    /// use fipe_semantic::decl::Declarations;
    /// use fipe_value::value::Value;
    /// use std::rc::Rc;
    ///
    /// type Machine = CheckedMachine<'static, (), ()>;
    ///
    /// fn run(
    ///     session: &mut CheckedSession,
    ///     machine: &mut Machine,
    ///     line: &str,
    /// ) -> Value {
    ///     let Outcome::Done(Ok(report)) = session.line(line) else {
    ///         panic!("{line}")
    ///     };
    ///     let code = report.into_executable().unwrap();
    ///     let ended = machine.run(&code, RunLimits::default()).unwrap();
    ///     let Outcome::Done(value) = ended else {
    ///         panic!("no host call")
    ///     };
    ///     value.unwrap()
    /// }
    ///
    /// let declarations = Declarations::new();
    /// let checked =
    ///     CheckedDeclarations::check(&declarations, &[], Limits::default())
    ///         .unwrap();
    /// let offers =
    ///     Offers::new(checked, vec![], OfferLimits::default()).unwrap();
    /// let mut machine = Machine::new(Rc::new(offers), None);
    /// let mut session = CheckedSession::new(
    ///     declarations,
    ///     check::Options::default(),
    ///     Limits::default(),
    ///     ProducerLimits::default(),
    /// )
    /// .unwrap();
    ///
    /// run(&mut session, &mut machine, "a = 1");
    /// let kept = (session.checkpoint(), machine.checkpoint().unwrap());
    /// run(&mut session, &mut machine, "b = a + 1");
    /// assert_eq!(run(&mut session, &mut machine, "a + b"), Value::Int(3));
    ///
    /// // Take back both lines, and give `b` another meaning.
    /// session.go_back(&kept.0).unwrap();
    /// let mut machine = kept.1.start(None);
    /// run(&mut session, &mut machine, "b = \"text\"");
    /// assert_eq!(run(&mut session, &mut machine, "b"), Value::text("text"));
    /// ```
    ///
    /// # Errors
    /// `InvalidTicket`, and no change, for a checkpoint of another session.
    ///
    /// [`CheckedMachine::checkpoint`]: crate::admit::CheckedMachine::checkpoint
    pub fn go_back(
        &mut self,
        to: &SessionCheckpoint,
    ) -> Result<(), super::PrepareError> {
        if !Rc::ptr_eq(&self.owner, &to.session.owner) {
            return Err(super::PrepareError::InvalidTicket);
        }
        // The numbers of revisions and generations go on, so that none is
        // given to two lines.
        self.owner
            .published
            .borrow_mut()
            .latest
            .clone_from(&to.latest);
        *self = to.session.copy();
        Ok(())
    }

    fn copy(&self) -> Self {
        Self {
            source: self.source.clone(),
            owner: Rc::clone(&self.owner),
            declaration_limits: self.declaration_limits,
            limits: self.limits,
            pending_source: self.pending_source.clone(),
            previous_last: self.previous_last.clone(),
            last: self.last,
            query: self.query.clone(),
        }
    }

    /// Check a line and accept it when it has no diagnostic. A line still
    /// awaiting a reply is abandoned.
    ///
    /// Run every accepted line in order on the same machine: later lines rely
    /// on values and member bodies delivered by earlier ones. Lines may be
    /// checked ahead of their runs: a run gets nothing of a line that has not
    /// run.
    pub fn line(
        &mut self,
        text: &str,
    ) -> Outcome<Result<CheckedReport, super::PrepareError>> {
        let meter = Rc::new(RunMeter::new(self.limits));
        let charge = u64::try_from(text.len())
            .ok()
            .and_then(|n| n.checked_mul(4))
            .ok_or(RunBound::Work)
            .and_then(|n| meter.work(n));
        if let Err(bound) = charge {
            return Outcome::Done(Err(super::PrepareError::LimitExceeded {
                bound,
            }));
        }
        self.query = None;
        if self.pending_source.is_none() {
            self.previous_last = self.source.admission_take_last();
        }
        self.pending_source = Some(String::from(text));
        let context = CompileContext::new(
            Rc::clone(&self.owner),
            meter,
            self.declaration_limits,
        );
        let outcome = self.source.admission_line(text, &context);
        self.finish(outcome, &context)
    }
    /// Answer the file request the session is waiting on.
    ///
    /// A valid file retained after an ordinary line diagnostic can exceed the
    /// producer limits and refuse later lines until the session is reset by
    /// replacement.
    ///
    /// # Errors
    ///
    /// `InvalidState` when no file request is owed or `reply` is not a file;
    /// `LimitExceeded` when the file text exceeds the producer limits.
    pub fn reply(
        &mut self,
        reply: Reply,
    ) -> Result<
        Outcome<Result<CheckedReport, super::PrepareError>>,
        super::PrepareError,
    > {
        let query = self
            .query
            .as_ref()
            .is_some_and(|(_, scratch)| scratch.admission_waiting());
        if !(query || self.source.admission_waiting())
            || !matches!(reply, Reply::File(_))
        {
            return Err(super::PrepareError::InvalidState);
        }
        let meter = Rc::new(RunMeter::new(self.limits));
        if let Reply::File(Some(text)) = &reply {
            meter
                .work(u64::try_from(text.len()).map_err(|_| {
                    super::PrepareError::LimitExceeded {
                        bound: RunBound::Work,
                    }
                })?)
                .map_err(|bound| super::PrepareError::LimitExceeded {
                    bound,
                })?;
        }
        let context = CompileContext::new(
            Rc::clone(&self.owner),
            meter,
            self.declaration_limits,
        );
        if let Some((text, mut scratch)) = self.query.take_if(|_| query) {
            let outcome = scratch.admission_reply(reply, &context);
            return Ok(self.finish_query(text, scratch, outcome, &context));
        }
        let outcome = self.source.admission_reply(reply, &context);
        Ok(self.finish(outcome, &context))
    }
    pub(super) fn finish(
        &mut self,
        outcome: Outcome<session::Report>,
        context: &CompileContext,
    ) -> Outcome<Result<CheckedReport, super::PrepareError>> {
        let meter = Rc::clone(&context.meter);
        let mut report = match outcome {
            Outcome::Request(request) => return Outcome::Request(request),
            Outcome::Done(report) => report,
        };
        let source = self.pending_source.take().unwrap_or_default();
        if let Some(error) = context.error.borrow_mut().take() {
            if let Some(accepted) = report.accepted.take() {
                self.source.withdraw(accepted);
            }
            self.source
                .admission_restore_last(self.previous_last.take());
            return Outcome::Done(Err(error));
        }
        let Some(original) = report.accepted.take() else {
            self.source
                .admission_restore_last(self.previous_last.take());
            return Outcome::Done(Ok(CheckedReport::new(
                source, report, None, None, None,
            )));
        };
        if !report.diagnostics.is_empty() {
            self.source.withdraw(original);
            self.source
                .admission_restore_last(self.previous_last.take());
            return Outcome::Done(Ok(CheckedReport::new(
                source, report, None, None, None,
            )));
        }
        let prepared = prepare(
            &self.owner,
            self.source.admission_declarations(),
            self.source.admission_sources(),
            self.source.admission_tables().as_deref(),
            self.source.source(),
            report.unit.as_ref(),
            context,
        );
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                // Use the actual accepted journal; its attempt serial stays monotonic.
                self.source.withdraw(original);
                self.source
                    .admission_restore_last(self.previous_last.take());
                return Outcome::Done(Err(error));
            }
        };
        let revision = prepared.0.revision;
        let executable =
            self.owner.publish(prepared, report.unit.as_ref(), &meter);
        self.owner.commit(context);
        self.previous_last = None;
        self.last = Some(LastPublished { revision, original });
        let accepted = CheckedAccepted {
            owner: Rc::clone(&self.owner),
            revision,
            original,
        };
        Outcome::Done(Ok(CheckedReport::new(
            source,
            report,
            executable,
            Some(accepted),
            None,
        )))
    }
    /// Check a line without accepting it, as [`Session::query`] does: an
    /// expression line is generalized, not defaulted. The query runs on a
    /// scratch copy of the session, so it accepts nothing, publishes
    /// nothing and leaves every later line exactly as it would be without
    /// it; files it loads stay in the copy. A file request is answered with
    /// [`Self::reply`]; a later [`Self::line`] or query that passes its
    /// first charge, or a withdrawal that succeeds, abandons it.
    ///
    /// It pays a fresh meter at the producer limits, before the copy: the
    /// text as a line does, then the copy, with the bytes of text the
    /// session holds, each once (source, lines, declaration modules, loaded
    /// files, absent and withdrawn names, a waiting line's text and stems)
    /// in work and its entries (parsed nodes, bindings, cached and settled
    /// entries, table nodes, a waiting line's file errors, and the type
    /// nodes of the lines, bindings and weak variables) in nodes and as
    /// much work again. Then it pays its checking and compile phase.
    ///
    /// # Errors
    ///
    /// `LimitExceeded` when the query exceeds the producer limits.
    pub fn query(
        &mut self,
        text: &str,
    ) -> Outcome<Result<CheckedReport, super::PrepareError>> {
        let meter = Rc::new(RunMeter::new(self.limits));
        // ponytail: the copy is charged in proportion to what it holds
        // (see `Session::admission_copy_size`), not by its exact
        // allocation; meter the clone itself if a query copy ever needs an
        // exact bound.
        let charge = (|| {
            let n = u64::try_from(text.len()).map_err(|_| RunBound::Work)?;
            meter.work(n.checked_mul(4).ok_or(RunBound::Work)?)?;
            let (bytes, entries) = self.source.admission_copy_size();
            meter.work(u64::try_from(bytes).map_err(|_| RunBound::Work)?)?;
            meter.nodes(entries)
        })();
        if let Err(bound) = charge {
            return Outcome::Done(Err(super::PrepareError::LimitExceeded {
                bound,
            }));
        }
        self.query = None;
        let mut scratch = Box::new(self.source.clone());
        let context = CompileContext::new(
            Rc::clone(&self.owner),
            meter,
            self.declaration_limits,
        );
        let outcome = scratch.admission_query(text, &context);
        self.finish_query(String::from(text), scratch, outcome, &context)
    }
    fn finish_query(
        &mut self,
        text: String,
        scratch: Box<Session>,
        outcome: Outcome<session::Report>,
        context: &CompileContext,
    ) -> Outcome<Result<CheckedReport, super::PrepareError>> {
        let report = match outcome {
            Outcome::Request(request) => {
                self.query = Some((text, scratch));
                return Outcome::Request(request);
            }
            Outcome::Done(report) => report,
        };
        if let Some(error) = context.error.borrow_mut().take() {
            return Outcome::Done(Err(error));
        }
        Outcome::Done(Ok(CheckedReport::new(
            text,
            report,
            None,
            None,
            Some(scratch),
        )))
    }

    /// Reject open implicit entries in later lines and queries, as
    /// [`Session::strict`]. Accepted lines keep their earlier checks.
    /// Cached declarations and comparisons are independent of this setting.
    pub fn strict(&mut self, enabled: bool) {
        self.source.strict(enabled);
        if let Some((_, scratch)) = &mut self.query {
            scratch.strict(enabled);
        }
    }

    /// The charge units each compile-time evaluation of later lines and
    /// queries may spend, as [`Session::compile_budget`]. This budget does
    /// not affect cached declarations or comparisons.
    pub fn compile_budget(&mut self, units: u64) {
        self.source.compile_budget(units);
        if let Some((_, scratch)) = &mut self.query {
            scratch.compile_budget(units);
        }
    }

    /// The accepted lines, each followed by a blank line.
    #[must_use]
    pub fn source(&self) -> &str {
        self.source.source()
    }

    /// Accepted lines in order, as [`Session::lines`].
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.source.lines()
    }

    /// Whether a withdrawn line bound `name`, as [`Session::withdrawn`].
    #[must_use]
    pub fn withdrawn(&self, name: &str) -> bool {
        self.source.withdrawn(name)
    }

    /// Open checks of accepted lines, or of the latest binding named
    /// `name`, as [`Session::checks`].
    #[must_use]
    pub fn checks(&self, name: Option<&str>) -> Vec<crate::typed::Check> {
        self.source.checks(name)
    }

    /// Entries the compile phase proved in accepted lines, or in the
    /// latest binding named `name`, as [`Session::settled`].
    #[must_use]
    pub fn settled(&self, name: Option<&str>) -> Vec<check::Settled> {
        self.source.settled(name)
    }

    /// Logical documentation on a binding or resolved name of `report`,
    /// as [`Session::documentation_view`]. A query's report reads the
    /// scratch copy it checked against.
    #[must_use]
    pub fn documentation_view<'a>(
        &'a self,
        report: &'a CheckedReport,
        id: crate::ast::ExprId,
    ) -> Vec<crate::documentation::LogicalBlock<'a>> {
        report
            .scratch
            .as_deref()
            .unwrap_or(&self.source)
            .documentation_view(&report.report, id)
    }

    /// Withdraw the last accepted line.
    ///
    /// Give the result to the machine that ran the line, with
    /// [`CheckedMachine::withdraw`], before it runs another. A host must not
    /// use a refusal to notice that it did not. Until it is told, the machine
    /// either refuses every line with `StaleContext` or runs them and gives
    /// right values. A line that gives a name a value, loads a file or a
    /// prepared module, writes an `impl` with members or declares a type with
    /// a test of its values (`where self < 5`) always leads to the refusal.
    /// `1 + 1` and `use net` do not. Others can too: `len "abc"` does when it
    /// is the first to use a limited type, so the text of a line does not
    /// tell.
    ///
    /// While each of the two has a line that the other has not, as when a new
    /// line waits for its run, the machine refuses with `StaleContext` a
    /// line that was checked before the last one it ran: tell it, or run a
    /// line checked after that one. Once it has run any line after the
    /// `withdraw`, also an earlier one again, the machine can no longer be
    /// told (`InvalidWithdrawal`).
    ///
    /// The code of the withdrawn line is refused with `StaleContext`.
    ///
    /// [`CheckedMachine::withdraw`]: crate::admit::CheckedMachine::withdraw
    ///
    /// # Errors
    ///
    /// `InvalidTicket` when `accepted` is not this session's last accepted
    /// line; `InvalidDeclarations` or `LimitExceeded` when rebuilding the
    /// earlier catalog fails.
    pub fn withdraw(
        &mut self,
        accepted: &CheckedAccepted,
    ) -> Result<Option<CheckedWithdrawal>, super::PrepareError> {
        if !Rc::ptr_eq(&self.owner, &accepted.owner)
            || self.last.as_ref().is_none_or(|last| {
                last.revision != accepted.revision
                    || last.original != accepted.original
            })
        {
            return Err(super::PrepareError::InvalidTicket);
        }
        let meter = Rc::new(RunMeter::new(self.limits));
        let Some(mut preview) = self.source.admission_withdraw_preview(
            accepted.original,
            self.previous_last.as_ref(),
            self.declaration_limits,
            &meter,
        )?
        else {
            return Err(super::PrepareError::InvalidTicket);
        };
        let recalled = self.owner.recall(
            self.source.admission_declarations(),
            &preview.files,
            self.declaration_limits,
        );
        let built = recalled.is_none();
        let checked_declarations = match recalled {
            Some(checked_declarations) => checked_declarations,
            None => Rc::new(
                crate::infer::declarations::check_context_bounded(
                    self.source.admission_declarations(),
                    SourceContext::new(
                        &preview.files,
                        self.source.admission_sources().prepared,
                    ),
                    self.declaration_limits,
                    Rc::clone(&meter),
                )
                .map_err(|error| prepare_error(error, &meter))?,
            ),
        };
        let mut state = self.owner.published.borrow_mut();
        let latest = state.latest.clone();
        let removed = latest.ok_or(super::PrepareError::InvalidTicket)?;
        let revision = state.next_revision;
        let next_revision = revision
            .checked_add(1)
            .ok_or(super::PrepareError::RevisionExhausted)?;
        let mut next = state.next_generation;
        let generations = Generations::extend(
            &preview.tables.0,
            Some(&removed.generations),
            &mut next,
            &meter,
        )
        .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        let prelude_selectors = capture_prelude_selectors(
            self.source.admission_declarations(),
            &checked_declarations,
            &meter,
        )?;
        let catalog = Rc::new(Catalog {
            compared: Box::default(),
            prelude_selectors,
            tables: Rc::new(RefCell::new(core::mem::take(
                &mut preview.tables.0,
            ))),
            checked_declarations: Rc::clone(&checked_declarations),
            generations,
            revision,
            source: preview.source.into_boxed_str(),
        });
        if self.pending_source.is_some() {
            self.source
                .admission_restore_last(self.previous_last.take());
        }
        self.source.admission_abandon();
        let Some(original) = self.source.withdraw(accepted.original) else {
            return Err(super::PrepareError::InvalidTicket);
        };
        // A waiting query's copy still holds the withdrawn line.
        self.query = None;
        state.latest = Some(Rc::clone(&catalog));
        state.next_revision = next_revision;
        state.next_generation = next;
        if built {
            *self.owner.remembered.borrow_mut() = Some(Remembered {
                declarations: self.source.admission_declarations().clone(),
                files: preview.files,
                limits: self.declaration_limits,
                checked_declarations,
                compared: Compared::default(),
            });
        }
        self.last = None;
        self.pending_source = None;
        Ok(Some(CheckedWithdrawal {
            owner: Rc::clone(&self.owner),
            removed,
            catalog,
            original,
        }))
    }
}

#[cfg(test)]
pub(super) fn execute_metered(
    session: &CheckedSession,
    code: &super::code::Code,
    context: &CompileContext,
    limits: super::RunLimits,
) -> (
    Outcome<Result<crate::value::Value, crate::vm::Fault>>,
    u64,
    Rc<RunMeter>,
) {
    use crate::check::Preparation;
    let meter = Rc::new(RunMeter::new(limits));
    let mut machine = crate::vm::Machine::new(None);
    let outcome = crate::vm::retained::evaluate_prepared(
        &mut machine,
        &code.program,
        |machine, program, mapping| {
            crate::vm::retained::install_shapes(
                machine,
                program,
                mapping,
                &code.shapes,
                context.meter(),
            )?;
            context.install(
                machine,
                program,
                session.source.admission_declarations(),
                session.source.admission_sources(),
            )?;
            crate::vm::retained::install_meter(machine, Rc::clone(&meter));
            Ok::<_, super::PrepareError>(())
        },
    )
    .unwrap();
    (outcome, machine.charged(), meter)
}
