//! `Context`, `Checked` and `Execution`: preparing and running checked work.
#![deny(clippy::wildcard_enum_match_arm)]

use super::interface::{declarations, offers, Machine, WorkOffers};
use super::routing::Running;
use super::{
    Host, Progress, Rc, RefCell, Refusal, ResourceDomain, Selection, Status,
    Value, Weak, Withheld,
};
use fipe_admit::admit;
use fipe_admit::admit::{CheckedSession, Executable};
use fipe_ast::ast::{Entry, ExprKind, ItemKind};
use fipe_base::meter::{
    declarations::Limits as DeclarationLimits, ProducerLimits, RunError,
    RunLimits,
};
use fipe_check::check;
use fipe_embed::embed::{Outcome, Reply, Request};
use fipe_lex::lex;
use fipe_library::library;
use fipe_parse::parse;
use fipe_semantic::decl;

pub(super) struct ContextState {
    pub(super) identity: ResourceDomain,
    pub(super) executions: Vec<Weak<RefCell<Running>>>,
}

pub(super) const fn refusal(error: &RunError) -> Refusal {
    match error {
        RunError::InputArity { .. }
        | RunError::InputMismatch { .. }
        | RunError::InvalidInputReference { .. } => Refusal::Input,
        RunError::MissingMember { .. } => Refusal::Member,
        RunError::InvalidCall | RunError::AlreadyDispatched => {
            Refusal::Association
        }
        RunError::MissingProducer
        | RunError::StaleContext { .. }
        | RunError::InvalidContract { .. }
        | RunError::InvalidReference { .. }
        | RunError::ValueProof { .. }
        | RunError::IncompatibleDeclaration { .. }
        | RunError::MissingIntrinsic { .. }
        | RunError::IncompatibleIntrinsic { .. }
        | RunError::UnsupportedTransport { .. }
        | RunError::Incomplete { .. }
        | RunError::InvalidOffer { .. }
        | RunError::DuplicateOffer { .. }
        | RunError::InvalidReply
        | RunError::InvalidWithdrawal
        | RunError::RunPaused
        | RunError::LimitExceeded { .. } => Refusal::Profile,
    }
}

/// One original checked session over selected canonical facets and sources.
///
/// Prepared programs may import supplied sources and contain one closed
/// expression, with local block bindings. Each execution uses one set of offers.
pub struct Context {
    pub(super) session: CheckedSession,
    pub(super) declarations: decl::Declarations,
    sources: &'static [library::Source<'static>],
    imports: String,
    pub(super) offers: Rc<WorkOffers>,
    source: Rc<str>,
    pub(super) shared: Rc<RefCell<ContextState>>,
    pub(super) serial: u64,
}
impl Default for Context {
    fn default() -> Self {
        Self::withholding(&[])
    }
}
/// Private code/context pairing, not an artifact/admission certificate.
#[derive(Clone)]
pub struct Checked {
    pub(super) code: Executable,
    pub(super) context: ResourceDomain,
    pub(super) source: Rc<str>,
}
pub struct Execution(pub(super) Rc<RefCell<Running>>);
impl Context {
    /// Install selected canonical declarations and run `imports` in one session.
    ///
    /// Registration order is `time_types`, `time_effects`, `io_types`,
    /// `io_effects`, `app.work`, `app.data`, skipping unselected facets.
    /// Source requests are answered only from `sources`, and Core caches each
    /// loaded source in the session.
    /// No declaration text or host handler comes from the consumer.
    /// Unselected facets are absent. If execution can reach a declared
    /// member without an offer, admission refuses the run before any host
    /// call. Unsupported facets or time groups give [`Refusal::Selection`].
    /// Bad or unknown sources give [`Refusal::Source`].
    pub fn new(
        selection: &Selection<'_>,
        sources: &'static [library::Source<'static>],
        imports: &str,
    ) -> Result<Self, Refusal> {
        selection.validate()?;
        if sources.iter().enumerate().any(|(index, source)| {
            sources[..index]
                .iter()
                .any(|prior| prior.name == source.name)
        }) {
            return Err(Refusal::Source);
        }
        let declarations = declarations(selection);
        let offers = offers(&declarations, selection);
        Self::with_offers(declarations, sources, imports, offers)
    }
    fn with_offers(
        declarations: decl::Declarations,
        sources: &'static [library::Source<'static>],
        imports: &str,
        offers: Rc<WorkOffers>,
    ) -> Result<Self, Refusal> {
        let mut session = CheckedSession::new(
            declarations.clone(),
            check::Options::default(),
            DeclarationLimits::default(),
            ProducerLimits::default(),
        )
        .map_err(|_| Refusal::Profile)?;
        let report = Self::line(&mut session, sources, imports)?;
        Ok(Self {
            source: report.source().into(),
            session,
            declarations,
            sources,
            imports: imports.into(),
            offers,
            shared: Rc::new(RefCell::new(ContextState {
                identity: ResourceDomain::new(),
                executions: vec![],
            })),
            serial: 0,
        })
    }
    fn line(
        session: &mut CheckedSession,
        sources: &[library::Source<'_>],
        source: &str,
    ) -> Result<admit::CheckedReport, Refusal> {
        let mut outcome = session.line(source);
        loop {
            match outcome {
                Outcome::Done(report) => {
                    let report = report.map_err(|_| Refusal::Source)?;
                    if !report.diagnostics().is_empty() {
                        return Err(Refusal::Source);
                    }
                    return Ok(report);
                }
                Outcome::Request(Request::File { stem }) => {
                    let text = sources
                        .iter()
                        .find(|source| source.name == stem)
                        .map(|source| source.text.to_owned());
                    outcome = session
                        .reply(Reply::File(text))
                        .map_err(|_| Refusal::Source)?;
                }
                Outcome::Request(Request::Call { .. }) => {
                    return Err(Refusal::Source)
                }
            }
        }
    }
    /// Select all compiled legacy facets, omitting the named work/data labels.
    /// A run reaching an omitted member refuses before any host call.
    ///
    /// # Panics
    /// If the engine's canonical declarations or legacy imports do not check.
    #[must_use]
    pub fn withholding(withheld: &[&str]) -> Self {
        let selection = Selection {
            time: None,
            io: None,
            work: cfg!(feature = "native-io").then_some(Withheld(withheld)),
            data: cfg!(feature = "data").then_some(Withheld(withheld)),
        };
        let mut imports = String::new();
        if selection.work.is_some() {
            imports.push_str("use app.work\n");
        }
        if selection.data.is_some() {
            imports.push_str("use app.data\n");
        }
        Self::new(&selection, &[], imports.trim_end()).unwrap()
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn prepare(&mut self, source: &str) -> Result<Checked, Refusal> {
        let serial = self.serial.checked_add(1).ok_or(Refusal::Exhausted)?;
        let module =
            parse::parse_line(lex::lex(source)).map_err(|_| Refusal::Source)?;
        let mut expressions = 0;
        for entry in &module.entries {
            match entry {
                Entry::Item(item)
                    if matches!(item.kind, ItemKind::Use { .. }) => {}
                Entry::Line(id)
                    if !matches!(
                        module.expr(*id).unwrap().kind,
                        ExprKind::Bind { .. }
                    ) =>
                {
                    expressions += 1;
                }
                Entry::Item(_) | Entry::Line(_) => {
                    return Err(Refusal::Profile)
                }
            }
        }
        if expressions != 1 {
            return Err(Refusal::Profile);
        }
        let report = Self::line(&mut self.session, self.sources, source)?;
        let code = report.into_executable().ok_or(Refusal::Source)?;
        self.serial = serial;
        self.source = code.source().into();
        Ok(Checked {
            source: self.source.clone(),
            code,
            context: self.shared.borrow().identity.clone(),
        })
    }
    pub fn execute(
        &mut self,
        host: &mut Host,
        checked: &Checked,
        input: Option<Value>,
    ) -> Result<(Execution, Progress), Refusal> {
        let identity = self.shared.borrow().identity.clone();
        if identity != checked.context {
            return Err(Refusal::Context);
        }
        {
            let state = host.state.borrow();
            if state.context.as_ref().is_some_and(|c| c != &identity) {
                return Err(Refusal::Context);
            }
        }
        let mut machine = Machine::new(self.offers.clone(), Some(100_000));
        let limits = RunLimits::default();
        let outcome = match input {
            Some(input) => machine.run_with_input(&checked.code, input, limits),
            None => machine.run(&checked.code, limits),
        }
        .map_err(|error| refusal(&error))?;
        host.state.borrow_mut().context = Some(identity.clone());
        let mut running = Running {
            machine,
            code: checked.code.clone(),
            source: checked.source.clone(),
            context: identity,
            execution: ResourceDomain::new(),
            call: None,
            pending: None,
            valid: true,
        };
        let progress = running.pump(host, outcome);
        let execution = Execution(Rc::new(RefCell::new(running)));
        let mut shared = self.shared.borrow_mut();
        shared.executions.retain(|e| e.strong_count() > 0);
        shared.executions.push(Rc::downgrade(&execution.0));
        Ok((execution, progress))
    }
    /// Preflight generations, invalidate observers, abandon Machines, then revoke old resources.
    /// Rebuild the checked session without changing the Host clock or retained deadlines.
    pub fn reset(&mut self, host: &mut Host) -> Result<Vec<Status>, Refusal> {
        let generation = host
            .state
            .borrow()
            .generation
            .checked_add(1)
            .ok_or(Refusal::Exhausted)?;
        let serial = self.serial.checked_add(1).ok_or(Refusal::Exhausted)?;
        {
            let state = host.state.borrow();
            if state
                .context
                .as_ref()
                .is_some_and(|c| c != &self.shared.borrow().identity)
            {
                return Err(Refusal::Context);
            }
        }
        #[cfg(feature = "data")]
        host.state
            .borrow()
            .data
            .registry
            .borrow()
            .preflight_reset()
            .map_err(|_| Refusal::Exhausted)?;
        let fresh = Self::with_offers(
            self.declarations.clone(),
            self.sources,
            &self.imports,
            Rc::clone(&self.offers),
        )?;
        for execution in &self.shared.borrow().executions {
            if let Some(execution) = execution.upgrade() {
                let mut e = execution.borrow_mut();
                e.pending = None;
                e.call = None;
                e.valid = false;
                e.machine.abandon();
            }
        }
        let abandoned = {
            let mut state = host.state.borrow_mut();
            #[cfg(feature = "data")]
            state.data.registry.borrow_mut().reset();
            let abandoned = state.invalidate();
            state.generation = generation;
            state.operations.next = 0;
            #[cfg(feature = "native-io")]
            {
                state.native.fail_setup = false;
            }
            abandoned
        };
        *self = Self {
            serial,
            offers: Rc::clone(&self.offers),
            ..fresh
        };
        Ok(abandoned)
    }
}
impl Execution {
    /// Reuse this Machine only after its previous request was answered, in its original context.
    pub fn run(
        &mut self,
        context: &Context,
        host: &mut Host,
        checked: &Checked,
        input: Option<Value>,
    ) -> Result<Progress, Refusal> {
        let mut running = self.0.borrow_mut();
        if running.pending.is_some() {
            return Err(Refusal::Busy);
        }
        if !running.valid
            || running.context != context.shared.borrow().identity
            || running.context != checked.context
        {
            return Err(Refusal::Context);
        }
        {
            let state = host.state.borrow();
            if state.context.as_ref() != Some(&running.context) {
                return Err(Refusal::Context);
            }
        }
        let limits = RunLimits::default();
        let outcome = match input {
            Some(input) => {
                running.machine.run_with_input(&checked.code, input, limits)
            }
            None => running.machine.run(&checked.code, limits),
        }
        .map_err(|error| refusal(&error))?;
        running.source = checked.source.clone();
        running.code = checked.code.clone();
        Ok(running.pump(host, outcome))
    }
}

#[cfg(test)]
#[path = "context_tests.rs"]
mod tests;
