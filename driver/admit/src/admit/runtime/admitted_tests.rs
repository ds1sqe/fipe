//! The admitted value (`Executable::admit`, `Admitted::start`): the proof is
//! made once, and a start gives what `begin` on a new machine gives.
use super::{
    test_host::{
        checked_run::finish, checked_with_source as checked, drive_checked,
        line, offers, request, session, Host, GEN, IO, NET, PROOFS,
    },
    CheckedMachine, RunError,
};
use crate::{
    admit::{producer::Executable, Admitted, Offers, RunLimits},
    embed::{Outcome, Reply, Request},
    value::Value,
    vm::{Fault, Stop},
};
use alloc::{format, rc::Rc, string::String, vec::Vec};
use core::fmt::Write;

const ALL: &[(&str, &str)] = &[("io", IO), ("net", NET), ("gen", GEN)];
const READS: &str = "use io\n(io.read ()) + (io.read ())";
const GLOBAL: &str = "use io\nn: Integer = io.read ()\nn + n";
const OPEN: &str = "use io\nio.open ()";
const TEXT: &str = "use io\necho: String -> String = s => s\necho";
const BYTES: &str = "use io\nsize: Vec<U8> -> Integer = b => len b\nsize";
const INCREMENT: &str = "use io\nf: Integer -> Integer = x => x + 1\nf";

type Owner = CheckedMachine<'static, Host, Reply>;
type Served = (Result<Value, Fault>, u64, Vec<(usize, Vec<Value>)>, i64);

fn proofs() -> usize {
    PROOFS.with(core::cell::Cell::get)
}

fn limits() -> RunLimits {
    RunLimits::default()
}

/// Run a begun machine to its end: the result, the charge, each host
/// call with its arguments, and the reads the host counted.
fn served(mut machine: Owner, mut host: Host) -> Served {
    let (result, charged) = drive_checked(&mut machine, &mut host);
    let seen = host
        .seen
        .iter()
        .map(|(selector, _, arguments)| (*selector, arguments.clone()))
        .collect();
    (result, charged, seen, host.reads)
}

fn begun(
    offers: &Rc<Offers<'static, Host, Reply>>,
    code: &Executable,
) -> Result<Owner, RunError> {
    let mut machine = CheckedMachine::new(Rc::clone(offers), Some(1_000_000));
    machine.begin(code, limits())?;
    Ok(machine)
}

#[test]
fn a_second_start_proves_nothing() {
    let mut source = session(ALL);
    let offers = offers(ALL, &["read"], None);
    let plain = checked(&mut source, "use io\n(io.read ()) + 1");
    let before = proofs();
    let admitted = plain.admit(&offers, limits()).unwrap();
    let proved = proofs();
    assert_eq!(proved, before + 1, "admit proves once");
    for _ in 0..3 {
        let machine = admitted.start(Some(1_000_000), limits()).unwrap();
        let (result, ..) = served(machine, Host::default());
        assert_eq!(result, Ok(Value::Int(2)));
    }
    assert_eq!(proofs(), proved, "no start proves");
}

#[test]
fn admit_then_start_gives_what_begin_gives() {
    let mut source = session(ALL);
    let offers = offers(ALL, &["read"], None);
    for text in [
        "use io\n1 + 2",
        READS,
        GLOBAL,
        OPEN,
        "use io\n(io.write 65)\n(io.write 66)\nio.read ()",
        // The last line takes an input: `admit` and `start` are `begin`,
        // which leaves that line's value unapplied.
        TEXT,
        BYTES,
        INCREMENT,
    ] {
        let code = checked(&mut source, text);
        let admitted = code.admit(&offers, limits());
        let by_begin = begun(&offers, &code);
        match (&admitted, by_begin) {
            (Ok(admitted), Ok(machine)) => {
                let theirs = served(machine, Host::default());
                let started =
                    admitted.start(Some(1_000_000), limits()).unwrap();
                let mine = served(started, Host::default());
                assert_eq!(mine.1, theirs.1, "{text}: charge");
                assert_eq!(mine.2, theirs.2, "{text}: host calls");
                assert_eq!(mine.3, theirs.3, "{text}: reads");
                if text == OPEN {
                    assert!(matches!(mine.0, Ok(Value::Resource(_))));
                    assert!(matches!(theirs.0, Ok(Value::Resource(_))));
                } else {
                    assert_eq!(mine.0, theirs.0, "{text}");
                }
            }
            (Err(admitted), Err(refused)) => {
                assert_eq!(admitted, &refused, "{text}");
            }
            (admitted, begun) => panic!(
                "{text}: admit {:?}, begin {:?}",
                admitted.as_ref().err(),
                begun.err()
            ),
        }
    }
}

#[test]
fn admit_refuses_what_begin_refuses_with_an_equal_error() {
    let mut source = session(ALL);
    let tcp = checked(&mut source, "use net\nnet.tcp 1");
    let reads = checked(&mut source, READS);
    let starved = RunLimits {
        work: 0,
        ..limits()
    };
    for (code, offered, bound) in [
        (&tcp, &["read"][..], limits()),
        (&tcp, &[][..], limits()),
        (&reads, &["read"][..], starved),
    ] {
        let offers = offers(ALL, offered, None);
        let mut machine = CheckedMachine::new(Rc::clone(&offers), None);
        let refused = machine.begin(code, bound).unwrap_err();
        assert_eq!(code.admit(&offers, bound).err(), Some(refused));
    }
}

#[test]
fn machines_from_one_value_run_independently() {
    let mut source = session(ALL);
    let offers = offers(ALL, &["read", "open"], None);
    let code = checked(&mut source, GLOBAL);
    let admitted = code.admit(&offers, limits()).unwrap();
    let (mut one, mut other) = (Host::default(), Host::default());
    one.reads = 10;
    let mut first = admitted.start(Some(1_000_000), limits()).unwrap();
    let mut second = admitted.start(Some(1_000_000), limits()).unwrap();
    // A machine that runs out of fuel faults alone.
    let mut starved = admitted.start(Some(2), limits()).unwrap();
    let mut third = Host::default();
    let (fault, _) = drive_checked(&mut starved, &mut third);
    assert!(fault.is_err(), "{fault:?}");
    // The two runs interleave their host calls.
    request(&mut first);
    let (result, _) = drive_checked(&mut second, &mut other);
    assert_eq!(result, Ok(Value::Int(2)));
    let (result, _) = drive_checked(&mut first, &mut one);
    assert_eq!(result, Ok(Value::Int(22)));
    assert_eq!((one.reads, other.reads), (11, 1));
    // The globals each initializer set belong to their machines.
    let globals = |machine: &Owner| -> Vec<Value> {
        machine.globals().map(|(_, value)| value.clone()).collect()
    };
    assert_eq!(globals(&first), [Value::Int(11)]);
    assert_eq!(globals(&second), [Value::Int(1)]);
    assert!(globals(&starved).is_empty());
    // A later start is as the first was, whatever the others did.
    let mut fourth = admitted.start(Some(1_000_000), limits()).unwrap();
    assert!(globals(&fourth).is_empty());
    let (result, _) = drive_checked(&mut fourth, &mut Host::default());
    assert_eq!(result, Ok(Value::Int(2)));

    // Resources: each machine's host issues its own and the machines end
    // in either order.
    let opened = checked(&mut source, OPEN);
    let admitted = opened.admit(&offers, limits()).unwrap();
    let (mut one, mut other) = (Host::default(), Host::default());
    let mut first = admitted.start(Some(1_000_000), limits()).unwrap();
    let mut second = admitted.start(Some(1_000_000), limits()).unwrap();
    let (result, _) = drive_checked(&mut second, &mut other);
    assert!(matches!(result, Ok(Value::Resource(_))), "{result:?}");
    drop(second);
    let (result, _) = drive_checked(&mut first, &mut one);
    assert!(matches!(result, Ok(Value::Resource(_))), "{result:?}");
    assert_eq!((one.issued.len(), other.issued.len()), (1, 1));
}

#[test]
fn a_line_published_or_withdrawn_after_the_admission_is_stale() {
    let mut source = session(ALL);
    let offers = offers(ALL, &["read"], None);
    let first = checked(&mut source, "use io\n1 + 2");
    let text = checked(&mut source, TEXT);
    let kept = first.admit(&offers, limits()).unwrap();
    let admitted = text.admit(&offers, limits()).unwrap();
    assert!(admitted.start(None, limits()).is_ok());

    // A later line makes both out of date.
    let (_, accepted) = line(&mut source, "use io\n4");
    let stale = |admitted: &Admitted<'_, Host, Reply>| {
        assert!(matches!(
            admitted.start(None, limits()),
            Err(RunError::StaleContext { .. })
        ));
    };
    stale(&admitted);
    stale(&kept);
    // Taking the line back is a change too.
    source.withdraw(&accepted).unwrap().unwrap();
    stale(&admitted);
    stale(&kept);
    // `begin` of the same code still runs it.
    let mut machine = CheckedMachine::new(Rc::clone(&offers), None);
    assert!(machine.begin(&first, limits()).is_ok());
}

#[test]
fn a_line_admitted_after_a_later_check_takes_nothing_of_it() {
    let mut source = session(ALL);
    let shown = checked(&mut source, "type P: Show { n: Integer }\nshow [P 1]");
    checked(&mut source, "impl P: Show { show = self => \"written\" }");
    let admitted = shown.admit(&offers(ALL, &[], None), limits()).unwrap();
    let machine = admitted.start(Some(1_000_000), limits()).unwrap();
    assert_eq!(served(machine, Host::default()).0, Ok(Value::text("[P 1]")));
}

#[test]
fn a_started_machine_goes_on_with_later_lines() {
    let mut source = session(ALL);
    let offers = offers(ALL, &["read"], None);
    let first = checked(&mut source, "use io\nn: Integer = io.read ()\nn");
    let admitted = first.admit(&offers, limits()).unwrap();
    let mut machine = admitted.start(Some(1_000_000), limits()).unwrap();
    let mut other = admitted.start(Some(1_000_000), limits()).unwrap();
    let mut host = Host::default();
    let outcome = Outcome::Request(request(&mut machine));
    assert_eq!(
        finish(&mut machine, &mut host, outcome),
        Outcome::Done(Ok(Value::Int(1)))
    );
    let second = checked(&mut source, "use io\nn + 1");
    machine.begin(&second, limits()).unwrap();
    assert_eq!(drive_checked(&mut machine, &mut host).0, Ok(Value::Int(2)));
    // The other machine kept the program of the admission.
    assert_eq!(
        drive_checked(&mut other, &mut Host::default()).0,
        Ok(Value::Int(1))
    );
}

/// What a machine does to its end, as one line: the run's price flag, each
/// call's identity, then the result, the charge and the host's counters; or
/// the refusal or stop error where it came.
fn ends(started: Result<Owner, RunError>) -> String {
    let mut machine = match started {
        Ok(machine) => machine,
        Err(error) => return format!("REFUSED {error:?}"),
    };
    let mut host = Host::default();
    let mut log = format!("ordinary={}", machine.ordinary_resources());
    loop {
        match machine.next_stop(limits()) {
            Err(error) => return format!("{log} STOP {error:?}"),
            Ok(Stop::Request(_)) => {
                match machine.dispatch(&mut host, limits()) {
                    Err(error) => return format!("{log} DISPATCH {error:?}"),
                    Ok(done) => {
                        let (call, reply) = done.into_parts();
                        let _ = write!(
                            log,
                            " call({},{},{})",
                            call.run, call.request, call.offers
                        );
                        if let Err(error) =
                            machine.answer(&call, reply, limits())
                        {
                            return format!("{log} ANSWER {error:?}");
                        }
                    }
                }
            }
            Ok(Stop::Done(result)) => {
                return format!(
                    "{log} DONE {result:?} charged={} reads={} writes={} tcp={} issued={}",
                    machine.charged(),
                    host.reads,
                    host.writes,
                    host.tcp,
                    host.issued.len()
                );
            }
            Ok(Stop::Before(_) | Stop::After(..)) => (),
        }
    }
}

/// `begin` on a new machine against `admit` and a start, each run to its
/// end: the two lines of `ends`.
fn pair(code: &Executable, registered: &[&str]) -> (String, String) {
    let offers = offers(ALL, registered, None);
    let theirs = ends(begun(&offers, code));
    let mine = match code.admit(&offers, limits()) {
        Err(error) => format!("REFUSED {error:?}"),
        Ok(admitted) => ends(admitted.start(Some(1_000_000), limits())),
    };
    (theirs, mine)
}

fn script(text: &str) -> Executable {
    Executable::check_script(
        text,
        "program",
        Vec::new(),
        &super::test_host::declarations(ALL),
        crate::check::Options::default(),
        crate::admit::Limits::default(),
        crate::admit::ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap()
}

#[test]
fn programs_with_effects_and_resources_that_run_are_equal() {
    let offered = ["read", "write", "open"];
    let mut source = session(ALL);
    let mut ran = 0;
    for text in [
        "use io\n(io.write 65)\n(io.write 66)\nio.read ()",
        OPEN,
        "use io\ntake: io.File -> Integer = h => 7\n(io.write 1)\ntake (io.open ())",
        GLOBAL,
    ] {
        for code in [checked(&mut source, text), script(text)] {
            let (theirs, mine) = pair(&code, &offered);
            assert!(theirs.contains(" DONE "), "{text}: {theirs}");
            assert_eq!(mine, theirs, "{text}");
            ran += 1;
        }
    }
    assert_eq!(ran, 8);
    let (theirs, _) = pair(&script(OPEN), &offered);
    assert!(theirs.contains("issued=1"), "{theirs}");
}

#[test]
fn a_deferred_transport_is_checked_at_the_call_as_after_begin() {
    let mut source = session(ALL);
    let code = checked(
        &mut source,
        "use gen\nrelay: a -> a = v => gen.echo v\n(relay, gen.echo 3)",
    );
    let offers = offers(ALL, &["echo"], None);
    let admitted = code.admit(&offers, limits()).unwrap();
    let mut by_begin = begun(&offers, &code).unwrap();
    let mut by_start = admitted.start(Some(1_000_000), limits()).unwrap();
    for machine in [&mut by_begin, &mut by_start] {
        request(machine);
        let owed = machine.owed.as_mut().unwrap();
        assert_eq!(owed.deferred.len(), 2, "argument and result of the relay");
        // An argument that is no scalar fails the deferred check before the
        // handler runs; the call stays owed.
        let Request::Call { arguments, .. } = &mut owed.request else {
            unreachable!()
        };
        let original = core::mem::replace(
            &mut arguments[0],
            Value::Seq(Rc::new(alloc::vec![Value::Int(1)])),
        );
        let mut host = Host::default();
        assert!(matches!(
            machine.dispatch(&mut host, limits()),
            Err(RunError::UnsupportedTransport { .. })
        ));
        assert_eq!(host.seen.len(), 0);
        let owed = machine.owed.as_mut().unwrap();
        let Request::Call { arguments, .. } = &mut owed.request else {
            unreachable!()
        };
        arguments[0] = original;
        let (result, _) = drive_checked(machine, &mut host);
        assert!(matches!(result, Ok(Value::Tuple(_))), "{result:?}");
    }
}

#[test]
fn offers_replaced_on_a_paused_machine_are_proved_as_after_begin() {
    let mut source = session(ALL);
    let reads = checked(&mut source, READS);
    let with = offers(ALL, &["read"], None);
    let without = offers(ALL, &["write"], None);
    let admitted = reads.admit(&with, limits()).unwrap();
    let mut outcomes = Vec::new();
    for next in [&without, &with] {
        let mut by_begin = begun(&with, &reads).unwrap();
        let mut by_start = admitted.start(Some(1_000_000), limits()).unwrap();
        for machine in [&mut by_begin, &mut by_start] {
            request(machine);
            outcomes.push(format!(
                "{:?}",
                machine.replace_offers(Rc::clone(next), limits())
            ));
        }
    }
    assert_eq!(outcomes[0], outcomes[1]);
    assert!(outcomes[0].contains("MissingMember"), "{outcomes:?}");
    assert_eq!(outcomes[2], outcomes[3]);
    assert_eq!(outcomes[2], "Ok(())");
}

#[test]
fn globals_of_a_machine_that_ended_do_not_reach_the_next() {
    let mut source = session(ALL);
    let offers = offers(ALL, &["read"], None);
    let code = checked(&mut source, GLOBAL);
    let admitted = code.admit(&offers, limits()).unwrap();
    let mut host = Host {
        reads: 10,
        ..Host::default()
    };
    let mut first = admitted.start(None, limits()).unwrap();
    assert_eq!(drive_checked(&mut first, &mut host).0, Ok(Value::Int(22)));
    drop(first);
    let mut next = Host::default();
    let mut second = admitted.start(None, limits()).unwrap();
    assert_eq!(second.globals().count(), 0);
    assert_eq!(drive_checked(&mut second, &mut next).0, Ok(Value::Int(2)));
    assert_eq!(next.reads, 1, "the initializer ran again");
}

#[test]
fn a_start_installs_the_natives_and_facts_that_begin_installs() {
    let mut source = session(ALL);
    let code = checked(&mut source, "use io\n[1, 2] | map (x => x + 1) | sum");
    let offers = offers(ALL, &[], None);
    let admitted = code.admit(&offers, limits()).unwrap();
    let installed = |machine: Owner| {
        let installed = machine.installed.as_ref().unwrap();
        (installed.natives.clone(), installed.facts.is_some())
    };
    let theirs = installed(begun(&offers, &code).unwrap());
    let mine = installed(admitted.start(None, limits()).unwrap());
    assert!(!theirs.0.is_empty(), "the program calls natives");
    assert_eq!(mine, theirs);
}

#[test]
fn a_start_refuses_limits_too_small_for_the_start() {
    let mut source = session(ALL);
    let code = checked(&mut source, "use io\n1 + 2");
    let offers = offers(ALL, &[], None);
    let admitted = code.admit(&offers, limits()).unwrap();
    let none = RunLimits {
        work: 0,
        ..limits()
    };
    assert!(matches!(
        admitted.start(None, none),
        Err(RunError::LimitExceeded { .. })
    ));
}
