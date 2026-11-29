//! Scenario 5, restored in memory: a checked session prepares a table from
//! one Host call, the machine's whole environment is captured and the
//! machine dropped, and a fresh machine over a fresh Host restores it and
//! runs later session lines with no Host call.
use super::{test_host, CheckedMachine};
use crate::{
    admission::{
        CheckedAccepted, CheckedSession, Entry, Executable, Interface,
        Invocation, Limits, ProducerLimits, Profile, ProfileLimits, RunError,
        RunLimits, TransferError, TransferLimits, Transport,
    },
    embed::{Outcome, Reply},
    value::{Reason, Value},
};
use alloc::{rc::Rc, vec};

const FUEL: u64 = 10_000_000;

const PREPARATION: &str = "\
use data
type Row { name: String, x: I64, sq: I64, tag: I64 }
table: Vec<Row> = data.rows () | map ((name, x, tag) => Row name x (x * x) tag)
alias = table
total = table | map (r => r.sq) | sum
one = 1
bytes: Vec<U8> = [1, 0, 0, 0]
score: I64 -> Natural -> I64 = k t => table | filter (r => r.x > t) | map (r => r.sq * k) | sum
doubled = score 2
over = t => alias | filter (r => r.x > t)";

// A global callable is read before the line's `sum`; admission proves
// that the native call leaves it unchanged.
const SUFFIX_A: &str = "{ d = doubled 15
  (table | filter (r => r.x > 15) | map (r => r.sq) | sum, d) }";
const SUFFIX_C: &str = "{ s = score 2 34
  (table | filter (r => r.x >= 35) | map (r => r.sq) | sum, s) }";

/// The test's own effect counters: `data.rows` calls, and the record
/// fields those calls read (a name's counter and tag per row).
#[derive(Default)]
struct Counter {
    rows: usize,
    reads: u64,
}

type Machine = CheckedMachine<'static, Counter, Reply>;

fn declarations() -> crate::decl::Declarations {
    test_host::declarations(&[(
        "data",
        "pub rows: () -> Vec<String * I64 * I64>",
    )])
}

fn profile() -> Rc<Profile<'static, Counter, Reply>> {
    let interface =
        Interface::check(&declarations(), &[], Limits::default()).unwrap();
    let entries = (0..interface.members().len())
        .filter_map(|selector| interface.provider(selector))
        .map(|provider| {
            Entry::new(
                provider,
                Transport::Value,
                |counter: &mut Counter, _: Invocation<'_>| {
                    counter.rows += 1;
                    counter.reads += 8;
                    let row = |name: &str, x, tag| {
                        Value::Tuple(Rc::new(vec![
                            Value::text(name),
                            Value::Int(x),
                            Value::Int(tag),
                        ]))
                    };
                    Reply::Value(Ok(Value::seq(vec![
                        row("a", 10, 0),
                        row("b", 20, 1),
                        row("c", 30, 2),
                        row("d", 40, 3),
                    ])))
                },
            )
        })
        .collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}

fn new_session() -> CheckedSession {
    CheckedSession::new(
        declarations(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

fn check(
    session: &mut CheckedSession,
    text: &str,
) -> (Executable, CheckedAccepted) {
    let Outcome::Done(report) = session.line(text) else {
        panic!("no file modules are used")
    };
    let report = report.unwrap();
    assert_eq!(report.diagnostics(), [], "{text}");
    let accepted = report.accepted().unwrap().clone();
    (report.into_executable().unwrap(), accepted)
}

/// Run `code` to its end, answering each Host request from `counter`.
fn run(
    machine: &mut Machine,
    code: &Executable,
    counter: &mut Counter,
) -> Result<Result<Value, Reason>, RunError> {
    let limits = RunLimits::default();
    let mut outcome = machine.run(code, limits)?;
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(counter, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    let Outcome::Done(end) = outcome else {
        unreachable!()
    };
    Ok(end.map_err(|fault| fault.reason))
}

/// Check, run and withdraw one suffix line.
fn suffix(
    session: &mut CheckedSession,
    machine: &mut Machine,
    counter: &mut Counter,
    text: &str,
) -> Result<Value, Reason> {
    let (code, accepted) = check(session, text);
    let end = run(machine, &code, counter).unwrap();
    let withdrawal = session.withdraw(&accepted).unwrap().unwrap();
    machine.withdraw(&withdrawal).unwrap();
    end
}

struct Prepared {
    session: CheckedSession,
    code: Executable,
    machine: Machine,
    counter: Counter,
}

fn prepared() -> Prepared {
    let mut session = new_session();
    let (code, _) = check(&mut session, PREPARATION);
    let mut machine = Machine::new(profile(), Some(FUEL));
    let mut counter = Counter::default();
    assert_eq!(
        run(&mut machine, &code, &mut counter).unwrap(),
        Ok(Value::Unit)
    );
    assert_eq!((counter.rows, counter.reads), (1, 8));
    Prepared {
        session,
        code,
        machine,
        counter,
    }
}

fn global(machine: &Machine, label: &str) -> Value {
    let view = machine.view().unwrap();
    let at = view
        .tables()
        .definitions
        .iter()
        .rposition(|definition| definition.label == label)
        .unwrap();
    drop(view);
    machine
        .globals()
        .find(|(index, _)| *index == at)
        .unwrap_or_else(|| panic!("no global {label}"))
        .1
        .clone()
}

fn pair(a: i64, b: i64) -> Value {
    Value::Tuple(Rc::new(vec![Value::Int(a), Value::Int(b)]))
}

fn stale(error: &TransferError) -> bool {
    matches!(error, TransferError::Run(RunError::StaleContext { .. }))
}

#[test]
fn restored_machine_runs_later_lines_without_host_calls() {
    let Prepared {
        mut session,
        code,
        machine,
        counter,
    } = prepared();
    let mut capture = machine.capture(TransferLimits::default()).unwrap();
    // Only the capture and the session's own code survive the machine.
    drop(machine);
    let mut fresh = Counter::default();
    let mut machine = Machine::restore(
        &mut capture,
        &code,
        profile(),
        Some(FUEL),
        TransferLimits::default(),
    )
    .unwrap_or_else(|error| panic!("restore: {error:?}"));
    // No decoded node is attached to the session's own producer.
    assert!(!code.0.owner.transfer_attached());
    let (Value::Seq(table), Value::Seq(alias)) =
        (global(&machine, "table"), global(&machine, "alias"))
    else {
        panic!("the table is a Vec")
    };
    assert!(Rc::ptr_eq(&table, &alias), "the alias stays one allocation");
    drop((table, alias));
    assert_eq!(
        suffix(&mut session, &mut machine, &mut fresh, SUFFIX_C),
        Ok(pair(1600, 3200))
    );
    assert_eq!(
        suffix(&mut session, &mut machine, &mut fresh, SUFFIX_A),
        Ok(pair(2900, 5800))
    );
    assert_eq!(
        suffix(
            &mut session,
            &mut machine,
            &mut fresh,
            "(one, bytes, total)"
        ),
        Ok(Value::Tuple(Rc::new(vec![
            Value::Int(1),
            Value::seq(vec![1, 0, 0, 0].into_iter().map(Value::Int).collect()),
            Value::Int(3000),
        ])))
    );
    // Row a's tag is 0: the filled `doubled` meets -1, and the Natural
    // guard on `score`'s threshold refutes it after the restore too.
    let Err(Reason::Failed { value, .. }) = suffix(
        &mut session,
        &mut machine,
        &mut fresh,
        "table | map (r => doubled (r.tag - 1))",
    ) else {
        panic!("the guard Faults")
    };
    assert_eq!(value, "-1");
    assert_eq!(
        suffix(&mut session, &mut machine, &mut fresh, SUFFIX_C),
        Ok(pair(1600, 3200))
    );
    assert_eq!((fresh.rows, fresh.reads), (0, 0));
    assert_eq!((counter.rows, counter.reads), (1, 8));
    // The capture survives its use: it restores again.
    let mut again = Machine::restore(
        &mut capture,
        &code,
        profile(),
        Some(FUEL),
        TransferLimits::default(),
    )
    .unwrap();
    assert_eq!(
        suffix(&mut session, &mut again, &mut fresh, SUFFIX_C),
        Ok(pair(1600, 3200))
    );
    assert_eq!((fresh.rows, fresh.reads), (0, 0));
}

#[test]
fn a_restored_machine_can_be_captured_again() {
    let Prepared {
        mut session,
        code,
        machine,
        ..
    } = prepared();
    let mut capture = machine.capture(TransferLimits::default()).unwrap();
    drop(machine);
    let restored = Machine::restore(
        &mut capture,
        &code,
        profile(),
        Some(FUEL),
        TransferLimits::default(),
    )
    .unwrap();
    let mut second = restored.capture(TransferLimits::default()).unwrap();
    drop((restored, capture));
    let mut machine = Machine::restore(
        &mut second,
        &code,
        profile(),
        Some(FUEL),
        TransferLimits::default(),
    )
    .unwrap();
    let mut fresh = Counter::default();
    assert_eq!(
        suffix(&mut session, &mut machine, &mut fresh, SUFFIX_C),
        Ok(pair(1600, 3200))
    );
    assert_eq!((fresh.rows, fresh.reads), (0, 0));
}

#[test]
fn a_paused_machine_refuses_capture() {
    let mut session = new_session();
    let (code, _) = check(&mut session, PREPARATION);
    let mut machine = Machine::new(profile(), Some(FUEL));
    let limits = RunLimits::default();
    assert!(matches!(
        machine.run(&code, limits).unwrap(),
        Outcome::Request(_)
    ));
    let paused = |machine: &Machine| {
        matches!(
            machine.capture(TransferLimits::default()),
            Err(TransferError::Run(RunError::RunPaused))
        )
    };
    assert!(paused(&machine), "a request is owed");
    let mut counter = Counter::default();
    let (call, reply) =
        machine.dispatch(&mut counter, limits).unwrap().into_parts();
    assert!(paused(&machine), "a reply is owed");
    assert!(matches!(
        machine.reply(&call, reply, limits).unwrap(),
        Outcome::Done(Ok(Value::Unit))
    ));
    assert!(machine.capture(TransferLimits::default()).is_ok());
    // A begun run whose result is not yet taken is paused too.
    let (code, _) = check(&mut session, "one");
    machine.begin(&code, limits).unwrap();
    assert!(paused(&machine), "a stepped run is in progress");
    loop {
        match machine.next_stop(limits).unwrap() {
            crate::vm::Stop::Done(end) => {
                break assert_eq!(end, Ok(Value::Int(1)))
            }
            _ => assert!(paused(&machine), "a stepped run stopped midway"),
        }
    }
    assert!(machine.capture(TransferLimits::default()).is_ok());
    // A machine that never ran has nothing to capture.
    assert!(matches!(
        Machine::new(profile(), None).capture(TransferLimits::default()),
        Err(TransferError::Run(RunError::InvalidCall))
    ));
}

#[test]
fn a_resource_global_refuses_capture() {
    use test_host::{Host, IO};
    let mut session = CheckedSession::new(
        test_host::declarations(&[("io", IO)]),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(
        test_host::profile(&[("io", IO)], &["open"], None),
        None,
    );
    let (code, _) = check(&mut session, "use io\nhandle = io.open ()");
    let limits = RunLimits::default();
    let mut host = Host::default();
    let Outcome::Request(_) = machine.run(&code, limits).unwrap() else {
        panic!("open is a Host call")
    };
    let (call, reply) =
        machine.dispatch(&mut host, limits).unwrap().into_parts();
    assert!(matches!(
        machine.reply(&call, reply, limits).unwrap(),
        Outcome::Done(Ok(Value::Unit))
    ));
    assert!(matches!(
        machine.capture(TransferLimits::default()),
        Err(TransferError::Affinity { .. })
    ));
}

#[test]
fn withdrawn_or_regenerated_definitions_refuse_capture_and_restore() {
    // The session withdraws a line the machine ran, and the machine does
    // not: its `bonus` is withdrawn, then the next line takes its slot.
    let Prepared {
        mut session,
        mut machine,
        mut counter,
        ..
    } = prepared();
    let (bonus, accepted) = check(&mut session, "bonus = 7");
    assert_eq!(
        run(&mut machine, &bonus, &mut counter).unwrap(),
        Ok(Value::Unit)
    );
    let withdrawal = session.withdraw(&accepted).unwrap().unwrap();
    assert!(stale(
        &machine.capture(TransferLimits::default()).err().unwrap()
    ));
    let (_, other) = check(&mut session, "other = 8");
    assert!(stale(
        &machine.capture(TransferLimits::default()).err().unwrap()
    ));
    drop(session.withdraw(&other).unwrap().unwrap());
    machine.withdraw(&withdrawal).unwrap();
    assert!(machine.capture(TransferLimits::default()).is_ok());

    // The same, after the capture.
    let Prepared {
        mut session,
        code,
        mut machine,
        mut counter,
    } = prepared();
    let (bonus, accepted) = check(&mut session, "bonus = 7");
    assert_eq!(
        run(&mut machine, &bonus, &mut counter).unwrap(),
        Ok(Value::Unit)
    );
    let mut capture = machine.capture(TransferLimits::default()).unwrap();
    drop(machine);
    let restore = |capture: &mut _| {
        Machine::restore(
            capture,
            &code,
            profile(),
            Some(FUEL),
            TransferLimits::default(),
        )
    };
    drop(session.withdraw(&accepted).unwrap().unwrap());
    assert!(stale(&restore(&mut capture).err().unwrap()));
    let (_, other) = check(&mut session, "other = 8");
    assert!(stale(&restore(&mut capture).err().unwrap()));
    drop(session.withdraw(&other).unwrap().unwrap());
    let _ = check(&mut session, "bonus = 7");
    assert!(
        stale(&restore(&mut capture).err().unwrap()),
        "a definition checked again is another generation"
    );
}

#[test]
fn another_producers_code_refuses_restore() {
    let Prepared {
        mut session,
        code,
        machine,
        ..
    } = prepared();
    let mut capture = machine.capture(TransferLimits::default()).unwrap();
    drop(machine);
    // The same declarations and lines, checked by another session.
    let mut other = new_session();
    let (foreign, _) = check(&mut other, PREPARATION);
    let mut fresh = Counter::default();
    let refused = Machine::restore(
        &mut capture,
        &foreign,
        profile(),
        Some(FUEL),
        TransferLimits::default(),
    );
    assert!(stale(&refused.err().unwrap()));
    // The refused capture is intact.
    let mut machine = Machine::restore(
        &mut capture,
        &code,
        profile(),
        Some(FUEL),
        TransferLimits::default(),
    )
    .unwrap();
    assert_eq!(
        suffix(&mut session, &mut machine, &mut fresh, SUFFIX_C),
        Ok(pair(1600, 3200))
    );
    assert_eq!(fresh.rows, 0);
}

/// The same scenario through a sealed `.fipec` file.
#[cfg(feature = "checkpoint")]
mod framed {
    use super::*;
    use crate::admission::{
        cache::sha256::Sha256, checkpoint::refusal, inspect,
        transfer::source::Snapshot, transfer::Capture, CheckpointError,
        CheckpointLimits, TransferBound,
    };

    fn limits() -> CheckpointLimits {
        CheckpointLimits {
            transfer: TransferLimits::default(),
            file: 64 << 20,
            provider: 1 << 20,
        }
    }

    fn restore(
        capture: &mut Capture,
        code: &Executable,
    ) -> Result<Machine, CheckpointError> {
        Machine::restore(
            capture,
            code,
            profile(),
            Some(FUEL),
            TransferLimits::default(),
        )
        .map_err(refusal)
    }

    #[test]
    fn a_sealed_file_restores_and_runs_later_lines_without_host_calls() {
        let Prepared {
            mut session,
            code,
            machine,
            counter,
        } = prepared();
        let checkpoint = machine.save_checkpoint(b"rows", limits()).unwrap();
        drop(machine);
        let bytes = checkpoint.bytes().to_vec();
        let mut capture = Capture::open(&bytes, checkpoint.seal(), limits())
            .unwrap_or_else(|error| panic!("open: {error:?}"));
        let mut machine = restore(&mut capture, &code).unwrap();
        assert!(!code.0.owner.transfer_attached());
        let mut fresh = Counter::default();
        assert_eq!(
            suffix(&mut session, &mut machine, &mut fresh, SUFFIX_C),
            Ok(pair(1600, 3200))
        );
        // Row 267: the integer one and the bytes 1, 0, 0, 0 stay distinct.
        let Ok(Value::Tuple(values)) =
            suffix(&mut session, &mut machine, &mut fresh, "(one, bytes)")
        else {
            panic!("a pair")
        };
        assert_eq!(values[0], Value::Int(1));
        assert_eq!(
            values[1],
            Value::seq(vec![1, 0, 0, 0].into_iter().map(Value::Int).collect())
        );
        assert_ne!(values[0], values[1]);
        assert_eq!((fresh.rows, fresh.reads), (0, 0));
        assert_eq!((counter.rows, counter.reads), (1, 8));
    }

    #[test]
    fn another_sessions_seal_is_stale_and_a_reframed_file_is_unsealed() {
        let Prepared { code, machine, .. } = prepared();
        let ours = machine.save_checkpoint(&[], limits()).unwrap();
        let theirs = prepared().machine.save_checkpoint(&[], limits()).unwrap();
        // Another session's file opens under its own seal, and its
        // producer refuses our code.
        let mut capture =
            Capture::open(theirs.bytes(), theirs.seal(), limits()).unwrap();
        assert_eq!(
            restore(&mut capture, &code).err(),
            Some(CheckpointError::Stale)
        );
        // Identical sessions write identical bytes; the seal still names
        // its own producer.
        assert_eq!(ours.bytes(), theirs.bytes());
        let mut capture =
            Capture::open(ours.bytes(), theirs.seal(), limits()).unwrap();
        assert_eq!(
            restore(&mut capture, &code).err(),
            Some(CheckpointError::Stale)
        );
        // The last graph byte flipped, section 6 recomputed: a valid file,
        // but not the sealed one.
        let mut forged = ours.bytes().to_vec();
        let end = forged.len() - 32;
        forged[end - 16 - 20 - 32 - 1] ^= 1;
        let mut digest = Sha256::new();
        digest.update(&forged[..end - 16]);
        forged[end..].copy_from_slice(&digest.finish());
        assert!(inspect(&forged, limits()).is_ok());
        assert_eq!(
            Capture::open(&forged, ours.seal(), limits()).err(),
            Some(CheckpointError::Unsealed)
        );
        let mut capture =
            Capture::open(ours.bytes(), ours.seal(), limits()).unwrap();
        assert!(restore(&mut capture, &code).is_ok());
    }

    #[test]
    fn the_seal_length_is_checked_before_any_byte_is_hashed() {
        let checkpoint =
            prepared().machine.save_checkpoint(&[], limits()).unwrap();
        let tight = CheckpointLimits {
            transfer: TransferLimits {
                run: RunLimits {
                    work: 1,
                    ..RunLimits::default()
                },
                ..TransferLimits::default()
            },
            ..limits()
        };
        let mut longer = checkpoint.bytes().to_vec();
        longer.push(0);
        assert_eq!(
            Capture::open(&longer, checkpoint.seal(), tight).err(),
            Some(CheckpointError::Unsealed)
        );
        // Hashing bytes of the sealed length costs a work unit per byte.
        assert!(matches!(
            Capture::open(checkpoint.bytes(), checkpoint.seal(), tight).err(),
            Some(CheckpointError::Transfer(TransferError::Run(_)))
        ));
    }

    #[test]
    fn decoded_text_holds_at_exact_and_refuses_one_less() {
        let Prepared { code, machine, .. } = prepared();
        let checkpoint = machine.save_checkpoint(&[], limits()).unwrap();
        let view = inspect(checkpoint.bytes(), limits()).unwrap();
        let exact = Snapshot::decoded_text(view.graph());
        assert!(exact > 0);
        let open = |payload| {
            let transfer = TransferLimits {
                payload,
                ..TransferLimits::default()
            };
            let limits = CheckpointLimits {
                transfer,
                ..limits()
            };
            Capture::open(checkpoint.bytes(), checkpoint.seal(), limits)
        };
        let mut capture =
            open(exact).unwrap_or_else(|error| panic!("open: {error:?}"));
        assert!(restore(&mut capture, &code).is_ok());
        for payload in [exact - 1, 0] {
            assert_eq!(
                open(payload).err(),
                Some(CheckpointError::LimitExceeded {
                    bound: TransferBound::Payload
                })
            );
        }
    }
}
