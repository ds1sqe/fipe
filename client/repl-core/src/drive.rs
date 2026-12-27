//! Driving input through checking, execution and replies from the driver.

#![deny(clippy::wildcard_enum_match_arm)]

use crate::{
    describe::{names, types},
    diagnostics::{from_file, located, refused, unknown, visible},
    entry::{code, command_entry, comment, continuation},
    host::HOST,
    host_path, ir, mir,
    protocol::{DriveError, Out, RequestId, ResumeId, RunEnd, RunId},
    render, rep, Execution, Mode, Outs, Pending, Repl, Reset, Terminal, Wait,
};
use alloc::{
    boxed::Box,
    format,
    rc::Rc,
    string::{String, ToString},
    vec::Vec,
};
use fipe_admit::admit::{
    CallId, CheckedReport, PrepareError, RunError, RunLimits,
};
use fipe_ast::ast;
use fipe_embed::embed::{Outcome, Reply, Request};
use fipe_semantic::decl;
use fipe_value::value::Value;
use fipe_vm::vm::{Fault, Stop};

impl<H> Repl<H> {
    /// Answer the last [`Out::File`] with its text. Pass `None` when
    /// the file is missing or cannot be read as UTF-8. Use the exact
    /// requested path, including any control characters.
    ///
    /// ```
    /// use fipe_repl_core::{Out, Repl};
    /// let mut repl = Repl::new();
    /// let request = repl.host_directory("my host").unwrap();
    /// let [Out::File { id, path }] = &request[..] else { panic!() };
    /// assert_eq!(path, "my host/commands.fipe");
    /// let reply = repl.file(id, path, None).unwrap();
    /// let [Out::Write(text)] = &reply[..] else { panic!() };
    /// assert!(text.starts_with(b"my host/commands.fipe: error[REP015] repl.host-file: "));
    /// ```
    ///
    /// # Errors
    /// [`DriveError::WrongRequest`] unless this identity and path are pending.
    pub fn file(
        &mut self,
        id: &RequestId,
        path: &str,
        text: Option<&str>,
    ) -> Result<Vec<Out>, DriveError> {
        let current = match &self.wait {
            Some(Wait::Line {
                id: pending, stem, ..
            }) => pending == id && self.path(stem) == path,
            Some(Wait::Host {
                id: pending,
                dir,
                texts,
            }) => {
                pending == id
                    && HOST
                        .get(texts.len())
                        .is_some_and(|name| host_path(dir, name) == path)
            }
            _ => false,
        };
        if !current {
            return Err(DriveError::WrongRequest);
        }
        let mut out = Outs::default();
        match self.wait.take() {
            Some(Wait::Line {
                stem,
                text: line,
                mode,
                ..
            }) => {
                if let Some(text) = text {
                    if matches!(mode, Mode::Accept | Mode::Load) {
                        self.withdrawn_loads.retain(|(name, _)| *name != stem);
                        if !self.paths.iter().any(|(name, _)| name == &stem) {
                            self.paths.push((stem.clone(), String::from(path)));
                        }
                        self.files.push((stem, text.to_string()));
                    } else {
                        self.query_files.push((stem, text.to_string()));
                    }
                } else if let Some((name, path)) =
                    self.withdrawn_loads.iter().find(|(name, _)| *name == stem)
                {
                    let path = decl::visible(path);
                    out.write(
                        format!(
                            "`{name}`: {}: the earlier load of {path} was withdrawn. \
                             Check the file, then repeat your original line or `:load` command with its original path.\n",
                            rep::WITHDRAWN_LOAD.label()
                        )
                        .as_bytes(),
                    );
                }
                let reply = Reply::File(text.map(String::from));
                match self.session.reply(reply) {
                    Ok(outcome) => self.step(line, mode, outcome, &mut out),
                    Err(error) => {
                        refused(&error, &mut out);
                        self.query_files.clear();
                    }
                }
            }
            Some(Wait::Host { dir, mut texts, .. }) => match text {
                None => out.write(
                    format!(
                        "{}: {}: host file not found or unreadable\n",
                        decl::visible(path),
                        rep::HOST_FILE.label()
                    )
                    .as_bytes(),
                ),
                Some(text) => {
                    texts.push(text.to_string());
                    if let Some(name) = HOST.get(texts.len()) {
                        let id = RequestId::new();
                        out.0.push(Out::File {
                            id: id.clone(),
                            path: host_path(&dir, name),
                        });
                        self.wait = Some(Wait::Host { id, dir, texts });
                    } else {
                        let sources: Vec<_> = HOST
                            .iter()
                            .zip(&texts)
                            .map(|(name, text)| (*name, text.as_str()))
                            .collect();
                        self.host(&dir, &sources, &mut out);
                    }
                }
            },
            _ => unreachable!("the file request was checked before taking it"),
        }
        self.run(&mut out);
        Ok(self.finish(out))
    }

    /// Dispatch the last [`Out::Call`] to its handler, deliver the reply
    /// and resume the run. A call the host parks yields [`Out::Parked`]
    /// with the same identity. Answering it polls the host and parks
    /// the call again while the reply is pending.
    ///
    /// # Errors
    /// [`DriveError::WrongRequest`] unless this host call is pending. The
    /// host is never invoked for a stale or wrong-kind identity.
    pub fn answer(&mut self, id: &RequestId) -> Result<Vec<Out>, DriveError> {
        if !matches!(&self.wait, Some(Wait::Call(pending)) if pending.id == *id)
        {
            return Err(DriveError::WrongRequest);
        }
        let Some(Wait::Call(mut pending)) = self.wait.take() else {
            unreachable!("the host call was checked before taking it")
        };
        let mut out = Outs::default();
        let limits = RunLimits::default();
        match self.hosted_reply(pending.parked.take(), limits) {
            Ok((call, None)) => {
                out.0.push(Out::Parked {
                    id: pending.id.clone(),
                });
                pending.parked = Some(call);
                self.wait = Some(Wait::Call(pending));
            }
            Ok((call, Some(reply))) => {
                let outcome = self.machine.reply(&call, reply, limits);
                self.settle(pending.execution, outcome, &mut out);
            }
            Err(error) => self.settle(pending.execution, Err(error), &mut out),
        }
        self.run(&mut out);
        Ok(self.finish(out))
    }

    /// Get the owed reply from the handler, through [`Parking::dispatch`]
    /// if the host can park, or poll a parked call. Return `None` while
    /// the call remains parked.
    fn hosted_reply(
        &mut self,
        parked: Option<CallId>,
        limits: RunLimits,
    ) -> Result<(CallId, Option<Reply>), RunError> {
        match (parked, &self.parking) {
            (Some(call), Some(parking)) => {
                let view = self
                    .machine
                    .view()
                    .expect("a parked call's run has its code");
                Ok((call, (parking.poll)(&mut self.host, view.tables())))
            }
            (None, Some(parking)) => {
                (parking.dispatch)(&mut self.host, &mut self.machine, limits)
            }
            (_, None) => {
                let (call, reply) =
                    self.machine.dispatch(&mut self.host, limits)?.into_parts();
                Ok((call, Some(reply)))
            }
        }
    }

    /// Dispatch the owed call to its handler and deliver the reply.
    fn dispatch(&mut self) -> Result<Outcome<Result<Value, Fault>>, RunError> {
        let limits = RunLimits::default();
        let (call, reply) =
            self.machine.dispatch(&mut self.host, limits)?.into_parts();
        self.machine.reply(&call, reply, limits)
    }

    /// Acknowledge a runtime boundary or session reset before the pump advances.
    ///
    /// # Errors
    /// [`DriveError::WrongContinuation`] for a stale, foreign or wrong-stage ID;
    /// the pending boundary is unchanged.
    pub fn resume(&mut self, id: &ResumeId) -> Result<Vec<Out>, DriveError> {
        if !matches!(&self.wait,
            Some(Wait::Start { resume, .. } | Wait::End { resume, .. } | Wait::Reset { resume, .. }) if resume == id)
        {
            return Err(DriveError::WrongContinuation);
        }
        let mut out = Outs::default();
        match self.wait.take() {
            Some(Wait::Start { execution, .. }) => {
                let outcome = self.advance();
                self.settle(*execution, outcome, &mut out);
            }
            Some(Wait::End {
                execution, result, ..
            }) => {
                self.complete_execution(*execution, result, &mut out);
            }
            Some(Wait::Reset { action, .. }) => match action {
                Reset::Host(replacement) => self.install(*replacement),
                Reset::Exit => {
                    // Owner disposal was acknowledged; release all old language aliases.
                    self.release();
                    self.quit = true;
                    out.0.push(Out::Exit);
                }
            },
            _ => unreachable!("the continuation was checked before taking it"),
        }
        self.run(&mut out);
        Ok(self.finish(out))
    }

    pub(super) fn run(&mut self, out: &mut Outs) {
        while !self.quit && self.wait.is_none() {
            if self.closing {
                self.reset(Reset::Exit, out);
                break;
            }
            if let Some(replay) = &mut self.replay {
                if let Some(line) = replay.lines.get(replay.next).cloned() {
                    replay.next += 1;
                    match self.replay(&line) {
                        Ok(report) => {
                            self.done(report, line, Mode::Accept, out);
                        }
                        Err(error) => refused(&error, out),
                    }
                } else {
                    self.replay = None;
                    if let Some(offers) = &self.offers {
                        self.machine
                            .replace_offers(
                                Rc::clone(offers),
                                RunLimits::default(),
                            )
                            .expect("an idle machine takes any offers");
                    }
                    out.write(format!("host: {}\n", self.host_dir).as_bytes());
                }
                continue;
            }
            let Some(end) = self.input.iter().position(|&b| b == b'\n') else {
                if self.ended && !self.entry.is_empty() {
                    self.submit(out);
                    continue;
                }
                break;
            };
            if !self.entry.is_empty()
                && self.continuation.quote.is_none()
                && self.continuation.depth <= 0
                && command_entry(&String::from_utf8_lossy(&self.input[..end]))
            {
                // A command submits the entry before it and stands alone.
                self.submit(out);
                continue;
            }
            let bytes: Vec<u8> = self.input.drain(..=end).collect();
            let line = String::from_utf8_lossy(&bytes);
            let line = line.trim_end_matches(['\n', '\r']);
            let blank = line.trim().is_empty();
            if self.entry.is_empty() {
                if blank || comment(line) {
                    continue;
                }
                self.entry = line.to_string();
                self.continuation = continuation(code(line), 0);
            } else if blank && !self.continuation.open {
                self.submit(out);
                continue;
            } else {
                self.entry.push('\n');
                self.entry.push_str(line);
                self.extend(line);
                if blank && !self.continuation.open {
                    self.submit(out);
                    continue;
                }
            }
            if command_entry(&self.entry) && !self.continuation.open {
                // A command runs once what it opened is closed.
                self.submit(out);
            }
        }
        if !self.quit
            && !self.ended
            && self.wait.is_none()
            && self.input.is_empty()
        {
            out.write(self.prompt().as_bytes());
        }
    }

    pub(super) fn start(&mut self, text: &str, mode: Mode, out: &mut Outs) {
        // `load` noted what stood before it changed `paths`.
        if matches!(mode, Mode::Accept) {
            self.before = (self.files.len(), self.paths.clone());
        }
        if matches!(mode, Mode::Accept | Mode::Load) {
            self.mark();
        }
        let outcome = match mode {
            Mode::Accept | Mode::Load => self.session.line(text),
            Mode::Resolve | Mode::Types | Mode::Help | Mode::Ir | Mode::Mir => {
                self.session.query(text)
            }
        };
        self.step(text.to_string(), mode, outcome, out);
    }

    fn step(
        &mut self,
        text: String,
        mode: Mode,
        outcome: Outcome<Result<CheckedReport, PrepareError>>,
        out: &mut Outs,
    ) {
        match outcome {
            Outcome::Request(Request::File { stem }) => {
                let id = RequestId::new();
                out.0.push(Out::File {
                    id: id.clone(),
                    path: self.path(&stem),
                });
                self.wait = Some(Wait::Line {
                    id,
                    stem,
                    text,
                    mode,
                });
            }
            Outcome::Request(Request::Call { .. }) => {
                unreachable!("a session asks only for files")
            }
            Outcome::Done(result) => {
                match result {
                    Ok(report) => self.done(report, text, mode, out),
                    Err(error) => refused(&error, out),
                }
                self.query_files.clear();
            }
        }
    }

    fn done(
        &mut self,
        report: CheckedReport,
        text: String,
        mode: Mode,
        out: &mut Outs,
    ) {
        if matches!(mode, Mode::Help)
            && report.diagnostics().iter().any(unknown)
        {
            let text = format!("no name `{text}` in scope\n");
            return out.write(text.as_bytes());
        }
        for warning in report.warnings() {
            let reading = match warning.style {
                ast::CallStyle::Space => "one tuple argument",
                ast::CallStyle::Parenthesized => "an argument list",
            };
            let label = warning.entry().label();
            let message = format!(
                "{label}: written as {reading}; both readings bind; \
                 write double parentheses to keep the tuple"
            );
            located("", &text, warning.span, &message, out);
        }
        for diagnostic in report.diagnostics() {
            self.diagnostic(diagnostic, &report, &text, out);
        }
        let report = Rc::new(report);
        if matches!(mode, Mode::Accept) && report.module().is_some() {
            self.parsed = Some(Rc::clone(&report));
        }
        match mode {
            Mode::Accept | Mode::Load => {
                if report.diagnostics().iter().all(from_file) {
                    self.execute(report, text, out);
                }
            }
            Mode::Resolve => names(&self.session, &report, &text, out),
            Mode::Types | Mode::Help => {
                types(&self.session, &report, &text, out);
            }
            Mode::Ir => ir::render(self.display(Some(&text)).as_ref(), out),
            Mode::Mir => mir::render(self.display(Some(&text)).as_ref(), out),
        }
    }

    /// Run an accepted line on the machine: its value in the language's
    /// spelling, nothing for `()`, or the Fault where it happened, after
    /// which the line is withdrawn. A line that stands is the last.
    ///
    /// The run is admitted before its Start: a line the machine refuses
    /// says why and is withdrawn, with no boundary and no effect.
    fn execute(
        &mut self,
        report: Rc<CheckedReport>,
        text: String,
        out: &mut Outs,
    ) {
        let Some(code) = report.executable() else {
            self.keep(&report);
            self.last = Some((report, text));
            return;
        };
        if let Err(error) = self.machine.begin(code, RunLimits::default()) {
            out.write(format!("not run: {}\n", error.diagnostic()).as_bytes());
            self.withdraw(&report, false);
            return;
        }
        let execution = Execution {
            run: RunId::new(),
            report,
            text,
        };
        let resume = ResumeId::new();
        out.0.push(Out::Start {
            run: execution.run.clone(),
            resume: resume.clone(),
        });
        self.wait = Some(Wait::Start {
            resume,
            execution: Box::new(execution),
        });
    }

    /// Step the begun run to its first host call or its end.
    fn advance(&mut self) -> Result<Outcome<Result<Value, Fault>>, RunError> {
        loop {
            match self.machine.next_stop(RunLimits::default())? {
                Stop::Request(request) => return Ok(Outcome::Request(request)),
                Stop::Done(result) => return Ok(Outcome::Done(result)),
                Stop::Before(_) | Stop::After(..) => {}
            }
        }
    }

    /// Drive the line to completion. In a hosted session the run waits
    /// for the driver to answer each host call. Otherwise the handler
    /// names the declaration and the call faults. If the machine cannot
    /// continue after an effect, abandon the run and report why.
    fn settle(
        &mut self,
        execution: Execution,
        mut outcome: Result<Outcome<Result<Value, Fault>>, RunError>,
        out: &mut Outs,
    ) {
        loop {
            match outcome {
                Ok(Outcome::Request(_)) => {}
                Ok(Outcome::Done(result)) => {
                    self.terminal(execution, Terminal::Vm(result), out);
                    return;
                }
                Err(error) => {
                    self.machine.abandon();
                    out.write(
                        format!(
                            "the run cannot continue: {}\n",
                            error.diagnostic()
                        )
                        .as_bytes(),
                    );
                    self.terminal(execution, Terminal::Abandoned, out);
                    return;
                }
            }
            if self.hosted.is_some() && self.replay.is_none() {
                if let Some(mark) = &mut self.mark {
                    mark.called = true;
                }
                let id = RequestId::new();
                out.0.push(Out::Call { id: id.clone() });
                self.wait = Some(Wait::Call(Box::new(Pending {
                    id,
                    execution,
                    parked: None,
                })));
                return;
            }
            let next = self.dispatch();
            // The reply can end the run, which leaves its values only here.
            if let Ok(Outcome::Request(request)) =
                core::mem::replace(&mut outcome, next)
            {
                request.release();
            }
        }
    }

    pub(super) fn terminal(
        &mut self,
        execution: Execution,
        result: Terminal,
        out: &mut Outs,
    ) {
        let terminal = match &result {
            Terminal::Vm(Ok(_)) => RunEnd::Success,
            Terminal::Vm(Err(fault)) => RunEnd::Fault(fault.clone()),
            Terminal::Abandoned => RunEnd::Abandoned,
        };
        let resume = ResumeId::new();
        out.0.push(Out::End {
            run: execution.run.clone(),
            result: terminal,
            resume: resume.clone(),
        });
        self.wait = Some(Wait::End {
            resume,
            execution: Box::new(execution),
            result,
        });
    }

    fn complete_execution(
        &mut self,
        execution: Execution,
        result: Terminal,
        out: &mut Outs,
    ) {
        match result {
            Terminal::Vm(result) => {
                if self.ended(&execution.report, &execution.text, &result, out)
                {
                    self.keep(&execution.report);
                    self.last = Some((execution.report, execution.text));
                }
            }
            Terminal::Abandoned => self.withdraw(&execution.report, true),
        }
    }

    /// A run's end: the value written, or the Fault and the line
    /// withdrawn. Whether the line stands.
    fn ended(
        &mut self,
        report: &CheckedReport,
        text: &str,
        result: &Result<Value, Fault>,
        out: &mut Outs,
    ) -> bool {
        let view = self.machine.view().filter(|_| self.replay.is_none());
        if let Some(view) = &view {
            let tables = view.tables();
            match result {
                Ok(Value::Unit) => {}
                Ok(value) => {
                    let shown = render::value(value, tables);
                    out.write(format!("{}\n", visible(&shown)).as_bytes());
                }
                Err(fault) => {
                    let reason = render::fault(&fault.reason, tables);
                    if let Some((path, source)) =
                        self.fault_source(tables, fault.namespace)
                    {
                        let prefix = format!("fault at {path}:");
                        located(&prefix, source, fault.span, &reason, out);
                    } else {
                        self.fault(fault, &reason, report.offset(), text, out);
                    }
                }
            }
        }
        drop(view);
        if result.is_err() {
            self.withdraw(report, true);
        }
        result.is_ok()
    }

    /// Take back the line `report` accepted, from the session and, when
    /// its run `began`, from the machine; a line the machine refused never
    /// joined it.
    fn withdraw(&mut self, report: &CheckedReport, began: bool) {
        let Some(accepted) = report.accepted() else {
            return;
        };
        let Ok(Some(withdrawn)) = self.session.withdraw(accepted) else {
            return;
        };
        if began {
            self.machine
                .withdraw(&withdrawn)
                .expect("an ended run's line is the machine's last");
        }
        let (files, paths) = core::mem::take(&mut self.before);
        self.files.truncate(files);
        for load in &self.paths {
            if !paths.contains(load) {
                self.withdrawn_loads.retain(|(name, _)| *name != load.0);
                self.withdrawn_loads.push(load.clone());
            }
        }
        self.paths = paths;
    }
}
