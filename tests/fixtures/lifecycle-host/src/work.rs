//! Bounded optional std producer. Checked identities are not grants or admission certificates.
use crate::{Owner, Ownership, ReadJob};
use fipe::{
    ast::{Entry, ExprKind}, compile, decl::Declarations,
    embed::{Outcome, Reply, Request}, mir::Program, session::Session, token::Span,
    value::{resource::{ResourceDomain, ResourceType}, Value}, vm::{Fault, Frame, Machine},
};
use std::{cell::RefCell, io::{self, Read}, os::unix::net::UnixStream, path::PathBuf, rc::{Rc, Weak}};

const API: &str = "pub type resource File\npub type resource Stream\npub type resource Work\npub file: String -> File\npub stream: String -> Stream\npub start_read: File -> Work\npub start_stream_read: Stream -> Work\npub wait: Work -> String";
const LIMIT: usize = 4;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal { Source, Profile, Context, Busy, Exhausted, Limit, Name, Type, Issuer, Key, Session, Grant, Closed, Setup, Association, Input }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Terminal { Text(Rc<str>), Error(io::ErrorKind), Abandoned }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site { pub source: Rc<str>, pub namespace: usize, pub span: Span }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub id: u64, pub generation: u64, pub start: Site, pub terminal: Option<Terminal>,
    pub attempts: u64, pub publications: u64, pub deliveries: u64, pub physical: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Drive { pub pending: usize, pub retired: usize, pub published: usize, pub old: Vec<Retired> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retired { pub generation: u64, pub id: u64, pub result: Result<Vec<u8>, io::ErrorKind>, pub native: crate::Status }
enum Provider { File { owner: Box<Owner>, path: PathBuf }, Stream(Option<UnixStream>) }
struct Endpoint { name: String, provider: Provider, witness: Option<ResourceType>, start_granted: bool, closed: bool, busy: bool }
enum Job { File(ReadJob), Stream { stream: UnixStream, bytes: [u8; 3] } }
struct Work { status: Status, witness: ResourceType, endpoint: usize, job: Option<Job> }
struct Debt { generation: u64, id: u64, job: ReadJob, retirement: crate::Retirement }
struct State {
    domain: ResourceDomain, context: Option<ResourceDomain>, generation: u64, next: u64,
    endpoints: Vec<Endpoint>, works: Vec<Work>, debt: Vec<Debt>, observers: Vec<Weak<()>>,
    observe_granted: bool, alive: bool, fail_setup: bool,
}
impl State {
    fn physical(&self) -> usize { self.debt.len() + self.works.iter().filter(|w| w.job.is_some()).count() }
    fn invalidate(&mut self) {
        self.observers.clear();
        for mut work in self.works.drain(..) {
            if work.status.terminal.is_none() { work.status.terminal = Some(Terminal::Abandoned); }
            if let Some(Job::File(job)) = work.job.take() {
                let Provider::File { owner, .. } = &self.endpoints[work.endpoint].provider else { unreachable!() };
                self.debt.push(Debt { generation: work.status.generation, id: work.status.id, job, retirement: owner.retirement() });
            }
        }
        // Returned WouldBlock holds no kernel access. Dropping its job stops future attempts.
        self.endpoints.clear();
        self.context = None;
        self.observe_granted = false;
    }
    fn drive(&mut self) -> Drive {
        let mut report = Drive::default();
        for i in 0..self.works.len() {
            let Some(job) = self.works[i].job.take() else { continue };
            match job {
                Job::File(job) if !job.is_finished() => self.works[i].job = Some(Job::File(job)),
                Job::File(job) => {
                    let result = job.finish().result;
                    self.publish(i, result);
                    report.retired += 1; report.published += 1;
                }
                Job::Stream { mut stream, mut bytes } => {
                    self.works[i].status.attempts = self.works[i].status.attempts.saturating_add(1);
                    match stream.read(&mut bytes) {
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => self.works[i].job = Some(Job::Stream { stream, bytes }),
                        result => {
                            let endpoint = &mut self.endpoints[self.works[i].endpoint];
                            if !endpoint.closed { endpoint.provider = Provider::Stream(Some(stream)); }
                            self.publish(i, result.map(|n| bytes[..n].to_vec()).map_err(|e| e.kind()));
                            report.retired += 1; report.published += 1;
                        }
                    }
                }
            }
        }
        let mut i = 0;
        while i < self.debt.len() {
            if self.debt[i].job.is_finished() {
                let debt = self.debt.remove(i);
                report.old.push(Retired { generation: debt.generation, id: debt.id, result: debt.job.finish().result, native: debt.retirement.status() });
                report.retired += 1;
            } else { i += 1; }
        }
        report.pending = self.physical();
        report
    }
    fn publish(&mut self, i: usize, result: Result<Vec<u8>, io::ErrorKind>) {
        let work = &mut self.works[i];
        assert!(work.status.terminal.is_none());
        work.status.terminal = Some(match result {
            Ok(bytes) => match std::str::from_utf8(&bytes) { Ok(text) => Terminal::Text(Rc::from(text)), Err(_) => Terminal::Error(io::ErrorKind::InvalidData) },
            Err(error) => Terminal::Error(error),
        });
        work.status.publications += 1;
        work.status.physical = false;
        self.endpoints[work.endpoint].busy = false;
    }
    fn key(&self, witness: &ResourceType, slot: u64) -> Value {
        let mut key = self.generation.to_le_bytes().to_vec(); key.extend(slot.to_le_bytes());
        self.domain.issue(witness, Rc::from(key))
    }
    fn identity(&self, value: &Value) -> Result<(u64, ResourceType), Refusal> {
        let Value::Resource(r) = value else { return Err(Refusal::Type) };
        if r.domain() != &self.domain { return Err(Refusal::Issuer) }
        let key: [u8; 16] = r.key().try_into().map_err(|_| Refusal::Key)?;
        if u64::from_le_bytes(key[..8].try_into().unwrap()) != self.generation { return Err(Refusal::Session) }
        Ok((u64::from_le_bytes(key[8..].try_into().unwrap()), r.resource_type().clone()))
    }
    fn work(&self, value: &Value) -> Result<usize, Refusal> {
        let (id, witness) = self.identity(value)?;
        let i = self.works.iter().position(|w| w.status.id == id).ok_or(Refusal::Key)?;
        if witness != self.works[i].witness { return Err(Refusal::Type) }
        Ok(i)
    }
    fn acquire(&mut self, name: &str, file: bool, witness: ResourceType) -> Result<Value, Refusal> {
        let i = self.endpoints.iter().position(|e| e.name == name).ok_or(Refusal::Name)?;
        let endpoint = &mut self.endpoints[i];
        if matches!(endpoint.provider, Provider::File { .. }) != file { return Err(Refusal::Type) }
        if endpoint.witness.as_ref().is_some_and(|w| w != &witness) { return Err(Refusal::Type) }
        if !endpoint.start_granted { return Err(Refusal::Grant) }
        if endpoint.closed { return Err(Refusal::Closed) }
        if let Provider::File { owner, path } = &mut endpoint.provider { owner.open(path, witness.clone()).map_err(|_| Refusal::Setup)?; }
        endpoint.witness = Some(witness.clone());
        Ok(self.key(&witness, i as u64))
    }
    fn start(&mut self, value: &Value, file: bool, witness: ResourceType, site: Site) -> Result<Value, Refusal> {
        let (slot, ty) = self.identity(value)?;
        let i = usize::try_from(slot).map_err(|_| Refusal::Key)?;
        let endpoint = self.endpoints.get(i).ok_or(Refusal::Key)?;
        if endpoint.witness.as_ref() != Some(&ty) || matches!(endpoint.provider, Provider::File { .. }) != file { return Err(Refusal::Type) }
        if !endpoint.start_granted { return Err(Refusal::Grant) }
        if endpoint.closed { return Err(Refusal::Closed) }
        if endpoint.busy { return Err(Refusal::Busy) }
        let id = self.next.checked_add(1).ok_or(Refusal::Exhausted)?;
        if self.works.len() == LIMIT || self.physical() == LIMIT { return Err(Refusal::Limit) }
        self.works.push(Work { status: Status { id, generation: self.generation, start: site, terminal: None, attempts: 1, publications: 0, deliveries: 0, physical: false }, witness: witness.clone(), endpoint: i, job: None });
        if self.fail_setup { self.fail_setup = false; self.works.pop(); return Err(Refusal::Setup) }
        let endpoint = &mut self.endpoints[i];
        let job = match &mut endpoint.provider {
            Provider::File { owner, .. } => owner.begin_read(&owner.alias().unwrap()).map(Job::File).map_err(|_| Refusal::Setup),
            Provider::Stream(stream) => Ok(Job::Stream { stream: stream.take().expect("idle endpoint"), bytes: [0; 3] }),
        };
        let job = match job { Ok(job) => job, Err(error) => { self.works.pop(); return Err(error) } };
        self.next = id;
        endpoint.busy = true;
        let index = self.works.len() - 1;
        match job {
            Job::Stream { mut stream, mut bytes } => match stream.read(&mut bytes) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => self.works[index].job = Some(Job::Stream { stream, bytes }),
                result => { endpoint.provider = Provider::Stream(Some(stream)); self.publish(index, result.map(|n| bytes[..n].to_vec()).map_err(|e| e.kind())); }
            },
            job => self.works[index].job = Some(job),
        }
        self.works[index].status.physical = self.works[index].job.is_some();
        Ok(self.key(&witness, id))
    }
}
/// Session-owned endpoints and bounded work cache. Defaults deny all grants.
pub struct Host { state: Rc<RefCell<State>> }
impl Default for Host {
    fn default() -> Self { Self { state: Rc::new(RefCell::new(State { domain: ResourceDomain::new(), context: None, generation: 1, next: 0, endpoints: vec![], works: vec![], debt: vec![], observers: vec![], observe_granted: false, alive: true, fail_setup: false })) } }
}
impl Host {
    pub fn register_file(&mut self, name: &str, path: PathBuf) -> Result<(), Refusal> { self.register(name, Provider::File { owner: Box::new(Owner::new(path.clone(), Ownership::Session)), path }) }
    pub fn register_stream(&mut self, name: &str, stream: UnixStream) -> Result<(), Refusal> {
        stream.set_nonblocking(true).map_err(|_| Refusal::Setup)?;
        self.register(name, Provider::Stream(Some(stream)))
    }
    fn register(&mut self, name: &str, provider: Provider) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut();
        if state.endpoints.iter().any(|e| e.name == name) { return Err(Refusal::Name) }
        if state.endpoints.len() == LIMIT { return Err(Refusal::Limit) }
        state.endpoints.push(Endpoint { name: name.into(), provider, witness: None, start_granted: false, closed: false, busy: false }); Ok(())
    }
    pub fn grant_start(&mut self, name: &str, granted: bool) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut(); let e = state.endpoints.iter_mut().find(|e| e.name == name).ok_or(Refusal::Name)?;
        e.start_granted = granted;
        if let Provider::File { owner, .. } = &mut e.provider { owner.grant_read(granted); } Ok(())
    }
    pub fn grant_observe(&mut self, granted: bool) { self.state.borrow_mut().observe_granted = granted; }
    pub fn close(&mut self, name: &str) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut(); let e = state.endpoints.iter_mut().find(|e| e.name == name).ok_or(Refusal::Name)?;
        if e.closed { return Err(Refusal::Closed) }
        e.closed = true;
        match &mut e.provider { Provider::File { owner, .. } => { owner.dispose().map_err(|_| Refusal::Exhausted)?; }, Provider::Stream(stream) => { stream.take(); } } Ok(())
    }
    /// Controlled setup injection; it never attempts OS resource exhaustion.
    pub fn inject_setup_failure(&mut self) { self.state.borrow_mut().fail_setup = true; }
    pub fn inject_cleanup_failure(&mut self, name: &str) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut(); let e = state.endpoints.iter_mut().find(|e| e.name == name).ok_or(Refusal::Name)?;
        let Provider::File { owner, .. } = &mut e.provider else { return Err(Refusal::Type) }; owner.inject_cleanup_failure(); Ok(())
    }
    pub fn native_retirement(&self, name: &str) -> Result<crate::Retirement, Refusal> {
        let state = self.state.borrow(); let e = state.endpoints.iter().find(|e| e.name == name).ok_or(Refusal::Name)?;
        let Provider::File { owner, .. } = &e.provider else { return Err(Refusal::Type) }; Ok(owner.retirement())
    }
    pub fn status(&self, work: &Value) -> Result<Status, Refusal> { let state = self.state.borrow(); Ok(state.works[state.work(work)?].status.clone()) }
    pub fn physical(&self) -> usize { self.state.borrow().physical() }
    pub fn drive(&mut self) -> Drive { self.state.borrow_mut().drive() }
    pub fn retirement(&self) -> Retirement { Retirement(self.state.clone()) }
}
impl Drop for Host { fn drop(&mut self) { let mut state = self.state.borrow_mut(); state.alive = false; state.invalidate(); } }
/// Retain explicitly to drive/join old File jobs after reset or Host wrapper loss.
#[derive(Clone)]
pub struct Retirement(Rc<RefCell<State>>);
impl Retirement { pub fn drive(&self) -> Drive { self.0.borrow_mut().drive() } pub fn physical(&self) -> usize { self.0.borrow().physical() } }

struct ContextState { identity: ResourceDomain, executions: Vec<Weak<RefCell<Running>>> }
/// One original Session; source is a single closed expression, with local block bindings allowed.
pub struct Context { session: Session, shared: Rc<RefCell<ContextState>>, serial: u64 }
impl Default for Context {
    fn default() -> Self {
        let mut declarations = Declarations::new(); declarations.module("app.work", API).unwrap();
        let mut session = Session::new(declarations);
        let Outcome::Done(report) = session.line("use app.work") else { unreachable!() };
        assert!(report.diagnostics.is_empty());
        Self { session, shared: Rc::new(RefCell::new(ContextState { identity: ResourceDomain::new(), executions: vec![] })), serial: 0 }
    }
}
/// Private program/context pairing, not an artifact/admission certificate.
#[derive(Clone)]
pub struct Checked { program: Program, context: ResourceDomain, source: Rc<str> }
#[derive(Clone, PartialEq, Eq)]
struct Association { execution: ResourceDomain, context: ResourceDomain, host: ResourceDomain, generation: u64, run: u64, request: u64, work: usize }
/// Opaque cloneable token; only its exact still-pending execution can consume it once.
#[derive(Clone)]
pub struct Observer(Association);
struct Pending { association: Association, _permit: Rc<()> }
struct Running { machine: Machine, program: Program, source: Rc<str>, context: ResourceDomain, execution: ResourceDomain, run: u64, request: u64, pending: Option<Pending>, valid: bool }
pub struct Execution(Rc<RefCell<Running>>);
pub enum Progress { Done(Result<Value, Fault>), Pending(Observer) }
impl Context {
    pub fn source(&self) -> &str { self.session.source() }
    pub fn prepare(&mut self, source: &str) -> Result<Checked, Refusal> {
        let serial = self.serial.checked_add(1).ok_or(Refusal::Exhausted)?;
        let module = fipe::parse::parse_line(fipe::lex::lex(source)).map_err(|_| Refusal::Source)?;
        let [Entry::Line(id)] = module.entries.as_slice() else { return Err(Refusal::Profile) };
        if matches!(module.expr(*id).unwrap().kind, ExprKind::Bind { .. }) { return Err(Refusal::Profile) }
        let mut probe = self.session.clone();
        let Outcome::Done(report) = probe.line(source) else { return Err(Refusal::Profile) };
        if !report.diagnostics.is_empty() || report.unit.is_none() { return Err(Refusal::Source) }
        let Outcome::Done(report) = self.session.line(source) else { unreachable!("preflight") };
        let program = compile::compile(report.unit.as_ref().expect("preflight"));
        self.serial = serial;
        Ok(Checked { program, context: self.shared.borrow().identity.clone(), source: Rc::from(self.session.source()) })
    }
    pub fn execute(&mut self, host: &mut Host, checked: &Checked, input: Option<Value>) -> Result<(Execution, Progress), Refusal> {
        let identity = self.shared.borrow().identity.clone();
        if identity != checked.context { return Err(Refusal::Context) }
        { let state = host.state.borrow(); if state.context.as_ref().is_some_and(|c| c != &identity) { return Err(Refusal::Context) } }
        let mut machine = Machine::new(Some(100_000));
        let outcome = match input { Some(input) => machine.run_with_input(&checked.program, input).map_err(|_| Refusal::Input)?, None => machine.run(&checked.program) };
        host.state.borrow_mut().context = Some(identity.clone());
        let mut running = Running { machine, program: checked.program.clone(), source: checked.source.clone(), context: identity, execution: ResourceDomain::new(), run: 1, request: 0, pending: None, valid: true };
        let progress = running.pump(host, outcome);
        let execution = Execution(Rc::new(RefCell::new(running)));
        let mut shared = self.shared.borrow_mut(); shared.executions.retain(|e| e.strong_count() > 0);
        shared.executions.push(Rc::downgrade(&execution.0));
        Ok((execution, progress))
    }
    /// Preflight generations, invalidate observers, abandon Machines, then revoke old resources.
    pub fn reset(&mut self, host: &mut Host) -> Result<(), Refusal> {
        let generation = host.state.borrow().generation.checked_add(1).ok_or(Refusal::Exhausted)?;
        let serial = self.serial.checked_add(1).ok_or(Refusal::Exhausted)?;
        { let state = host.state.borrow(); if state.context.as_ref().is_some_and(|c| c != &self.shared.borrow().identity) { return Err(Refusal::Context) } }
        let fresh = Self::default();
        for execution in &self.shared.borrow().executions { if let Some(execution) = execution.upgrade() { let mut e = execution.borrow_mut(); e.pending = None; e.valid = false; e.machine.abandon(); } }
        { let mut state = host.state.borrow_mut(); state.invalidate(); state.generation = generation; state.next = 0; state.fail_setup = false; }
        *self = Self { serial, ..fresh }; Ok(())
    }
}
impl Running {
    fn site(&self) -> Site {
        // Public frames retain the exact current call node until its owed reply.
        let program = self.machine.program().unwrap();
        let node = match self.machine.frames().last().unwrap() {
            Frame::Native(frame) => frame.node,
            Frame::Body(frame) => *program.bodies[frame.body].blocks[frame.block].nodes.last().unwrap(),
        };
        let tables = program.tables.borrow(); let node = &tables.nodes[node];
        Site { source: self.source.clone(), namespace: node.namespace, span: node.span }
    }
    fn pump(&mut self, host: &mut Host, mut outcome: Outcome<Result<Value, Fault>>) -> Progress {
        loop {
            let result = match outcome {
                Outcome::Done(result) => return Progress::Done(result),
                Outcome::Request(Request::Call { declaration, arguments, .. }) => {
                    let route = { let tables = self.program.tables.borrow(); let d = &tables.declarations[declaration]; (tables.namespaces[d.namespace].clone(), d.label.clone()) };
                    let Some(request) = self.request.checked_add(1) else { outcome = self.machine.reply(&self.program, Reply::Value(Err(format!("{:?}", Refusal::Exhausted)))); continue };
                    self.request = request;
                    if route.0 != "app.work" { Err(Refusal::Profile) } else {
                        let mut state = host.state.borrow_mut();
                        match route.1.as_str() {
                            "file" | "stream" => match (&arguments[0], self.machine.pending_resource_type()) {
                                (Value::Text(name), Ok(witness)) => state.acquire(name, route.1 == "file", witness), _ => Err(Refusal::Type),
                            },
                            "start_read" | "start_stream_read" => match self.machine.pending_resource_type() { Ok(witness) => state.start(&arguments[0], route.1 == "start_read", witness, self.site()), Err(_) => Err(Refusal::Type) },
                            "wait" => match state.work(&arguments[0]) {
                                Err(error) => Err(error),
                                Ok(i) if !state.observe_granted => Err(Refusal::Grant),
                                Ok(i) => match state.works[i].status.terminal.clone() {
                                    Some(terminal) => { state.works[i].status.deliveries = state.works[i].status.deliveries.saturating_add(1); drop(state); outcome = self.machine.reply(&self.program, Reply::Value(terminal_value(terminal))); continue; },
                                    None => {
                                        state.observers.retain(|p| p.strong_count() > 0);
                                        if state.observers.len() == LIMIT { Err(Refusal::Limit) } else {
                                            let permit = Rc::new(()); state.observers.push(Rc::downgrade(&permit));
                                            let association = Association { execution: self.execution.clone(), context: self.context.clone(), host: state.domain.clone(), generation: state.generation, run: self.run, request, work: i };
                                            self.pending = Some(Pending { association: association.clone(), _permit: permit });
                                            return Progress::Pending(Observer(association));
                                        }
                                    }
                                }
                            },
                            _ => Err(Refusal::Profile),
                        }
                    }
                }
                Outcome::Request(_) => Err(Refusal::Profile),
            };
            outcome = self.machine.reply(&self.program, Reply::Value(result.map_err(|e| format!("{e:?}"))));
        }
    }
}
fn terminal_value(terminal: Terminal) -> Result<Value, String> { match terminal { Terminal::Text(text) => Ok(Value::text(&text)), Terminal::Error(error) => Err(format!("{error:?}")), Terminal::Abandoned => Err("Abandoned".into()) } }
impl Execution {
    /// Observation never drives I/O. Wrong, duplicate and stale tokens leave the owed call intact.
    pub fn observe(&mut self, host: &mut Host, observer: &Observer) -> Result<Progress, Refusal> {
        let mut running = self.0.borrow_mut();
        if !running.valid || running.pending.as_ref().map(|p| &p.association) != Some(&observer.0) { return Err(Refusal::Association) }
        let mut state = host.state.borrow_mut();
        if !state.alive || observer.0.host != state.domain || observer.0.generation != state.generation || state.context.as_ref() != Some(&observer.0.context) { return Err(Refusal::Association) }
        let i = observer.0.work;
        let result = if !state.observe_granted { Err(format!("{:?}", Refusal::Grant)) } else {
            let Some(terminal) = state.works[i].status.terminal.clone() else { return Ok(Progress::Pending(observer.clone())) };
            state.works[i].status.deliveries = state.works[i].status.deliveries.saturating_add(1);
            terminal_value(terminal)
        };
        drop(state); running.pending = None;
        let program = running.program.clone(); let outcome = running.machine.reply(&program, Reply::Value(result));
        Ok(running.pump(host, outcome))
    }
    /// Reuse this Machine only after its previous request was answered, in its original context.
    pub fn run(&mut self, context: &Context, host: &mut Host, checked: &Checked, input: Option<Value>) -> Result<Progress, Refusal> {
        let mut running = self.0.borrow_mut();
        if running.pending.is_some() { return Err(Refusal::Busy) }
        if !running.valid || running.context != context.shared.borrow().identity || running.context != checked.context { return Err(Refusal::Context) }
        { let state = host.state.borrow(); if state.context.as_ref() != Some(&running.context) { return Err(Refusal::Context) } }
        let run = running.run.checked_add(1).ok_or(Refusal::Exhausted)?;
        let outcome = match input { Some(input) => running.machine.run_with_input(&checked.program, input).map_err(|_| Refusal::Input)?, None => running.machine.run(&checked.program) };
        running.run = run; running.program = checked.program.clone(); running.source = checked.source.clone();
        Ok(running.pump(host, outcome))
    }
}
