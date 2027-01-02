//! Checking source and scripts to produce checked code (`Code` and `Executable`) and reports, choosing the catalog a run of the code is in and lending it to native backends.

use super::catalog::{Catalog, Space};
use super::checked_session::{CheckedReport, CheckedSession};
use super::preparation::{prepare, CompileContext};
use super::{charge_prepared, Producer};
use crate::check;
use crate::embed::{Outcome, Reply, Request};
use crate::meter::{RunBound, RunMeter};
use crate::resolve::sources::SourceContext;
use crate::session;
use crate::value::copy::Copier;
use crate::{capture::requirements, compile::admission::compile, hir};
use alloc::{rc::Rc, string::String, vec::Vec};

pub struct Code {
    // The program drops before its catalog owner.
    pub(crate) program: crate::mir::Program,
    pub(crate) shapes: Vec<Rc<crate::mir::shape::BodyShape>>,
    /// Original main IR roots; latest-catalog lowering never replays source/checking.
    pub(crate) roots: Vec<usize>,
    pub(crate) catalog: Rc<Catalog>,
    pub(crate) owner: Rc<Producer>,
    pub(crate) charges: super::Charges,
}
impl Drop for Code {
    fn drop(&mut self) {
        crate::mir::shape::drain_program(&mut self.program);
    }
}
/// Original compiler code, with no conversion from public Unit or Program.
#[derive(Clone)]
pub struct Executable(
    pub(crate) Rc<Code>,
    /// Source-only lowering input; transfer snapshots can hold only Code.
    pub(crate) Option<Rc<Vec<usize>>>,
    /// Fresh script evidence. Retained and reconstructed code has none.
    pub(in super::super) Option<hir::Assessment>,
    /// Whether the program declares resources, read from its tables
    /// before any engine could reach them. Admission reads this, never
    /// the catalog's shared tables, which an external engine can write.
    pub(crate) bool,
);
impl Executable {
    #[must_use]
    pub fn source(&self) -> &str {
        &self.0.catalog.source
    }

    /// Borrow the program for a native backend whose data members are
    /// `members` (`namespace.label` keys): an ordinary program, a data
    /// program whose every Host declaration is a member, or a carried
    /// program, whose resources sit only at closed positions. A backend
    /// runs a carried program at the full resource price, and only
    /// against an admitted run that issues its resources
    /// ([`super::CheckedMachine::begin_external`](super::super::CheckedMachine::begin_external));
    /// [`crate::check::Standalone::for_native`] refuses it.
    ///
    /// The program is the join a [`super::CheckedMachine`](super::super::CheckedMachine) installs for
    /// this code when no earlier run of its producer is installed, as
    /// [`super::CheckedMachine::begin_external`](super::super::CheckedMachine::begin_external) does on a fresh machine:
    /// body for body the program admission proves. It is joined under
    /// [`super::RunLimits::default`], and no owned program escapes the
    /// borrow.
    ///
    /// # Errors
    /// The source namespace and byte span of an open or unproved
    /// transport position, or of a data position the members do not
    /// cover. Code without fresh script evidence, and code whose join is
    /// refused, is refused at main.
    pub fn for_native<T>(
        &self,
        members: &'static [&'static str],
        emit: impl FnOnce(&crate::mir::Program) -> T,
    ) -> Result<T, (usize, crate::token::Span)> {
        use crate::{capture::resources::data_members, hir::Ingress};
        let main = || {
            let program = &self.0.program;
            let tables = program.tables.borrow();
            let node = &tables.nodes[program.bodies[program.main].node];
            (node.namespace, node.span)
        };
        // The route is the one checking assessed; only a data program's
        // declarations, which `emit` reads as they are, are read here.
        if self.3 {
            let admitted = self.2.filter(|proof| match proof.ingress {
                Ingress::Ordinary | Ingress::Carried => true,
                Ingress::Data => {
                    data_members(&self.0.program.tables.borrow(), members)
                }
                Ingress::Unknown => false,
            });
            if admitted.is_none() {
                return Err(self
                    .2
                    .map_or_else(main, |proof| (proof.namespace, proof.span)));
            }
        }
        let meter = Rc::new(RunMeter::new(super::RunLimits::default()));
        let prepared = self
            .to_run(None, &meter)
            .and_then(|code| {
                super::machine::prepare_program(
                    &crate::vm::Machine::new(None),
                    &code,
                    &[],
                    None,
                    true,
                    &meter,
                )
            })
            .map_err(|_| main())?;
        let program = prepared.program();
        // The shared read borrow stays held: `emit` cannot write the tables.
        let _tables = program.tables.borrow();
        Ok(emit(program))
    }
    #[must_use]
    pub fn preparation_charges(&self) -> super::Charges {
        self.0.charges
    }
    /// This code for a run on a machine that has `installed` of its producer.
    ///
    /// It runs in the catalog it was checked in. The latest can have lines
    /// that were checked and did not run yet, whose files, members and
    /// meanings are not for this run. A machine that ran a later line needs
    /// the code compiled anew, in what the machine and the session both have.
    ///
    /// `StaleContext` when the session does not have the line, and when the
    /// machine and the session went apart: each has a line that the other has
    /// not, so neither catalog is right for this run.
    pub(crate) fn to_run(
        &self,
        installed: Option<&Rc<Catalog>>,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, super::RunError> {
        let latest = self.latest(meter)?;
        let own = &self.0.catalog;
        let holds = |catalog: &Rc<Catalog>, earlier: &Rc<Catalog>| {
            Rc::ptr_eq(catalog, earlier)
                || catalog.generations.holds(&earlier.generations)
        };
        let stale = || super::RunError::StaleContext {
            at: super::Locator::default(),
        };
        if !holds(&latest, own) {
            return Err(stale());
        }
        let newer =
            installed.filter(|installed| installed.revision > own.revision);
        let target = match newer {
            None => own,
            Some(newer) if holds(&latest, newer) => newer,
            // The machine was not told of a withdrawal.
            Some(newer) if holds(newer, &latest) => &latest,
            Some(_) => return Err(stale()),
        };
        // A withdrawal publishes a newer catalog with fewer lines, and
        // `CheckedSession::go_back` can bring the line back to the session
        // alone: the machine then has no line after this one.
        if Rc::ptr_eq(target, own) || !holds(target, own) {
            meter.edges(1)?;
            return Ok(self.clone());
        }
        self.compiled_in(target, meter)
    }

    pub(crate) fn latest(
        &self,
        meter: &RunMeter,
    ) -> Result<Rc<Catalog>, super::RunError> {
        self.0
            .owner
            .latest(meter)?
            .ok_or(super::RunError::MissingProducer)
    }

    /// This code compiled anew in `target`, after checking that it has all
    /// the code names. The checks always pass, as `target` holds the code's
    /// own catalog; they stay so that an earlier line that runs again costs
    /// what it did.
    fn compiled_in(
        &self,
        target: &Rc<Catalog>,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, super::RunError> {
        for (space, indices) in [
            (Space::Node, self.0.roots.as_slice()),
            (
                Space::Definition,
                self.1.as_deref().map_or(&[], Vec::as_slice),
            ),
        ] {
            meter.work(
                u64::try_from(indices.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            for index in indices {
                let old = self.0.catalog.generations.get(space, *index);
                if old.is_none() || old != target.generations.get(space, *index)
                {
                    return Err(super::RunError::StaleContext {
                        at: super::Locator {
                            node: (space == Space::Node).then_some(*index),
                            ..super::Locator::default()
                        },
                    });
                }
            }
        }
        meter.edges(self.0.shapes.len())?;
        let shapes = self
            .0
            .shapes
            .iter()
            .map(|shape| Some(Rc::clone(shape)))
            .collect::<Vec<_>>();
        let count = self
            .0
            .program
            .inits
            .len()
            .checked_add(1)
            .ok_or_else(|| meter.refuse(RunBound::Edges))?;
        meter.edges(count)?;
        let mut roots = alloc::vec![self.0.program.main];
        for (module, body) in &self.0.program.inits {
            meter.work(1)?;
            let old = self.0.catalog.generations.get(Space::Module, *module);
            if old.is_none()
                || old != target.generations.get(Space::Module, *module)
            {
                return Err(super::RunError::StaleContext {
                    at: super::Locator::default(),
                });
            }
            roots.push(*body);
        }
        super::machine::program_generation_references(
            &self.0.program,
            &shapes,
            &roots,
            super::machine::ReferenceOrigins::Uniform(&self.0.catalog),
            target,
            meter,
        )?;
        let roots = Copier {
            meter: Rc::clone(meter),
        }
        .scalars(&self.0.roots)?;
        meter.nodes(1)?;
        meter.edges(3)?;
        let mut unit = hir::Unit {
            assessment: None,
            tables: Rc::clone(&target.tables),
            written_members: self.1.clone(),
            modules: target.tables.borrow().modules.len(),
            main: roots,
            parameters: Vec::new(),
            plan: Vec::new(),
            input: self.0.program.input,
        };
        let compiled = compile(&unit, Rc::clone(meter), requirements)?;
        Ok(Self(
            Rc::new(Code {
                program: compiled.program,
                shapes: compiled.shapes,
                roots: core::mem::take(&mut unit.main),
                catalog: Rc::clone(target),
                owner: Rc::clone(&self.0.owner),
                charges: meter.charges(),
            }),
            unit.written_members,
            None,
            self.3,
        ))
    }

    /// Check `source` in a fresh session, answering its file requests from
    /// `files_text`.
    ///
    /// # Errors
    ///
    /// Any [`CheckedSession::new`] or [`CheckedSession::reply`] error;
    /// `InvalidState` when the source asks for a host call; `InvalidSource`
    /// at the first diagnostic when the source does not check.
    pub fn check_source(
        source: &str,
        declarations: crate::decl::Declarations,
        mut files_text: Vec<(String, String)>,
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<Self, super::PrepareError> {
        let mut session = CheckedSession::new(
            declarations,
            options,
            declaration_limits,
            limits,
        )?;
        let mut outcome = session.line(source);
        loop {
            outcome = match outcome {
                Outcome::Request(Request::File { stem }) => {
                    let text = files_text
                        .iter()
                        .position(|(name, _)| *name == stem)
                        .map(|index| files_text.swap_remove(index).1);
                    session.reply(Reply::File(text))?
                }
                Outcome::Request(Request::Call { .. }) => {
                    return Err(super::PrepareError::InvalidState)
                }
                Outcome::Done(report) => {
                    let report = report?;
                    return report.executable.ok_or_else(|| {
                        super::PrepareError::InvalidSource {
                            site: report
                                .report
                                .diagnostics
                                .first()
                                .map_or_else(
                                    crate::token::Span::default,
                                    diagnostic_span,
                                ),
                        }
                    });
                }
            };
        }
    }
}

impl Executable {
    /// Check `source` as a script, with the semantics of
    /// [`check::check_at`]: the entry is the `main` namespace
    /// (`Origin::This`), `home` is its file stem so `self.child` resolves
    /// beside it, and every module it uses comes from `files_text` (stem,
    /// text), as `check_at` takes them. Unlike [`Self::check_source`],
    /// which checks `source` as one session line, documentation follows
    /// whole-file rules and every diagnostic is returned.
    ///
    /// The report carries the warnings and all diagnostics; its
    /// executable is present exactly when there are none. It has no
    /// accepted line: a script is not a session.
    ///
    /// # Errors
    ///
    /// `InvalidDeclarations` if the host declarations fail to check,
    /// `LimitExceeded` if checking, lowering or compiling exceeds `limits`,
    /// or `InvalidSource` if the checked source names an incompatible
    /// intrinsic.
    ///
    /// # Examples
    ///
    /// The raw script checker expects source texts in its third argument.
    ///
    /// ```compile_fail,E0308
    /// # use fipe_admit::admit::Executable;
    /// # use fipe_semantic::decl;
    /// # use fipe_library::library;
    /// fn check(input: library::Prepared) {
    ///     let _ = Executable::check_script("1", "main", input, &decl::Declarations::new(),
    ///         Default::default(), Default::default(), Default::default());
    /// }
    /// ```
    pub fn check_script(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        declarations: &crate::decl::Declarations,
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        Self::script(
            source,
            home,
            files_text,
            (declarations, None),
            options,
            declaration_limits,
            limits,
        )
    }

    /// Check a script with the declarations and owner-local imports in `prepared`.
    /// Adjacent raw files may have the same name as a row-local spelling:
    /// the owner retains its binding and the entry can import the raw file.
    /// Prepared text is charged once at the file-reply rate.
    ///
    /// # Errors
    ///
    /// As for [`Self::check_script`]. A raw stem equal to a selected
    /// prepared source is refused with `InvalidSource` before parsing.
    ///
    /// # Examples
    ///
    /// The checked script and session constructors retain the original source context.
    ///
    /// ```
    /// # use fipe_admit::admit::{self, Executable};
    /// # use fipe_library::library;
    /// fn check(input: library::Prepared) -> Result<(), admit::PrepareError> {
    ///     Executable::check_prepared_script("1", "main", vec![], &input,
    ///         Default::default(), Default::default(), Default::default())?;
    ///     admit::CheckedSession::with_prepared(input, Default::default(),
    ///         Default::default(), Default::default())?;
    ///     Ok(())
    /// }
    /// ```
    pub fn check_prepared_script(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        prepared: &crate::library::Prepared,
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        refuse_selected(prepared, &files_text)?;
        Self::script(
            source,
            home,
            files_text,
            (prepared.declarations(), Some(prepared)),
            options,
            declaration_limits,
            limits,
        )
    }

    fn script(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        input: (
            &crate::decl::Declarations,
            Option<&crate::library::Prepared>,
        ),
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        let owner = Producer::new(input.0, None, declaration_limits, limits)?;
        Self::script_owned(
            &owner,
            source,
            home,
            files_text,
            input,
            options,
            declaration_limits,
            limits,
        )
    }

    /// Check a script as [`Self::check_script`] does, published by `owner`.
    #[expect(
        clippy::too_many_arguments,
        reason = "the script inputs of check_script plus its owner"
    )]
    pub(crate) fn script_owned(
        owner: &Rc<Producer>,
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        input: (
            &crate::decl::Declarations,
            Option<&crate::library::Prepared>,
        ),
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        Self::script_sharing(
            owner,
            None,
            source,
            home,
            files_text,
            input,
            options,
            declaration_limits,
            limits,
        )
    }

    /// As [`Self::script_owned`], taking the host declarations from
    /// `shared` when it keeps them.
    #[expect(
        clippy::too_many_arguments,
        reason = "the script inputs of check_script plus its owner and shared declarations"
    )]
    pub(super) fn script_sharing(
        owner: &Rc<Producer>,
        shared: Option<Rc<super::scripts::SharedDeclarations>>,
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        input: (
            &crate::decl::Declarations,
            Option<&crate::library::Prepared>,
        ),
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        let (declarations, prepared) = input;
        let meter = Rc::new(RunMeter::new(limits));
        if let Some(prepared) = prepared {
            charge_prepared(prepared, &meter)?;
        }
        // The charges of a session line and of its file replies.
        let charged = (|| {
            let n = u64::try_from(source.len()).map_err(|_| RunBound::Work)?;
            meter.work(n.checked_mul(4).ok_or(RunBound::Work)?)?;
            for (_, text) in &files_text {
                meter.work(
                    u64::try_from(text.len()).map_err(|_| RunBound::Work)?,
                )?;
            }
            Ok(())
        })();
        charged
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        let report = |diagnostics, warnings, executable| {
            script_report(source, diagnostics, warnings, executable)
        };
        let mut diagnostics = Vec::new();
        let module = crate::parse::parse(crate::lex::lex(source))
            .map_err(|errors| {
                diagnostics
                    .extend(errors.into_iter().map(check::Error::Syntax));
            })
            .ok();
        let mut files = alloc::borrow::Cow::Borrowed(
            prepared.map_or(&[][..], crate::library::Prepared::modules),
        );
        for (stem, text) in files_text {
            match crate::parse::parse(crate::lex::lex(&text)) {
                Ok(module) => files.to_mut().push((stem, module)),
                Err(errors) => {
                    diagnostics.extend(errors.into_iter().map(|error| {
                        check::Error::File {
                            stem: stem.clone(),
                            error,
                        }
                    }));
                }
            }
        }
        let Some(module) = module.filter(|_| diagnostics.is_empty()) else {
            return Ok(report(diagnostics, Vec::new(), None));
        };
        let mut context = CompileContext::new(
            Rc::clone(owner),
            Rc::clone(&meter),
            declaration_limits,
        );
        context.shared = shared;
        let sources = SourceContext::new(&files, prepared);
        let (unit, warnings) = check::check_at_checked(
            &module,
            declarations,
            sources,
            options,
            Some(home),
            &context,
        );
        if let Some(error) = context.error.borrow_mut().take() {
            return Err(error);
        }
        let unit = match unit {
            Ok(unit) => unit,
            Err(diagnostics) => return Ok(report(diagnostics, warnings, None)),
        };
        let prepared = prepare(
            owner,
            declarations,
            sources,
            Some(&unit.tables()),
            source,
            Some(&unit),
            &context,
        )?;
        let mut executable = owner.publish(prepared, Some(&unit), &meter);
        if let Some(code) = &mut executable {
            code.2 = unit.assessment;
        }
        Ok(report(Vec::new(), warnings, executable))
    }
}

/// Refuse a raw file whose stem is that of a selected prepared source.
pub(super) fn refuse_selected(
    prepared: &crate::library::Prepared,
    files_text: &[(String, String)],
) -> Result<(), super::PrepareError> {
    if files_text.is_empty() {
        return Ok(());
    }
    let selected: alloc::collections::BTreeSet<_> =
        prepared.sources().map(|(name, _)| name).collect();
    if files_text
        .iter()
        .any(|(name, _)| selected.contains(name.as_str()))
    {
        return Err(super::PrepareError::InvalidSource {
            site: crate::token::Span::default(),
        });
    }
    Ok(())
}

/// A script's report: it has no parsed line and no accepted ticket.
pub(super) fn script_report(
    source: &str,
    diagnostics: Vec<session::Diagnostic>,
    warnings: Vec<crate::typed::Warning>,
    executable: Option<Executable>,
) -> CheckedReport {
    CheckedReport::new(
        String::from(source),
        session::Report {
            warnings,
            module: None,
            offset: 0,
            diagnostics,
            resolved: None,
            typed: None,
            checks: Vec::new(),
            settled: Vec::new(),
            unit: None,
            accepted: None,
        },
        executable,
        None,
        None,
    )
}

const fn diagnostic_span(
    diagnostic: &session::Diagnostic,
) -> crate::token::Span {
    match diagnostic {
        check::Error::Syntax(error) | check::Error::File { error, .. } => {
            error.span
        }
        check::Error::Resolve(error)
        | check::Error::FileResolve { error, .. } => error.span,
        check::Error::Type(error) | check::Error::FileType { error, .. } => {
            error.span
        }
        check::Error::Compile { span, .. } => *span,
    }
}
