//! A checkpoint of a checked machine: a machine started from one goes on as
//! the run did, and the two machines do not reach each other.

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, Checkpoint,
    Executable, HostCall, Limits, Offer, OfferLimits, Offers, ProducerLimits,
    RunError, RunLimits, TransferLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::{
        resource::{ResourceDomain, ResourceType},
        Reason, Value,
    },
    vm::Stop,
};
use std::{convert::Infallible, rc::Rc};

const HEADERS: [(&str, &str); 3] = [
    (
        "io",
        "pub type resource File\npub read: () -> Integer\npub open: () -> File",
    ),
    ("net", "pub tcp: Integer -> Integer"),
    ("gen", "pub echo: a -> a"),
];
const ALL: [&str; 4] = ["read", "open", "tcp", "echo"];

const LIMITS: RunLimits = RunLimits {
    nodes: 1_000_000,
    edges: 4_000_000,
    members: 65_536,
    work: 100_000_000,
};
const FUEL: Option<u64> = Some(1_000_000);

/// Its state is part of what `read` answers, so a host that goes back with
/// the machine has to go back too.
#[derive(Clone, Default)]
struct Host {
    calls: i64,
    domain: ResourceDomain,
}

type Machine = CheckedMachine<'static, Host, Reply>;
type Kept = Checkpoint<'static, Host, Reply>;

fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    for (name, text) in HEADERS {
        declarations.module(name, text).unwrap();
    }
    declarations
}

fn handled(name: &str, host: &mut Host, mut call: HostCall<'_>) -> Reply {
    host.calls += 1;
    Reply::Value(Ok(match (name, call.arguments()) {
        ("read", _) => Value::Int(host.calls),
        ("open", _) => {
            let ty = call.pending_resource_type().unwrap();
            host.domain.issue(&ty, Rc::from(&b"file"[..]))
        }
        ("tcp", [Value::Int(port)]) => Value::Int(port + 1000),
        ("echo", [value]) => value.clone(),
        other => panic!("no answer for {other:?}"),
    }))
}

fn offers(names: &[&str]) -> Rc<Offers<'static, Host, Reply>> {
    let checked =
        CheckedDeclarations::check(&declarations(), &[], Limits::default())
            .unwrap();
    let rows = checked
        .members()
        .iter()
        .enumerate()
        .filter(|(_, source)| names.contains(&source.member.name.as_str()))
        .map(|(index, source)| {
            let name = source.member.name.clone();
            Offer::new(
                checked.declaration(index).unwrap(),
                Transport::Value,
                move |host: &mut Host, call: HostCall<'_>| {
                    handled(&name, host, call)
                },
            )
        })
        .collect();
    Rc::new(Offers::new(checked, rows, OfferLimits::default()).unwrap())
}

fn session() -> CheckedSession {
    CheckedSession::new(
        declarations(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

fn line(source: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(Ok(report)) = source.line(text) else {
        panic!("{text}: no file modules are used")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    report.into_executable().unwrap()
}

fn begun(code: &Executable, fuel: Option<u64>) -> Machine {
    let mut machine = CheckedMachine::new(offers(&ALL), fuel);
    machine.begin(code, LIMITS).unwrap();
    machine
}

fn begun_either(code: &Executable, at_call: bool) -> Machine {
    let machine = CheckedMachine::new(offers(&ALL), FUEL);
    let mut machine = if at_call { machine.at_call() } else { machine };
    machine.begin(code, LIMITS).unwrap();
    machine
}

fn answer(machine: &mut Machine, host: &mut Host) {
    let (call, reply) = machine.dispatch(host, LIMITS).unwrap().into_parts();
    machine.answer(&call, reply, LIMITS).unwrap();
}

/// What the host sees from here to the end: each stop, and the charge at it.
/// Two resources of two hosts are never equal, so the stops are kept as text.
fn finish(machine: &mut Machine, host: &mut Host) -> Vec<(String, u64)> {
    finish_by(machine, |machine| answer(machine, host))
}

/// As `finish`, with `reply` for each call.
fn finish_by(
    machine: &mut Machine,
    mut reply: impl FnMut(&mut Machine),
) -> Vec<(String, u64)> {
    let mut seen = Vec::new();
    loop {
        let stop = machine.next_stop(LIMITS).unwrap();
        seen.push((format!("{stop:?}"), machine.charged()));
        match stop {
            Stop::Done(_) => return seen,
            Stop::Request(_) => reply(machine),
            Stop::Before(_) | Stop::After(..) => {}
        }
    }
}

/// The value of a run from here.
fn value(machine: &mut Machine) -> Result<Value, Reason> {
    let mut host = Host::default();
    loop {
        match machine.next_stop(LIMITS).unwrap() {
            Stop::Done(end) => return end.map_err(|fault| fault.reason),
            Stop::Request(_) => answer(machine, &mut host),
            Stop::Before(_) | Stop::After(..) => {}
        }
    }
}

fn run(machine: &mut Machine, code: &Executable) -> Result<Value, Reason> {
    machine.begin(code, LIMITS).unwrap();
    value(machine)
}

/// Between them they stop inside each built-in that calls a function: an
/// applied function, `map`, `filter`, `fold`, `sort`, `count`, `then`, the
/// walks of `show`, `==` and `<` with a written member, and the test of a
/// type's limit. They hold a `with` value, resources and type parameters.
const PROGRAMS: [&str; 13] = [
    "use io\n(io.read ()) + (io.read ())",
    "use io\nn: Integer = io.read ()\n\
     [3, 1, 2] | map (x => x * n + (io.read ())) | sum",
    "use io\ntype P: Show { x: Integer }\n\
     impl P: Show { show = self => show (self.x + (io.read ())) }\n\
     [P 1, P 2] | map (p => show p)",
    "use net\nf: Integer -> Integer -> Integer = a b => net.tcp (a + b)\n\
     [1, 2, 3] | filter (x => (f 1 x) > 1002) | map (f 2) | map (x => (x, \"t\"))",
    "use net\n[3, 1, 2] | fold 0 (a x => a + (net.tcp x))",
    "use net\n[3, 1, 2] | sort -by (x => net.tcp x)",
    "use io\nwith marker \"m\" { [1, 2] | map (x => x + (io.read ())) }",
    "use io\nh = io.open ()\nk = io.open ()\nio.read ()",
    "use gen\nk: Integer = gen.echo 4\nk + 1",
    "use io\ntype P: Eq { x: Integer }\n\
     impl P: Eq { eq = other self => self.x + (io.read ()) == other.x }\n\
     ([P 1, P 2] == [P 2, P 4], [P 1, P 1] | count | len)",
    "use io\ntype P: Eq & Ord { x: Integer }\n\
     impl P: Eq { eq = other self => self.x == other.x }\n\
     impl P: Ord { cmp = other self => (self.x * (io.read ())).cmp other.x }\n\
     ((P 1, P 2) < (P 1, P 3), [P 3, P 1, P 2] | sort | map (p => p.x))",
    "small: Integer -> Bool = n => n + 0 < 5\n\
     type Few: Integer where (small self) && self > 0\n\
     f: a -> Few -> Few -> (a * Integer) = x n m => (x, n + m)\n\
     g = f \"t\" 1\n(g 2, [1, 2] | map (f () 1))",
    "use net\n(Just 1).then (x => Just (net.tcp x))",
];

/// Run `text` with a checkpoint at each moment the host has control: before
/// the first stop, after each stop, and on both sides of each reply. Each is
/// kept with the host of that moment and the number of stops the run had
/// seen, without the one of a call that waits.
fn every_moment(machine: &mut Machine) -> Vec<(Kept, Host, usize)> {
    let mut host = Host::default();
    let mut kept = vec![(machine.checkpoint().unwrap(), host.clone(), 0)];
    for stops in 1.. {
        match machine.next_stop(LIMITS).unwrap() {
            Stop::Done(_) => break,
            Stop::Request(_) => {
                let before = host.clone();
                let mut keep = |machine: &Machine| {
                    let checkpoint = machine.checkpoint().unwrap();
                    kept.push((checkpoint, before.clone(), stops - 1));
                };
                keep(machine);
                let (call, reply) =
                    machine.dispatch(&mut host, LIMITS).unwrap().into_parts();
                keep(machine);
                machine.answer(&call, reply, LIMITS).unwrap();
            }
            Stop::Before(_) | Stop::After(..) => {}
        }
        kept.push((machine.checkpoint().unwrap(), host.clone(), stops));
    }
    kept
}

#[test]
fn a_start_from_every_moment_ends_as_the_run_did() {
    for text in PROGRAMS {
        let code = line(&mut session(), text);
        for at_call in [false, true] {
            let begin = || begun_either(&code, at_call);
            let whole = finish(&mut begin(), &mut Host::default());
            let kept = every_moment(&mut begin());
            assert!(kept.len() >= whole.len(), "{text}");
            for (kept, host, stops) in kept.iter().rev() {
                // Once more from the same one: a start does not change it.
                for _ in 0..2 {
                    let mut machine = kept.start(FUEL);
                    let seen = finish(&mut machine, &mut host.clone());
                    assert_eq!(seen, whole[*stops..], "{text}, stop {stops}");
                }
            }
        }
    }
}

#[test]
fn the_run_goes_on_beside_the_machines_started_from_it() {
    for text in PROGRAMS {
        let code = line(&mut session(), text);
        let whole = finish(&mut begun(&code, FUEL), &mut Host::default());
        let mut machine = begun(&code, FUEL);
        let (mut host, mut seen) = (Host::default(), Vec::new());
        let mut others = Vec::new();
        loop {
            // One is dropped at once, one ends now and one ends last.
            let kept = machine.checkpoint().unwrap();
            drop(kept.start(FUEL));
            let ended = finish(&mut kept.start(FUEL), &mut host.clone());
            others.push((kept.start(FUEL), host.clone(), ended));
            drop(kept);
            let stop = machine.next_stop(LIMITS).unwrap();
            seen.push((format!("{stop:?}"), machine.charged()));
            match stop {
                Stop::Done(_) => break,
                Stop::Request(_) => answer(&mut machine, &mut host),
                Stop::Before(_) | Stop::After(..) => {}
            }
        }
        assert_eq!(seen, whole, "{text}");
        drop(machine);
        for (mut other, mut host, ended) in others {
            assert_eq!(finish(&mut other, &mut host), ended, "{text}");
        }
    }
}

#[test]
fn two_machines_at_one_call_take_different_replies() {
    let code = line(&mut session(), "use io\n(io.read (), io.read ())");
    let mut first = begun(&code, FUEL);
    let mut host = Host::default();
    while !matches!(first.next_stop(LIMITS).unwrap(), Stop::Request(_)) {}
    let kept = first.checkpoint().unwrap();
    let mut second = kept.start(FUEL);
    let mut id = |machine: &mut Machine| {
        machine.dispatch(&mut host, LIMITS).unwrap().into_parts().0
    };
    let (a, b) = (id(&mut first), id(&mut second));
    assert_ne!(a, b);
    let reply = |n| Reply::Value(Ok(Value::Int(n)));
    let refused = Err(RunError::InvalidCall);
    assert_eq!(first.answer(&b, reply(0), LIMITS), refused);
    assert_eq!(second.answer(&a, reply(0), LIMITS), refused);
    // A machine started later refuses both.
    let mut third = kept.start(FUEL);
    third.dispatch(&mut host, LIMITS).unwrap();
    assert_eq!(third.answer(&a, reply(0), LIMITS), refused);
    assert_eq!(third.answer(&b, reply(0), LIMITS), refused);
    first.answer(&a, reply(10), LIMITS).unwrap();
    second.answer(&b, reply(20), LIMITS).unwrap();
    let pair =
        |a, b| Ok(Value::Tuple(Rc::new(vec![Value::Int(a), Value::Int(b)])));
    assert_eq!(value(&mut second), pair(20, 1));
    assert_eq!(value(&mut first), pair(10, 1));
}

#[test]
fn a_call_dispatched_before_the_checkpoint_is_reported_and_made_again() {
    let code = line(&mut session(), "use io\n(io.read ()) + 1");
    let mut machine = begun(&code, FUEL);
    let mut host = Host::default();
    let request = loop {
        if let Stop::Request(request) = machine.next_stop(LIMITS).unwrap() {
            break request;
        }
    };
    let (call, reply) =
        machine.dispatch(&mut host, LIMITS).unwrap().into_parts();
    let kept = machine.checkpoint().unwrap();
    let mut again = kept.start(FUEL);
    assert_eq!(host.calls, 1, "neither of the two calls a handler");
    assert_eq!(again.next_stop(LIMITS), Ok(Stop::Request(request)));
    let refused = again.answer(&call, Reply::Value(Ok(Value::Int(5))), LIMITS);
    assert_eq!(refused, Err(RunError::InvalidCall));
    answer(&mut again, &mut host);
    assert_eq!(host.calls, 2);
    assert_eq!(value(&mut again), Ok(Value::Int(3)));
    // The first machine still waits for the reply of its own call.
    machine.answer(&call, reply, LIMITS).unwrap();
    assert_eq!(value(&mut machine), Ok(Value::Int(2)));
}

/// The replies of a run, resources and values of a type parameter among them,
/// give the same run again when the host takes each call to answer it itself.
#[test]
fn recorded_replies_give_the_same_run_and_no_handler_runs() {
    for text in PROGRAMS {
        let code = line(&mut session(), text);
        for at_call in [false, true] {
            let mut host = Host::default();
            let mut replies = Vec::new();
            let mut first = begun_either(&code, at_call);
            let whole = finish_by(&mut first, |machine| {
                let sent = machine.dispatch(&mut host, LIMITS).unwrap();
                let (call, reply) = sent.into_parts();
                replies.push(reply.clone());
                machine.answer(&call, reply, LIMITS).unwrap();
            });
            let mut replies = replies.into_iter();
            let mut again = begun_either(&code, at_call);
            let seen = finish_by(&mut again, |machine| {
                let call = machine.take_call(LIMITS).unwrap();
                let reply = replies.next().unwrap();
                machine.answer(&call, reply, LIMITS).unwrap();
            });
            assert_eq!(seen, whole, "{text}");
            assert_eq!(replies.next(), None, "{text}");
        }
    }
}

#[test]
fn a_call_the_host_takes_counts_as_dispatched_and_its_reply_is_checked() {
    let code = line(&mut session(), "use io\n(io.read ()) + 1");
    let mut machine = begun(&code, FUEL);
    assert_eq!(machine.take_call(LIMITS), Err(RunError::InvalidCall));
    while !matches!(machine.next_stop(LIMITS).unwrap(), Stop::Request(_)) {}
    let call = machine.take_call(LIMITS).unwrap();
    assert_eq!(machine.take_call(LIMITS), Err(RunError::AlreadyDispatched));
    let mut host = Host::default();
    let refused = machine.dispatch(&mut host, LIMITS).err();
    assert_eq!(refused, Some(RunError::AlreadyDispatched));
    assert_eq!(host.calls, 0);
    let text = Reply::Value(Ok(Value::text("5")));
    let refused = machine.answer(&call, text, LIMITS);
    assert_eq!(refused, Err(RunError::InvalidReply));
    // From here the call is reported again, and the host may take it or not.
    let kept = machine.checkpoint().unwrap();
    let five = || Reply::Value(Ok(Value::Int(5)));
    let mut taken = kept.start(FUEL);
    let refused = taken.answer(&call, five(), LIMITS);
    assert_eq!(refused, Err(RunError::InvalidCall));
    let again = taken.take_call(LIMITS).unwrap();
    taken.answer(&again, five(), LIMITS).unwrap();
    assert_eq!(value(&mut taken), Ok(Value::Int(6)));
    let mut asked = kept.start(FUEL);
    answer(&mut asked, &mut host);
    assert_eq!(value(&mut asked), Ok(Value::Int(2)));
    // The refused reply left the first call waiting.
    machine.answer(&call, five(), LIMITS).unwrap();
    assert_eq!(value(&mut machine), Ok(Value::Int(6)));
    let late = machine.answer(&call, five(), LIMITS);
    assert_eq!(late, Err(RunError::InvalidCall));
}

/// A host that takes a call has no `HostCall` to ask for the type of a
/// resource result.
#[test]
fn a_host_makes_the_resource_it_replies_with() {
    let code = line(&mut session(), "use io\nio.open ()");
    let mut machine = begun(&code, FUEL);
    while !matches!(machine.next_stop(LIMITS).unwrap(), Stop::Request(_)) {}
    let kept = machine.checkpoint().unwrap();
    let view = machine.view().unwrap();
    let ty = ResourceType::registered(view.tables(), "io", "File").unwrap();
    drop(view);
    let call = machine.take_call(LIMITS).unwrap();
    let file = ResourceDomain::new().issue(&ty, Rc::from(&b"file"[..]));
    let reply = Reply::Value(Ok(file.clone()));
    machine.answer(&call, reply, LIMITS).unwrap();
    assert_eq!(value(&mut machine), Ok(file.clone()));
    // Recorded, it is taken again in a machine of the same session, and not
    // by another session over the same text.
    let mut again = kept.start(FUEL);
    let call = again.take_call(LIMITS).unwrap();
    again
        .answer(&call, Reply::Value(Ok(file.clone())), LIMITS)
        .unwrap();
    let other = line(&mut session(), "use io\nio.open ()");
    let mut machine = begun(&other, FUEL);
    while !matches!(machine.next_stop(LIMITS).unwrap(), Stop::Request(_)) {}
    let call = machine.take_call(LIMITS).unwrap();
    let refused = machine.answer(&call, Reply::Value(Ok(file)), LIMITS);
    assert_eq!(refused, Err(RunError::InvalidReply));
}

/// A reply that fails ends the run, and a kept value entered again has no
/// frames at all: in both, the result waits for the next stop.
#[test]
fn a_result_not_taken_yet_is_given_by_each_machine() {
    let code = line(&mut session(), "use io\nio.read ()");
    let mut machine = begun(&code, FUEL);
    while !matches!(machine.next_stop(LIMITS).unwrap(), Stop::Request(_)) {}
    let (call, _) = machine
        .dispatch(&mut Host::default(), LIMITS)
        .unwrap()
        .into_parts();
    let failed = Reply::Value(Err("no input".into()));
    machine.answer(&call, failed, LIMITS).unwrap();
    assert!(machine.frames().is_empty());
    let mut started = machine.checkpoint().unwrap().start(FUEL);
    let end = value(&mut machine);
    assert!(matches!(end, Err(Reason::Host(_))), "{end:?}");
    assert_eq!(value(&mut started), end);

    let code = line(&mut session(), "(1, 2)");
    let mut machine = begun(&code, FUEL);
    let pair = value(&mut machine).unwrap();
    let root = machine.retain_result().unwrap();
    machine.begin_root(&root, None, LIMITS).unwrap();
    let mut started = machine.checkpoint().unwrap().start(FUEL);
    assert!(started.retain_result().is_err(), "it was not given yet");
    assert_eq!(value(&mut started), Ok(pair.clone()));
    assert_eq!(value(&mut machine), Ok(pair));

    // A result that was given, and its root, belong to the machine that gave
    // it. A machine started later has neither.
    let root = started.retain_result().unwrap();
    let mut later = started.checkpoint().unwrap().start(FUEL);
    assert_eq!(later.next_stop(LIMITS), Err(RunError::InvalidCall));
    assert!(later.retain_result().is_err());
    let limits = TransferLimits::default();
    assert!(later.export(&root, limits).is_err());
    assert!(started.export(&root, limits).is_ok());
}

#[test]
fn a_run_ended_by_its_budget_goes_on_with_more() {
    let text = "[1, 2, 3, 4] | map (x => x * x) | sum";
    let code = line(&mut session(), text);
    let mut whole = begun(&code, None);
    assert_eq!(value(&mut whole), Ok(Value::Int(30)));
    let spent = whole.charged();

    let mut machine = begun(&code, Some(spent - 1));
    let mut kept = Vec::new();
    loop {
        kept.push(machine.checkpoint().unwrap());
        if let Stop::Done(end) = machine.next_stop(LIMITS).unwrap() {
            assert_eq!(end.unwrap_err().reason, Reason::Budget);
            break;
        }
    }
    assert!(machine.frames().is_empty());
    for kept in kept.iter().rev().filter(|kept| {
        // The last is taken after the run ended.
        !kept.start(None).frames().is_empty()
    }) {
        // What was spent before counts, so the whole run's charge is enough
        // and one less is not.
        let mut short = kept.start(Some(spent - 1));
        assert_eq!(value(&mut short), Err(Reason::Budget));
        let mut enough = kept.start(Some(spent));
        assert_eq!(value(&mut enough), Ok(Value::Int(30)));
        assert_eq!(enough.charged(), spent);
    }
}

#[test]
fn a_started_machine_runs_later_lines() {
    let mut source = session();
    let mut machine = CheckedMachine::new(offers(&ALL), FUEL);
    let empty = machine.checkpoint().unwrap();
    let first = line(&mut source, "use io\na = 1\nf = x => x + a");
    run(&mut machine, &first).unwrap();
    let idle = machine.checkpoint().unwrap();
    let second = line(&mut source, "c = (f 1) + (io.read ())");
    machine.begin(&second, LIMITS).unwrap();
    while !matches!(machine.next_stop(LIMITS).unwrap(), Stop::Request(_)) {}
    let waiting = machine.checkpoint().unwrap();
    answer(
        &mut machine,
        &mut Host {
            calls: 100,
            ..Host::default()
        },
    );
    value(&mut machine).unwrap();
    let third = line(&mut source, "c + (f 10)");
    assert_eq!(run(&mut machine, &third), Ok(Value::Int(114)));

    // From the call that waits, with another reply.
    let mut started = waiting.start(FUEL);
    value(&mut started).unwrap();
    assert_eq!(run(&mut started, &third), Ok(Value::Int(14)));
    // Between two lines, and before the first.
    let mut started = idle.start(FUEL);
    run(&mut started, &second).unwrap();
    assert_eq!(run(&mut started, &third), Ok(Value::Int(14)));
    let mut started = empty.start(FUEL);
    for code in [&first, &second] {
        run(&mut started, code).unwrap();
    }
    assert_eq!(run(&mut started, &third), Ok(Value::Int(14)));
    // The first machine still has its own value.
    assert_eq!(run(&mut machine, &third), Ok(Value::Int(114)));
}

/// A call into loaded code: the root is held by the run until it ends.
#[test]
fn a_called_function_goes_on_from_its_host_call() {
    let mut source = session();
    let mut machine = CheckedMachine::new(offers(&ALL), FUEL);
    let code = line(
        &mut source,
        "use io\nk = 5\nf: Integer -> Integer = n => n * (io.read ()) + k\nf",
    );
    run(&mut machine, &code).unwrap();
    let root = machine.retain_result().unwrap();
    machine
        .begin_root(&root, Some(Value::Int(10)), LIMITS)
        .unwrap();
    // Before the first step the entry is not in a frame yet.
    let first = machine.checkpoint().unwrap();
    while !matches!(machine.next_stop(LIMITS).unwrap(), Stop::Request(_)) {}
    let waiting = machine.checkpoint().unwrap();
    assert_eq!(value(&mut machine), Ok(Value::Int(15)));
    for kept in [first, waiting] {
        let mut started = kept.start(FUEL);
        assert_eq!(value(&mut started), Ok(Value::Int(15)));
        assert_eq!(started.charged(), machine.charged());
        let refused = started.run_root(&root, Some(Value::Int(1)), LIMITS);
        assert!(refused.is_err(), "the root is the first machine's");
    }
}

#[test]
fn the_setting_and_the_offers_are_those_of_the_checkpoint() {
    let text = "use net\n(net.tcp 1) + (net.tcp 2)";
    let code = line(&mut session(), text);
    // Without a proof a run may start that reaches a member with no offer.
    let machine = CheckedMachine::new(offers(&["read"]), FUEL).at_call();
    let mut started = machine.checkpoint().unwrap().start(FUEL);
    assert!(matches!(
        started.run(&code, LIMITS),
        Ok(Outcome::Request(_))
    ));
    let mut again = started.checkpoint().unwrap().start(FUEL);
    for machine in [&mut started, &mut again] {
        let refused = machine.dispatch(&mut Host::default(), LIMITS);
        assert!(matches!(refused, Err(RunError::MissingMember { .. })));
    }
    // A machine that proves its runs still does.
    let machine = CheckedMachine::new(offers(&["read"]), FUEL);
    let mut started = machine.checkpoint().unwrap().start(FUEL);
    let refused = started.run(&code, LIMITS);
    assert!(matches!(refused, Err(RunError::MissingMember { .. })));
    // Offers replaced later are not in an earlier checkpoint.
    let mut machine = CheckedMachine::new(offers(&ALL), FUEL);
    assert!(matches!(
        machine.run(&code, LIMITS),
        Ok(Outcome::Request(_))
    ));
    let kept = machine.checkpoint().unwrap();
    let fewer = offers(&["tcp"]);
    machine.replace_offers(Rc::clone(&fewer), LIMITS).unwrap();
    let reads = line(&mut session(), "use io\nio.read ()");
    for (machine, offered) in [
        (&mut machine.checkpoint().unwrap().start(FUEL), false),
        (&mut kept.start(FUEL), true),
        (&mut machine, false),
    ] {
        assert_eq!(value(machine), Ok(Value::Int(2003)));
        assert_eq!(machine.begin(&reads, LIMITS).is_ok(), offered);
    }
}

#[test]
fn a_run_of_an_external_engine_is_refused() {
    let mut source = session();
    let code = line(&mut source, "use io\nio.read ()");
    let mut machine = CheckedMachine::new(offers(&ALL), FUEL);
    let idle = machine.checkpoint().unwrap();
    machine
        .begin_external(&code, LIMITS, |_| Err::<Value, _>(()))
        .unwrap();
    assert!(matches!(machine.checkpoint(), Err(RunError::InvalidCall)));
    // An ordinary run replaces it.
    machine.begin(&code, LIMITS).unwrap();
    let mut started = machine.checkpoint().unwrap().start(FUEL);
    assert_eq!(value(&mut started), Ok(Value::Int(1)));
    let mut started = idle.start(FUEL);
    assert_eq!(run(&mut started, &code), Ok(Value::Int(1)));
}

/// The input is a value of the run like any other.
#[test]
fn an_input_goes_with_the_run() {
    let mut source = session();
    let code = line(
        &mut source,
        "use io\nadd: Integer -> Integer = n => n + (io.read ())\nadd",
    );
    let mut machine = CheckedMachine::new(offers(&ALL), FUEL);
    machine
        .begin_with_input_from(&code, LIMITS, |_| {
            Ok::<_, Infallible>(Value::Int(40))
        })
        .unwrap();
    let mut started = machine.checkpoint().unwrap().start(FUEL);
    assert_eq!(value(&mut machine), Ok(Value::Int(41)));
    assert_eq!(value(&mut started), Ok(Value::Int(41)));
}
