//! Checked machine-side `withdraw` (C1, C3, C7) and live lineage: a new
//! run of an older handle selects the newest compatible catalog, a paused
//! run keeps its own, and only an owner-bound joined line is withdrawn.
use super::{
    test_host::{declarations, profile, Host, CB, IO, NET},
    CallId, CheckedMachine, RunError,
};
use crate::{
    admission::{
        producer::{
            Catalog, CheckedAccepted, CheckedSession, CheckedWithdrawal,
            Executable, Space,
        },
        Limits, ProducerLimits, RunLimits,
    },
    embed::{Outcome, Reply, Request},
    value::Value,
    vm::{Fault, Machine},
};
use alloc::{format, rc::Rc, string::String, vec, vec::Vec};

const LAYOUT: &str = "pub type Empty<T,n>\npub value: Empty<Integer,3>";
const ALL: &[(&str, &str)] =
    &[("io", IO), ("net", NET), ("cb", CB), ("layout", LAYOUT)];
const GIVE: &str = "use cb\nrun: ((Integer -> Integer) * Integer) -> Integer = (f, n) => f n\nrun (cb.give ())";
const MAKE: &str = "use net\nmake: Integer -> (Integer -> Integer) = k => (x => net.tcp (x + k))\nmake 7";

type Owner = CheckedMachine<'static, Host, Reply>;
type Run = Outcome<Result<Value, Fault>>;

fn session() -> CheckedSession {
    CheckedSession::new(
        declarations(ALL),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}
fn line(
    source: &mut CheckedSession,
    text: &str,
) -> (Executable, CheckedAccepted) {
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    (
        report.executable().unwrap().clone(),
        report.accepted().unwrap().clone(),
    )
}
fn withdraw(
    source: &mut CheckedSession,
    accepted: &CheckedAccepted,
) -> CheckedWithdrawal {
    source.withdraw(accepted).unwrap().unwrap()
}
fn machine(registered: &[&str]) -> Owner {
    CheckedMachine::new(profile(ALL, registered, None), Some(1_000_000))
}
/// Serve every request of a run that stopped at `outcome`.
fn finish(owner: &mut Owner, host: &mut Host, mut outcome: Run) -> Run {
    while let Outcome::Request(_) = outcome {
        let (call, reply) = dispatch(owner, host);
        outcome = owner.reply(&call, reply, RunLimits::default()).unwrap();
    }
    outcome
}
fn dispatch(owner: &mut Owner, host: &mut Host) -> (CallId, Reply) {
    owner
        .dispatch(host, RunLimits::default())
        .unwrap()
        .into_parts()
}
fn run(owner: &mut Owner, host: &mut Host, code: &Executable) -> Run {
    let outcome = owner.run(code, RunLimits::default()).unwrap();
    finish(owner, host, outcome)
}
fn catalog(owner: &Owner) -> &Rc<Catalog> {
    &owner.installed.as_ref().unwrap().catalog
}
/// Everything a refused withdrawal must leave intact: the whole legacy
/// Machine (program, globals, caches, PCs, waiting, stops, fuel), the
/// owed call, and the installed catalog.
type State = (String, Option<(CallId, Request, bool)>, usize);
fn state(owner: &Owner) -> State {
    (
        format!("{:?}", owner.machine),
        owner.owed.as_ref().map(|owed| {
            (owed.call.clone(), owed.request.clone(), owed.dispatched)
        }),
        Rc::as_ptr(catalog(owner)) as usize,
    )
}
fn definition(code: &Executable, label: &str) -> usize {
    code.0
        .catalog
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == label)
        .unwrap()
}
fn meaning(catalog: &Catalog, label: &str) -> Option<usize> {
    catalog
        .tables
        .borrow()
        .meanings
        .iter()
        .position(|meaning| meaning.label == label)
}
/// The label of the meaning `slot` is fixed to in `catalog`, if fixed.
fn fixed(catalog: &Catalog, slot: usize) -> Option<String> {
    let tables = catalog.tables.borrow();
    match tables.session_meanings.get(slot)? {
        Some(crate::ir::Type::Meaning { index, .. }) => {
            Some(tables.meanings[*index].label.clone())
        }
        Some(other) => Some(format!("{other:?}")),
        None => None,
    }
}
fn weak_slot(code: &Executable) -> usize {
    code.0
        .catalog
        .tables
        .borrow()
        .session_meanings
        .iter()
        .position(Option::is_none)
        .expect("actual weak Session slot")
}
fn empty_seq(outcome: &Run) -> bool {
    matches!(outcome, Outcome::Done(Ok(Value::Seq(values))) if values.is_empty())
}

#[test]
fn older_getter_after_newer_setter_runs_latest_compatible() {
    let mut source = session();
    let (getter, _) =
        line(&mut source, "use io\n[empty] = [[]]\n(io.read (), empty)");
    let slot = weak_slot(&getter);
    let mut owner = machine(&["read"]);
    let mut host = Host::default();
    let first = owner.run(&getter, RunLimits::default()).unwrap();
    assert!(matches!(first, Outcome::Request(_)), "{first:?}");
    // A newer setter is published while the getter's run is paused.
    let (setter, _) = line(
        &mut source,
        "type Token: Default {}\nimpl Token: Default { default = Self {} }\nfixed: [Token; 0] = empty\nliteral: Token = Token {}\n()",
    );
    assert_eq!(fixed(&setter.0.catalog, slot).as_deref(), Some("Token"));
    assert_eq!(fixed(&getter.0.catalog, slot), None, "frozen old catalog");
    // The paused run keeps the catalog it was admitted with.
    let (call, reply) = dispatch(&mut owner, &mut host);
    assert!(Rc::ptr_eq(catalog(&owner), &getter.0.catalog));
    let done = owner.reply(&call, reply, RunLimits::default()).unwrap();
    let Outcome::Done(Ok(Value::Tuple(parts))) = &done else {
        panic!("the getter's value: {done:?}")
    };
    assert_eq!(parts[0], Value::Int(1));
    assert!(matches!(&parts[1], Value::Seq(values) if values.is_empty()));
    assert!(Rc::ptr_eq(catalog(&owner), &getter.0.catalog));
    // The setter runs, then the older getter: its new run selects the
    // newest compatible catalog, where the setter fixed the weak slot.
    assert_eq!(
        run(&mut owner, &mut host, &setter),
        Outcome::Done(Ok(Value::Unit))
    );
    assert!(Rc::ptr_eq(catalog(&owner), &setter.0.catalog));
    let again = run(&mut owner, &mut host, &getter);
    assert!(Rc::ptr_eq(catalog(&owner), &setter.0.catalog));
    assert!(Rc::ptr_eq(
        &owner.installed.as_ref().unwrap().code.0.catalog,
        &setter.0.catalog
    ));
    assert_eq!(fixed(catalog(&owner), slot).as_deref(), Some("Token"));
    let Outcome::Done(Ok(Value::Tuple(parts))) = &again else {
        panic!("the getter's value: {again:?}")
    };
    assert_eq!(parts[0], Value::Int(2));
    assert!(matches!(&parts[1], Value::Seq(values) if values.is_empty()));
    assert_eq!(host.reads, 2);
}

#[test]
fn weak_fix_withdraw_then_different_fix() {
    let mut source = session();
    let (getter, _) = line(&mut source, "[empty] = [[]]\nempty");
    let slot = weak_slot(&getter);
    let mut owner = machine(&[]);
    let mut host = Host::default();
    assert!(empty_seq(&run(&mut owner, &mut host, &getter)));
    let (first, accepted) = line(&mut source, "xs: [Integer; 0] = empty\nxs");
    assert!(empty_seq(&run(&mut owner, &mut host, &first)));
    assert_eq!(fixed(catalog(&owner), slot).as_deref(), Some("Integer"));
    // A control machine that joined the fix too, but is never withdrawn.
    let mut control = machine(&[]);
    assert!(empty_seq(&run(&mut control, &mut host, &getter)));
    assert!(empty_seq(&run(&mut control, &mut host, &first)));
    let withdrawal = withdraw(&mut source, &accepted);
    assert_eq!(fixed(&withdrawal.catalog, slot), None, "journal restored");
    owner.withdraw(&withdrawal).unwrap();
    assert!(Rc::ptr_eq(catalog(&owner), &withdrawal.catalog));
    assert!(Rc::ptr_eq(
        &owner.machine.program().unwrap().tables,
        &withdrawal.catalog.tables
    ));
    assert_eq!(fixed(catalog(&owner), slot), None);
    let (second, _) = line(&mut source, "ys: [String; 0] = empty\nys");
    let index = definition(&second, "ys");
    assert_eq!(index, definition(&first, "xs"), "numeric index reused");
    assert_ne!(
        second.0.catalog.generations.get(Space::Definition, index),
        first.0.catalog.generations.get(Space::Definition, index),
        "fresh creation generation"
    );
    assert!(empty_seq(&run(&mut owner, &mut host, &second)));
    assert_eq!(fixed(catalog(&owner), slot).as_deref(), Some("String"));
    // Without the machine-side withdrawal the reused index is stale.
    let before = format!("{:?}", control.machine);
    assert!(matches!(
        control.run(&second, RunLimits::default()),
        Err(RunError::StaleContext { .. })
    ));
    assert_eq!(format!("{:?}", control.machine), before);
    // The older getter now runs in the differently fixed catalog.
    assert!(empty_seq(&run(&mut owner, &mut host, &getter)));
    assert!(Rc::ptr_eq(catalog(&owner), &second.0.catalog));
}

#[test]
fn shape_completion_undo_refill_index_reuse_keeps_live_prefix() {
    let mut source = session();
    let (prefix, _) =
        line(&mut source, "f: Integer -> Integer = x => x + 1\nf 1");
    assert_eq!(meaning(&prefix.0.catalog, "Empty"), None);
    let mut owner = machine(&[]);
    let mut host = Host::default();
    assert_eq!(
        run(&mut owner, &mut host, &prefix),
        Outcome::Done(Ok(Value::Int(2)))
    );
    let f = definition(&prefix, "f");
    let body = owner.machine.program().unwrap().definitions[f].unwrap();
    let (completed, accepted) = line(
        &mut source,
        "use layout\nh: layout.Empty<Integer,3> -> Integer = e => f 5\nf 2",
    );
    let shape = meaning(&completed.0.catalog, "Empty").expect("completed");
    assert_eq!(
        run(&mut owner, &mut host, &completed),
        Outcome::Done(Ok(Value::Int(3)))
    );
    let withdrawal = withdraw(&mut source, &accepted);
    assert_eq!(meaning(&withdrawal.catalog, "Empty"), None, "rolled back");
    owner.withdraw(&withdrawal).unwrap();
    assert_eq!(meaning(catalog(&owner), "Empty"), None);
    let (refilled, _) = line(
        &mut source,
        "use layout\nk: layout.Empty<String,4> -> Integer = e => f 9\nf 3",
    );
    assert_eq!(meaning(&refilled.0.catalog, "Empty"), Some(shape));
    assert_ne!(
        refilled.0.catalog.generations.get(Space::Meaning, shape),
        completed.0.catalog.generations.get(Space::Meaning, shape),
        "the refilled shape is a fresh creation"
    );
    let index = definition(&refilled, "k");
    assert_eq!(index, definition(&completed, "h"), "numeric index reused");
    assert_eq!(
        run(&mut owner, &mut host, &refilled),
        Outcome::Done(Ok(Value::Int(4)))
    );
    // The live prefix keeps its retained body and its original owner.
    let program = owner.machine.program().unwrap();
    assert_eq!(program.definitions[f], Some(body));
    assert!(Rc::ptr_eq(
        &owner.installed.as_ref().unwrap().bodies[body],
        &prefix.0.catalog
    ));
    assert_eq!(
        run(&mut owner, &mut host, &prefix),
        Outcome::Done(Ok(Value::Int(2)))
    );
}

#[test]
fn foreign_or_duplicate_withdrawal_is_invalid() {
    let base = "f: Integer -> Integer = x => x + 1\nf 1";
    let next = "g: Integer -> Integer = x => f (x * 2)\ng 3";
    let mut source = session();
    let (prefix, _) = line(&mut source, base);
    let mut owner = machine(&[]);
    let mut host = Host::default();
    // No installed run: nothing was joined.
    let (_, unrun) = line(&mut source, next);
    let never = withdraw(&mut source, &unrun);
    assert_eq!(owner.withdraw(&never), Err(RunError::InvalidWithdrawal));
    assert_eq!(
        run(&mut owner, &mut host, &prefix),
        Outcome::Done(Ok(Value::Int(2)))
    );
    // A published and withdrawn line this machine never joined.
    let before = state(&owner);
    for _ in 0..2 {
        assert_eq!(owner.withdraw(&never), Err(RunError::InvalidWithdrawal));
        assert_eq!(state(&owner), before);
    }
    let (joined, accepted) = line(&mut source, next);
    assert_eq!(
        run(&mut owner, &mut host, &joined),
        Outcome::Done(Ok(Value::Int(7)))
    );
    // A foreign producer's ticket for an equal line.
    let mut other = session();
    line(&mut other, base);
    let (_, foreign) = line(&mut other, next);
    let foreign = withdraw(&mut other, &foreign);
    let withdrawal = withdraw(&mut source, &accepted);
    assert_eq!(foreign.original, withdrawal.original, "an equal cut");
    let before = state(&owner);
    for _ in 0..2 {
        assert_eq!(owner.withdraw(&foreign), Err(RunError::InvalidWithdrawal));
        assert_eq!(state(&owner), before);
    }
    // The genuine ticket applies exactly once.
    owner.withdraw(&withdrawal).unwrap();
    let after = state(&owner);
    assert_ne!(after, before);
    for _ in 0..2 {
        assert_eq!(
            owner.withdraw(&withdrawal),
            Err(RunError::InvalidWithdrawal)
        );
        assert_eq!(state(&owner), after);
    }
    // A machine that never ran anything refuses it too.
    let mut fresh = machine(&[]);
    assert_eq!(
        fresh.withdraw(&withdrawal),
        Err(RunError::InvalidWithdrawal)
    );
    assert!(fresh.installed.is_none());
}

#[test]
fn withdraw_while_owed_is_refused_and_keeps_the_owed_call() {
    let mut source = session();
    let (make, _) = line(&mut source, MAKE);
    let mut owner = machine(&["give", "tcp"]);
    let Outcome::Done(Ok(callback)) =
        run(&mut owner, &mut Host::default(), &make)
    else {
        panic!("a genuine callback")
    };
    let (give, accepted) = line(&mut source, GIVE);
    let mut host = Host {
        callback: Some(callback),
        ..Host::default()
    };
    let first = owner.run(&give, RunLimits::default()).unwrap();
    assert!(matches!(first, Outcome::Request(_)), "{first:?}");
    // The source line is withdrawn while its run is paused.
    let withdrawal = withdraw(&mut source, &accepted);
    let mut answer = None;
    for dispatched in [false, true] {
        if dispatched {
            answer = Some(dispatch(&mut owner, &mut host));
        }
        let before = state(&owner);
        for _ in 0..2 {
            assert_eq!(owner.withdraw(&withdrawal), Err(RunError::RunPaused));
            assert_eq!(state(&owner), before);
        }
    }
    // The callable reply is gated in the paused run's own catalog, not in
    // the newer withdrawal catalog that no longer has this line.
    let (call, reply) = answer.unwrap();
    let outcome = owner.reply(&call, reply, RunLimits::default()).unwrap();
    assert!(Rc::ptr_eq(catalog(&owner), &give.0.catalog));
    assert_eq!(
        finish(&mut owner, &mut host, outcome),
        Outcome::Done(Ok(Value::Int(1012)))
    );
    // Once the run ended the same ticket applies, and the line's index is
    // free for a different body.
    owner.withdraw(&withdrawal).unwrap();
    let (changed, _) = line(&mut source, &GIVE.replace("f n", "f (n + 1)"));
    assert_eq!(definition(&changed, "run"), definition(&give, "run"));
    assert_eq!(
        run(&mut owner, &mut host, &changed),
        Outcome::Done(Ok(Value::Int(1013)))
    );
    assert_eq!(host.tcp, 2);
}

/// Serve `program` on the ordinary Machine, recording every stop.
fn ordinary(
    control: &mut Machine,
    host: &mut Host,
    program: &crate::mir::Program,
    served: &crate::admission::profile::Profile<'_, Host, Reply>,
) -> Vec<(Run, u64)> {
    let mut outcome = control.run(program);
    let mut stops = vec![(outcome.clone(), control.charged())];
    while let Outcome::Request(request) = &outcome {
        let reply = super::test_host::dispatch(served, host, control, request);
        outcome = control.reply(program, reply);
        stops.push((outcome.clone(), control.charged()));
    }
    stops
}
/// Serve a checked line on the checked machine, recording every stop.
fn checked(
    owner: &mut Owner,
    host: &mut Host,
    code: &Executable,
) -> Vec<(Run, u64)> {
    let mut outcome = owner.run(code, RunLimits::default()).unwrap();
    let mut stops = vec![(outcome.clone(), owner.machine.charged())];
    while let Outcome::Request(_) = outcome {
        let (call, reply) = dispatch(owner, host);
        outcome = owner.reply(&call, reply, RunLimits::default()).unwrap();
        stops.push((outcome.clone(), owner.machine.charged()));
    }
    stops
}

#[test]
fn session_line_withdraw_rerun_matches_the_ordinary_session() {
    let lines = [
        "use io\nf: Integer -> Integer = x => x + (io.read ())\nf 1",
        "g: Integer -> Integer = x => f (x * 2)\ng 3",
        "g: Integer -> Integer = x => f (x * 3)\ng 3",
        "(f 10, g 4)",
        "use io\n(io.read ()) + 1",
    ];
    let fuel = Some(1_000_000);
    let mut source = session();
    let mut owner = machine(&["read"]);
    let mut host = Host::default();
    // The ordinary Machine runs the same checked programs, and the
    // ordinary Session with its own compiled lines gives the same values.
    let mut control = Machine::new(fuel);
    let mut served = Host::default();
    let mut ordinary_session = crate::session::Session::new(declarations(ALL));
    let mut legacy = Machine::new(fuel);
    let mut legacy_host = Host::default();
    let served_profile = profile(ALL, &["read"], None);
    for (index, text) in lines.iter().enumerate() {
        let (code, accepted) = line(&mut source, text);
        let Outcome::Done(report) = ordinary_session.line(text) else {
            panic!("ordinary line")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let program = crate::compile::compile(report.unit.as_ref().unwrap());
        let stops = checked(&mut owner, &mut host, &code);
        assert_eq!(
            stops,
            ordinary(
                &mut control,
                &mut served,
                &code.0.program,
                &served_profile
            ),
            "{text}"
        );
        // Identity lookups cost the same in the checked machine's dense
        // cache as in the legacy Session's sparse one, so fuel agrees too.
        assert_eq!(
            stops,
            ordinary(&mut legacy, &mut legacy_host, &program, &served_profile),
            "{text}"
        );
        if index == 1 {
            // The second line is taken back on every path and redone.
            let withdrawal = withdraw(&mut source, &accepted);
            let removed =
                ordinary_session.withdraw(report.accepted.unwrap()).unwrap();
            assert_eq!(withdrawal.original, removed);
            owner.withdraw(&withdrawal).unwrap();
            control.withdraw(&withdrawal.original);
            legacy.withdraw(&removed);
            assert_eq!(owner.machine.charged(), control.charged());
            assert_eq!(owner.machine.charged(), legacy.charged());
        }
    }
    assert_eq!(owner.machine.charged(), control.charged());
    assert_eq!(owner.machine.charged(), legacy.charged());
    assert_eq!((host.reads, served.reads, legacy_host.reads), (6, 6, 6));
}

#[test]
fn many_resource_types_price_the_checked_run_like_the_ordinary_one() {
    use core::fmt::Write as _;
    let mut header = String::new();
    for index in 0..10 {
        writeln!(header, "pub type resource R{index}").unwrap();
    }
    // `keep` puts every resource meaning into the line's tables.
    header.push_str(concat!(
        "pub open: () -> R0\n",
        "pub keep: (R1 * R2 * R3 * R4 * R5 * R6 * R7 * R8 * R9) -> ()",
    ));
    let modules = [("many", header.as_str())];
    let text = "use many\nkeep = many.keep\nmany.open ()";
    let served = profile(&modules, &["open"], None);
    let mut source = CheckedSession::new(
        declarations(&modules),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let (code, _) = line(&mut source, text);
    let mut ordinary_session =
        crate::session::Session::new(declarations(&modules));
    let Outcome::Done(report) = ordinary_session.line(text) else {
        panic!("ordinary line")
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let program = crate::compile::compile(report.unit.as_ref().unwrap());
    // The checked catalog seeds every meaning; the legacy cache stays sparse.
    assert!(code.0.catalog.tables.borrow().resource_cache.len() >= 10);
    let fuel = |stops: &[(Run, u64)]| -> Vec<u64> {
        stops.iter().map(|(_, charged)| *charged).collect()
    };
    let mut legacy = Machine::new(Some(1_000_000));
    let legacy_stops =
        ordinary(&mut legacy, &mut Host::default(), &program, &served);
    assert!(program.tables.borrow().resource_cache.len() < 3);
    let mut owner = CheckedMachine::new(Rc::clone(&served), Some(1_000_000));
    let stops = checked(&mut owner, &mut Host::default(), &code);
    assert_eq!(fuel(&stops), fuel(&legacy_stops));
    let total = legacy.charged();
    for (budget, done) in [(total, true), (total - 1, false)] {
        let mut owner = CheckedMachine::new(Rc::clone(&served), Some(budget));
        let stops = checked(&mut owner, &mut Host::default(), &code);
        let last = &stops.last().unwrap().0;
        assert_eq!(
            matches!(last, Outcome::Done(Ok(Value::Resource(_)))),
            done,
            "{budget}: {last:?}"
        );
    }
}
