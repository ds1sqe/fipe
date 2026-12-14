//! The Fipe REPL without I/O: bytes in, bytes and file requests out.
//!
//! A driver passes input to [`Repl::feed`] and acts on each [`Out`] in
//! order: it writes [`Out::Write`], answers [`Out::File`] with [`Repl::file`]
//! using its request identity and path, lets its host answer a call
//! ([`Out::Call`], when it hosts the session: [`Repl::with_host`]) with
//! [`Repl::answer`] using its request identity,
//! acknowledges [`Out::Start`], [`Out::End`] and [`Out::Reset`] with [`Repl::resume`] after its
//! boundary actions, and stops at [`Out::Exit`]. Lines end at LF; at end of input the driver calls
//! [`Repl::flush`] so a last line without LF runs, drains it, then calls
//! [`Repl::close`] and handles its gates through Exit before disposal.
//! The prompt comes out whenever the input holds no partial line and
//! nothing is awaited, so `feed(&[])` yields the first one; none comes
//! after `flush`. At a terminal a driver edits each line with
//! [`edit`] before feeding it, and [`Repl::prompt`] names the prompt
//! the line is drawn after.
//!
//! An entry is the input up to a blank line: the lines before it are
//! one compilation unit, checked and accepted once, as a file's lines
//! are, whether they arrive together or one at a time. A blank line
//! inside an open bracket, in a quote across lines or after a doc
//! comment waiting for its item stays inside the entry, which is
//! prompted by `....> `. End of input submits what is held. A command
//! line, `:` first, runs on its own line after submitting the entry
//! before it; a bracket or quote it opens is closed first. A comment
//! line between entries is skipped.
//!
//! Lines are checked by a [`CheckedSession`] and run on a
//! [`CheckedMachine`], each run admitted before its [`Out::Start`]; a run
//! admission refuses says why, makes no effect and withdraws its line.
//! `:ir` and `:mir` display a legacy compile of the accepted lines that
//! never runs.
//!
//! `:ast` prints the last line that parsed, accepted or not: a tree
//! never depends on checking. Commands: `:ast`, `:r [line]`, `:t [line]`,
//! `:ir [line]`, `:mir [line]`, `:load <stem or path>`, `:checks [name]`,
//! `:host [dir]`, `:help [name]`, `:q`; any other line goes to the
//! session. `:help` lists them, one line each.
//!
//! With [`Repl::with_parking`] the host may park a call instead of
//! blocking the run, such as a sleep: [`Out::Parked`] asks the driver
//! to wait with [`Parking::wait`] and answer the call again.
//!
//! [`Repl::with_prepared_host`] starts the session over a prepared
//! library, such as `std`, and its declarations; replay, `:ir`, `:mir`
//! and completion keep it, and `:host` replaces it with the host's
//! declarations alone.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod complete;
pub mod edit;
pub mod highlight;
mod ir;
mod mir;
#[cfg(test)]
mod query_tests;
mod render;
mod source;
mod tree;

use alloc::{
    boxed::Box,
    format,
    rc::Rc,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt::Write as _;
use fipe_admit::admit::{
    CallId, CheckedDeclarations, CheckedMachine, CheckedReport, CheckedSession,
    Entry as Handler, Limits, PrepareError, ProducerLimits, Profile,
    ProfileLimits, RunError, RunLimits, Transport,
};
use fipe_ast::ast::{self, Entry, ExprKind};
use fipe_base::token::{Kind, Source, Span, Symbol};
use fipe_check::check;
pub use fipe_check::check::COMPILE_BUDGET;
use fipe_embed::embed::{Outcome, Reply, Request};
use fipe_hir::hir::{self, Tables};
use fipe_lex::lex::{lex, Lexed};
use fipe_library::library::Prepared;
use fipe_semantic::{
    decl::{self, Declarations},
    infer, resolve, typed,
};
use fipe_session::session::{self, Diagnostic, Session};
use fipe_value::value::Value;
use fipe_vm::vm::{Fault, Stop};
use render::Context;
use resolve::Origin;
use source::open_quote;
pub use source::{source_continuation, ContinuationReason, SourceContinuation};

const PROMPT: &str = "fipe> ";
/// The REPL's own budget per line when the driver names none: a surface
/// constant, not the language's.
pub const BUDGET: u64 = 1 << 20;
const MORE: &str = "....> ";
const HOST_DIR: &str = "tests/fixtures/host";
/// The commands: how each is written, and what it does.
const COMMANDS: [(&str, &str); 10] = [
    (":ast", "the syntax tree of the last line that parsed"),
    (
        ":r [line]",
        "what each name of the line, or the last one, refers to",
    ),
    (
        ":t [line]",
        "the types of the line, or of the last accepted one",
    ),
    (
        ":ir [line]",
        "the checked unit of the line, or of the last one",
    ),
    (
        ":mir [line]",
        "the machine program of the line, or of the last one",
    ),
    (":load <stem or path>", "use the module of a file"),
    (
        ":checks [name]",
        "the session's checks, or those of a binding",
    ),
    (
        ":host [dir]",
        "load host declarations, tests/fixtures/host if none",
    ),
    (":help [name]", "this list, or a name's doc and type"),
    (":q", "quit"),
];
/// The command namespace first, then the host modules by name.
const HOST: [&str; 6] = ["commands", "fs", "sys", "cli", "text", "config"];

/// The identity of one pending file request or host call.
///
/// Cloning preserves identity; only the REPL can create a fresh request.
#[derive(Clone)]
pub struct RequestId(Rc<()>);

impl RequestId {
    fn new() -> Self {
        Self(Rc::new(()))
    }
}

impl PartialEq for RequestId {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for RequestId {}

impl core::fmt::Debug for RequestId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("RequestId(..)")
    }
}

/// The identity of one ordinary executable unit.
///
/// Cloning preserves identity; only the REPL creates a fresh identity.
#[derive(Clone)]
pub struct RunId(Rc<()>);

impl RunId {
    fn new() -> Self {
        Self(Rc::new(()))
    }
}
impl PartialEq for RunId {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for RunId {}
impl core::fmt::Debug for RunId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("RunId(..)")
    }
}

/// The identity of one pending execution boundary.
///
/// Cloning preserves identity; only the REPL creates a fresh identity.
#[derive(Clone)]
pub struct ResumeId(Rc<()>);

impl ResumeId {
    fn new() -> Self {
        Self(Rc::new(()))
    }
}
impl PartialEq for ResumeId {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ResumeId {}
impl core::fmt::Debug for ResumeId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("ResumeId(..)")
    }
}

/// The actual VM terminal, before presentation and language withdrawal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunEnd {
    /// VM success, including a language-level `Err` value.
    Success,
    /// A source-located VM failure.
    Fault(Fault),
    /// The driver stopped an unfinished run; prior effects are not rolled back.
    Abandoned,
}

/// Why the driver must dispose its session owner before resuming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetReason {
    HostReplacement,
    Exit,
}

/// A driver operation refused without changing the pending request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveError {
    /// No request of this kind, identity and path is pending.
    WrongRequest,
    /// No boundary with this continuation identity is pending.
    WrongContinuation,
    /// A request or boundary must be handled before this operation.
    Busy,
    /// The instance has completed its exit protocol.
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    Write(Vec<u8>),
    /// Runtime execution waits for the driver to acknowledge this start.
    Start {
        run: RunId,
        resume: ResumeId,
    },
    /// The driver handles this terminal before acknowledging presentation/next input.
    End {
        run: RunId,
        result: RunEnd,
        resume: ResumeId,
    },
    /// The driver reads this path and answers with [`Repl::file`].
    File {
        id: RequestId,
        path: String,
    },
    /// A host call of the line's run, which the driver lets the host
    /// answer with [`Repl::answer`]; only when it hosts the session
    /// ([`Repl::with_host`]).
    Call {
        id: RequestId,
    },
    /// The host parked the call of [`Out::Call`] `id`, which stays
    /// owed: the driver waits ([`Parking::wait`]) and answers it again
    /// with [`Repl::answer`]; only with [`Repl::with_parking`].
    Parked {
        id: RequestId,
    },
    /// Dispose the old session owner before acknowledging this reset;
    /// with [`Repl::with_parking`], run [`Parking::drain`] on the host
    /// first, so its stopped work is joined and the next session binds
    /// afresh.
    Reset {
        reason: ResetReason,
        resume: ResumeId,
    },
    Exit,
}

/// What builds a hosted session's profile over each declaration set:
/// [`Repl::with_host`].
pub type ProfileOf<H> =
    fn(CheckedDeclarations) -> Result<Profile<'static, H, Reply>, RunError>;

/// [`Parking::dispatch`]: the owed call, and its reply unless parked.
type Dispatch<H> = fn(
    &mut H,
    &mut CheckedMachine<'static, H, Reply>,
    RunLimits,
) -> Result<(CallId, Option<Reply>), RunError>;

/// How a host parks a call instead of blocking the line's run, as
/// functions of the host, as [`ProfileOf`] is: [`Repl::with_parking`].
pub struct Parking<H> {
    /// Dispatch the owed call to its entry; `None` when the host parked
    /// it, and the call stays owed.
    pub dispatch: Dispatch<H>,
    /// The parked call's reply, over the run's tables, once it is ready.
    pub poll: fn(&mut H, &Tables) -> Option<Reply>,
    /// Block until the parked call may be ready: the driver's, before
    /// it answers [`Out::Parked`].
    pub wait: fn(&H),
    /// Stop the parked operation, whose call is not answered.
    pub abandon: fn(&mut H),
    /// Join the host's stopped work and drop its session bindings: the
    /// driver's, before it resumes [`Out::Reset`].
    pub drain: fn(&mut H),
}

impl<H> Clone for Parking<H> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<H> Copy for Parking<H> {}

/// The REPL over a [`CheckedSession`] and a [`CheckedMachine`]: each line
/// is admitted before it runs. `H` is the host its calls dispatch to;
/// `()` when it hosts nothing ([`Repl::new`]).
// The flags are independent session facts, not one state machine.
#[allow(clippy::struct_excessive_bools)]
pub struct Repl<H = ()> {
    session: CheckedSession,
    /// The session's declarations, for completion.
    declarations: Declarations,
    /// The library the session was started over, until `:host`
    /// replaces it ([`Repl::with_prepared_host`]).
    prepared: Option<Prepared>,
    strict: bool,
    /// The host's compile budget, kept across a host reload.
    compile_budget: u64,
    input: Vec<u8>,
    /// The entry's lines so far.
    entry: String,
    continuation: Continuation,
    wait: Option<Wait<H>>,
    /// The host each call dispatches to.
    host: H,
    /// What builds the host's profile, when the driver answers host
    /// calls; otherwise each call Faults.
    hosted: Option<ProfileOf<H>>,
    /// How the host parks a call, when it may.
    parking: Option<Parking<H>>,
    /// The host's profile over the current declarations, once replay
    /// has ended; the machine runs replayed lines under [`refusing`].
    profile: Option<Rc<Profile<'static, H, Reply>>>,
    /// [`refusing`] over the current declarations.
    refusing: Rc<Profile<'static, H, Reply>>,
    /// Replied file texts by stem, for replays and file diagnostics.
    files: Vec<(String, String)>,
    /// Query replies live only until their diagnostics and views are rendered.
    query_files: Vec<(String, String)>,
    /// Declaration sources by namespace, for diagnostics and docs.
    host_texts: Vec<(String, String)>,
    /// The directory the declaration sources came from.
    host_dir: String,
    /// Paths `:load` chose for module names; others are `<name>.fipe`.
    paths: Vec<(String, String)>,
    /// How many file texts, and which paths, stood before the line in
    /// progress: what a withdrawn line leaves.
    before: (usize, Vec<(String, String)>),
    /// Paths `:load` chose on lines later withdrawn, by module name: a
    /// later `use` of the name says why its file is not found.
    withdrawn_loads: Vec<(String, String)>,
    /// Whether the last output was a prompt, which exit ends with LF.
    prompted: bool,
    /// The last accepted line, for `:t` and `:r`.
    last: Option<(Rc<CheckedReport>, String)>,
    /// The last line that parsed, accepted or not, for `:ast`.
    parsed: Option<Rc<CheckedReport>>,
    /// The machine every accepted line runs on; its globals are the
    /// session's values.
    machine: CheckedMachine<'static, H, Reply>,
    /// Accepted lines replayed after a host reload run without output.
    replay: Option<Replay>,
    closing: bool,
    quit: bool,
    ended: bool,
}

struct Replacement<H> {
    parts: Parts<H>,
    declarations: Declarations,
    texts: Vec<(String, String)>,
    dir: String,
    lines: Vec<String>,
}
struct Replay {
    lines: Vec<String>,
    next: usize,
}
enum Reset<H> {
    Host(Box<Replacement<H>>),
    Exit,
}
enum Terminal {
    Vm(Result<Value, Fault>),
    Abandoned,
}
enum Wait<H> {
    Reset {
        resume: ResumeId,
        action: Reset<H>,
    },
    Start {
        resume: ResumeId,
        execution: Box<Execution>,
    },
    End {
        resume: ResumeId,
        execution: Box<Execution>,
        result: Terminal,
    },
    Line {
        id: RequestId,
        stem: String,
        text: String,
        mode: Mode,
    },
    Host {
        id: RequestId,
        dir: String,
        texts: Vec<String>,
    },
    /// A line's run waiting on the driver's answer to a host call.
    Call(Box<Pending>),
}

/// A line's run stopped at a host call.
struct Pending {
    id: RequestId,
    execution: Execution,
    /// The owed call, once the host parked it.
    parked: Option<CallId>,
}

/// One execution moves through its boundaries and host calls without copying source.
struct Execution {
    run: RunId,
    report: Rc<CheckedReport>,
    text: String,
}

#[derive(Clone, Copy)]
enum Mode {
    Accept,
    /// `:load`'s `use`, accepted like a line but never continued.
    Load,
    Resolve,
    Types,
    /// `:help name`: as `:t`, but an unknown name is one line.
    Help,
    Ir,
    Mir,
}

/// Output with adjacent writes merged.
#[derive(Default)]
struct Outs(Vec<Out>);

impl Outs {
    fn write(&mut self, bytes: &[u8]) {
        if let Some(Out::Write(last)) = self.0.last_mut() {
            last.extend_from_slice(bytes);
        } else {
            self.0.push(Out::Write(bytes.to_vec()));
        }
    }
}

impl Default for Repl {
    fn default() -> Self {
        Self::new()
    }
}

impl Repl {
    /// A session over the prelude alone, hosting nothing: each host call
    /// Faults `no host for <namespace>.<name>`.
    ///
    /// # Panics
    /// Never: the prelude alone checks within the default limits.
    #[must_use]
    pub fn new() -> Self {
        Self::over((), None, None)
    }
}

impl<H> Repl<H> {
    /// A session over the prelude alone whose host calls go to `host`:
    /// each comes out as [`Out::Call`] and [`Repl::answer`] dispatches it
    /// to its entry in `profile`'s table for the declarations of the
    /// time. `profile` runs again over each `:host` reload's declarations;
    /// a member it leaves out refuses a run that reaches it before any
    /// effect. Replayed lines never reach the host.
    ///
    /// # Panics
    /// If `profile` fails to build the host's profile.
    #[must_use]
    pub fn with_host(host: H, profile: ProfileOf<H>) -> Self {
        Self::over(host, Some(profile), None)
    }

    /// As [`Repl::with_host`], over `declarations`, which `prepared`
    /// was prepared over, with its library modules in scope for `use`,
    /// such as `use std.env`. The library stays across withdrawn lines;
    /// `:host` replaces it with the host's declarations alone. Runs are
    /// refused when `declarations` are not `prepared`'s.
    ///
    /// # Panics
    /// If `profile` fails to build the host's profile.
    #[must_use]
    pub fn with_prepared_host(
        host: H,
        profile: ProfileOf<H>,
        declarations: Declarations,
        prepared: Prepared,
    ) -> Self {
        Self::over(host, Some(profile), Some((declarations, prepared)))
    }

    fn over(
        host: H,
        hosted: Option<ProfileOf<H>>,
        library: Option<(Declarations, Prepared)>,
    ) -> Self {
        let (declarations, prepared) = match library {
            Some((declarations, prepared)) => (declarations, Some(prepared)),
            None => (Declarations::new(), None),
        };
        let Parts {
            session,
            mut machine,
            profile,
            refusing,
        } = checked(
            &declarations,
            prepared.as_ref(),
            false,
            COMPILE_BUDGET,
            hosted,
            Some(BUDGET),
        )
        .unwrap_or_else(|reason| panic!("cannot create the REPL: {reason}"));
        if let Some(profile) = &profile {
            machine
                .replace_profile(Rc::clone(profile), RunLimits::default())
                .expect("an idle machine takes any profile");
        }
        Self {
            session,
            declarations,
            prepared,
            strict: false,
            compile_budget: COMPILE_BUDGET,
            input: Vec::new(),
            entry: String::new(),
            continuation: Continuation::default(),
            wait: None,
            host,
            hosted,
            parking: None,
            profile,
            refusing,
            files: Vec::new(),
            query_files: Vec::new(),
            host_texts: Vec::new(),
            host_dir: String::new(),
            paths: Vec::new(),
            withdrawn_loads: Vec::new(),
            before: (0, Vec::new()),
            prompted: false,
            last: None,
            parsed: None,
            machine,
            replay: None,
            closing: false,
            quit: false,
            ended: false,
        }
    }

    /// Let the host park a call instead of blocking the run: each call
    /// goes to `parking.dispatch`, and a parked one comes out as
    /// [`Out::Parked`], answered once `parking.poll` gives its reply.
    /// Interrupt and close stop a parked call with `parking.abandon`.
    #[must_use]
    pub const fn with_parking(mut self, parking: Parking<H>) -> Self {
        self.parking = Some(parking);
        self
    }

    /// The host calls dispatch to, for a driver's own work around them,
    /// such as writing its output before and after each.
    pub const fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    /// The charge budget each accepted line runs under.
    pub const fn budget(&mut self, budget: u64) {
        self.machine.set_budget(Some(budget));
    }

    /// Reject open implicit checks, including after a host reload.
    pub fn strict(&mut self, enabled: bool) {
        self.strict = enabled;
        self.session.strict(enabled);
    }

    /// The charge units each compile-time evaluation may spend,
    /// including after a host reload.
    pub fn compile_budget(&mut self, units: u64) {
        self.compile_budget = units;
        self.session.compile_budget(units);
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Out> {
        if self.quit {
            return Vec::new();
        }
        self.input.extend_from_slice(bytes);
        let mut out = Outs::default();
        self.run(&mut out);
        self.finish(out)
    }

    /// Submit trailing input, after an LF that ends the prompt's line.
    ///
    /// This drains input, not ownership: drain the outputs then call close at EOF.
    pub fn flush(&mut self) -> Vec<Out> {
        if self.quit {
            return Vec::new();
        }
        let mut out = Outs::default();
        if !self.ended && self.prompted {
            out.write(b"\n");
        }
        self.ended = true;
        if !self.input.is_empty() && !self.input.ends_with(b"\n") {
            self.input.push(b'\n');
        }
        self.run(&mut out);
        self.finish(out)
    }

    /// The prompt for the next line: `....> ` while an entry is held.
    #[must_use]
    pub const fn prompt(&self) -> &'static str {
        if self.entry.is_empty() {
            PROMPT
        } else {
            MORE
        }
    }

    /// Drop input and abandon an unfinished run, preserving computed terminals.
    ///
    /// Withdrawal follows acknowledgement of the resulting Abandoned End.
    ///
    /// # Panics
    /// If an internal pending Call has no active machine execution.
    pub fn interrupt(&mut self) -> Vec<Out> {
        if self.quit {
            return Vec::new();
        }
        self.clear_input();
        let mut out = Outs::default();
        self.abandon(&mut out);
        self.run(&mut out);
        self.finish(out)
    }

    /// Dispose explicitly: acknowledge any returned End, then Reset, before drop.
    ///
    /// # Errors
    /// Busy preserves an already computed End or Reset, including its input/intent.
    /// Drain that boundary and retry. Repeated close after Exit is inert.
    ///
    /// # Panics
    /// If an internal pending Call has no active machine execution.
    pub fn close(&mut self) -> Result<Vec<Out>, DriveError> {
        if self.quit {
            return Ok(Vec::new());
        }
        if matches!(self.wait, Some(Wait::End { .. } | Wait::Reset { .. })) {
            return Err(DriveError::Busy);
        }
        self.clear_input();
        self.closing = true;
        let mut out = Outs::default();
        self.abandon(&mut out);
        self.run(&mut out);
        Ok(self.finish(out))
    }

    fn clear_input(&mut self) {
        self.input.clear();
        self.entry.clear();
        self.continuation = Continuation::default();
        self.query_files.clear();
    }

    fn abandon(&mut self, out: &mut Outs) {
        // Taking the Wait invalidates the driver's association before VM work.
        let execution = match self.wait.take() {
            Some(Wait::Start { execution, .. }) => {
                // Admitted and begun before its Start, it ends unstepped.
                self.machine.abandon();
                Some(*execution)
            }
            Some(Wait::Call(pending)) => {
                assert!(
                    self.machine.abandon(),
                    "a pending call has active execution"
                );
                if let (Some(_), Some(parking)) =
                    (&pending.parked, &self.parking)
                {
                    (parking.abandon)(&mut self.host);
                }
                Some(pending.execution)
            }
            Some(wait @ (Wait::End { .. } | Wait::Reset { .. })) => {
                self.wait = Some(wait);
                return;
            }
            Some(Wait::Line { .. } | Wait::Host { .. }) | None => None,
        };
        if let Some(replay) = &mut self.replay {
            replay.lines.truncate(replay.next);
        }
        if let Some(execution) = execution {
            self.terminal(execution, Terminal::Abandoned, out);
        }
    }

    fn reset(&mut self, action: Reset<H>, out: &mut Outs) {
        let reason = match &action {
            Reset::Host(_) => ResetReason::HostReplacement,
            Reset::Exit => ResetReason::Exit,
        };
        let resume = ResumeId::new();
        out.0.push(Out::Reset {
            reason,
            resume: resume.clone(),
        });
        self.wait = Some(Wait::Reset { resume, action });
    }

    fn finish(&mut self, out: Outs) -> Vec<Out> {
        if let Some(Out::Write(bytes)) = out.0.last() {
            self.prompted = bytes.ends_with(PROMPT.as_bytes())
                || bytes.ends_with(MORE.as_bytes());
        }
        out.0
    }

    /// The answer to the last [`Out::File`]: its text, or `None` when
    /// the path does not exist.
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
                    out.write(
                        format!(
                            "`{name}`: its `:load` of {path} was withdrawn; load it again with `:load {path}`\n"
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
                None => out.write(format!("{path}: not found\n").as_bytes()),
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

    /// The answer to the last [`Out::Call`]: the call is dispatched to
    /// its entry in the host's profile, with the host, and its reply
    /// delivered, after which the run goes on. A call the host parks
    /// comes out as [`Out::Parked`] with the same identity; answering
    /// that polls the host, and parks it again while it is not ready.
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

    /// The owed call's reply from the host: its entry's, through
    /// [`Parking::dispatch`] when the host may park, or the host's poll
    /// of the call it `parked`; `None` while the call is parked.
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

    /// Dispatch the owed call to its entry with the host, then reply.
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

    fn run(&mut self, out: &mut Outs) {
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
                    if let Some(profile) = &self.profile {
                        self.machine
                            .replace_profile(
                                Rc::clone(profile),
                                RunLimits::default(),
                            )
                            .expect("an idle machine takes any profile");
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
                && self.continuation.depth == 0
                && self.input[..end].trim_ascii_start().starts_with(b":")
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
                self.continuation = continuation(code(line), &lex(code(line)));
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

    /// Carry the continuation over a line added to the entry. Outside a
    /// quote and a pending doc only the new line is lexed, whatever the
    /// bracket depth, so a long entry costs its own length once; an open
    /// raw quote waits for a line holding `'`; otherwise the whole entry
    /// is read again, since the quote changes how its lines lex.
    fn extend(&mut self, line: &str) {
        if self.continuation.quote.is_none() && !self.continuation.doc {
            let depth = self.continuation.depth;
            self.continuation = continuation(line, &lex(line));
            self.continuation.depth += depth;
            self.continuation.open |= self.continuation.depth > 0;
        } else if self.continuation.quote != Some('\'') || line.contains('\'') {
            self.continuation =
                continuation(code(&self.entry), &lex(code(&self.entry)));
        }
    }

    fn submit(&mut self, out: &mut Outs) {
        let entry = core::mem::take(&mut self.entry);
        self.continuation = Continuation::default();
        self.command(&entry, out);
    }

    fn command(&mut self, line: &str, out: &mut Outs) {
        let Some(command) = line.trim().strip_prefix(':') else {
            if !line.trim().is_empty() {
                self.start(line, Mode::Accept, out);
            }
            return;
        };
        let (name, arg) = command
            .split_once(char::is_whitespace)
            .map_or((command, ""), |(name, arg)| (name, arg.trim()));
        match (name, arg) {
            ("q", "") => {
                self.clear_input();
                self.closing = true;
            }
            ("t", "") => match &self.last {
                Some((report, text)) => types(&self.session, report, text, out),
                None => out.write(b"no accepted line\n"),
            },
            ("t", arg) => self.start(arg, Mode::Types, out),
            ("ir", "") => match &self.last {
                Some(_) => ir::render(self.display(None).as_ref(), out),
                None => out.write(b"no accepted line\n"),
            },
            ("ir", arg) => self.start(arg, Mode::Ir, out),
            ("mir", "") => match &self.last {
                Some(_) => mir::render(self.display(None).as_ref(), out),
                None => out.write(b"no accepted line\n"),
            },
            ("mir", arg) => self.start(arg, Mode::Mir, out),
            ("checks", arg) => {
                if !arg.is_empty() {
                    self.start(arg, Mode::Types, out);
                }
                self.checks((!arg.is_empty()).then_some(arg), out);
            }
            ("ast", "") => self.ast(out),
            ("ast", _) => {
                out.write(b"usage: :ast (the last line that parsed)\n");
            }
            ("r", "") => match &self.last {
                Some((report, text)) => names(&self.session, report, text, out),
                None => out.write(b"no accepted line\n"),
            },
            ("r", line) => self.start(line, Mode::Resolve, out),
            ("load", "") => out.write(b"usage: :load <stem or path>\n"),
            ("load", arg) => self.load(arg, out),
            ("host", dir) => self.request_host(dir, out),
            ("help", arg) => self.help(arg, out),
            _ => out.write(format!("unknown command :{name}\n").as_bytes()),
        }
    }

    /// `:help`: the commands, one line each; `:help :cmd` that command's
    /// line; `:help name` the name's doc and type.
    fn help(&mut self, arg: &str, out: &mut Outs) {
        let width = COMMANDS.iter().map(|(usage, _)| usage.len()).max();
        let line = |(usage, what): &(&str, &str)| {
            let padding = " ".repeat(width.unwrap_or_default() - usage.len());
            format!("{usage}{padding}  {what}\n")
        };
        if arg.is_empty() {
            for command in &COMMANDS {
                out.write(line(command).as_bytes());
            }
        } else if let Some(name) = arg.strip_prefix(':') {
            let found = COMMANDS
                .iter()
                .find(|(usage, _)| usage[1..].split(' ').next() == Some(name));
            match found {
                Some(command) => out.write(line(command).as_bytes()),
                None => {
                    out.write(format!("unknown command :{name}\n").as_bytes());
                }
            }
        } else if is_name(arg) {
            self.start(arg, Mode::Help, out);
        } else {
            out.write(b"usage: :help [name or :command]\n");
        }
    }

    /// Load host declarations by namespace, with `commands` first when
    /// present. Dotted module names create submodules. `dir` names where
    /// the sources come from, as a Fault in one is located.
    ///
    /// # Errors
    /// [`DriveError::Busy`] while a request, boundary or replay is pending;
    /// [`DriveError::Closed`] after Exit.
    pub fn host_sources(
        &mut self,
        dir: &str,
        sources: &[(&str, &str)],
    ) -> Result<Vec<Out>, DriveError> {
        if self.quit {
            return Err(DriveError::Closed);
        }
        if self.wait.is_some() || self.replay.is_some() {
            return Err(DriveError::Busy);
        }
        let mut out = Outs::default();
        self.host(dir, sources, &mut out);
        self.run(&mut out);
        Ok(self.finish(out))
    }

    /// Load host declarations from a directory without interpreting it as input.
    ///
    /// # Errors
    /// [`DriveError::Busy`] while a request, boundary or replay is pending;
    /// [`DriveError::Closed`] after Exit.
    pub fn host_directory(
        &mut self,
        dir: &str,
    ) -> Result<Vec<Out>, DriveError> {
        if self.quit {
            return Err(DriveError::Closed);
        }
        if self.wait.is_some() || self.replay.is_some() {
            return Err(DriveError::Busy);
        }
        let mut out = Outs::default();
        self.request_host(dir, &mut out);
        Ok(self.finish(out))
    }

    fn request_host(&mut self, dir: &str, out: &mut Outs) {
        let dir = if dir.is_empty() { HOST_DIR } else { dir };
        if dir.contains('\0') {
            out.write(b"host path contains a NUL character\n");
            return;
        }
        let id = RequestId::new();
        out.0.push(Out::File {
            id: id.clone(),
            path: host_path(dir, HOST[0]),
        });
        self.wait = Some(Wait::Host {
            id,
            dir: dir.to_string(),
            texts: Vec::new(),
        });
    }

    fn checks(&self, name: Option<&str>, out: &mut Outs) {
        for settled in self.session.settled(name) {
            if name.is_none() {
                if let Some(owner) = &settled.check.owner {
                    out.write(format!("{owner}: ").as_bytes());
                }
            }
            let test = self.check_test(&settled.check);
            out.write(render::settled(&settled, test).as_bytes());
        }
        let checks = self.session.checks(name);
        let lines: Vec<_> = checks
            .iter()
            .map(|check| render::check(check, None, self.check_test(check)))
            .collect();
        let mut counts = alloc::collections::BTreeMap::new();
        for line in &lines {
            *counts.entry(line).or_insert(0) += 1;
        }
        let mut offset = 0;
        let sources: alloc::collections::BTreeMap<_, _> = self
            .session
            .lines()
            .map(|text| {
                let start = offset;
                offset += text.len() + 2;
                (start, text)
            })
            .collect();
        for (check, line) in checks.iter().zip(&lines) {
            if name.is_none() {
                if let Some(owner) = &check.owner {
                    out.write(format!("{owner}: ").as_bytes());
                }
            }
            if counts.get(line).is_some_and(|count| *count > 1) {
                let (source, prefix, offset) = match &check.place_origin {
                    resolve::Origin::File(stem) => (
                        self.shown(stem).unwrap_or_default(),
                        format!("{stem}:"),
                        0,
                    ),
                    _ => sources
                        .range(..=check.place.start)
                        .next_back()
                        .map_or_else(
                            || (self.session.source(), String::new(), 0),
                            |(offset, text)| (*text, String::new(), *offset),
                        ),
                };
                let (line, column) =
                    Source::new(source).line_col(check.place.start - offset);
                out.write(
                    render::check(
                        check,
                        Some(&format!("{prefix}{line}:{column}")),
                        self.check_test(check),
                    )
                    .as_bytes(),
                );
            } else {
                out.write(line.as_bytes());
            }
        }
    }

    fn check_test(&self, check: &typed::Check) -> Option<&str> {
        if check.test_count <= 1 {
            return None;
        }
        let source = match &check.limit_origin {
            Origin::This | Origin::Line(_) => self.session.source(),
            Origin::File(stem) => self.shown(stem)?,
            Origin::Prelude => decl::prelude_source(),
            Origin::Commands => self
                .host_texts
                .iter()
                .find(|(name, _)| name == "commands")?
                .1
                .as_str(),
            Origin::Host(name) => {
                self.host_texts.iter().find(|(n, _)| n == name)?.1.as_str()
            }
        };
        Source::new(source).slice(check.limit)
    }

    /// `use` the module of a stem or path; a file name that is not a
    /// Name, such as `01-files`, is used by its name part, `files`.
    fn load(&mut self, arg: &str, out: &mut Outs) {
        let stem = arg.strip_suffix(".fipe").unwrap_or(arg);
        let file = stem.rsplit('/').next().unwrap_or(stem);
        let name = module_name(file);
        if name.is_empty() {
            let text = format!("{arg}: no module name in the file name\n");
            return out.write(text.as_bytes());
        }
        // The host's modules shadow file modules once `:host` runs.
        if HOST[1..].contains(&name.as_str()) {
            let text = format!("{arg}: `{name}` is a host module\n");
            return out.write(text.as_bytes());
        }
        let path = format!("{stem}.fipe");
        if self.cached(&name).is_some() && self.path(&name) != path {
            let text = format!("{file}: already loaded as `{name}`\n");
            return out.write(text.as_bytes());
        }
        self.before = (self.files.len(), self.paths.clone());
        if name != file {
            out.write(format!("{file} as {name}\n").as_bytes());
        }
        self.paths.retain(|(known, _)| *known != name);
        self.paths.push((name.clone(), path));
        self.start(&format!("use {name}"), Mode::Load, out);
    }

    fn path(&self, stem: &str) -> String {
        if let Some((_, path)) =
            self.paths.iter().find(|(name, _)| name == stem)
        {
            return path.clone();
        }
        if let Some((parent, child)) = stem.rsplit_once('.') {
            let owner = self.path(parent);
            return format!(
                "{}/{child}.fipe",
                owner.strip_suffix(".fipe").unwrap_or(&owner)
            );
        }
        format!("{stem}.fipe")
    }

    fn start(&mut self, text: &str, mode: Mode, out: &mut Outs) {
        // `load` noted what stood before it changed `paths`.
        if matches!(mode, Mode::Accept) {
            self.before = (self.files.len(), self.paths.clone());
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
            located("", &text, warning.span, &format!("warning: written as {reading}; both readings bind; write double parentheses to keep the tuple"), out);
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
            self.last = Some((report, text));
            return;
        };
        if let Err(error) = self.machine.begin(code, RunLimits::default()) {
            out.write(format!("not run: {error:?}\n").as_bytes());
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

    /// Carry a line's run to its end: each host call goes to the driver
    /// when it hosts the session, the run then waiting on its answer;
    /// otherwise the call's entry refuses it, naming its declaration, and
    /// the run Faults there. A run the machine cannot carry on after an
    /// effect is abandoned, saying why.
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
                        format!("the run cannot continue: {error:?}\n")
                            .as_bytes(),
                    );
                    self.terminal(execution, Terminal::Abandoned, out);
                    return;
                }
            }
            if self.hosted.is_some() && self.replay.is_none() {
                let id = RequestId::new();
                out.0.push(Out::Call { id: id.clone() });
                self.wait = Some(Wait::Call(Box::new(Pending {
                    id,
                    execution,
                    parked: None,
                })));
                return;
            }
            outcome = self.dispatch();
        }
    }

    fn terminal(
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
                    let namespace = &tables.namespaces[fault.namespace];
                    if let Some((path, source)) = self.source_of(namespace) {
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

    fn fault(
        &self,
        fault: &Fault,
        reason: &str,
        offset: usize,
        text: &str,
        out: &mut Outs,
    ) {
        let Span { start, end } = fault.span;
        if start >= offset && end - offset <= text.len() {
            let span = Span {
                start: start - offset,
                end: end - offset,
            };
            return located("fault at ", text, span, reason, out);
        }
        let source = self.session.source();
        if end > source.len() {
            return out
                .write(format!("fault: {}\n", visible(reason)).as_bytes());
        }
        let before = &source[..start];
        let number = before.matches("\n\n").count() + 1;
        let first = before.rfind("\n\n").map_or(0, |at| at + 2);
        let last = source[first..]
            .find("\n\n")
            .map_or(source.len(), |at| first + at);
        let span = Span {
            start: start - first,
            end: end.min(last) - first,
        };
        let prefix = format!("fault at line {number}, ");
        located(&prefix, &source[first..last], span, reason, out);
    }

    fn diagnostic(
        &self,
        diagnostic: &Diagnostic,
        report: &CheckedReport,
        line: &str,
        out: &mut Outs,
    ) {
        let at = Context {
            source: self.session.source(),
            line,
        };
        match diagnostic {
            Diagnostic::Syntax(error) => {
                let reason = render::syntax(error.reason);
                located("", line, error.span, &reason, out);
            }
            Diagnostic::Resolve(error) => {
                let mut reason = render::resolve(&error.reason, &at);
                let word = line.get(error.span.start..error.span.end);
                if matches!(
                    error.reason,
                    resolve::Reason::UnknownName | resolve::Reason::UnknownType
                ) && word.is_some_and(|word| self.session.withdrawn(word))
                {
                    let word = word.unwrap_or_default();
                    reason = format!(
                        "{reason}: the line that bound `{word}` was withdrawn; give it again"
                    );
                }
                located("", line, error.span, &reason, out);
            }
            Diagnostic::Type(error) => {
                let mut reason = render::infer(&error.reason);
                if matches!(error.reason, infer::Reason::Mismatch { .. })
                    && unbound_word(report, error.span)
                {
                    let word = line
                        .get(error.span.start..error.span.end)
                        .unwrap_or_default();
                    let _ = write!(
                        reason,
                        "; `{word}` is text here: no name `{word}` is bound"
                    );
                }
                if error.reason == infer::Reason::LiteralApplied {
                    let word = line
                        .get(error.span.start..error.span.end)
                        .unwrap_or_default();
                    reason = format!("{reason}: `{word}` is an operand here");
                    if !word.is_empty()
                        && !word.chars().any(char::is_alphanumeric)
                    {
                        reason.push_str(
                            ", not an operator; the arithmetic operators are `+ - * / %`",
                        );
                    }
                }
                located("", line, error.span, &reason, out);
            }
            Diagnostic::File { stem, error } => {
                let text = self.shown(stem).unwrap_or_default();
                let path = format!("{}:", self.path(stem));
                let reason = render::syntax(error.reason);
                located(&path, text, error.span, &reason, out);
            }
            Diagnostic::FileResolve { stem, error } => {
                let text = self.shown(stem).unwrap_or_default();
                let path = format!("{}:", self.path(stem));
                let at = Context {
                    source: "",
                    line: text,
                };
                let reason = render::resolve(&error.reason, &at);
                located(&path, text, error.span, &reason, out);
            }
            Diagnostic::FileType { stem, error } => {
                let text = self.shown(stem).unwrap_or_default();
                let path = format!("{}:", self.path(stem));
                let reason = render::infer(&error.reason);
                located(&path, text, error.span, &reason, out);
            }
            Diagnostic::Compile {
                origin,
                span,
                what,
                reason,
            } => {
                self.compile_diagnostic(
                    origin,
                    *span,
                    &render::compile(what, reason),
                    line,
                    out,
                );
            }
        }
    }

    fn compile_diagnostic(
        &self,
        origin: &resolve::Origin,
        span: Span,
        reason: &str,
        line: &str,
        out: &mut Outs,
    ) {
        match origin {
            Origin::This => located("", line, span, reason, out),
            Origin::Line(_) => {
                located("", self.session.source(), span, reason, out);
            }
            Origin::File(stem) => {
                let path = format!("{}:", self.path(stem));
                located(
                    &path,
                    self.shown(stem).unwrap_or_default(),
                    span,
                    reason,
                    out,
                );
            }
            Origin::Prelude | Origin::Commands | Origin::Host(_) => {
                let name = match origin {
                    Origin::Host(name) => name.as_str(),
                    Origin::Prelude => "prelude",
                    _ => "commands",
                };
                if let Some((path, source)) = self.source_of(name) {
                    located(&format!("{path}:"), source, span, reason, out);
                } else {
                    out.write(
                        format!("{name}: {reason} (source unavailable)\n")
                            .as_bytes(),
                    );
                }
            }
        }
    }

    /// The path and text of a source other than the session's, by the
    /// namespace a Fault names: the prelude, a host declaration file or
    /// a loaded file module. `None` for the session's lines.
    fn source_of(&self, namespace: &str) -> Option<(String, &str)> {
        if namespace == "main" || namespace.starts_with("line ") {
            return None;
        }
        if namespace == "prelude" {
            return Some((
                String::from("prelude.fipe"),
                decl::prelude_source(),
            ));
        }
        if let Some((_, text)) =
            self.host_texts.iter().find(|(name, _)| name == namespace)
        {
            return Some((host_path(&self.host_dir, namespace), text));
        }
        let text = self.shown(namespace)?;
        Some((self.path(namespace), text))
    }

    fn cached(&self, stem: &str) -> Option<&str> {
        self.files
            .iter()
            .chain(&self.query_files)
            .rev()
            .find(|(cached, _)| cached == stem)
            .map(|(_, text)| text.as_str())
    }

    /// The text of a module to show: a replied file's, or a prepared
    /// library module's. File requests are answered from replies alone.
    fn shown(&self, stem: &str) -> Option<&str> {
        self.cached(stem).or_else(|| {
            self.prepared
                .as_ref()?
                .sources()
                .find(|(name, _)| *name == stem)
                .map(|(_, text)| text)
        })
    }

    fn ast(&self, out: &mut Outs) {
        let Some(report) = &self.parsed else {
            return out.write(b"no line has parsed\n");
        };
        let Some(module) = report.module() else {
            return;
        };
        if let Some(doc) = &module.doc {
            out.write(format!("Module doc {doc:?}\n").as_bytes());
        }
        for entry in report.entries() {
            out.write(tree::entry(module, entry).as_bytes());
        }
    }

    /// Rebuild the session over the host's declarations and replay the
    /// accepted lines, answering their `use` requests from the cache.
    fn host(&mut self, dir: &str, texts: &[(&str, &str)], out: &mut Outs) {
        let mut declarations = Declarations::new();
        let mut failed = false;
        for (name, text) in texts {
            let result = if *name == "commands" {
                declarations.commands(text)
            } else {
                declarations.module(name, text)
            };
            if let Err(errors) = result {
                failed = true;
                let path = format!("{}:", host_path(dir, name));
                for decl::Error { span, reason } in errors {
                    let reason = render::declaration(&reason, text);
                    located(&path, text, span, &reason, out);
                }
            }
        }
        if failed {
            return;
        }
        let checked = checked(
            &declarations,
            None,
            self.strict,
            self.compile_budget,
            self.hosted,
            self.machine.budget(),
        );
        let parts = match checked {
            Ok(parts) => parts,
            Err(reason) => {
                return out.write(format!("{dir}: {reason}\n").as_bytes());
            }
        };
        let replacement = Replacement {
            parts,
            declarations,
            texts: texts
                .iter()
                .map(|(name, text)| (String::from(*name), String::from(*text)))
                .collect(),
            dir: String::from(dir),
            lines: self.session.lines().map(String::from).collect(),
        };
        self.reset(Reset::Host(Box::new(replacement)), out);
    }

    /// A new producer and machine over the replacement's declarations;
    /// the old ones are dropped here, once the driver disposed what it
    /// owned of them.
    fn install(&mut self, replacement: Replacement<H>) {
        self.host_texts = replacement.texts;
        self.host_dir = replacement.dir;
        self.declarations = replacement.declarations;
        // A full replacement: the library goes with the declarations.
        self.prepared = None;
        self.session = replacement.parts.session;
        self.machine = replacement.parts.machine;
        self.profile = replacement.parts.profile;
        self.refusing = replacement.parts.refusing;
        self.last = None;
        self.parsed = None;
        self.replay = Some(Replay {
            lines: replacement.lines,
            next: 0,
        });
    }

    /// Accept a line again, answering its `use` requests from the cache.
    fn replay(&mut self, line: &str) -> Result<CheckedReport, PrepareError> {
        self.before = (self.files.len(), self.paths.clone());
        let mut outcome = self.session.line(line);
        loop {
            match outcome {
                Outcome::Request(Request::File { stem }) => {
                    let text = self.cached(&stem).map(String::from);
                    outcome = self.session.reply(Reply::File(text))?;
                }
                Outcome::Request(Request::Call { .. }) => {
                    unreachable!("a session asks only for files")
                }
                Outcome::Done(report) => return report,
            }
        }
    }

    /// The checked unit of the last accepted line, or of `query` after
    /// it, from a legacy session over the accepted lines that answers
    /// their `use` requests from the cache. It is for `:ir` and `:mir`
    /// to display, never run; the line or query itself was checked by
    /// the session first, which asked for any file it reads.
    fn display(&self, query: Option<&str>) -> Option<hir::Unit> {
        let mut session = self.prepared.clone().map_or_else(
            || Session::new(self.declarations.clone()),
            Session::with_prepared,
        );
        session.strict(self.strict);
        session.compile_budget(self.compile_budget);
        let mut unit = None;
        for line in self.session.lines() {
            unit = self.legacy(&mut session, line, true).unit;
        }
        query.map_or(unit, |text| self.legacy(&mut session, text, false).unit)
    }

    fn legacy(
        &self,
        session: &mut Session,
        text: &str,
        accept: bool,
    ) -> session::Report {
        let mut outcome = if accept {
            session.line(text)
        } else {
            session.query(text)
        };
        loop {
            match outcome {
                Outcome::Request(Request::File { stem }) => {
                    let text = self.cached(&stem).map(String::from);
                    outcome = session.reply(Reply::File(text));
                }
                Outcome::Request(Request::Call { .. }) => {
                    unreachable!("a session asks only for files")
                }
                Outcome::Done(report) => return report,
            }
        }
    }

    /// Drop the machine, whose values may alias what the driver owned,
    /// and every report and text kept for the lines, once the driver
    /// acknowledged its disposal at exit. The session holds no run's
    /// values; it stays, unused, with the host.
    fn release(&mut self) {
        self.machine = CheckedMachine::new(Rc::clone(&self.refusing), None);
        self.profile = None;
        self.files.clear();
        self.host_texts.clear();
        self.paths.clear();
        self.before = (0, Vec::new());
        self.withdrawn_loads.clear();
        self.last = None;
        self.parsed = None;
        self.replay = None;
        self.clear_input();
    }
}

/// What a session over a set of declarations is made of.
struct Parts<H> {
    session: CheckedSession,
    /// The machine its lines run on, under `refusing` until replaced.
    machine: CheckedMachine<'static, H, Reply>,
    /// The host's profile, when it is hosted.
    profile: Option<Rc<Profile<'static, H, Reply>>>,
    refusing: Rc<Profile<'static, H, Reply>>,
}

/// The [`Parts`] of a session over `declarations`, which are
/// `prepared`'s when it is given.
fn checked<H>(
    declarations: &Declarations,
    prepared: Option<&Prepared>,
    strict: bool,
    compile_budget: u64,
    hosted: Option<ProfileOf<H>>,
    budget: Option<u64>,
) -> Result<Parts<H>, String> {
    let options = check::Options {
        strict,
        compile_budget,
    };
    let (limits, producer) = (Limits::default(), ProducerLimits::default());
    let session = prepared
        .map_or_else(
            || {
                CheckedSession::new(
                    declarations.clone(),
                    options,
                    limits,
                    producer,
                )
            },
            |prepared| {
                CheckedSession::with_prepared(
                    prepared.clone(),
                    options,
                    limits,
                    producer,
                )
            },
        )
        .map_err(|error| format!("the declarations are refused: {error:?}"))?;
    let checked_declarations =
        CheckedDeclarations::check(declarations, &[], limits).map_err(
            |error| format!("the declarations are refused: {error:?}"),
        )?;
    let profile = hosted
        .map(|profile| profile(checked_declarations.clone()).map(Rc::new))
        .transpose()
        .map_err(|error| format!("the host's profile is refused: {error:?}"))?;
    let refusing =
        Rc::new(refusing(checked_declarations).map_err(|error| {
            format!("the declarations are refused: {error:?}")
        })?);
    let machine = CheckedMachine::new(Rc::clone(&refusing), budget);
    Ok(Parts {
        session,
        machine,
        profile,
        refusing,
    })
}

/// For a session without a host and for lines replayed after a reload,
/// give each external declaration in `checked_declarations` an entry
/// that faults at the call with `no host for <namespace>.<name>`.
fn refusing<H>(
    checked_declarations: CheckedDeclarations,
) -> Result<Profile<'static, H, Reply>, RunError> {
    let entries = (0..checked_declarations.members().len())
        .filter_map(|selector| checked_declarations.declaration(selector))
        .map(|member| {
            Handler::new(member, Transport::Value, |_: &mut H, call| {
                let tables = call.tables();
                let declaration = &tables.declarations[call.declaration()];
                Reply::Value(Err(format!(
                    "no host for {}.{}",
                    tables.namespaces[declaration.namespace], declaration.label
                )))
            })
        })
        .collect();
    Profile::new(checked_declarations, entries, ProfileLimits::default())
}

/// A line, query or reply the session refused at its producer limits
/// or state, with nothing accepted.
fn refused(error: &PrepareError, out: &mut Outs) {
    out.write(format!("not checked: {error:?}\n").as_bytes());
}

fn host_path(dir: &str, name: &str) -> String {
    format!("{}/{name}.fipe", dir.trim_end_matches('/'))
}

/// `line:col: reason`, the source line and a caret under the span.
fn located(prefix: &str, text: &str, span: Span, reason: &str, out: &mut Outs) {
    let (line, col) = Source::new(text).line_col(span.start);
    let at = span.start.min(text.len());
    let start = text
        .get(..at)
        .and_then(|s| s.rfind('\n'))
        .map_or(0, |i| i + 1);
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let marked = text.get(at..span.end.clamp(at, end)).unwrap_or_default();
    let width = visible(marked).chars().count().max(1);
    let row = visible(&text[start..end]);
    let padding = text
        .get(start..at)
        .map_or(0, |text| visible(text).chars().count());
    let prefix = visible(prefix);
    let reason = visible(reason);
    // Padding by repetition: a format width panics above 65535.
    let mut rendered = format!("{prefix}{line}:{col}: {reason}\n{row}\n");
    rendered.push_str(&" ".repeat(padding));
    rendered.push_str(&"^".repeat(width));
    rendered.push('\n');
    out.write(rendered.as_bytes());
}

/// Keep source line breaks; escape controls that can alter a terminal.
fn visible(text: &str) -> String {
    let mut rendered = String::new();
    for ch in text.chars() {
        if ch.is_control() && ch != '\n' {
            rendered.extend(ch.escape_default());
        } else {
            rendered.push(ch);
        }
    }
    rendered
}

/// Each name expression of the line: line:col and target, with
/// spans in the line's text and a `Local` site in the session's source.
fn names(
    session: &CheckedSession,
    report: &CheckedReport,
    line: &str,
    out: &mut Outs,
) {
    let (Some(module), Some(resolved)) = (report.module(), report.resolved())
    else {
        return;
    };
    let mut names: Vec<_> = resolved
        .expressions()
        .filter_map(|(id, target)| {
            let expr = module.expr(id)?;
            let ExprKind::Name(name) = &expr.kind else {
                return None;
            };
            let start = expr.span.start.checked_sub(report.offset())?;
            let end = expr.span.end - report.offset();
            Some((start, end, name.segments.join("."), target))
        })
        .collect();
    names.sort_by_key(|&(start, ..)| start);
    if names.is_empty() {
        out.write(
            b"no names to resolve: operators and literals name nothing\n",
        );
    }
    for (start, _, name, target) in names {
        let (l, c) = Source::new(line).line_col(start);
        let at = Context {
            source: session.source(),
            line,
        };
        let target = render::target(target, &at);
        let text = format!("{l}:{c} {name}: {target}\n");
        out.write(text.as_bytes());
    }
}

/// Whether the line's expression at `span` (in the line's coordinates)
/// is an unbound name in an argument position, which is text.
fn unbound_word(report: &CheckedReport, span: Span) -> bool {
    let (Some(module), Some(resolved)) = (report.module(), report.resolved())
    else {
        return false;
    };
    resolved.expressions().any(|(id, target)| {
        matches!(target, resolve::Target::Word)
            && module.expr(id).is_some_and(|expr| {
                expr.span.start.checked_sub(report.offset()) == Some(span.start)
                    && expr.span.end - report.offset() == span.end
            })
    })
}

/// The exact spelling of a combined-text span, in the line's own text.
fn text_of(line: &str, offset: usize, span: Span) -> Option<&str> {
    let start = span.start.checked_sub(offset)?;
    let end = span.end.checked_sub(offset)?;
    Source::new(line).slice(Span { start, end })
}

/// Each top-level entry of the line: a binding's name and its scheme, or
/// the entry's own source text and its type.
fn types(
    session: &CheckedSession,
    report: &CheckedReport,
    line: &str,
    out: &mut Outs,
) {
    let (Some(module), Some(typed)) = (report.module(), report.typed()) else {
        return;
    };
    for entry in report.entries() {
        let Entry::Line(id) = entry else { continue };
        let Some(expr) = module.expr(*id) else {
            continue;
        };
        let rendered = if let ExprKind::Bind { pattern, .. } = &expr.kind {
            let name = module
                .pattern(*pattern)
                .and_then(|pattern| {
                    text_of(line, report.offset(), pattern.span)
                })
                .unwrap_or_default();
            let Some(scheme) = typed.binding(*id) else {
                continue;
            };
            format!("{name}: {scheme}\n")
        } else {
            let source =
                text_of(line, report.offset(), expr.span).unwrap_or_default();
            let source = if source.contains(['\'', '"']) {
                visible(source)
            } else {
                source.lines().map(str::trim).collect::<Vec<_>>().join(" ")
            };
            // A query's line has a generalized scheme; an accepted
            // line's expression only its type.
            if let Some(scheme) = typed.binding(*id) {
                format!("{source}: {scheme}\n")
            } else if let Some(ty) = typed.expr(*id) {
                format!("{source}: {ty}\n")
            } else {
                continue;
            }
        };
        for block in session.documentation_view(report, *id) {
            let text = block
                .parameter
                .and_then(|parameter| parameter.name.or(parameter.label))
                .map_or_else(
                    || block.text.text.clone(),
                    |name| format!("- {name}: {}", block.text.text),
                );
            out.write(visible(&text).as_bytes());
            out.write(b"\n");
        }
        out.write(rendered.as_bytes());
        let value = if let ExprKind::Bind { value, .. } = expr.kind {
            value
        } else {
            *id
        };
        if let Some(known) = typed.known(value) {
            out.write(format!("{known}").as_bytes());
            if known.phase != typed::Phase::Eval {
                out.write(format!("known at {}\n", known.phase).as_bytes());
            }
            if let Some(holding) = &known.holding {
                out.write(format!("{holding}\n").as_bytes());
            }
        }
    }
}

/// A diagnostic of a file the line loaded, which does not reject it.
const fn from_file(diagnostic: &Diagnostic) -> bool {
    match diagnostic {
        Diagnostic::File { .. }
        | Diagnostic::FileResolve { .. }
        | Diagnostic::FileType { .. } => true,
        Diagnostic::Syntax(_)
        | Diagnostic::Resolve(_)
        | Diagnostic::Type(_)
        | Diagnostic::Compile { .. } => false,
    }
}

/// An unknown name or type, which `:help` says in one line.
const fn unknown(diagnostic: &Diagnostic) -> bool {
    matches!(
        diagnostic,
        Diagnostic::Resolve(resolve::Error {
            reason: resolve::Reason::UnknownName
                | resolve::Reason::UnknownNameIn { .. }
                | resolve::Reason::UnknownType,
            ..
        })
    )
}

/// A qualified name: Name segments joined by dots.
fn is_name(text: &str) -> bool {
    text.split('.').all(|segment| {
        segment.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// A comment-only line, which is blank to the grammar.
fn comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
        && (!line.trim_start().starts_with("##")
            || line.trim_start().starts_with("###"))
}

/// A command entry, which runs once what it opened is closed.
fn command_entry(entry: &str) -> bool {
    entry.trim_start().starts_with(':')
}

/// What keeps a blank line inside an entry: an unclosed bracket, a
/// quote across lines, or a doc comment waiting for its item.
#[derive(Default)]
struct Continuation {
    open: bool,
    depth: isize,
    quote: Option<char>,
    doc: bool,
}

fn code(entry: &str) -> &str {
    entry
        .trim_start()
        .strip_prefix(':')
        .map_or(entry, |command| {
            command
                .split_once(char::is_whitespace)
                .map_or("", |(_, arg)| arg)
        })
}

fn continuation(code: &str, lexed: &Lexed) -> Continuation {
    let quote = open_quote(code, lexed);
    let tokens = &lexed.tokens;
    let doc = tokens
        .iter()
        .rev()
        .find(|token| !matches!(token.kind, Kind::Newline | Kind::Eof))
        .is_some_and(|token| matches!(token.kind, Kind::Doc(_)))
        && matches!(
            source_continuation(code),
            SourceContinuation::Open(
                ContinuationReason::Documentation
                    | ContinuationReason::Delimiter
            )
        );
    let mut result = Continuation {
        open: quote.is_some() || doc,
        quote,
        doc,
        depth: 0,
    };
    if result.open || !lexed.errors.is_empty() {
        return result;
    }
    let mut depth = 0_isize;
    for token in tokens {
        match token.kind {
            Kind::Symbol(
                Symbol::LParen | Symbol::LBracket | Symbol::LBrace,
            ) => {
                depth += 1;
            }
            Kind::Symbol(
                Symbol::RParen | Symbol::RBracket | Symbol::RBrace,
            ) => {
                depth -= 1;
            }
            _ => {}
        }
    }
    result.doc = depth > 0
        && tokens
            .iter()
            .rev()
            .find(|token| !matches!(token.kind, Kind::Newline | Kind::Eof))
            .is_some_and(|token| matches!(token.kind, Kind::Doc(_)));
    result.depth = depth;
    result.open = depth > 0;
    result
}

/// The Name part of a file stem: from its first letter or `_`, with
/// every other character that a Name cannot hold as `_`.
fn module_name(file: &str) -> String {
    file.trim_start_matches(|ch: char| !ch.is_ascii_alphabetic() && ch != '_')
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect()
}
