//! The VM is the oracle. A fixture compiles once; the VM runs it under
//! the conformance host, and the executable the backend builds runs as
//! a child under the same host, which this test is: it reads the
//! child's frames on the child's fd 3, answers on its fd 4, and applies
//! the sink policy. Both observations (the value or the located Fault,
//! the ordered host calls with their replies, the success and error
//! bytes) and the units charged must be equal.

use fipe_ast::ast;
use fipe_base::token;
use fipe_check::check;
use fipe_codegen_x64_elf::{
    host_declarations,
    lower::{listing, lower, object},
};
use fipe_embed::embed::{Outcome, Reply, Request};
use fipe_hir::hir;
use fipe_lex::lex;
use fipe_mir::mir;
use fipe_mir::mir::Program;
use fipe_native::codec::{self, Frame, NativeInput, Unit};
use fipe_parse::parse;
use fipe_semantic::{decl, infer, limits, resolve, typed, types};
use fipe_session::session;
use fipe_value::value;
use fipe_value::value::{Reason, Value};
use fipe_vm::vm;
use fipe_vm::vm::{Fault, Machine, Observation};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
};

// Every pipe owner reaps its child on early framing/write failure or assertion.
struct PipeChild(Option<std::process::Child>);
impl PipeChild {
    const fn new(child: std::process::Child) -> Self {
        Self(Some(child))
    }
    fn wait_with_output(mut self) -> std::io::Result<std::process::Output> {
        self.0.take().unwrap().wait_with_output()
    }
}
impl std::ops::Deref for PipeChild {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        self.0.as_ref().unwrap()
    }
}
impl std::ops::DerefMut for PipeChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut().unwrap()
    }
}
impl Drop for PipeChild {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
fn pipe_reply(
    output: &mut impl Write,
    reply: &Result<Value, String>,
) -> Result<(), String> {
    // Serialization/size refusal occurs before even the eight-byte header.
    let encoded =
        codec::encode_reply(reply).map_err(|error| error.to_string())?;
    pipe_payload(output, &encoded)
}
fn pipe_payload(output: &mut impl Write, encoded: &[u8]) -> Result<(), String> {
    let length = u64::try_from(encoded.len()).unwrap();
    if length > codec::MAX_REPLY_BYTES {
        return Err(codec::Error::TooLong(length).to_string());
    }
    output
        .write_all(&length.to_le_bytes())
        .and_then(|()| output.write_all(encoded))
        .map_err(|error| error.to_string())
}

mod common;
#[path = "../../../tests/host/replies.rs"]
mod replies;
#[path = "../../../tests/host/trace.rs"]
mod trace;

/// What the conformance host's `trace` reads besides the fixture.
mod examples {
    pub const GEOMETRY: &str =
        include_str!("../../../Documentation/examples/geometry.fipe");
}

const FIRST: &str = include_str!("fixtures/first.fipe");
const FILES: &str =
    include_str!("../../../Documentation/examples/01-files.fipe");

/// The other examples, each with its trace fixture.
const EXAMPLES: &[(&str, &str, &str)] = &[
    (
        "02-outcomes",
        include_str!("../../../Documentation/examples/02-outcomes.fipe"),
        include_str!("../../../tests/fixtures/traces/02-outcomes.txt"),
    ),
    (
        "03-types",
        include_str!("../../../Documentation/examples/03-types.fipe"),
        include_str!("../../../tests/fixtures/traces/03-types.txt"),
    ),
    (
        "04-text",
        include_str!("../../../Documentation/examples/04-text.fipe"),
        include_str!("../../../tests/fixtures/traces/04-text.txt"),
    ),
    (
        "05-modules",
        include_str!("../../../Documentation/examples/05-modules.fipe"),
        include_str!("../../../tests/fixtures/traces/05-modules.txt"),
    ),
    (
        "geometry",
        examples::GEOMETRY,
        include_str!("../../../tests/fixtures/traces/geometry.txt"),
    ),
];

/// One program per copied family, each run on the VM and natively.
const DRIFT: &[(&str, &str)] = &[
    ("closures", include_str!("fixtures/drift/closures.fipe")),
    ("guards", include_str!("fixtures/drift/guards.fipe")),
    (
        "returned-guards",
        include_str!("fixtures/drift/returned-guards.fipe"),
    ),
    (
        "higher-order",
        include_str!("fixtures/drift/higher-order.fipe"),
    ),
    ("dispatch", include_str!("fixtures/drift/dispatch.fipe")),
    ("sums", include_str!("fixtures/drift/sums.fipe")),
    ("witnesses", include_str!("fixtures/drift/witnesses.fipe")),
    (
        "conversions",
        include_str!("fixtures/drift/conversions.fipe"),
    ),
    ("gates", include_str!("fixtures/drift/gates.fipe")),
    ("sequences", include_str!("fixtures/drift/sequences.fipe")),
    ("packs", include_str!("fixtures/drift/packs.fipe")),
    (
        "environment",
        include_str!("fixtures/drift/environment.fipe"),
    ),
    ("modules", include_str!("fixtures/drift/modules.fipe")),
    ("prelude", include_str!("fixtures/drift/prelude.fipe")),
    ("functions", include_str!("fixtures/drift/functions.fipe")),
];

/// A fixture's unit under the conformance host, with the file module
/// `geometry` it may `use` (`tests/host.rs`), and its program.
fn unit(source: &str) -> (Unit, Program) {
    let host =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/host");
    let files = vec![("geometry".into(), examples::GEOMETRY.into())];
    Unit::new(source, host_declarations(&host).unwrap(), files).unwrap()
}

/// The VM's run under a budget, answered by the conformance host: the
/// observation and the units charged (`tests/host.rs`).
fn on_vm(
    program: &Program,
    budget: Option<u64>,
    sources: &trace::Sources<'_>,
) -> (Observation, u64) {
    let mut machine = Machine::new(budget);
    let mut host = replies::Host::default();
    let mut trace = Vec::new();
    let mut outcome = machine.run(program);
    let result = loop {
        match outcome {
            Outcome::Done(result) => break result,
            Outcome::Request(request) => {
                host.write_lines(machine.lines(), &program.tables.borrow());
                let reply = Reply::Value(
                    host.answer(&program.tables.borrow(), &request),
                );
                trace.push((request, reply.clone()));
                outcome = machine.reply(program, reply);
            }
        }
    };
    host.write_lines(machine.lines(), &program.tables.borrow());
    let observation = finish(program, sources, result, trace, host);
    (observation, machine.charged())
}

/// The executable's run under a budget, answered by the conformance
/// host over the pipe: the observation, the units charged and the exit
/// code. `sh` puts the pipe on fds 3 and 4.
fn native(
    executable: &Path,
    program: &Program,
    budget: Option<u64>,
    sources: &trace::Sources<'_>,
) -> (Observation, u64, i32) {
    let stderr_path = executable.with_extension("stderr");
    let stderr = std::fs::File::create(&stderr_path).unwrap();
    let mut command = Command::new("sh");
    command
        .args(["-c", "exec \"$0\" 3>&1 4<&0 1>&2 0</dev/null"])
        .arg(executable)
        .env_remove("FIPE_BUDGET")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(stderr));
    if let Some(budget) = budget {
        command.env("FIPE_BUDGET", budget.to_string());
    }
    let mut child = PipeChild::new(command.spawn().unwrap());
    let mut frames = child.stdout.take().unwrap();
    let mut replies = child.stdin.take().unwrap();
    let mut host = replies::Host::default();
    let mut trace = Vec::new();
    let (result, charged) = loop {
        let mut length = [0; 8];
        if let Err(error) = frames.read_exact(&mut length) {
            drop(replies);
            drop(frames);
            let mut supervisor_killed = false;
            let mut kill_error = None;
            let status = child.try_wait().unwrap().unwrap_or_else(|| {
                match child.kill() {
                    Ok(()) => supervisor_killed = true,
                    Err(error) => kill_error = Some(error.to_string()),
                }
                child.wait().unwrap()
            });
            let mut stderr = Vec::new();
            std::fs::File::open(&stderr_path)
                .unwrap()
                .take(65_536)
                .read_to_end(&mut stderr)
                .unwrap();
            let stderr = String::from_utf8_lossy(&stderr);
            panic!(
                "native frame header: {error}; executable={}; budget={budget:?}; status={status}; supervisor_killed={supervisor_killed}; kill_error={kill_error:?}; stderr(first64KiB)={stderr:?}",
                executable.display()
            );
        }
        let mut payload =
            vec![0; usize::try_from(u64::from_le_bytes(length)).unwrap()];
        frames.read_exact(&mut payload).unwrap();
        match Frame::decode(&payload).unwrap() {
            Frame::Call { request, lines } => {
                host.write_lines(&lines, &program.tables.borrow());
                let answer = host.answer(&program.tables.borrow(), &request);
                if let Err(error) = pipe_reply(&mut replies, &answer) {
                    drop(replies);
                    drop(frames);
                    drop(child);
                    panic!("native reply failed before completion: {error}");
                }
                trace.push((request, Reply::Value(answer)));
            }
            Frame::Done {
                result,
                lines,
                charged,
            } => {
                host.write_lines(&lines, &program.tables.borrow());
                break (result, charged);
            }
        }
    };
    drop(replies);
    let output = child.wait_with_output().unwrap();
    assert_eq!(std::fs::read(&stderr_path).unwrap(), b"");
    let code = output.status.code().unwrap();
    (finish(program, sources, result, trace, host), charged, code)
}

/// The observation of a finished run: the host's output, its main
/// lines already written by the sink policy, and a Fault, located, to
/// the error output (`tests/host.rs`).
fn finish(
    program: &Program,
    sources: &trace::Sources<'_>,
    result: Result<Value, Fault>,
    trace: Vec<(Request, Reply)>,
    host: replies::Host,
) -> Observation {
    let tables = program.tables.borrow();
    let success = host.success;
    let mut error = host.error;
    if let Err(fault) = &result {
        error.extend(trace::located(fault, &tables, sources).bytes());
        error.push(b'\n');
    }
    drop(tables);
    Observation {
        result,
        trace,
        success,
        error,
    }
}

fn traced(
    program: &Program,
    observation: &Observation,
    sources: &trace::Sources<'_>,
) -> String {
    trace::write(observation, &program.tables.borrow(), sources)
}

/// A result as the pipe carries it: a function in it becomes the
/// placeholder the host shows as `<function>`, the rest is unchanged.
fn carried(result: Result<Value, Fault>) -> Result<Value, Fault> {
    let done = Frame::Done {
        result,
        lines: Vec::new(),
        charged: 0,
    };
    let Frame::Done { result, .. } =
        Frame::decode(&done.encode().unwrap()).unwrap()
    else {
        unreachable!("a Done frame decodes to one")
    };
    result
}

/// A program run on the VM and natively, unbounded and under budgets
/// that stop it partway: equal observations (their traces too) and
/// units each time. The native observation of the unbounded run, its
/// units and its exit code.
fn equal(name: &str, source: &str) -> (Observation, u64, i32) {
    let (unit, program) = unit(source);
    equal_prepared(name, source, &unit, &program)
}

fn equal_prepared(
    name: &str,
    source: &str,
    unit: &Unit,
    program: &Program,
) -> (Observation, u64, i32) {
    assert_eq!(
        unit.sources
            .iter()
            .find(|(name, _)| name == "main")
            .map(|(_, text)| text.as_str()),
        Some(source)
    );
    // The actual unit owns declaration/file texts; no geometry placeholder may
    // shadow a supplied source when locating a budget Fault in a written body.
    let sources = trace::Sources(
        unit.sources
            .iter()
            .chain(&unit.files)
            .map(|(name, text)| (name.as_str(), text.as_str()))
            .collect(),
    );
    let executable = common::executable(name, unit, program);
    let (mut vm, whole) = on_vm(program, None, &sources);
    vm.result = carried(vm.result);
    let (observed, units, code) = native(&executable, program, None, &sources);
    assert_eq!(
        traced(program, &observed, &sources),
        traced(program, &vm, &sources),
        "{name}"
    );
    assert_eq!(observed, vm, "{name}");
    assert_eq!(units, whole, "{name}");
    for budget in [whole / 3, whole / 2, whole.saturating_sub(1)] {
        let (mut vm, vm_units) = on_vm(program, Some(budget), &sources);
        vm.result = carried(vm.result);
        let (cut, units, _) =
            native(&executable, program, Some(budget), &sources);
        assert_eq!(cut, vm, "{name} under budget {budget}");
        assert_eq!(units, vm_units, "{name} under budget {budget}");
    }
    (observed, units, code)
}

#[test]
fn files_observes_as_on_the_vm_and_replays_its_trace() {
    let (observed, units, code) = equal("files", FILES);
    let (_, program) = unit(FILES);
    assert_eq!(
        traced(&program, &observed, &trace::Sources::of(FILES)),
        include_str!("../../../tests/fixtures/traces/01-files.txt")
    );
    assert!(units > 0);
    assert_eq!(code, 0);
}

fn resource_value_boundary_assert_roots(value: &Value) {
    use fipe_base::token::Span;
    let call = |arguments, environment, lines| Frame::Call {
        request: Request::Call {
            declaration: 0,
            arguments,
            environment,
        },
        lines,
    };
    let bad = [
        call(vec![value.clone()], vec![], vec![]),
        call(vec![], vec![(0, value.clone())], vec![]),
        call(vec![], vec![], vec![(0, value.clone())]),
        Frame::Done {
            result: Ok(value.clone()),
            lines: vec![],
            charged: 0,
        },
        Frame::Done {
            result: Ok(Value::Unit),
            lines: vec![(0, value.clone())],
            charged: 0,
        },
        Frame::Done {
            result: Err(Fault {
                span: Span::default(),
                namespace: 0,
                reason: Reason::Budget,
            }),
            lines: vec![(0, value.clone())],
            charged: 0,
        },
    ];
    for frame in bad {
        assert_eq!(frame.encode(), Err(codec::Error::Opaque));
    }
    assert_eq!(
        codec::encode_reply(&Ok(value.clone())),
        Err(codec::Error::Opaque)
    );
}

#[test]
fn hidden_meaning_witnesses_link_and_run() {
    let (observed, units, code) =
        equal("witnesses", include_str!("fixtures/drift/witnesses.fipe"));
    assert!(observed.result.is_ok());
    assert!(units > 0);
    assert_eq!(code, 0);
}

type HostRun = (
    Result<Value, Fault>,
    Vec<(Request, Reply, Vec<(usize, Value)>)>,
    Vec<(usize, Value)>,
    u64,
    i32,
);

fn host_run_vm(
    program: &Program,
    budget: Option<u64>,
    mut reply: impl FnMut(&Request) -> Value,
) -> HostRun {
    host_run_vm_observed(program, budget, |_, request| reply(request))
}

fn host_run_vm_observed(
    program: &Program,
    budget: Option<u64>,
    mut reply: impl FnMut(&Machine, &Request) -> Value,
) -> HostRun {
    let mut machine = Machine::new(budget);
    let mut calls = Vec::new();
    let mut outcome = machine.run(program);
    let result = loop {
        match outcome {
            Outcome::Request(request) => {
                let answer = Reply::Value(Ok(reply(&machine, &request)));
                calls.push((request, answer.clone(), machine.lines().to_vec()));
                outcome = machine.reply(program, answer);
            }
            Outcome::Done(result) => break result,
        }
    };
    let code = i32::from(result.is_err());
    (
        result,
        calls,
        machine.lines().to_vec(),
        machine.charged(),
        code,
    )
}

fn host_run_native(
    executable: &Path,
    budget: Option<u64>,
    mut reply: impl FnMut(&Request) -> Value,
) -> HostRun {
    let mut command = Command::new("sh");
    command
        .args(["-c", "exec \"$0\" 3>&1 4<&0 1>&2 0</dev/null"])
        .arg(executable)
        .env_remove("FIPE_BUDGET")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(limit) = budget {
        command.env("FIPE_BUDGET", limit.to_string());
    }
    let mut child = PipeChild::new(command.spawn().unwrap());
    let mut frames = child.stdout.take().unwrap();
    let mut replies = child.stdin.take().unwrap();
    let mut calls = Vec::new();
    let (result, lines, charged) = loop {
        let mut length = [0; 8];
        frames.read_exact(&mut length).unwrap();
        let mut payload =
            vec![0; usize::try_from(u64::from_le_bytes(length)).unwrap()];
        frames.read_exact(&mut payload).unwrap();
        match Frame::decode(&payload).unwrap() {
            Frame::Call { request, lines } => {
                let value = reply(&request);
                let encoded = match codec::encode_reply(&Ok(value.clone())) {
                    Ok(encoded) => encoded,
                    Err(error) => {
                        drop(replies);
                        drop(frames);
                        drop(child);
                        panic!("supplied reply refused before header: {error}");
                    }
                };
                calls.push((request, Reply::Value(Ok(value)), lines));
                if let Err(error) = pipe_payload(&mut replies, &encoded) {
                    drop(replies);
                    drop(frames);
                    drop(child);
                    panic!("supplied reply failed before completion: {error}");
                }
            }
            Frame::Done {
                result,
                lines,
                charged,
            } => break (result, lines, charged),
        }
    };
    drop(replies);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let code = output.status.code().expect("native exits normally");
    assert_eq!(
        code,
        i32::from(result.is_err()),
        "framed Host success/Fault exit status"
    );
    (result, calls, lines, charged, code)
}

fn supplied_host_reply(
    tables: &hir::Tables,
    request: &Request,
    saved: &mut (Option<Value>, Option<Value>),
    wrong: bool,
) -> Value {
    let prelude = value::Prelude::new(tables);
    let Request::Call {
        declaration,
        arguments,
        environment,
    } = request
    else {
        panic!("only supplied calls")
    };
    let label = tables.declarations[*declaration].label.as_str();
    if label == "keep" {
        assert!(environment.is_empty());
        saved.0 = Some(arguments[0].clone());
        return Value::Unit;
    }
    if label == "keep_wrong" {
        assert!(environment.is_empty());
        saved.1 = Some(arguments[0].clone());
        return Value::Unit;
    }
    if label == "after" {
        assert!(environment.is_empty(), "with environment closes");
        return Value::Unit;
    }
    assert_eq!(
        environment.len(),
        1,
        "supplied row keeps exactly the open with key"
    );
    assert_eq!(tables.keys[environment[0].0], "lang");
    assert_eq!(environment[0].1, Value::text("audit"));
    if wrong {
        return if matches!(label, "default" | "zero" | "add") {
            saved
                .1
                .as_ref()
                .expect("actual script-issued wrong generic record")
                .clone()
        } else {
            Value::Unit
        };
    }
    match label {
        "eq" => prelude.bool(true),
        "cmp" => prelude.ordering(std::cmp::Ordering::Less),
        "show" => Value::text("wrapped"),
        "len" => Value::Int(17),
        "add" => arguments[1].clone(),
        "zero" | "default" => saved
            .0
            .as_ref()
            .expect("script-issued generic record")
            .clone(),
        _ => panic!("unexpected supplied row {label}"),
    }
}

fn current_callable_assert_parity(
    name: &str,
    whole: &HostRun,
    on_vm: impl Fn(Option<u64>) -> HostRun,
    on_native: impl Fn(Option<u64>) -> HostRun,
) {
    assert!(whole.3 > 0);
    assert_eq!(&on_native(None), whole, "{name}: complete result/located Fault, callbacks/replies/lines, work and exit");
    for allowance in [whole.3 / 3, whole.3 / 2, whole.3.saturating_sub(1)] {
        let expected = on_vm(Some(allowance));
        assert!(matches!(&expected.0, Err(fault) if fault.reason == Reason::Budget),
            "{name}: measured cut {allowance} is actual Budget, not semantic refusal");
        assert_eq!(on_native(Some(allowance)), expected,
            "{name}: exact whole/cut-work and callback-prefix contract at {allowance}");
    }
}

fn row_native_call<'a>(
    program: &Program,
    request: &'a Request,
) -> (String, &'a [Value]) {
    let Request::Call {
        declaration,
        arguments,
        environment,
    } = request
    else {
        panic!(
            "only the supplied typed Host callbacks are allowed: {request:?}"
        )
    };
    assert!(environment.is_empty());
    let tables = program.tables.borrow();
    let declaration = &tables.declarations[*declaration];
    let namespace = &tables.namespaces[declaration.namespace];
    assert!(namespace == "host" || namespace == "methods");
    (format!("{namespace}.{}", declaration.label), arguments)
}

const RESOURCE_CONTRACT_MAIN: &str = "use api\nb = api.acquire ()\nalias = b\nmake: api.Buffer<()> -> (() -> api.Info) = x => (_ => api.info x)\nread = make alias\ni = read ()\n(i.label, i.length)";

struct ResourceContractOwner {
    domain: value::resource::ResourceDomain,
    witness: value::resource::ResourceType,
    key: std::rc::Rc<[u8]>,
    payload: Option<String>,
    live: bool,
    acquisitions: usize,
    accesses: usize,
}
impl ResourceContractOwner {
    fn acquire(witness: value::resource::ResourceType) -> (Self, Value) {
        let owner = Self {
            domain: value::resource::ResourceDomain::new(),
            witness,
            key: std::rc::Rc::from(&b"one-never-reused-entry"[..]),
            payload: Some(String::from("private buffer")),
            live: true,
            acquisitions: 1,
            accesses: 0,
        };
        let value = owner.domain.issue(&owner.witness, owner.key.clone());
        (owner, value)
    }
    fn info(
        &mut self,
        argument: &Value,
        program: &Program,
    ) -> Result<Value, String> {
        let Value::Resource(reference) = argument else {
            panic!("checked resource argument");
        };
        if reference.domain() != &self.domain {
            return Err(String::from("foreign buffer owner"));
        }
        if reference.resource_type() != &self.witness
            || reference.key() != self.key.as_ref()
        {
            return Err(String::from("wrong buffer entry"));
        }
        if !self.live {
            return Err(String::from("revoked buffer entry"));
        }
        let payload = self.payload.as_ref().expect("live owner payload");
        self.accesses += 1;
        let tables = program.tables.borrow();
        let found: Vec<_> = tables
            .meanings
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                tables.namespaces[m.namespace] == "api" && m.label == "Info"
            })
            .collect();
        let [(meaning, shape)] = found.as_slice() else {
            panic!("one checked api.Info meaning");
        };
        assert!(!shape.resource);
        assert_eq!(shape.constructors.len(), 1);
        let fields = &shape.constructors[0].fields;
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].label, "label");
        assert_eq!(fields[1].label, "length");
        for (field, label) in fields.iter().zip(["String", "Integer"]) {
            let hir::Type::Meaning { index, arguments } = &field.ty else {
                panic!("concrete checked Info field");
            };
            assert!(arguments.is_empty());
            assert_eq!(tables.meanings[*index].label, label);
            assert_eq!(
                tables.namespaces[tables.meanings[*index].namespace],
                "prelude"
            );
        }
        Ok(Value::Record(std::rc::Rc::new(value::Record {
            meaning: *meaning,
            constructor: 0,
            fields: vec![
                Value::text(payload),
                Value::Int(i64::try_from(payload.len()).unwrap()),
            ],
        })))
    }
    fn revoke(&mut self) {
        assert!(self.live);
        self.live = false;
        assert!(self.payload.take().is_some());
    }
}

fn resource_contract_line(
    session: &mut session::Session,
    source: &str,
) -> (session::Report, Program) {
    let Outcome::Done(report) = session.line(source) else {
        panic!("fixture has no file/provider requests");
    };
    assert!(
        report.diagnostics.is_empty(),
        "{source}: {:?}",
        report.diagnostics
    );
    assert!(report.accepted.is_some());
    let program = check::program(report.unit.as_ref().unwrap());
    (report, program)
}

fn resource_contract_request(
    outcome: Outcome<Result<Value, Fault>>,
    machine: &Machine,
    label: &str,
) -> Vec<Value> {
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    else {
        panic!("expected {label} request: {outcome:?}");
    };
    let tables = machine.program().unwrap().tables.borrow();
    let declared = &tables.declarations[declaration];
    assert_eq!(tables.namespaces[declared.namespace], "api");
    assert_eq!(declared.label, label);
    arguments
}

fn resource_contract_same_alias(left: &Value, right: &Value) {
    let (Value::Resource(left), Value::Resource(right)) = (left, right) else {
        panic!("actual resource aliases");
    };
    assert!(std::rc::Rc::ptr_eq(left, right));
    assert_eq!(left.domain(), right.domain());
    assert_eq!(left.resource_type(), right.resource_type());
    assert_eq!(left.key(), right.key());
}

#[test]
fn resource_fipi_decision_integration_smoke() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/resource-contract.fipi");
    let source = std::fs::read_to_string(path).unwrap();
    assert_eq!(
        source.as_bytes(),
        include_bytes!("fixtures/resource-contract.fipi")
    );
    let mut declarations = decl::Declarations::new();
    declarations.module("api", &source).unwrap();
    let namespace = declarations.get_module("api").unwrap();
    for (name, marked) in [("Buffer", true), ("Other", true), ("Packet", false)]
    {
        let declared =
            namespace.types.iter().find(|ty| ty.name == name).unwrap();
        assert!(
            matches!(declared.kind, decl::Kind::Type { resource, .. } if resource == marked)
        );
    }
    let mut session = session::Session::new(declarations.clone());
    let (report, program) =
        resource_contract_line(&mut session, RESOURCE_CONTRACT_MAIN);
    assert_eq!(report.offset, 0);
    let mut machine = Machine::new(Some(100_000));
    let outcome = machine.run(&program);
    assert_eq!(
        resource_contract_request(outcome, &machine, "acquire"),
        [Value::Unit]
    );
    let info_site =
        resource_contract_site(&report, machine.program().unwrap(), "info");
    let witness = machine.pending_resource_type().unwrap();
    let (mut owner, original) = ResourceContractOwner::acquire(witness.clone());
    assert_eq!(owner.witness, witness);
    let outcome = machine.reply(&program, Reply::Value(Ok(original.clone())));
    let arguments = resource_contract_request(outcome, &machine, "info");
    let [argument] = arguments.as_slice() else {
        panic!("info receiver");
    };
    resource_contract_same_alias(argument, &original);
    let reply = owner.info(argument, machine.program().unwrap());
    let encoded = codec::encode_reply(&reply).unwrap();
    assert_eq!(codec::decode_reply(&encoded).unwrap(), reply);
    let outcome = machine.reply(&program, Reply::Value(reply));
    assert_eq!(
        outcome,
        Outcome::Done(Ok(Value::Tuple(std::rc::Rc::new(vec![
            Value::text("private buffer"),
            Value::Int(14),
        ]))))
    );
    assert_eq!((owner.acquisitions, owner.accesses), (1, 1));
    let saved = resource_contract_bindings(&report, &machine, &original);
    resource_contract_persistence(
        &declarations,
        &source,
        &program,
        &original,
        &saved,
    );
    resource_contract_wrong_replies(
        &mut session,
        &mut machine,
        &owner,
        &original,
    );
    resource_contract_foreign(
        &mut session,
        &mut machine,
        &mut owner,
        &original,
    );
    resource_contract_revoked(
        &mut session,
        &mut machine,
        &mut owner,
        &original,
        info_site,
    );
}

use resource_contract::{
    resource_contract_bindings, resource_contract_foreign,
    resource_contract_persistence, resource_contract_revoked,
    resource_contract_site, resource_contract_wrong_replies,
};

#[path = "equivalence/allocations.rs"]
mod allocations;
#[path = "equivalence/bodyless.rs"]
mod bodyless;
#[path = "equivalence/bound_arguments.rs"]
mod bound_arguments;
#[path = "equivalence/callables.rs"]
mod callables;
#[path = "equivalence/defaults.rs"]
mod defaults;
#[path = "equivalence/evaluation.rs"]
mod evaluation;
#[path = "equivalence/fixtures.rs"]
mod fixtures;
#[path = "equivalence/frames.rs"]
mod frames;
#[path = "equivalence/packed.rs"]
mod packed;
#[path = "equivalence/predicates.rs"]
mod predicates;
#[path = "equivalence/receivers.rs"]
mod receivers;
#[path = "equivalence/reply_errors.rs"]
mod reply_errors;
#[path = "equivalence/resource_contract.rs"]
mod resource_contract;
#[path = "equivalence/resources.rs"]
mod resources;
#[path = "equivalence/size.rs"]
mod size;
#[path = "equivalence/sorted.rs"]
mod sorted;
#[path = "equivalence/supplied.rs"]
mod supplied;
