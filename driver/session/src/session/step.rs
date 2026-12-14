//! Running a line from its first submission through any file replies.

use super::{
    Accepted, Diagnostic, Files, Last, Pending, Report, Request, Session,
    SEPARATOR,
};
use crate::{
    ast::Module,
    check::{local, timed_compile, Preparation},
    embed::{Outcome, Reply},
    frame::Frame,
    lex::{lex, Lexed},
    parse::{self, parse},
    resolve::{self, Resolved},
    token::Span,
    typed::Typed,
};
use alloc::{string::String, vec::Vec};

type Lowered = (
    crate::hir::Unit,
    Vec<crate::check::Settled>,
    Option<crate::lowering::Journal>,
);

impl Session {
    pub(super) fn reply_with_context(
        &mut self,
        reply: Reply,
        context: Option<&dyn Preparation>,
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

    pub(super) fn start(
        &mut self,
        text: &str,
        accept: bool,
        context: Option<&dyn Preparation>,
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

    fn step(
        &mut self,
        mut pending: Pending,
        context: Option<&dyn Preparation>,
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
        let (mut checked, files) =
            self.check_line(&module, &mut pending, offset);
        let lowered = self.lower_clean(
            &module,
            &mut checked,
            offset,
            pending.accept,
            context,
        );
        let (unit, settled, journal) = match lowered {
            Some((unit, proved, kept)) => (Some(unit), proved, kept),
            None => (None, Vec::new(), None),
        };
        let crate::check::Checked {
            resolved,
            typed,
            diagnostics,
        } = checked;
        let checks = typed
            .as_ref()
            .map_or_else(Vec::new, |typed| typed.checks.clone());
        let accepted = match (&resolved, &typed) {
            (Some(resolved), Some(typed))
                if can_accept(
                    pending.accept,
                    diagnostics.len(),
                    files,
                    context,
                ) =>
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

    fn file_diagnostics(&self, pending: &mut Pending) -> Vec<Diagnostic> {
        let mut diagnostics = core::mem::take(&mut pending.errors);
        for stem in &pending.loaded {
            diagnostics.extend(crate::check::file_errors(
                stem,
                &self.declarations,
                &self.files,
                &self.declared,
            ));
        }
        diagnostics
    }

    fn check_line(
        &self,
        module: &Module,
        pending: &mut Pending,
        offset: usize,
    ) -> (crate::check::Checked, usize) {
        let mut diagnostics = self.file_diagnostics(pending);
        let files = diagnostics.len();
        let mut checked = crate::check::stages(
            module,
            &self.declarations,
            &self.files,
            Some(&self.frame),
            &self.declared,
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
        checked.diagnostics = diagnostics;
        (checked, files)
    }

    fn lower_clean(
        &mut self,
        module: &Module,
        checked: &mut crate::check::Checked,
        offset: usize,
        accept: bool,
        context: Option<&dyn Preparation>,
    ) -> Option<Lowered> {
        let files_valid = self.declared.files.borrow().values().all(|file| {
            file.resolve_errors.is_empty() && file.type_errors.is_empty()
        });
        if !checked.diagnostics.is_empty() || !files_valid {
            return None;
        }
        let (Some(resolved), Some(typed)) =
            (&checked.resolved, &mut checked.typed)
        else {
            return None;
        };
        match self.lower(module, resolved, typed, offset, accept, context) {
            Ok(lowered) => lowered,
            Err(errors) => {
                checked.diagnostics.extend(errors);
                None
            }
        }
    }

    /// Lower a checked line and run the compile phase over it.
    fn lower(
        &mut self,
        module: &Module,
        resolved: &Resolved,
        typed: &mut Typed,
        offset: usize,
        accept: bool,
        context: Option<&dyn Preparation>,
    ) -> Result<Option<Lowered>, Vec<Diagnostic>> {
        // An accepted line is emitted into the session's index, journaled
        // so a refusal by the compile phase undoes it; a query owns a copy.
        let lines = self.frame.lines().len();
        let empty = crate::lowering::Index::default();
        let reader = self.index.as_ref().unwrap_or(&empty);
        if let Some(context) = context {
            let charged = (|| {
                for shape in &typed.shapes {
                    context.meter().work(1)?;
                    context.meter().edges(shape.parameter_kinds.len())?;
                }
                Ok::<_, crate::meter::RunBound>(())
            })();
            if let Err(bound) = charged {
                context.failed(crate::meter::PrepareError::LimitExceeded {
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
            if let Err(bound) = crate::lowering::Index::precharge_shape_roles(
                &prepared,
                context.meter(),
            ) {
                context.failed(crate::meter::PrepareError::LimitExceeded {
                    bound,
                });
                return Err(Vec::new());
            }
        }
        let index = self.index.get_or_insert_with(crate::check::host_index);
        index.capture_instantiations(context.map(Preparation::shared_meter));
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
        unit: &mut crate::hir::Unit,
        first: usize,
        (module, resolved): (&Module, &Resolved),
        typed: &mut Typed,
        (offset, origins): (usize, &[resolve::Origin]),
        context: Option<&dyn Preparation>,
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
                resolve::Origin::This => timed_compile(module, resolved, span),
                resolve::Origin::Line(index) => {
                    frame.lines().get(*index).is_some_and(|line| {
                        timed_compile(
                            &frame.accepted.modules()[*index],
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
        journal: Option<crate::lowering::Journal>,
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
    pub(super) fn source_imports(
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
            frame.map(|f| &f.accepted),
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

/// A submitted line must pass its own checks and any admission checks.
fn can_accept(
    accept: bool,
    diagnostics: usize,
    files: usize,
    context: Option<&dyn Preparation>,
) -> bool {
    accept
        && diagnostics == files
        && (context.is_none() || files == 0)
        && context.is_none_or(|context| !context.is_failed())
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
