//! Run-entry bounds (C9 D1, D2): every entry taking `RunLimits` pays each
//! counter on its own fresh meter, inclusively and before any effect.
use super::{
    test_host::{declarations, profile, Host, CB, GEN, IO, NET},
    CallId, CheckedMachine, RunError,
};
use crate::{
    admission::{
        producer::{CheckedSession, Executable},
        profile::{Entry, Profile, Transport},
        Charges, Interface, Limits, ProducerLimits, ProfileLimits, RunBound,
        RunLimits,
    },
    embed::{Outcome, Reply},
    value::Value,
    vm::{Fault, Machine, Stop},
};
use alloc::{format, rc::Rc, string::String, vec, vec::Vec};

const ALL: &[(&str, &str)] =
    &[("io", IO), ("net", NET), ("cb", CB), ("gen", GEN)];
const MEMBERS: &[&str] = &["read", "tcp", "give", "echo"];
const MAKE: &str = "use net\nmake: Integer -> (Integer -> Integer) = k => (x => net.tcp (x + k))\nmake 7";
const READS: &str = "use io\n(io.read ()) + (io.read ())";
const APPLY: &str =
    "use io\napply: (Integer -> Integer) -> Integer = g => g (io.read ())\napply";
const GIVE: &str = "use cb\nrun: ((Integer -> Integer) * Integer) -> Integer = (f, n) => f n\nrun (cb.give ())";
/// Four retained generic relays defer eight transports to every `echo`
/// call: each later step pays more lookup than a value reply's own gate.
const ECHOES: &str = "use gen\nr1: a -> a = v => gen.echo v\nr2: a -> a = v => gen.echo v\nr3: a -> a = v => gen.echo v\nr4: a -> a = v => gen.echo v\n(r1, r2, r3, r4, (gen.echo 1) + (gen.echo 2))";
const GENEROUS: RunLimits = RunLimits {
    nodes: 1_000_000,
    edges: 4_000_000,
    members: 65_536,
    work: 100_000_000,
};

type Owner = CheckedMachine<'static, Host, Reply>;
type Run = Outcome<Result<Value, Fault>>;

fn session(modules: &[(&str, &str)]) -> CheckedSession {
    CheckedSession::new(
        declarations(modules),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}
fn checked(source: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    report.executable().unwrap().clone()
}
fn dispatch(owner: &mut Owner, host: &mut Host) -> (CallId, Reply) {
    owner.dispatch(host, GENEROUS).unwrap().into_parts()
}
/// Step a begun run to its next owed call.
fn request(owner: &mut Owner) {
    loop {
        match owner.next_stop(GENEROUS).unwrap() {
            Stop::Request(_) => return,
            Stop::Done(result) => panic!("the run asks the Host: {result:?}"),
            _ => (),
        }
    }
}
/// Serve every request of a run that stopped at `outcome`.
fn finish(owner: &mut Owner, host: &mut Host, mut outcome: Run) -> Run {
    while let Outcome::Request(_) = outcome {
        let (call, reply) = dispatch(owner, host);
        outcome = owner.reply(&call, reply, GENEROUS).unwrap();
    }
    outcome
}

/// Everything a refusal must leave intact: the whole legacy Machine
/// (waiting, stops, caches), its fuel, the owed call, the profile, and the
/// installed run's epoch, catalog and bindings.
fn state(owner: &Owner) -> String {
    let owed = owner
        .owed
        .as_ref()
        .map(|owed| (owed.call.clone(), owed.request.clone(), owed.dispatched));
    let installed = owner.installed.as_ref().map(|installed| {
        (
            installed.run,
            installed.epoch,
            Rc::as_ptr(&installed.catalog) as usize,
            Rc::as_ptr(&installed.profile).cast::<()>() as usize,
            format!("{:?} {:?}", installed.hosts, installed.natives),
            installed.deferred.len(),
            installed.replies.len(),
        )
    });
    format!(
        "{:?}\nfuel {}\nowed {owed:?}\nprofile {:?}\ninstalled {installed:?}",
        owner.machine,
        owner.machine.charged(),
        Rc::as_ptr(&owner.profile).cast::<()>() as usize,
    )
}

/// The checked lines every row draws on, from one producer.
struct Fixture {
    make: Executable,
    reads: Executable,
    apply: Executable,
    give: Executable,
    echoes: Executable,
    profile: Rc<Profile<'static, Host, Reply>>,
    /// An equal but distinct profile, for `replace_profile`.
    other: Rc<Profile<'static, Host, Reply>>,
}
impl Fixture {
    fn new() -> Self {
        let mut source = session(ALL);
        Self {
            make: checked(&mut source, MAKE),
            reads: checked(&mut source, READS),
            apply: checked(&mut source, APPLY),
            give: checked(&mut source, GIVE),
            echoes: checked(&mut source, ECHOES),
            profile: profile(ALL, MEMBERS, None),
            other: profile(ALL, MEMBERS, None),
        }
    }
    /// A machine that ran `make`, holding its genuine tcp callback.
    fn machine(&self) -> Case {
        let mut owner = CheckedMachine::new(Rc::clone(&self.profile), None);
        let mut host = Host::default();
        let made = owner.run(&self.make, GENEROUS).unwrap();
        let Outcome::Done(Ok(callback)) = finish(&mut owner, &mut host, made)
        else {
            panic!("a genuine callback")
        };
        host.callback = Some(callback.clone());
        Case {
            owner,
            host,
            callback,
            owed: None,
        }
    }
    /// `READS` paused at its first, dispatched `read`.
    fn paused(&self) -> Case {
        let mut case = self.machine();
        assert!(matches!(
            case.owner.run(&self.reads, GENEROUS),
            Ok(Outcome::Request(_))
        ));
        case.owed = Some(dispatch(&mut case.owner, &mut case.host));
        case
    }
    /// `code` begun (with `input`) and stepped to its first owed call,
    /// which is dispatched when `dispatched`.
    fn owing(&self, code: &Executable, input: bool, dispatched: bool) -> Case {
        let mut case = self.machine();
        let begun = if input {
            case.owner
                .begin_with_input(code, case.callback.clone(), GENEROUS)
        } else {
            case.owner.begin(code, GENEROUS)
        };
        begun.unwrap();
        request(&mut case.owner);
        if dispatched {
            case.owed = Some(dispatch(&mut case.owner, &mut case.host));
        }
        case
    }
}
struct Case {
    owner: Owner,
    host: Host,
    callback: Value,
    owed: Option<(CallId, Reply)>,
}

/// One C7 entry, its starting state and its accepted outcome, rendered.
struct Row {
    entry: &'static str,
    setup: fn(&Fixture) -> Case,
    attempt: fn(&Fixture, &mut Case, RunLimits) -> Result<String, RunError>,
}
fn run_outcome(outcome: Result<Run, RunError>) -> Result<String, RunError> {
    outcome.map(|outcome| format!("{outcome:?}"))
}
fn owed(case: &Case) -> (CallId, Reply) {
    case.owed.clone().expect("a dispatched call")
}
fn rows() -> Vec<Row> {
    vec![
        Row {
            entry: "run",
            setup: Fixture::paused,
            attempt: |fx, case, limits| {
                run_outcome(case.owner.run(&fx.reads, limits))
            },
        },
        Row {
            entry: "run_with_input",
            setup: Fixture::paused,
            attempt: |fx, case, limits| {
                let input = case.callback.clone();
                run_outcome(case.owner.run_with_input(&fx.apply, input, limits))
            },
        },
        Row {
            entry: "begin",
            setup: Fixture::paused,
            attempt: |fx, case, limits| {
                case.owner.begin(&fx.reads, limits).map(|()| String::new())
            },
        },
        Row {
            entry: "begin_with_input",
            setup: Fixture::paused,
            attempt: |fx, case, limits| {
                let input = case.callback.clone();
                case.owner
                    .begin_with_input(&fx.apply, input, limits)
                    .map(|()| String::new())
            },
        },
        Row {
            entry: "next_stop",
            setup: |fx| {
                let mut case = fx.machine();
                case.owner.begin(&fx.echoes, GENEROUS).unwrap();
                case
            },
            attempt: |_, case, limits| {
                case.owner.next_stop(limits).map(|stop| format!("{stop:?}"))
            },
        },
        Row {
            entry: "dispatch",
            setup: |fx| fx.owing(&fx.echoes, false, false),
            attempt: |_, case, limits| {
                let (_, reply) =
                    case.owner.dispatch(&mut case.host, limits)?.into_parts();
                Ok(format!("{reply:?}"))
            },
        },
        Row {
            entry: "answer (value)",
            setup: |fx| fx.owing(&fx.echoes, false, true),
            attempt: |_, case, limits| {
                let (call, reply) = owed(case);
                case.owner
                    .answer(&call, reply, limits)
                    .map(|()| String::new())
            },
        },
        Row {
            entry: "reply (value)",
            setup: |fx| fx.owing(&fx.echoes, false, true),
            attempt: |_, case, limits| {
                let (call, reply) = owed(case);
                run_outcome(case.owner.reply(&call, reply, limits))
            },
        },
        Row {
            entry: "answer (callback)",
            setup: |fx| fx.owing(&fx.give, false, true),
            attempt: |_, case, limits| {
                let (call, reply) = owed(case);
                case.owner
                    .answer(&call, reply, limits)
                    .map(|()| String::new())
            },
        },
        Row {
            entry: "reply (callback)",
            setup: |fx| fx.owing(&fx.give, false, true),
            attempt: |_, case, limits| {
                let (call, reply) = owed(case);
                run_outcome(case.owner.reply(&call, reply, limits))
            },
        },
        Row {
            entry: "replace_profile",
            setup: |fx| fx.owing(&fx.apply, true, true),
            attempt: |fx, case, limits| {
                case.owner
                    .replace_profile(Rc::clone(&fx.other), limits)
                    .map(|()| String::new())
            },
        },
    ]
}

fn cap(limits: RunLimits, bound: RunBound, value: u64) -> RunLimits {
    let size = usize::try_from(value).unwrap();
    match bound {
        RunBound::Nodes => RunLimits {
            nodes: size,
            ..limits
        },
        RunBound::Edges => RunLimits {
            edges: size,
            ..limits
        },
        RunBound::Members => RunLimits {
            members: size,
            ..limits
        },
        RunBound::Work => RunLimits {
            work: value,
            ..limits
        },
    }
}
fn required(used: Charges, bound: RunBound) -> u64 {
    match bound {
        RunBound::Nodes => used.nodes as u64,
        RunBound::Edges => used.edges as u64,
        RunBound::Members => used.members as u64,
        RunBound::Work => used.work,
    }
}

#[test]
fn each_run_cap_zero_exact_one_less_with_others_generous() {
    extern crate std;
    let fx = Fixture::new();
    for row in rows() {
        // The requirement, measured with generous limits on a fresh case.
        let mut case = (row.setup)(&fx);
        case.owner.peak.set(Charges::default());
        let generous = (row.attempt)(&fx, &mut case, GENEROUS)
            .unwrap_or_else(|error| panic!("{}: {error:?}", row.entry));
        let accepted = state(&case.owner);
        let used = case.owner.peak.get();
        std::eprintln!(
            "BOUNDS {} nodes={} edges={} members={} work={}",
            row.entry,
            used.nodes,
            used.edges,
            used.members,
            used.work
        );
        for bound in [
            RunBound::Nodes,
            RunBound::Edges,
            RunBound::Members,
            RunBound::Work,
        ] {
            let need = required(used, bound);
            let mut tried = Vec::new();
            for value in [0, need, need.saturating_sub(1)] {
                if tried.contains(&value) {
                    continue;
                }
                tried.push(value);
                let label =
                    format!("{} {bound:?}={value} (need {need})", row.entry);
                let mut case = (row.setup)(&fx);
                let before = state(&case.owner);
                let limits = cap(GENEROUS, bound, value);
                let outcome = (row.attempt)(&fx, &mut case, limits);
                if value >= need {
                    // Exact (or a zero requirement) accepts like generous.
                    assert_eq!(outcome.as_ref(), Ok(&generous), "{label}");
                    assert_eq!(state(&case.owner), accepted, "{label}");
                } else {
                    assert!(
                        matches!(outcome, Err(RunError::LimitExceeded { bound: b, .. }) if b == bound),
                        "{label}: {outcome:?}"
                    );
                    assert_eq!(state(&case.owner), before, "{label}");
                    // The refused case still accepts generously afterwards.
                    assert_eq!(
                        (row.attempt)(&fx, &mut case, GENEROUS).as_ref(),
                        Ok(&generous),
                        "{label}: retry"
                    );
                }
            }
        }
    }
}

/// `depth` levels of `Vec`, each sharing one child twice, over `leaf`: a
/// DAG of 2^depth logical leaves in `depth + 1` allocations.
fn shared_dag(depth: usize, leaf: Value) -> (String, Value) {
    let mut ty = String::from("(Integer -> Integer)");
    let mut value = leaf;
    for _ in 0..depth {
        ty = format!("Vec<{ty}>");
        value = Value::Seq(Rc::new(vec![value.clone(), value]));
    }
    (ty, value)
}
/// The `ALL` header plus `dag.tree`, whose handler answers `tree` (with
/// the Value transport) and whose `tcp` adds 1000.
fn dag_profile(dag: &str, tree: Value) -> Rc<Profile<'static, Host, Reply>> {
    let mut modules = ALL.to_vec();
    modules.push(("dag", dag));
    let interface =
        Interface::check(&declarations(&modules), &[], Limits::default())
            .unwrap();
    let selector = |name: &str| {
        interface
            .members()
            .iter()
            .position(|source| {
                source.member.name == name
                    && source.member.origin != crate::resolve::Origin::Prelude
            })
            .and_then(|selector| interface.provider(selector))
            .unwrap()
    };
    let entries = vec![
        Entry::new(
            selector("tcp"),
            Transport::Scalar,
            |host: &mut Host,
             call: crate::admission::profile::Invocation<'_>| {
                host.tcp += 1;
                match call.arguments() {
                    [Value::Int(port)] => {
                        Reply::Value(Ok(Value::Int(port + 1000)))
                    }
                    _ => {
                        Reply::Value(Err(String::from("tcp takes one Integer")))
                    }
                }
            },
        ),
        Entry::new(
            selector("read"),
            Transport::Scalar,
            |host: &mut Host, _| {
                host.reads += 1;
                Reply::Value(Ok(Value::Int(host.reads)))
            },
        ),
        Entry::new(
            selector("tree"),
            Transport::Value,
            move |_: &mut Host, _| Reply::Value(Ok(tree.clone())),
        ),
    ];
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}
/// Serve every request of `outcome`, replying with `limits`; Limit
/// refusals are returned, any panic fails the test.
fn served(
    owner: &mut Owner,
    host: &mut Host,
    mut outcome: Run,
    limits: RunLimits,
) -> Result<Run, RunError> {
    while let Outcome::Request(_) = outcome {
        let (call, reply) = owner.dispatch(host, limits)?.into_parts();
        outcome = owner.reply(&call, reply, limits)?;
    }
    Ok(outcome)
}

#[test]
#[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn recursive_and_shared_dag_programs_limit_without_panic_at_run() {
    const DEPTH: usize = 40;
    let mut source = session(ALL);
    // Recursion in the run's own code, in an input callback and in a reply
    // callback: the graph's recursive contexts terminate.
    let count = checked(
        &mut source,
        "use io\ncount: Integer -> Integer = n => if n == 0 { io.read () } else { count (n - 1) }\ncount 50",
    );
    let spin = checked(
        &mut source,
        "use net\nspin: Integer -> Integer = n => if n == 0 { net.tcp n } else { spin (n - 1) }\nspin",
    );
    let apply = checked(&mut source, APPLY);
    let give = checked(&mut source, GIVE);
    let mut owner =
        CheckedMachine::new(profile(ALL, MEMBERS, None), Some(1_000_000));
    let mut host = Host::default();
    let ran = owner.run(&count, GENEROUS).unwrap();
    assert_eq!(
        finish(&mut owner, &mut host, ran),
        Outcome::Done(Ok(Value::Int(1)))
    );
    let ran = owner.run(&spin, GENEROUS).unwrap();
    let Outcome::Done(Ok(spin)) = finish(&mut owner, &mut host, ran) else {
        panic!("a genuine recursive callback")
    };
    let ran = owner
        .run_with_input(&apply, spin.clone(), GENEROUS)
        .unwrap();
    assert_eq!(
        finish(&mut owner, &mut host, ran),
        Outcome::Done(Ok(Value::Int(1000)))
    );
    host.callback = Some(spin.clone());
    let ran = owner.run(&give, GENEROUS).unwrap();
    assert_eq!(
        finish(&mut owner, &mut host, ran),
        Outcome::Done(Ok(Value::Int(1000)))
    );
    // Starved, each of these refuses with Limit and leaves the machine.
    let before = state(&owner);
    for bound in [
        RunBound::Nodes,
        RunBound::Edges,
        RunBound::Members,
        RunBound::Work,
    ] {
        // One Host member costs less than three member units.
        let small = if bound == RunBound::Members { 0 } else { 3 };
        let starved = cap(GENEROUS, bound, small);
        for refused in [
            owner.run(&count, starved),
            owner.run_with_input(&apply, spin.clone(), starved),
            owner.run(&give, starved),
        ] {
            assert!(
                matches!(refused, Err(RunError::LimitExceeded { bound: b, .. }) if b == bound),
                "{bound:?}: {refused:?}"
            );
            assert_eq!(state(&owner), before, "{bound:?}");
        }
    }
    // A reply carrying the recursive callback, starved, keeps its call.
    let ran = owner.run(&give, GENEROUS).unwrap();
    assert!(matches!(ran, Outcome::Request(_)));
    let (call, reply) = dispatch(&mut owner, &mut host);
    let before = state(&owner);
    let refused =
        owner.reply(&call, reply.clone(), cap(GENEROUS, RunBound::Work, 3));
    assert!(
        matches!(
            refused,
            Err(RunError::LimitExceeded {
                bound: RunBound::Work,
                ..
            })
        ),
        "{refused:?}"
    );
    assert_eq!(state(&owner), before);
    let next = owner.reply(&call, reply, GENEROUS).unwrap();
    assert_eq!(
        served(&mut owner, &mut host, next, GENEROUS),
        Ok(Outcome::Done(Ok(Value::Int(1000))))
    );

    // A wide shared DAG of recursive callbacks, as input and as a reply:
    // 2^40 logical leaves, one allocation per level.
    let (ty, _) = shared_dag(DEPTH, Value::Unit);
    let dag = format!("pub tree: () -> {ty}");
    let mut source = session(&[ALL, &[("dag", dag.as_str())]].concat());
    let spin = checked(
        &mut source,
        "use net\nspin: Integer -> Integer = n => if n == 0 { net.tcp n } else { spin (n - 1) }\nspin",
    );
    let sized = checked(
        &mut source,
        &format!("use io\nsize: {ty} -> Integer = xs => 1\nsize"),
    );
    let replied = checked(
        &mut source,
        &format!(
            "use dag\nsize: {ty} -> Integer = xs => 1\nsize (dag.tree ())"
        ),
    );
    let mut owner =
        CheckedMachine::new(dag_profile(&dag, Value::Unit), Some(1_000_000));
    let ran = owner.run(&spin, GENEROUS).unwrap();
    let Outcome::Done(Ok(spin)) = finish(&mut owner, &mut host, ran) else {
        panic!("a genuine recursive callback")
    };
    let (_, tree) = shared_dag(DEPTH, spin);
    owner.profile = dag_profile(&dag, tree.clone());
    // Paid per allocation, the DAG fits the default quotas (2^40 leaves
    // would not); starved, it refuses with Limit and leaves the machine.
    let before = state(&owner);
    let starved = cap(GENEROUS, RunBound::Work, 3);
    let refused = owner.run_with_input(&sized, tree.clone(), starved);
    assert!(
        matches!(
            refused,
            Err(RunError::LimitExceeded {
                bound: RunBound::Work,
                ..
            })
        ),
        "{refused:?}"
    );
    assert_eq!(state(&owner), before);
    assert_eq!(
        owner.run_with_input(&sized, tree, GENEROUS),
        Ok(Outcome::Done(Ok(Value::Int(1))))
    );
    let ran = owner.run(&replied, GENEROUS).unwrap();
    assert!(matches!(ran, Outcome::Request(_)), "{ran:?}");
    let (call, reply) = dispatch(&mut owner, &mut host);
    let before = state(&owner);
    let refused = owner.reply(&call, reply.clone(), starved);
    assert!(
        matches!(
            refused,
            Err(RunError::LimitExceeded {
                bound: RunBound::Work,
                ..
            })
        ),
        "{refused:?}"
    );
    assert_eq!(state(&owner), before);
    assert_eq!(
        owner.reply(&call, reply, GENEROUS),
        Ok(Outcome::Done(Ok(Value::Int(1))))
    );
}

#[test]
fn refused_run_retried_with_exact_limits_matches_the_ordinary_machine() {
    let mut source = session(ALL);
    let code = checked(&mut source, READS);
    let fuel = Some(1_000_000);
    let profile = profile(ALL, MEMBERS, None);
    // The run's exact requirement, measured on a separate machine.
    let mut probe = CheckedMachine::new(Rc::clone(&profile), fuel);
    let first = probe.run(&code, GENEROUS).unwrap();
    assert!(matches!(first, Outcome::Request(_)), "{first:?}");
    let used = probe.peak.get();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    let mut owner = CheckedMachine::new(Rc::clone(&profile), fuel);
    let before = state(&owner);
    for bound in [
        RunBound::Nodes,
        RunBound::Edges,
        RunBound::Members,
        RunBound::Work,
    ] {
        let less = cap(exact, bound, required(used, bound) - 1);
        let refused = owner.run(&code, less);
        assert!(
            matches!(refused, Err(RunError::LimitExceeded { bound: b, .. }) if b == bound),
            "{bound:?}: {refused:?}"
        );
        assert_eq!(state(&owner), before, "{bound:?}");
    }
    // The same machine, retried with the exact limits, runs like the
    // ordinary Machine: every outcome and the VM fuel agree.
    let mut control = Machine::new(fuel);
    let mut legacy = control.run(&code.0.program);
    let mut outcome = owner.run(&code, exact).unwrap();
    let (mut mine, mut served) = (Host::default(), Host::default());
    loop {
        assert_eq!(outcome, legacy);
        assert_eq!(owner.machine.charged(), control.charged(), "VM fuel");
        let Outcome::Request(request) = &legacy else {
            break;
        };
        let reply = super::test_host::dispatch(
            &profile,
            &mut served,
            &control,
            request,
        );
        legacy = control.reply(&code.0.program, reply);
        let (call, reply) = dispatch(&mut owner, &mut mine);
        outcome = owner.reply(&call, reply, GENEROUS).unwrap();
    }
    assert_eq!(outcome, Outcome::Done(Ok(Value::Int(3))));
    assert_eq!(mine.reads, served.reads);
}
