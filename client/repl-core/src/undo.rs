//! `:undo`: what the REPL keeps of each accepted line to take it back.

#![deny(clippy::wildcard_enum_match_arm)]

use crate::{rep, Outs, Repl};
use alloc::{format, rc::Rc, string::String, vec::Vec};
use fipe_admit::admit::{CheckedReport, Checkpoint, SessionCheckpoint};
use fipe_embed::embed::Reply;
use fipe_semantic::decl;

/// How many accepted lines can be taken back: a session checkpoint grows
/// with the session, so keeping all would grow with its square.
const KEPT: usize = 20;

/// The REPL as it was before one line: the session and its machine, which
/// go back together, and the state kept beside them.
pub struct Mark<H> {
    session: SessionCheckpoint,
    machine: Checkpoint<'static, H, Reply>,
    files: usize,
    paths: Vec<(String, String)>,
    withdrawn_loads: Vec<(String, String)>,
    last: Option<(Rc<CheckedReport>, String)>,
    parsed: Option<Rc<CheckedReport>>,
    /// Whether the line's run made a host call.
    pub(super) called: bool,
}

impl<H> Repl<H> {
    /// Note the state before the line about to be given to the session;
    /// `before` already holds its files and paths.
    pub(super) fn mark(&mut self) {
        self.mark = Some(Mark {
            session: self.session.checkpoint(),
            machine: self
                .machine
                .checkpoint()
                .expect("the REPL begins no external run"),
            files: self.before.0,
            paths: self.before.1.clone(),
            withdrawn_loads: self.withdrawn_loads.clone(),
            last: self.last.clone(),
            parsed: self.parsed.clone(),
            called: false,
        });
    }

    /// The line `report` stands: it can be taken back, if the session
    /// accepted it. A replayed line has no mark.
    pub(super) fn keep(&mut self, report: &CheckedReport) {
        let Some(mark) = self.mark.take() else { return };
        if report.accepted().is_none() {
            return;
        }
        if self.history.len() == KEPT {
            self.history.pop_front();
        }
        self.history.push_back(mark);
    }

    /// Forget every line that could be taken back.
    pub(super) fn forget(&mut self) {
        self.mark = None;
        self.history.clear();
    }

    pub(super) fn undo(&mut self, arg: &str, out: &mut Outs) {
        let count = if arg.is_empty() {
            Some(1)
        } else {
            arg.parse::<usize>().ok().filter(|count| *count > 0)
        };
        let Some(count) = count else {
            return out.error(
                &rep::UNDO,
                &format!(":undo expects a count of 1 or more, got `{arg}`"),
            );
        };
        let kept = self.history.len();
        let Some(rest) = kept.checked_sub(count) else {
            let noun = if kept == 1 { "line" } else { "lines" };
            return out.error(
                &rep::UNDO,
                &format!("can take back {kept} {noun}, not {count}"),
            );
        };
        let mut taken = self.history.split_off(rest);
        let called = taken.iter().any(|mark| mark.called);
        let Some(mark) = taken.pop_front() else {
            return;
        };
        let lines: Vec<String> =
            self.session.lines().map(String::from).collect();
        self.session
            .go_back(&mark.session)
            .expect("a `:host` reload forgets the old session's lines");
        // Settings of the host, not of the line: the checkpoint has old ones.
        self.session.strict(self.strict);
        self.session.compile_budget(self.compile_budget);
        self.machine = mark.machine.start(self.machine.budget());
        self.files.truncate(mark.files);
        self.paths = mark.paths;
        self.withdrawn_loads = mark.withdrawn_loads;
        self.last = mark.last;
        self.parsed = mark.parsed;
        for line in &lines[self.session.lines().count()..] {
            let line = decl::visible(line);
            out.write(format!("took back: {line}\n").as_bytes());
        }
        if called {
            out.write(
                b"What a line that was taken back did outside stays done.\n",
            );
        }
    }
}
