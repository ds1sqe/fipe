//! A catalog compares each member once with the Prelude and once with the
//! offers in use. A later proof pays the same charge without comparing, and
//! is refused where the first one is.
use super::{
    test_host::{
        answered, checked, checked_run::finish, declarations, drive_checked,
        offers, request, session, Host, CB, IO, NET,
    },
    CheckedMachine, RunError,
};
use crate::{
    admit::{
        producer::MEMBER_COMPARISONS, Charges, Executable, Limits, Offers,
        ProducerLimits, RunBound, RunLimits, Scripts, TransferLimits,
    },
    embed::{Outcome, Reply},
    value::Value,
};
use alloc::{format, rc::Rc, vec};

type Rows = Rc<Offers<'static, Host, Reply>>;
type Owner = CheckedMachine<'static, Host, Reply>;

const ALL: &[(&str, &str)] = &[("io", IO), ("net", NET), ("cb", CB)];
/// The same members, but `read` gives a String.
const TEXT_IO: &str = "pub type resource File\npub read: () -> String\npub write: Integer -> ()\npub open: () -> File";
const READ: &str = "use io\n(io.read ()) + 1";

fn limits() -> RunLimits {
    RunLimits::default()
}

/// The comparisons that `run` makes, and what it gives.
fn compared<T>(run: impl FnOnce() -> T) -> (usize, T) {
    let count = || MEMBER_COMPARISONS.with(core::cell::Cell::get);
    let before = count();
    let given = run();
    (count() - before, given)
}

/// Code with a catalog of its own.
fn script(text: &str) -> Executable {
    Executable::check_script(
        text,
        "main",
        vec![],
        &declarations(ALL),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap()
}

/// A new machine that proves its runs, or one that looks up each call.
fn machine(offers: &Rows, at_call: bool) -> Owner {
    let machine = CheckedMachine::new(Rc::clone(offers), None);
    if at_call {
        machine.at_call()
    } else {
        machine
    }
}

#[test]
fn a_later_run_compares_nothing() {
    let offers = offers(ALL, &["tcp", "give"], None);
    for at_call in [false, true] {
        let mut source = session(ALL);
        let mut owner = machine(&offers, at_call);
        let mut host = Host::default();
        // The start of the same code on a second machine.
        let code = checked(&mut source, "use net\nn => net.tcp (n + 1)");
        let (first, _) = compared(|| owner.run(&code, limits()).unwrap());
        assert!(first > 0);
        let (second, _) = compared(|| {
            machine(&offers, at_call).run(&code, limits()).unwrap()
        });
        assert_eq!(second, 0, "at_call {at_call}");

        // A call of the kept function.
        let root = owner.retain_result().unwrap();
        let mut call = || {
            compared(|| {
                let input = Some(Value::Int(1));
                let run = owner.run_root(&root, input, limits()).unwrap();
                finish(&mut owner, &mut host, run)
            })
        };
        let (_, result) = call();
        assert_eq!(result, Outcome::Done(Ok(Value::Int(1002))));
        assert_eq!(call(), (0, result), "at_call {at_call}");
    }
}

#[test]
fn a_later_reply_with_a_function_compares_nothing() {
    let offers = offers(ALL, &["give"], None);
    for at_call in [false, true] {
        let mut source = session(ALL);
        let mut owner = machine(&offers, at_call);
        let mut host = Host::default();
        let code = checked(&mut source, "n => n + 1");
        let Outcome::Done(Ok(function)) = owner.run(&code, limits()).unwrap()
        else {
            panic!("a function")
        };
        host.callback = Some(function);
        let text = "use cb\nrun = () => { (f, n) = cb.give ()\nf n }\n(run (), run ())";
        owner.begin(&checked(&mut source, text), limits()).unwrap();
        let [_, second] = [(); 2].map(|()| {
            request(&mut owner);
            let sent = owner.dispatch(&mut host, limits()).unwrap();
            compared(|| answered(&mut owner, sent)).0
        });
        assert_eq!(second, 0, "at_call {at_call}");
    }
}

#[test]
fn a_member_is_compared_once_for_many_calls() {
    let offers = offers(ALL, &["tcp"], None);
    for count in [1, 50] {
        let calls = vec!["(net.tcp (1 + 2))"; count].join(", ");
        let code = script(&format!("use net\n[{calls}]"));
        let (made, begun) =
            compared(|| machine(&offers, false).begin(&code, limits()));
        begun.unwrap();
        let tables = code.0.program.tables.borrow();
        let prelude = tables
            .declarations
            .iter()
            .filter(|known| Some(known.namespace) == tables.prelude_namespace)
            .count();
        assert_eq!(made, prelude + 1, "{count} calls");
    }
}

/// What an attempt charged, or its refusal.
type Tried = Result<Charges, RunError>;

fn begin(offers: &Rows, code: &Executable, limits: RunLimits) -> Tried {
    let mut owner = machine(offers, false);
    owner.begin(code, limits)?;
    Ok(owner.peak.get())
}
/// The lookup made at the first call of a member.
fn look_up(offers: &Rows, code: &Executable, bound: RunLimits) -> Tried {
    let mut owner = machine(offers, true);
    owner.begin(code, limits()).unwrap();
    request(&mut owner);
    owner.peak.set(Charges::default());
    owner.dispatch(&mut Host::default(), bound)?;
    Ok(owner.peak.get())
}

/// Every limit gives the same with a catalog that has compared the members
/// as with one that has not: the least one of each bound, one less, and
/// those that end in the middle.
#[test]
fn a_kept_comparison_is_accepted_and_refused_as_the_first() {
    const PARTS: usize = 16;
    let offers = offers(ALL, &["read"], None);
    // Each script gets a catalog of its own.
    let scripts = Scripts::new(
        declarations(ALL),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let script = || {
        scripts
            .check(READ, "main", vec![], crate::check::Options::default())
            .unwrap()
            .into_executable()
            .unwrap()
    };
    for attempt in [begin, look_up] {
        let kept = script();
        let charged = attempt(&offers, &kept, limits()).unwrap();
        let least = RunLimits {
            nodes: charged.nodes,
            edges: charged.edges,
            members: charged.members,
            work: charged.work,
        };
        let same = |limits: RunLimits| {
            let first = attempt(&offers, &script(), limits);
            let later = attempt(&offers, &kept, limits);
            assert_eq!(later, first, "{limits:?}");
            later
        };
        assert_eq!(same(least), Ok(charged));
        for part in 1..=PARTS {
            let less = |whole: usize| whole - (whole * part / PARTS).max(1);
            let work = less(usize::try_from(least.work).unwrap());
            let work = u64::try_from(work).unwrap();
            let (nodes, edges) = (less(least.nodes), less(least.edges));
            let members = less(least.members);
            for (limits, expected) in [
                (RunLimits { nodes, ..least }, RunBound::Nodes),
                (RunLimits { edges, ..least }, RunBound::Edges),
                (RunLimits { members, ..least }, RunBound::Members),
                (RunLimits { work, ..least }, RunBound::Work),
                (
                    RunLimits {
                        work: least.work - part as u64,
                        ..least
                    },
                    RunBound::Work,
                ),
            ] {
                let refused = same(limits);
                assert!(
                    matches!(
                        refused,
                        Err(RunError::LimitExceeded { bound, .. })
                            if bound == expected
                    ),
                    "{limits:?}: {refused:?}"
                );
            }
        }
    }
}

/// Offers that are gone leave nothing to the ones made after them.
#[test]
fn replaced_offers_are_compared_again() {
    let text = &[("io", TEXT_IO), ("net", NET), ("cb", CB)];
    let good = || offers(ALL, &["read"], None);
    let other = || offers(text, &["read"], None);
    let incompatible = |result: &Result<(), RunError>| {
        matches!(result, Err(RunError::IncompatibleDeclaration { .. }))
    };
    for at_call in [false, true] {
        // To the first call, on a new machine.
        let run = |code: &Executable, offers: Rows| {
            let mut owner = machine(&offers, at_call);
            drop(offers);
            let (made, result) = compared(|| {
                owner.begin(code, limits())?;
                request(&mut owner);
                owner.dispatch(&mut Host::default(), limits()).map(drop)
            });
            (made, result)
        };
        let (_, refused) = run(&script(READ), other());
        assert!(incompatible(&refused), "{refused:?}");
        let code = script(READ);
        assert_eq!(run(&code, good()).1, Ok(()));
        for _ in 0..10 {
            // Only `read` is compared: the Prelude is as it was. A refusal
            // is not kept, so it is found again by comparing, once in each
            // of the two traces of a proof.
            let times = if at_call { 1 } else { 2 };
            assert_eq!(run(&code, other()), (times, refused.clone()));
            assert_eq!(run(&code, other()), (times, refused.clone()));
            assert_eq!(run(&code, good()), (1, Ok(())));
        }
        // The catalog alone still holds the list it compared last, so no
        // other list can have its address. It lets go of the one before.
        let last = good();
        let held = Rc::downgrade(&last.checked_declarations().projections);
        assert_eq!(run(&code, last), (1, Ok(())));
        assert!(held.upgrade().is_some());
        assert_eq!(run(&code, good()), (1, Ok(())));
        assert!(held.upgrade().is_none());
    }

    // The same on one machine, between runs and while a call waits.
    let code = script(READ);
    let mut owner = machine(&good(), false);
    for _ in 0..2 {
        owner.begin(&code, limits()).unwrap();
        request(&mut owner);
        for _ in 0..2 {
            let refused = owner.replace_offers(other(), limits());
            assert!(incompatible(&refused), "{refused:?}");
        }
        owner.replace_offers(good(), limits()).unwrap();
        owner.abandon();
        owner.replace_offers(other(), limits()).unwrap();
        let refused = owner.begin(&code, limits());
        assert!(incompatible(&refused), "{refused:?}");
        owner.replace_offers(good(), limits()).unwrap();
    }
}

/// A later line and an imported machine have a catalog of their own, which
/// starts with nothing kept.
#[test]
fn a_catalog_takes_nothing_from_another() {
    let offers = offers(ALL, &["tcp"], None);
    let mut source = session(ALL);
    let mut owner = machine(&offers, false);
    let first = checked(&mut source, "use net\nn => net.tcp (n + 1)");
    owner.begin(&first, limits()).unwrap();
    drive_checked(&mut owner, &mut Host::default()).0.unwrap();
    let root = owner.retain_result().unwrap();
    let call = |owner: &mut Owner, root| {
        owner.peak.set(Charges::default());
        let input = Some(Value::Int(1));
        let (made, begun) =
            compared(|| owner.begin_root(root, input, limits()));
        begun.unwrap();
        let charged = owner.peak.get();
        owner.abandon();
        (made, charged)
    };
    let (made, charged) = call(&mut owner, &root);
    assert_eq!(made, 0, "the first run compared them");

    let transfer = TransferLimits {
        allocations: 1 << 30,
        ..TransferLimits::default()
    };
    let packet = owner.export(&root, transfer).unwrap();
    let (made, (mut there, moved)) = compared(|| {
        CheckedMachine::import(packet, Rc::clone(&offers), None, transfer)
            .unwrap_or_else(|failure| panic!("{:?}", failure.into_parts().1))
    });
    assert!(made > 0, "an import compares for itself");
    let (made, charged_there) = call(&mut there, &moved);
    assert_eq!(made, 0);
    assert_eq!(charged_there.members, charged.members);

    let later = checked(&mut source, "n => net.tcp (n + 2)");
    let made = [&later, &later, &first].map(|code| {
        let begun = compared(|| {
            machine(&offers, false).begin(code, limits()).unwrap();
        });
        begun.0
    });
    assert!(made[0] > 0, "a later line has a catalog of its own");
    assert_eq!(made[1..], [0, 0], "each line keeps its own");
    assert_eq!(call(&mut owner, &root).1, charged);
}
