//! Caller-phase entries: delayed input (C8 `run_with_input_from`), the
//! pure input descriptor, `abandon`, and read-only run observation.
use super::{
    test_host::{
        checked_run::{dispatch, finish, state},
        line, offers, session, Host, IO, NET,
    },
    CallId, CheckedMachine, RunError,
};
use crate::{
    admit::{
        producer::CheckedSession, AcquireError, InputDescriptor, RunLimits,
    },
    embed::{Outcome, Reply},
    value::Value,
    vm::Stop,
};
use alloc::vec::Vec;
use core::cell::Cell;

const ALL: &[(&str, &str)] = &[("io", IO), ("net", NET)];
/// The last line takes a `String`; its body reads once.
const TEXT: &str = "use io\nf: String -> Integer = s => (io.read ()) + 1\nf";
/// The last line takes a `String`; its body calls `net.tcp`.
const TCP: &str = "use net\nf: String -> Integer = s => net.tcp 1\nf";

type Owner = CheckedMachine<'static, Host, Reply>;

fn owner(registered: &[&str]) -> Owner {
    CheckedMachine::new(offers(ALL, registered, None), Some(1_000_000))
}
/// A paused run of `use io\nio.read ()` whose call is dispatched.
fn paused(source: &mut CheckedSession, host: &mut Host) -> (Owner, CallId) {
    let (reads, _) = line(source, "use io\nio.read ()");
    let mut owner = owner(&["read"]);
    let outcome = owner.run(&reads, RunLimits::default()).unwrap();
    assert!(matches!(outcome, Outcome::Request(_)));
    let (call, _) = dispatch(&mut owner, host);
    (owner, call)
}

#[test]
fn arity_zero_runs_normally_and_never_reads() {
    let mut source = session(ALL);
    let (code, _) = line(&mut source, "use io\n(io.read ()) + 1");
    let calls = Cell::new(0);
    let read = |_| -> Result<Value, ()> {
        calls.set(calls.get() + 1);
        Ok(Value::Unit)
    };
    let mut owner = owner(&["read"]);
    let outcome = owner
        .run_with_input_from(&code, RunLimits::default(), read)
        .unwrap();
    let mut host = Host::default();
    let done = finish(&mut owner, &mut host, outcome);
    assert_eq!(done, Outcome::Done(Ok(Value::Int(2))));
    let mut stepped = self::owner(&["read"]);
    stepped
        .begin_with_input_from(&code, RunLimits::default(), read)
        .unwrap();
    assert!(matches!(
        stepped.next_stop(RunLimits::default()),
        Ok(Stop::Before(_) | Stop::After(..) | Stop::Request(_))
    ));
    assert_eq!(calls.get(), 0, "no input spot, no read");
    assert_eq!(code.input_descriptor(RunLimits::default()), Ok(None));
}

#[test]
fn reader_runs_once_after_the_gate_and_its_value_is_applied() {
    let mut source = session(ALL);
    let (code, _) = line(&mut source, TEXT);
    let mut seen = Vec::new();
    let mut owner = owner(&["read"]);
    let outcome = owner
        .run_with_input_from(&code, RunLimits::default(), |descriptor| {
            seen.push(descriptor);
            Ok::<_, ()>(Value::text("stdin"))
        })
        .unwrap();
    assert_eq!(seen, [InputDescriptor::Text]);
    let mut host = Host::default();
    assert_eq!(
        finish(&mut owner, &mut host, outcome),
        Outcome::Done(Ok(Value::Int(2)))
    );
    assert_eq!(host.reads, 1);
    // The stepped form and the pure descriptor agree.
    let mut stepped = self::owner(&["read"]);
    let mut kinds = Vec::new();
    stepped
        .begin_with_input_from(&code, RunLimits::default(), |descriptor| {
            kinds.push(descriptor);
            Ok::<_, ()>(Value::text("stdin"))
        })
        .unwrap();
    assert_eq!(kinds, [InputDescriptor::Text]);
    assert_eq!(
        code.input_descriptor(RunLimits::default()),
        Ok(Some(InputDescriptor::Text))
    );
    for (text, expected) in [
        (
            "bytes: Vec<U8> -> Integer = b => 1\nbytes",
            InputDescriptor::Bytes,
        ),
        (
            "number: Integer -> Integer = n => n\nnumber",
            InputDescriptor::Other,
        ),
    ] {
        let (code, _) = line(&mut source, text);
        assert_eq!(
            code.input_descriptor(RunLimits::default()),
            Ok(Some(expected)),
            "{text}"
        );
    }
    let (two, _) = line(
        &mut source,
        "pair: Integer -> Integer -> Integer = x => (y => x + y)\npair",
    );
    assert_eq!(
        two.input_descriptor(RunLimits::default()),
        Err(RunError::InputArity { spots: 2 })
    );
}

/// The later line fixes the type of `f`, whose input was open.
#[test]
fn the_descriptor_is_the_one_a_run_before_later_lines_gets() {
    let mut source = session(ALL);
    let mut owner = self::owner(&[]);
    let (open, _) = line(&mut source, "[f] = [(x => x)]\nf");
    let (later, _) = line(&mut source, "f \"a\"");
    let limits = RunLimits::default();
    let read = |owner: &mut Owner| {
        let mut kinds = Vec::new();
        let _ = owner
            .run_with_input_from(&open, limits, |descriptor| {
                kinds.push(descriptor);
                Ok::<_, ()>(Value::text("in"))
            })
            .unwrap();
        kinds
    };
    let described = open.input_descriptor(limits).unwrap().unwrap();
    assert_eq!(described, InputDescriptor::Other);
    assert_eq!(read(&mut owner), [described]);
    let _ = owner.run(&later, limits).unwrap();
    assert_eq!(read(&mut owner), [InputDescriptor::Text]);
}

/// The later line fixes the type of `f`. The session then takes back `1 + 1`
/// without the machine, and `()` waits: no catalog has only what ran, so the
/// first line is refused and takes no input of another type.
#[test]
fn an_input_of_a_fixed_type_is_not_taken_as_open() {
    let mut source = session(ALL);
    let mut owner = self::owner(&[]);
    let limits = RunLimits::default();
    let mut run = |owner: &mut Owner, text: &str| {
        let (code, accepted) = line(&mut source, text);
        let _ = owner.run(&code, limits).unwrap();
        (code, accepted)
    };
    let (open, _) = run(&mut owner, "[f] = [(x => x)]\nf");
    run(&mut owner, "f \"a\"");
    let (_, sum) = run(&mut owner, "1 + 1");
    source.withdraw(&sum).unwrap().unwrap();
    let (waits, _) = line(&mut source, "()");
    let with = |owner: &mut Owner| {
        owner.run_with_input(&open, Value::Int(5), limits).err()
    };
    assert!(matches!(
        with(&mut owner),
        Some(RunError::StaleContext { .. })
    ));
    let _ = owner.run(&waits, limits).unwrap();
    assert!(matches!(
        with(&mut owner),
        Some(RunError::ValueProof { .. })
    ));
}

#[test]
fn gate_refusals_precede_the_read_and_preserve_an_owed_call() {
    let mut source = session(ALL);
    let mut host = Host::default();
    let (mut owner, call) = paused(&mut source, &mut host);
    let (tcp, _) = line(&mut source, TCP);
    let (two, _) = line(
        &mut source,
        "pair: String -> String -> Integer = x => (y => 1)\npair",
    );
    let before = state(&owner);
    let reads = host.reads;
    let calls = Cell::new(0);
    let read = |_| -> Result<Value, ()> {
        calls.set(calls.get() + 1);
        Ok(Value::text("unread"))
    };
    // The body the input is applied to calls an unregistered member: the
    // gate proves it over an empty text before anything is read.
    let refused = owner.run_with_input_from(&tcp, RunLimits::default(), read);
    assert!(
        matches!(
            refused,
            Err(AcquireError::Refused(RunError::MissingMember { .. }))
        ),
        "{refused:?}"
    );
    assert_eq!(
        owner.begin_with_input_from(&two, RunLimits::default(), read),
        Err(AcquireError::Refused(RunError::InputArity { spots: 2 }))
    );
    assert_eq!(calls.get(), 0, "no read before the gate accepts");
    assert_eq!(state(&owner), before);
    assert_eq!(host.reads, reads);
    // The owed call is still current and replies normally.
    let outcome = owner
        .reply(&call, Reply::Value(Ok(Value::Int(9))), RunLimits::default())
        .unwrap();
    assert_eq!(outcome, Outcome::Done(Ok(Value::Int(9))));
}

#[test]
fn reader_error_leaves_machine_init_and_host_intact() {
    let mut source = session(ALL);
    let mut host = Host::default();
    let (mut owner, call) = paused(&mut source, &mut host);
    let (code, _) = line(&mut source, TEXT);
    let before = state(&owner);
    let reads = host.reads;
    let mut attempts = 0;
    let refused =
        owner.run_with_input_from(&code, RunLimits::default(), |_| {
            attempts += 1;
            Err::<Value, _>("stdin closed")
        });
    assert_eq!(refused, Err(AcquireError::Reader("stdin closed")));
    assert_eq!(attempts, 1);
    assert_eq!(state(&owner), before, "VM, inits and owed call unchanged");
    assert_eq!(host.reads, reads, "no handler ran");
    // A wrong value is refused by the final gate, still before any effect.
    let wrong = owner.run_with_input_from(&code, RunLimits::default(), |_| {
        Ok::<_, ()>(Value::Int(1))
    });
    assert!(
        matches!(
            wrong,
            Err(AcquireError::Refused(RunError::InputMismatch { .. }))
        ),
        "{wrong:?}"
    );
    assert_eq!(state(&owner), before);
    let outcome = owner
        .reply(&call, Reply::Value(Ok(Value::Int(4))), RunLimits::default())
        .unwrap();
    assert_eq!(outcome, Outcome::Done(Ok(Value::Int(4))));
}

#[test]
fn a_source_change_during_the_read_is_rechecked_before_commit() {
    let mut source = session(ALL);
    let (code, accepted) = line(&mut source, TEXT);
    let mut owner = owner(&["read"]);
    let before = state(&owner);
    // The reader withdraws the very line it reads input for.
    let refused =
        owner.run_with_input_from(&code, RunLimits::default(), |_| {
            source.withdraw(&accepted).unwrap().unwrap();
            Ok::<_, ()>(Value::text("late"))
        });
    assert!(
        matches!(
            refused,
            Err(AcquireError::Refused(RunError::StaleContext { .. }))
        ),
        "{refused:?}"
    );
    assert_eq!(state(&owner), before);
}

#[test]
fn abandon_drops_the_owed_call_and_unpauses_for_withdraw() {
    let mut source = session(ALL);
    let mut host = Host::default();
    let (reads, accepted) = line(&mut source, "use io\nio.read ()");
    let mut owner = owner(&["read"]);
    let paused = owner.run(&reads, RunLimits::default()).unwrap();
    assert!(matches!(paused, Outcome::Request(_)));
    let (call, reply) = dispatch(&mut owner, &mut host);
    let withdrawal = source.withdraw(&accepted).unwrap().unwrap();
    assert_eq!(owner.withdraw(&withdrawal), Err(RunError::RunPaused));
    let globals = owner.globals().count();
    let lines = owner.lines().to_vec();
    assert!(owner.abandon());
    assert!(!owner.abandon(), "a repeat is a no-op");
    assert_eq!(
        owner.reply(&call, reply.clone(), RunLimits::default()),
        Err(RunError::InvalidCall),
        "the abandoned call's id is stale"
    );
    assert_eq!(
        owner.answer(&call, reply, RunLimits::default()),
        Err(RunError::InvalidCall)
    );
    assert_eq!(
        owner.dispatch(&mut host, RunLimits::default()).err(),
        Some(RunError::InvalidCall)
    );
    assert_eq!(
        (owner.globals().count(), owner.lines()),
        (globals, &lines[..])
    );
    assert_eq!(owner.withdraw(&withdrawal), Ok(()));
    assert_eq!(host.reads, 1, "abandon invokes no handler");

    // An undispatched owed call is dropped the same way.
    let (again, _) = line(&mut source, "use io\nio.read ()");
    let paused = owner.run(&again, RunLimits::default()).unwrap();
    assert!(matches!(paused, Outcome::Request(_)));
    assert!(owner.abandon());
    assert_eq!(
        owner.dispatch(&mut host, RunLimits::default()).err(),
        Some(RunError::InvalidCall)
    );
    assert_eq!(host.reads, 1);
}

#[test]
fn observation_reads_the_run_without_aliasing_its_tables() {
    let mut source = session(ALL);
    let mut host = Host::default();
    let (code, _) = line(&mut source, "use io\nkept = 5\n(io.read ()) + kept");
    let mut owner = owner(&["read"]);
    assert!(owner.view().is_none(), "nothing installed yet");
    assert_eq!(owner.budget(), Some(1_000_000));
    owner.set_budget(Some(2_000_000));
    assert_eq!(owner.budget(), Some(2_000_000));
    let paused = owner.run(&code, RunLimits::default()).unwrap();
    assert!(matches!(paused, Outcome::Request(_)));
    assert!(!owner.frames().is_empty(), "paused at the call");
    assert_eq!(owner.frames().len(), owner.machine.frames().len());
    assert_eq!(owner.charged(), owner.machine.charged());
    {
        let view = owner.view().unwrap();
        let program = owner.machine.program().unwrap();
        assert!(core::ptr::eq(
            view.tables(),
            &raw const *program.tables.borrow()
        ));
        assert_eq!(view.bodies().len(), program.bodies.len());
        assert_eq!(view.main(), program.main);
        assert_eq!(
            view.receiver_contexts().len(),
            program.receiver_contexts.len()
        );
    }
    let (call, reply) = dispatch(&mut owner, &mut host);
    let done = owner.reply(&call, reply, RunLimits::default()).unwrap();
    assert_eq!(done, Outcome::Done(Ok(Value::Int(6))));
    assert!(owner.frames().is_empty());
    assert!(owner.charged() > 0);
    assert_eq!(owner.lines(), owner.machine.lines());
    assert!(owner.globals().any(|(_, value)| *value == Value::Int(5)));
}
