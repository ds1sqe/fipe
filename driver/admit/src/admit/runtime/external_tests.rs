//! The external-engine seam, driven by a Core test engine: a plain
//! `vm::Machine` runs `external_program()` and routes each Host request
//! into `dispatch_external`. Results, refusals and the handler's view of
//! each call equal `run_with_input_from` on the same profile.
use super::{test_host::declarations, CheckedMachine, ExternalCall, RunError};
use crate::infer::catalog::CheckedDeclarations;
use crate::{
    admit::{
        profile::{Entry, Invocation, Profile, Transport},
        AcquireError, Executable, Limits, ProducerLimits, ProfileLimits,
        RunLimits,
    },
    embed::{Outcome, Reply, Request},
    hir::Tables,
    mir::{Program, Terminator},
    token::Span,
    value::{Prelude, Record, Value},
    vm::{Fault, Frame, Machine},
};
use alloc::{rc::Rc, string::String, vec, vec::Vec};
use core::cell::Cell;

/// A deterministic clock with the two time grants the std host checks.
#[derive(Default)]
struct Clock {
    wall: bool,
    timer: bool,
    /// Every invocation's selector, site, namespace and arguments.
    seen: Vec<(usize, Span, usize, Vec<Value>)>,
}

type Owner = CheckedMachine<'static, Clock, Reply>;

fn denied(tables: &Tables) -> Value {
    let meaning = tables
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Error")
        .unwrap();
    let constructor = tables.meanings[meaning]
        .constructors
        .iter()
        .position(|constructor| constructor.label == "Denied")
        .unwrap();
    Prelude::new(tables).err(Value::Record(Rc::new(Record {
        meaning,
        constructor,
        fields: Vec::new(),
    })))
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the uniform handler shape `Entry::new` takes"
)]
fn wall_now(clock: &mut Clock, call: Invocation<'_>) -> Reply {
    let tables = call.tables();
    Reply::Value(Ok(if clock.wall {
        Prelude::new(tables).ok(Value::Int(1_700_000_000))
    } else {
        denied(tables)
    }))
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the uniform handler shape `Entry::new` takes"
)]
fn sleep(clock: &mut Clock, call: Invocation<'_>) -> Reply {
    let tables = call.tables();
    Reply::Value(match call.arguments() {
        // The grant is checked before a zero sleep is answered.
        [_] if !clock.timer => Ok(denied(tables)),
        [Value::Int(0)] => Ok(Prelude::new(tables).ok(Value::Unit)),
        _ => Err(String::from("only zero sleeps")),
    })
}

fn profile(registered: &[&str]) -> Rc<Profile<'static, Clock, Reply>> {
    let checked_declarations = CheckedDeclarations::check(
        &declarations(crate::library::time::DECLARATIONS),
        &[],
        Limits::default(),
    )
    .unwrap();
    let entries = registered
        .iter()
        .map(|name| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|source| source.member.name == *name)
                .unwrap();
            let handler: fn(&mut Clock, Invocation<'_>) -> Reply = match *name {
                "wall_now" => wall_now,
                "sleep" => sleep,
                other => panic!("no handler implements {other}"),
            };
            Entry::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Value,
                move |clock: &mut Clock, call| {
                    clock.seen.push((
                        call.selector(),
                        call.site(),
                        call.namespace(),
                        call.arguments().to_vec(),
                    ));
                    handler(clock, call)
                },
            )
        })
        .collect();
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    )
}

fn code(source: &str) -> Executable {
    let report = Executable::check_script(
        source,
        "",
        Vec::new(),
        &declarations(crate::library::time::DECLARATIONS),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.into_executable().unwrap()
}

/// What a run shows: its result as the language prints it (or its Fault),
/// the pricing, how often input was read, and every handler invocation.
type Seen = (String, bool, usize, Vec<(usize, Span, usize, Vec<Value>)>);

fn shown(result: &Result<Value, Fault>, tables: &Tables) -> String {
    match result {
        Ok(value) => crate::value::structural::show(value, tables),
        Err(fault) => alloc::format!("{fault:?}"),
    }
}

fn checked(code: &Executable, mut clock: Clock, input: Option<&Value>) -> Seen {
    let limits = RunLimits::default();
    let mut owner: Owner =
        CheckedMachine::new(profile(&["wall_now", "sleep"]), None);
    let reads = Cell::new(0);
    let mut outcome = owner
        .run_with_input_from(code, limits, |_| {
            reads.set(reads.get() + 1);
            input.cloned().ok_or(())
        })
        .unwrap();
    let ordinary = owner.machine.ordinary_resources;
    loop {
        match outcome {
            Outcome::Request(_) => {
                let (call, reply) =
                    owner.dispatch(&mut clock, limits).unwrap().into_parts();
                outcome = owner.reply(&call, reply, limits).unwrap();
            }
            Outcome::Done(result) => {
                let shown = shown(&result, owner.view().unwrap().tables());
                return (shown, ordinary, reads.get(), clock.seen);
            }
        }
    }
}

/// The waiting call's terminator node and result type, as a native engine
/// knows them from its own code.
fn pending(machine: &Machine, program: &Program) -> (usize, crate::hir::Type) {
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        panic!("a Host call waits in a body frame");
    };
    let body = &program.bodies[frame.body];
    let block = &body.blocks[frame.block];
    let Terminator::Call { dest, .. } = &block.terminator else {
        panic!("the frame waits at a call");
    };
    (*block.nodes.last().unwrap(), body.locals[*dest].ty.clone())
}

fn external(
    code: &Executable,
    mut clock: Clock,
    input: Option<&Value>,
) -> Seen {
    let limits = RunLimits::default();
    let mut owner: Owner =
        CheckedMachine::new(profile(&["wall_now", "sleep"]), None);
    let reads = Cell::new(0);
    let applied = owner
        .begin_external(code, limits, |_| {
            reads.set(reads.get() + 1);
            input.cloned().ok_or(())
        })
        .unwrap();
    let program = owner.external_program().unwrap();
    let mut machine = Machine::new(None);
    machine.ordinary_resources = owner.ordinary_resources();
    let mut outcome = match applied {
        Some(input) => machine.run_with_input(program, input).unwrap(),
        None => machine.run(program),
    };
    loop {
        match outcome {
            Outcome::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                let (node, result) = pending(&machine, program);
                let reply = owner
                    .dispatch_external(
                        &mut clock,
                        ExternalCall::new(
                            declaration,
                            node,
                            &arguments,
                            &environment,
                            &[],
                            &result,
                            &[],
                        ),
                        limits,
                    )
                    .unwrap();
                outcome = machine.reply(program, reply);
            }
            Outcome::Request(other) => panic!("unexpected {other:?}"),
            Outcome::Done(result) => {
                let shown = shown(&result, &program.tables.borrow());
                return (
                    shown,
                    owner.ordinary_resources(),
                    reads.get(),
                    clock.seen,
                );
            }
        }
    }
}

const WALL: &str = "use time_effects\ntime_effects.wall_now ()";
const SLEEP: &str =
    "use time_effects\ntime_effects.sleep (time_types.Duration 0)";
/// The last line takes an Integer, applied to the input.
const INPUT: &str = "use time_effects\nf: Integer -> Result<(), time_types.Error> = n => time_effects.sleep (time_types.Duration n)\nf";

#[test]
fn external_runs_equal_the_checked_run() {
    for (source, wall, timer, input, shows) in [
        (WALL, true, false, None, "Ok 1700000000"),
        (WALL, false, false, None, "Err Denied"),
        (SLEEP, false, true, None, "Ok ()"),
        (SLEEP, false, false, None, "Err Denied"),
        (INPUT, false, true, Some(Value::Int(0)), "Ok ()"),
        (INPUT, false, false, Some(Value::Int(0)), "Err Denied"),
    ] {
        let code = code(source);
        let clock = || Clock {
            wall,
            timer,
            ..Clock::default()
        };
        let reference = checked(&code, clock(), input.as_ref());
        let run = external(&code, clock(), input.as_ref());
        assert_eq!(run, reference, "{source}");
        assert_eq!(run.0, shows, "{source}");
        assert_eq!(run.2, usize::from(input.is_some()), "{source}: one read");
        assert_eq!(run.3.len(), 1, "{source}: one call");
    }
}

#[test]
fn forged_calls_are_refused_before_any_handler() {
    let limits = RunLimits::default();
    let wall = code(WALL);
    let mut clock = Clock {
        wall: true,
        ..Clock::default()
    };
    let unit = crate::hir::Type::Unit;
    let call = |declaration, node| {
        ExternalCall::new(declaration, node, &[], &[], &[], &unit, &[])
    };
    // No external run: a fresh machine, then one begun on the VM.
    let mut owner: Owner =
        CheckedMachine::new(profile(&["wall_now", "sleep"]), None);
    assert_eq!(owner.external_program().map(|_| ()), None);
    assert_eq!(
        owner
            .dispatch_external(&mut clock, call(0, 0), limits)
            .err(),
        Some(RunError::InvalidCall)
    );
    owner.begin(&wall, limits).unwrap();
    assert!(owner.external_program().is_none());
    owner.begin_external(&wall, limits, |_| Err(())).unwrap();
    let program = owner.external_program().unwrap();
    let main = &program.bodies[program.main];
    let (node, declaration, result) = main
        .blocks
        .iter()
        .find_map(|block| match &block.terminator {
            Terminator::Call {
                callee: crate::mir::Callee::Host(declaration),
                dest,
                ..
            } => Some((
                *block.nodes.last().unwrap(),
                *declaration,
                main.locals[*dest].ty.clone(),
            )),
            _ => None,
        })
        .unwrap();
    // Another declaration of the tables (a Prelude native) at the real node.
    let other = (0..program.tables.borrow().declarations.len())
        .find(|other| *other != declaration)
        .unwrap();
    let forged = (0..program.tables.borrow().nodes.len())
        .find(|forged| *forged != node)
        .unwrap();
    for (declaration, node) in [
        (other, node),
        (usize::MAX, node),
        (declaration, forged),
        (declaration, usize::MAX),
    ] {
        assert_eq!(
            owner
                .dispatch_external(&mut clock, call(declaration, node), limits)
                .err(),
            Some(RunError::InvalidCall),
            "({declaration}, {node})"
        );
    }
    // The real pair with a result type other than the site's.
    let tuple = crate::hir::Type::Tuple(vec![result.clone(), result.clone()]);
    let real = |result| {
        ExternalCall::new(declaration, node, &[], &[], &[], result, &[])
    };
    for forged in [&unit, &tuple] {
        assert_eq!(
            owner
                .dispatch_external(&mut clock, real(forged), limits)
                .err(),
            Some(RunError::InvalidCall),
            "{forged:?}"
        );
    }
    assert!(clock.seen.is_empty(), "no handler ran");
    let reply = owner
        .dispatch_external(&mut clock, real(&result), limits)
        .unwrap();
    assert!(matches!(reply, Reply::Value(Ok(_))));
    assert_eq!(clock.seen.len(), 1);
    // A VM run replaces the external one.
    owner.begin(&wall, limits).unwrap();
    assert_eq!(
        owner
            .dispatch_external(&mut clock, real(&result), limits)
            .err(),
        Some(RunError::InvalidCall)
    );
    assert_eq!(clock.seen.len(), 1);
}

#[test]
fn the_gate_refuses_before_read_and_install() {
    let limits = RunLimits::default();
    let mut owner: Owner = CheckedMachine::new(profile(&["sleep"]), None);
    let reads = Cell::new(0);
    let refused = owner.begin_external(&code(INPUT), limits, |_| {
        reads.set(reads.get() + 1);
        Ok::<_, ()>(Value::Int(0))
    });
    assert_eq!(refused, Ok(Some(Value::Int(0))), "sleep is registered");
    let refused = owner.begin_external(&code(WALL), limits, |_| {
        reads.set(reads.get() + 1);
        Ok::<_, ()>(Value::Int(0))
    });
    assert!(
        matches!(
            refused,
            Err(AcquireError::Refused(RunError::MissingMember { .. }))
        ),
        "{refused:?}"
    );
    let wall_input = code(
        "use time_effects\nf: Integer -> Result<time_types.Timestamp, time_types.Error> = n => time_effects.wall_now ()\nf",
    );
    let refused = owner.begin_external(&wall_input, limits, |_| {
        reads.set(reads.get() + 1);
        Ok::<_, ()>(Value::Int(0))
    });
    assert!(
        matches!(
            refused,
            Err(AcquireError::Refused(RunError::MissingMember { .. }))
        ),
        "{refused:?}"
    );
    assert_eq!(reads.get(), 1, "no read before the gate accepts");
    // The earlier external run stays installed.
    assert!(owner.external_program().is_some());
}

#[test]
fn the_admitted_program_is_the_one_for_native_emits() {
    for source in [
        "1 + 2",
        WALL,
        "f: Integer -> Integer = n => n + 1\nf 2",
        "g: Integer -> Integer = n => n * 2\nh: Integer -> Integer = n => g (n + 1)\nh 3",
    ] {
        let code = code(source);
        let emitted = code
            .for_native(&["time_effects.wall_now"], |program| {
                alloc::format!(
                    "{:?}{:?}{:?}",
                    program.bodies,
                    program.receiver_adapters,
                    program.receiver_contexts
                )
            })
            .unwrap();
        let mut owner: Owner =
            CheckedMachine::new(profile(&["wall_now"]), None);
        owner
            .begin_external(&code, RunLimits::default(), |_| Err(()))
            .unwrap();
        let program = owner.external_program().unwrap();
        let admitted = alloc::format!(
            "{:?}{:?}{:?}",
            program.bodies,
            program.receiver_adapters,
            program.receiver_contexts
        );
        assert_eq!(emitted, admitted, "{source}");
    }
    // A carried program is emitted whatever the members, which
    // `Standalone` refuses: its engine runs it against the admitted run
    // that issues its resources. `wall_now ()` is ordinary.
    let carried =
        "use time_effects\nf: time_types.Instant -> Integer = _ => 1\n\
        time_effects.wall_now ()";
    let standalone = crate::check::Standalone::check(
        &crate::parse::parse(crate::lex::lex(carried)).unwrap(),
        &declarations(crate::library::time::DECLARATIONS),
        &[],
        crate::check::Options::default(),
        None,
    )
    .unwrap();
    let members = &["time_effects.wall_now"];
    for members in [&[][..], members] {
        assert!(standalone.for_native(members, |_| ()).is_err());
        assert_eq!(code(carried).for_native(members, |_| ()), Ok(()));
    }
    let unused = "f: time_types.Instant -> Integer = _ => 1\n1";
    assert_eq!(code(unused).for_native(&[], |_| ()), Ok(()));
    assert_eq!(code(WALL).for_native(&[], |_| ()), Ok(()));
}

#[test]
fn for_native_keeps_the_checked_route_when_an_engine_writes_the_tables() {
    use super::test_host::{self, GEN, IO};
    // An open host result under a resource header: the route is Unknown.
    let modules = &[("io", IO), ("gen", GEN)];
    let unknown = Executable::check_script(
        "use gen\nx: Integer = gen.echo 3\nx",
        "",
        Vec::new(),
        &test_host::declarations(modules),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap();
    let refusal = unknown.for_native(&[], |_| ()).unwrap_err();
    let mut owner =
        CheckedMachine::new(test_host::profile(modules, &["echo"], None), None);
    owner
        .begin_external(&unknown, RunLimits::default(), |_| Err(()))
        .unwrap();
    // An engine keeps the shared tables past the borrow and clears the
    // resource flag checking set.
    let escaped = Rc::clone(&owner.external_program().unwrap().tables);
    escaped.borrow_mut().has_resources = false;
    assert_eq!(unknown.for_native(&[], |_| ()), Err(refusal));
    escaped.borrow_mut().has_resources = true;
}

type Relay = CheckedMachine<'static, super::test_host::Host, Reply>;

/// An external run of a program whose `gen.echo` is called from main and,
/// generic, from `relay`'s body, which defers its transports.
fn relay() -> Relay {
    use super::test_host::{self, GEN};
    let modules = &[("gen", GEN)];
    let code = Executable::check_script(
        "use gen\nrelay: a -> a = v => gen.echo v\n(relay, gen.echo 3)",
        "",
        Vec::new(),
        &test_host::declarations(modules),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap();
    let mut owner =
        CheckedMachine::new(test_host::profile(modules, &["echo"], None), None);
    owner
        .begin_external(&code, RunLimits::default(), |_| Err(()))
        .unwrap();
    assert_eq!(
        owner.installed.as_ref().unwrap().deferred.len(),
        2,
        "the retained relay defers its argument and result"
    );
    owner
}

/// The first direct Host call of `body`: its node, declaration and result
/// type in the body.
fn host_site(
    body: &crate::mir::Body,
) -> Option<(usize, usize, crate::hir::Type)> {
    body.blocks
        .iter()
        .find_map(|block| match &block.terminator {
            Terminator::Call {
                callee: crate::mir::Callee::Host(declaration),
                dest,
                ..
            } => Some((
                *block.nodes.last().unwrap(),
                *declaration,
                body.locals[*dest].ty.clone(),
            )),
            _ => None,
        })
}

#[test]
fn deferred_scalar_transports_are_checked_against_the_external_call() {
    let limits = RunLimits::default();
    let owner = relay();
    let program = owner.external_program().unwrap();
    let (node, declaration, result) =
        host_site(&program.bodies[program.main]).unwrap();
    let mut host = super::test_host::Host::default();
    let tuple = crate::hir::Type::Tuple(vec![result.clone(), result.clone()]);
    let sequence = [Value::Seq(Rc::new(vec![Value::Int(1)]))];
    let three = [Value::Int(3)];
    let call = |arguments, result| {
        ExternalCall::new(declaration, node, arguments, &[], &[], result, &[])
    };
    assert!(matches!(
        owner.dispatch_external(&mut host, call(&sequence, &result), limits),
        Err(RunError::UnsupportedTransport { .. })
    ));
    // A tuple result at main's site is not the site's: refused before the
    // transport check.
    assert_eq!(
        owner
            .dispatch_external(&mut host, call(&three, &tuple), limits)
            .err(),
        Some(RunError::InvalidCall)
    );
    assert!(host.seen.is_empty(), "no handler ran");
    let reply =
        owner.dispatch_external(&mut host, call(&three, &result), limits);
    assert_eq!(reply, Ok(Reply::Value(Ok(Value::Int(3)))));
    assert_eq!(host.seen.len(), 1);
}

#[test]
fn a_generic_site_takes_its_frame_witnesses() {
    use crate::hir::Type;
    let limits = RunLimits::default();
    let owner = relay();
    let program = owner.external_program().unwrap();
    let (body, (node, declaration, ty)) = program
        .bodies
        .iter()
        .enumerate()
        .filter(|(body, _)| *body != program.main)
        .find_map(|(_, body)| Some((body, host_site(body)?)))
        .unwrap();
    let Type::Parameter(parameter) = ty else {
        panic!("relay's echo returns its parameter");
    };
    assert_eq!(body.hidden, [parameter], "one witness, the parameter's");
    let integer = host_site(&program.bodies[program.main]).unwrap().2;
    let tuple = Type::Tuple(vec![integer.clone(), integer.clone()]);
    let three = [Value::Int(3)];
    let call = |result, meanings| {
        ExternalCall::new(declaration, node, &three, &[], &[], result, meanings)
    };
    let mut host = super::test_host::Host::default();
    assert_eq!(
        owner
            .dispatch_external(&mut host, call(&tuple, &[]), limits)
            .err(),
        Some(RunError::InvalidCall),
        "without the frame's witness the site's type is the parameter"
    );
    // A tuple witness makes a tuple the site's own result, and its
    // deferred transport is refused.
    let witness = core::slice::from_ref(&tuple);
    assert!(matches!(
        owner.dispatch_external(&mut host, call(&tuple, witness), limits),
        Err(RunError::UnsupportedTransport { .. })
    ));
    assert!(host.seen.is_empty(), "no handler ran");
    let witness = core::slice::from_ref(&integer);
    assert_eq!(
        owner.dispatch_external(&mut host, call(&integer, witness), limits),
        Ok(Reply::Value(Ok(Value::Int(3))))
    );
    assert_eq!(host.seen.len(), 1);
}

#[test]
fn witnesses_are_projected_from_the_external_result() {
    use super::test_host::{self, IO, RES};
    let limits = RunLimits::default();
    for (modules, member, source, resource) in [
        (&[("io", IO)], "open", "use io\nio.open ()", "File"),
        (&[("res", RES)], "pair", "use res\nres.pair ()", "Handle"),
    ] {
        let code = Executable::check_script(
            source,
            "",
            Vec::new(),
            &test_host::declarations(modules),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap()
        .into_executable()
        .unwrap();
        let mut owner = CheckedMachine::new(
            test_host::profile(modules, &[member], None),
            None,
        );
        owner.begin_external(&code, limits, |_| Err(())).unwrap();
        assert!(!owner.ordinary_resources(), "{source}: the full price");
        let program = owner.external_program().unwrap();
        let main = &program.bodies[program.main];
        let (node, declaration, result) = main
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                Terminator::Call {
                    callee: crate::mir::Callee::Host(declaration),
                    dest,
                    ..
                } => Some((
                    *block.nodes.last().unwrap(),
                    *declaration,
                    main.locals[*dest].ty.clone(),
                )),
                _ => None,
            })
            .unwrap();
        let mut host = test_host::Host::default();
        let reply = owner
            .dispatch_external(
                &mut host,
                ExternalCall::new(
                    declaration,
                    node,
                    &[],
                    &[],
                    &[],
                    &result,
                    &[],
                ),
                limits,
            )
            .unwrap();
        assert!(matches!(reply, Reply::Value(Ok(_))), "{source}: {reply:?}");
        let Value::Resource(issued) = &host.issued[0] else {
            panic!("{source}: a genuine resource")
        };
        let registered = crate::value::resource::ResourceType::registered(
            &program.tables.borrow(),
            modules[0].0,
            resource,
        )
        .unwrap();
        assert_eq!(issued.resource_type(), &registered, "{source}");
    }
}
