//! The shared core of a minimal application-owned Host.
//!
//! It needs only `core` and `alloc`: no OS, no scheduler and no Standard
//! adapter. The application supplies its allocator, the input and output
//! streams, and the driver loop. The one capability it grants is a read-only
//! in-memory document store.
//!
//! This file is shared by `examples/minimal_host` and
//! `tests/embedding_fixture.rs`, and is built alone for `x86_64-unknown-none`
//! as the `no_std` + `alloc` proof.

use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};
use fipe::{
    admit::{
        CheckedAccepted, CheckedDeclarations, CheckedMachine, CheckedSession,
        Entry, Executable, Invocation, Limits, PrepareError, ProducerLimits,
        Profile, ProfileLimits, RunError, RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    value::{
        resource::{ResourceDomain, ResourceType},
        Value,
    },
    vm::Fault,
};

/// Storage declarations include `write` for hosts with a writable store.
/// The minimal host does not grant it.
pub const STORE: &str = "## A stored document, open for reading.
pub type resource Doc
## Open a document by name.
pub open: String -> Doc
## The document's text.
pub read: Doc -> String
## Close a document.
pub close: Doc -> ()
## Replace a document's text.
pub write: (name: String) -> (text: String) -> ()";

/// Declarations for the output stream owned by the application.
pub const OUT: &str = "## Emit one line to the application's output.
pub emit: String -> ()";

/// The in-memory bundle of portable sources, by file-module stem.
pub const BUNDLE: &[(&str, &str)] = &[
    (
        "report",
        "use store
use out
## Emit a stored document shouted, and return its length.
pub shout = name => {
  doc = store.open name
  text = store.read doc
  store.close doc
  out.emit (upper text)
  len text
}",
    ),
    (
        "audit",
        "use store
use out
started = out.emit \"audit\"
## Mark a document as seen.
pub stamp = name => store.write name \"seen\"",
    ),
];

/// The declarations the application registers from memory.
#[must_use]
pub fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("store", STORE).expect("store header");
    declarations.module("out", OUT).expect("out header");
    declarations
}

/// One observable Host step, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Open(u64),
    Read(u64),
    Close(u64),
    Write(String),
    Emit(String),
    Denied(&'static str),
}

struct Handle {
    key: u64,
    witness: ResourceType,
    /// `None` once closed.
    name: Option<String>,
}

/// The application-owned capability state: documents, issued handles, the
/// current grant and the application's output stream.
pub struct Store {
    domain: ResourceDomain,
    docs: BTreeMap<String, String>,
    handles: Vec<Handle>,
    /// Whether reads are currently granted; rechecked on every operation.
    pub granted: bool,
    /// Whether this store accepts `write`. The minimal Host never does.
    pub writable: bool,
    /// How many times any handler ran.
    pub calls: usize,
    pub events: Vec<Event>,
    /// The application-supplied output stream.
    pub output: Vec<String>,
}

impl Store {
    #[must_use]
    pub fn new(docs: &[(&str, &str)]) -> Self {
        Self {
            domain: ResourceDomain::new(),
            docs: docs
                .iter()
                .map(|(name, text)| (String::from(*name), String::from(*text)))
                .collect(),
            handles: Vec::new(),
            granted: true,
            writable: false,
            calls: 0,
            events: Vec::new(),
            output: Vec::new(),
        }
    }

    fn deny(&mut self, why: &'static str) -> Result<Value, String> {
        self.events.push(Event::Denied(why));
        Err(String::from(why))
    }

    /// Issue a handle for a stored document.
    ///
    /// # Errors
    /// Without a grant, or for a missing document.
    pub fn open(
        &mut self,
        witness: ResourceType,
        name: &str,
    ) -> Result<Value, String> {
        self.calls += 1;
        if !self.granted {
            return self.deny("read not granted");
        }
        if !self.docs.contains_key(name) {
            return self.deny("no such document");
        }
        let key = self.handles.len() as u64 + 1;
        let reference =
            self.domain.issue(&witness, Rc::from(key.to_le_bytes()));
        self.handles.push(Handle {
            key,
            witness,
            name: Some(String::from(name)),
        });
        self.events.push(Event::Open(key));
        Ok(reference)
    }

    /// The live handle a value names: this domain, this type, not closed.
    fn handle(&self, value: &Value) -> Result<usize, &'static str> {
        let Value::Resource(reference) = value else {
            return Err("not a document");
        };
        if reference.domain() != &self.domain {
            return Err("foreign document");
        }
        let key = <[u8; 8]>::try_from(reference.key())
            .map(u64::from_le_bytes)
            .map_err(|_| "bad document key")?;
        let at = self
            .handles
            .iter()
            .position(|handle| handle.key == key)
            .ok_or("unknown document")?;
        let handle = &self.handles[at];
        if reference.resource_type() != &handle.witness {
            return Err("wrong document type");
        }
        if handle.name.is_none() {
            return Err("closed document");
        }
        Ok(at)
    }

    /// A live handle's text, after rechecking grant and lifetime.
    ///
    /// # Errors
    /// Without a grant, or for a foreign, unknown or closed handle.
    pub fn read(&mut self, value: &Value) -> Result<Value, String> {
        self.calls += 1;
        if !self.granted {
            return self.deny("read not granted");
        }
        let at = match self.handle(value) {
            Ok(at) => at,
            Err(why) => return self.deny(why),
        };
        let handle = &self.handles[at];
        let key = handle.key;
        let text = self.docs[handle.name.as_ref().unwrap()].clone();
        self.events.push(Event::Read(key));
        Ok(Value::text(&text))
    }

    /// Close a live handle.
    ///
    /// # Errors
    /// For a foreign, unknown or already closed handle.
    pub fn close(&mut self, value: &Value) -> Result<Value, String> {
        self.calls += 1;
        let at = match self.handle(value) {
            Ok(at) => at,
            Err(why) => return self.deny(why),
        };
        self.handles[at].name = None;
        self.events.push(Event::Close(self.handles[at].key));
        Ok(Value::Unit)
    }

    /// Replace a document, when this store is writable.
    ///
    /// # Errors
    /// On a read-only store.
    pub fn write(&mut self, name: &str, text: &str) -> Result<Value, String> {
        self.calls += 1;
        if !self.writable {
            return self.deny("store is read-only");
        }
        self.docs.insert(String::from(name), String::from(text));
        self.events.push(Event::Write(String::from(name)));
        Ok(Value::Unit)
    }

    /// Write one line to the application's output stream.
    pub fn emit(&mut self, line: &str) -> Value {
        self.calls += 1;
        self.events.push(Event::Emit(String::from(line)));
        self.output.push(String::from(line));
        Value::Unit
    }

    /// Close every handle still open, as the application does when a run
    /// ends. Returns how many it closed.
    pub fn close_all(&mut self) -> usize {
        let mut closed = 0;
        for handle in &mut self.handles {
            if handle.name.take().is_some() {
                self.events.push(Event::Close(handle.key));
                closed += 1;
            }
        }
        closed
    }

    /// How many handles are open.
    #[must_use]
    pub fn live(&self) -> usize {
        self.handles.iter().filter(|h| h.name.is_some()).count()
    }

    /// The text of a stored document.
    #[must_use]
    pub fn doc(&self, name: &str) -> Option<&str> {
        self.docs.get(name).map(String::as_str)
    }
}

fn text(value: Option<&Value>) -> &str {
    match value {
        Some(Value::Text(text)) => text,
        _ => "",
    }
}

/// The minimal Host's profile: `open`, `read`, `close` and `emit`. `write`
/// has no entry, so a run that can reach it is refused at admission.
///
/// # Panics
/// When the fixed headers do not check, a defect of this file.
#[must_use]
pub fn profile() -> Rc<Profile<'static, Store, Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&declarations(), &[], Limits::default())
            .expect("checked header");
    let selector = |name: &str| {
        checked_declarations
            .members()
            .iter()
            .position(|member| member.member.name == name)
            .and_then(|selector| checked_declarations.declaration(selector))
            .expect("declared provider member")
    };
    let entries = alloc::vec![
        Entry::new(
            selector("open"),
            Transport::Value,
            |store: &mut Store, mut call: Invocation<'_>| {
                let name = String::from(text(call.arguments().first()));
                Reply::Value(match call.pending_resource_type() {
                    Ok(witness) => store.open(witness, &name),
                    Err(_) => store.deny("no document type"),
                })
            },
        ),
        Entry::new(
            selector("read"),
            Transport::Value,
            |store: &mut Store, call: Invocation<'_>| {
                Reply::Value(store.read(&call.arguments()[0]))
            },
        ),
        Entry::new(
            selector("close"),
            Transport::Value,
            |store: &mut Store, call: Invocation<'_>| {
                Reply::Value(store.close(&call.arguments()[0]))
            },
        ),
        Entry::new(
            selector("emit"),
            Transport::Scalar,
            |store: &mut Store, call: Invocation<'_>| {
                Reply::Value(Ok(store.emit(text(call.arguments().first()))))
            },
        ),
    ];
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .expect("valid profile"),
    )
}

/// The minimal Host: a checked session, a checked machine over the read-only
/// profile, and the application-owned store.
pub struct MinimalHost {
    pub session: CheckedSession,
    pub machine: CheckedMachine<'static, Store, Reply>,
    pub store: Store,
}

impl MinimalHost {
    /// # Panics
    /// When the fixed headers do not check, a defect of this file.
    #[must_use]
    pub fn new(docs: &[(&str, &str)]) -> Self {
        let session = CheckedSession::new(
            declarations(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .expect("checked header");
        Self {
            session,
            machine: CheckedMachine::new(profile(), Some(1_000_000)),
            store: Store::new(docs),
        }
    }

    /// Check one line against the registered declarations and answer
    /// file-module requests from the in-memory bundle.
    ///
    /// # Errors
    /// A `PrepareError` from the session.
    ///
    /// # Panics
    /// When the line has diagnostics, a defect of the caller's source.
    pub fn check(&mut self, line: &str) -> Result<Line, PrepareError> {
        let mut outcome = self.session.line(line);
        loop {
            match outcome {
                Outcome::Done(report) => {
                    let report = report?;
                    assert!(report.diagnostics().is_empty(), "{line}");
                    let accepted = report.accepted().cloned();
                    let code = report.into_executable().expect("checked line");
                    return Ok(Line { code, accepted });
                }
                Outcome::Request(Request::File { stem }) => {
                    let text = BUNDLE
                        .iter()
                        .find(|(name, _)| *name == stem)
                        .map(|(_, text)| String::from(*text));
                    outcome = self.session.reply(Reply::File(text))?;
                }
                Outcome::Request(Request::Call { .. }) => {
                    unreachable!("checking calls no Host member")
                }
            }
        }
    }

    /// Run a checked line, applied to `input` when given, driven by the
    /// application: each request is dispatched once and replied to. Open
    /// handles are closed at the end of every admitted run, whether it
    /// finished, Faulted or was refused at a later step.
    ///
    /// A refused line is withdrawn when it is the session's latest, so its
    /// modules are not initialized by a later run.
    ///
    /// # Errors
    /// The admission refusal, before any handler runs or anything is opened;
    /// or a later `dispatch` or `reply` refusal, after the run's open handles
    /// are closed.
    pub fn run(
        &mut self,
        line: &Line,
        input: Option<Value>,
    ) -> Result<Result<Value, Fault>, RunError> {
        let limits = RunLimits::default();
        let admitted = match input {
            Some(input) => {
                self.machine.run_with_input(&line.code, input, limits)
            }
            None => self.machine.run(&line.code, limits),
        };
        let outcome = match admitted {
            Ok(outcome) => outcome,
            Err(refusal) => {
                self.withdraw(line);
                return Err(refusal);
            }
        };
        let result = self.drive(outcome, limits);
        self.store.close_all();
        result
    }

    /// Dispatch and reply to each request of an admitted run until it ends.
    fn drive(
        &mut self,
        mut outcome: Outcome<Result<Value, Fault>>,
        limits: RunLimits,
    ) -> Result<Result<Value, Fault>, RunError> {
        loop {
            match outcome {
                Outcome::Done(result) => return Ok(result),
                Outcome::Request(_) => {
                    let (call, reply) = self
                        .machine
                        .dispatch(&mut self.store, limits)?
                        .into_parts();
                    outcome = self.machine.reply(&call, reply, limits)?;
                }
            }
        }
    }

    /// Forget a refused line when it is still the session's latest; an
    /// earlier line stays, as the session can withdraw only its last one.
    /// The refusal left the machine unchanged, so it never joined the line
    /// and has nothing to withdraw.
    fn withdraw(&mut self, line: &Line) {
        if let Some(accepted) = &line.accepted {
            let _ = self.session.withdraw(accepted);
        }
    }
}

/// A checked line: its executable and the ticket that withdraws it.
pub struct Line {
    pub code: Executable,
    accepted: Option<CheckedAccepted>,
}
