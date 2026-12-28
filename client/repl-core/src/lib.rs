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
//! `:undo [n]`, `:host [dir]`, `:help [name]`, `:q`; any other line goes to
//! the session. `:help` lists them, one line each.
//!
//! `:undo [n]` takes back the last `n` accepted lines, of which the last 20
//! are kept, and leaves the host as it is: what a line did outside stays
//! done.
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

mod commands;
mod complete;
mod describe;
mod diagnostics;
mod drive;
pub mod edit;
mod entry;
pub mod highlight;
mod host;
mod ir;
mod mir;
mod protocol;
#[cfg(test)]
mod query_tests;
mod render;
mod source;
mod tree;
mod undo;

use alloc::{
    boxed::Box, collections::VecDeque, format, rc::Rc, string::String, vec::Vec,
};
use entry::Continuation;
use fipe_admit::admit::{
    CallId, CheckedDeclarations, CheckedMachine, CheckedReport, CheckedSession,
    Limits, Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits,
    Transport,
};
/// The error entries shared by the REPL and its terminal driver.
///
/// ```
/// use fipe_repl_core::{rep, DriveError};
/// assert_eq!(DriveError::Busy.entry(), &rep::BUSY);
/// ```
pub use fipe_base::error::rep;
use fipe_check::check;
pub use fipe_check::check::COMPILE_BUDGET;
use fipe_embed::embed::Reply;
use fipe_library::library::Prepared;
use fipe_semantic::decl::Declarations;
use fipe_value::value::Value;
use fipe_vm::vm::Fault;
use host::{Replacement, Replay};
pub use protocol::{
    DriveError, OffersOf, Out, Parking, RequestId, ResetReason, ResumeId,
    RunEnd, RunId,
};
pub use source::{source_continuation, ContinuationReason, SourceContinuation};

const PROMPT: &str = "fipe> ";
/// The REPL's own budget per line when the driver names none: a surface
/// constant, not the language's.
pub const BUDGET: u64 = 1 << 20;
const MORE: &str = "....> ";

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
    /// Build offers when the driver answers host calls.
    /// If the driver supplies no host, each call faults.
    hosted: Option<OffersOf<H>>,
    /// How the host parks a call, when it may.
    parking: Option<Parking<H>>,
    /// The host's offers for the current declarations after replay.
    /// The machine runs replayed lines under [`refusing`].
    offers: Option<Rc<Offers<'static, H, Reply>>>,
    /// [`refusing`] over the current declarations.
    refusing: Rc<Offers<'static, H, Reply>>,
    /// Replied file texts by stem, for replays and file diagnostics.
    files: Vec<(String, String)>,
    /// Query replies live only until their diagnostics and views are rendered.
    query_files: Vec<(String, String)>,
    /// Declaration sources by namespace, for diagnostics and docs.
    host_texts: Vec<(String, String)>,
    /// The directory the declaration sources came from.
    host_dir: String,
    /// Paths used for loaded modules and their children, by module name.
    paths: Vec<(String, String)>,
    /// How many file texts, and which paths, stood before the line in
    /// progress: what a withdrawn line leaves.
    before: (usize, Vec<(String, String)>),
    /// Paths added by withdrawn lines, for a later request for the same
    /// module that gets no file text.
    withdrawn_loads: Vec<(String, String)>,
    /// The state before the line in progress, kept if the line stands.
    mark: Option<undo::Mark<H>>,
    /// The state before each of the last accepted lines, for `:undo`.
    history: VecDeque<undo::Mark<H>>,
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
    fn error(&mut self, entry: &fipe_base::error::Entry, detail: &str) {
        let detail = fipe_semantic::decl::visible(detail);
        self.write(format!("{}: {detail}\n", entry.label()).as_bytes());
    }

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
    /// Start a session over the prelude alone. Each call to `host` yields
    /// [`Out::Call`]. [`Repl::answer`] dispatches it to the handler selected
    /// from the current offers. Each `:host` reload calls `offers` again
    /// with the new declarations. A run that can reach an omitted member
    /// is refused before any effect. Replayed lines never reach the host.
    ///
    /// # Panics
    /// Panics if `offers` fails for these declarations.
    #[must_use]
    pub fn with_host(host: H, offers: OffersOf<H>) -> Self {
        Self::over(host, Some(offers), None)
    }

    /// As [`Repl::with_host`], over `declarations`, which `prepared`
    /// was prepared over, with its library modules in scope for `use`,
    /// such as `use std.env`. The library stays across withdrawn lines;
    /// `:host` replaces it with the host's declarations alone. Runs are
    /// refused when `declarations` are not `prepared`'s.
    ///
    /// # Panics
    /// Panics if `offers` fails for these declarations.
    #[must_use]
    pub fn with_prepared_host(
        host: H,
        offers: OffersOf<H>,
        declarations: Declarations,
        prepared: Prepared,
    ) -> Self {
        Self::over(host, Some(offers), Some((declarations, prepared)))
    }

    fn over(
        host: H,
        hosted: Option<OffersOf<H>>,
        library: Option<(Declarations, Prepared)>,
    ) -> Self {
        let (declarations, prepared) = match library {
            Some((declarations, prepared)) => (declarations, Some(prepared)),
            None => (Declarations::new(), None),
        };
        let Parts {
            session,
            mut machine,
            offers,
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
        if let Some(offers) = &offers {
            machine
                .replace_offers(Rc::clone(offers), RunLimits::default())
                .expect("an idle machine takes any offers");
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
            offers,
            refusing,
            files: Vec::new(),
            query_files: Vec::new(),
            host_texts: Vec::new(),
            host_dir: String::new(),
            paths: Vec::new(),
            withdrawn_loads: Vec::new(),
            before: (0, Vec::new()),
            mark: None,
            history: VecDeque::new(),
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

    /// Drop the machine, whose values may alias what the driver owned,
    /// and every report and text kept for the lines, once the driver
    /// acknowledged its disposal at exit. The session holds no run's
    /// values; it stays, unused, with the host.
    fn release(&mut self) {
        self.forget();
        self.machine = CheckedMachine::new(Rc::clone(&self.refusing), None);
        self.offers = None;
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
    /// The host's offers for a hosted session.
    offers: Option<Rc<Offers<'static, H, Reply>>>,
    refusing: Rc<Offers<'static, H, Reply>>,
}

/// The [`Parts`] of a session over `declarations`, which are
/// `prepared`'s when it is given.
fn checked<H>(
    declarations: &Declarations,
    prepared: Option<&Prepared>,
    strict: bool,
    compile_budget: u64,
    hosted: Option<OffersOf<H>>,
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
        .map_err(|error| {
            format!("the declarations are refused: {}", error.diagnostic())
        })?;
    let checked_declarations =
        CheckedDeclarations::check(declarations, &[], limits).map_err(
            |error| {
                format!("the declarations are refused: {}", error.diagnostic())
            },
        )?;
    let offers = hosted
        .map(|offers| offers(checked_declarations.clone()).map(Rc::new))
        .transpose()
        .map_err(|error| {
            format!("the host's offers were refused: {}", error.diagnostic())
        })?;
    let refusing =
        Rc::new(refusing(checked_declarations).map_err(|error| {
            format!("the declarations are refused: {}", error.diagnostic())
        })?);
    let machine = CheckedMachine::new(Rc::clone(&refusing), budget);
    Ok(Parts {
        session,
        machine,
        offers,
        refusing,
    })
}

/// For a session without a host and for lines replayed after a reload,
/// offer each external declaration in `checked_declarations` with a handler
/// that faults at the call with `no host for <namespace>.<name>`.
fn refusing<H>(
    checked_declarations: CheckedDeclarations,
) -> Result<Offers<'static, H, Reply>, RunError> {
    let offer_rows = (0..checked_declarations.members().len())
        .filter_map(|selector| checked_declarations.declaration(selector))
        .map(|member| {
            Offer::new(member, Transport::Value, |_: &mut H, call| {
                let tables = call.tables();
                let declaration = &tables.declarations[call.declaration()];
                Reply::Value(Err(format!(
                    "no host for {}.{}",
                    tables.namespaces[declaration.namespace], declaration.label
                )))
            })
        })
        .collect();
    Offers::new(checked_declarations, offer_rows, OfferLimits::default())
}

fn host_path(dir: &str, name: &str) -> String {
    format!("{}/{name}.fipe", dir.trim_end_matches('/'))
}
