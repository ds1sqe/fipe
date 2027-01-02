//! A proof joins the calls of a recursion, and when that refuses, traces each
//! call apart. The second trace is the one of a proof that never joins.
use super::{
    test_host::{
        checked, declarations, drive_checked, offers, session, Host, CB, GEN,
        IO, NET, ONLY,
    },
    CheckedMachine, RunError,
};
use crate::{
    admit::{
        Charges, Executable, Limits, Offers, ProducerLimits, RunBound,
        RunLimits, TransferError, TransferLimits, TransferRoot,
    },
    embed::Reply,
    value::Value,
    vm::Fault,
};
use alloc::{rc::Rc, vec, vec::Vec};

type Rows = Rc<Offers<'static, Host, Reply>>;
type Owner = CheckedMachine<'static, Host, Reply>;

const ALL: &[(&str, &str)] = &[("io", IO), ("net", NET), ("cb", CB)];

/// The joined trace does not tell which `f` of a box came with which number.
const BOXES: &str = "use net
type Box { f: Integer -> Integer, n: Integer }
more: Box -> Box = b => Box b.f ((Box net.tcp 3).f 2)
around: (Box -> Integer) -> Box -> Integer = body b => body (more b)
run: Integer -> Integer = n => around (a => around (b => b.f (a.f n)) a) (Box net.tcp 2)
";
/// It names a sorted list by the list it is made from, without end.
const SORTS: &str = "use net
plus: Integer -> Integer = n => n + 1
around: (Vec<Integer -> Integer> -> Integer) -> Vec<Integer -> Integer> -> Integer = body l => (body l) + (l | map (f => f 1) | sum)
run: Integer -> Integer = n => around (a => around (b => net.tcp n) (a | sort -by (f => f 1))) [(x => x + 1), plus]
";
const SUM: &str = "use net
run: Integer -> Integer = n => if n < 1 { net.tcp n } else { n + (run (n - 1)) }
";
const TREE: &str = "type T { Leaf, Node(l: T, v: Integer, r: T) }
build: Integer -> T = n => if n < 1 { Leaf } else { Node (build (n - 1)) n (build (n - 1)) }
total: T -> Integer = t => t | { Leaf => 0, Node { l, v, r } => (total l) + v + (total r) }
run: Integer -> Integer = n => total (build n)
";
/// Each round makes the function of the next, so each call apart goes on and on.
const ROUNDS: &str = "use net
b: Integer -> (Integer -> Integer) -> Integer = n k => if n < 1 { k 0 } else { b (n - 1) (r => k (r + n)) }
run: Integer -> Integer = n => b n net.tcp
";
const PLAIN: &str = "use net
run: Integer -> Integer = n => [n, 2] | map net.tcp | sum
";

/// A tenth of the default, so that a trace without end is soon refused.
fn limits() -> RunLimits {
    let all = RunLimits::default();
    RunLimits {
        nodes: all.nodes / 10,
        edges: all.edges / 10,
        members: all.members,
        work: all.work / 10,
    }
}

fn only<T>(trace: Option<bool>, run: impl FnOnce() -> T) -> T {
    ONLY.with(|only| only.set(trace));
    let given = run();
    ONLY.with(|only| only.set(None));
    given
}

fn script(definitions: &str, last: &str) -> Executable {
    let report = Executable::check_script(
        &alloc::format!("{definitions}{last}"),
        "main",
        vec![],
        &declarations(ALL),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let found = alloc::format!("{:?}", report.diagnostics());
    report.into_executable().expect(&found)
}

fn machine(offers: &Rows) -> Owner {
    CheckedMachine::new(Rc::clone(offers), None)
}

fn begin(
    offers: &Rows,
    definitions: &str,
    limits: RunLimits,
) -> Result<Charges, RunError> {
    let mut owner = machine(offers);
    owner.begin(&script(definitions, "run 2"), limits)?;
    Ok(owner.peak.get())
}

fn charges(nodes: usize, edges: usize, members: usize, work: u64) -> Charges {
    Charges {
        nodes,
        edges,
        members,
        work,
    }
}

/// The charges are those of the release before calls were joined.
#[test]
fn without_joining_every_charge_is_as_before() {
    let offers = offers(ALL, &["tcp"], None);
    for (name, text, before) in [
        ("boxes", BOXES, Ok(charges(7_632, 8_153, 6, 70_923))),
        ("sorts", SORTS, Ok(charges(33_288, 35_017, 36, 433_447))),
        ("plain", PLAIN, Ok(charges(5_188, 5_360, 11, 90_250))),
        ("sum", SUM, Ok(charges(8_006, 8_435, 13, 138_701))),
        ("tree", TREE, Ok(charges(14_386, 15_479, 18, 229_804))),
        ("rounds", ROUNDS, Err(RunBound::Nodes)),
    ] {
        let apart = only(Some(false), || begin(&offers, text, limits()));
        let apart = apart.map_err(|error| match error {
            RunError::LimitExceeded { bound, .. } => bound,
            other => panic!("{name}: {other:?}"),
        });
        assert_eq!(apart, before, "{name}");
    }
}

/// The joined trace refuses both, one for a call it cannot follow and one at
/// the limit. Then the start is charged what the other trace alone is.
#[test]
fn a_start_by_the_second_trace_is_charged_for_that_trace_only() {
    let offers = offers(ALL, &["tcp"], None);
    for text in [BOXES, SORTS] {
        let joined = only(Some(true), || begin(&offers, text, limits()));
        assert!(
            matches!(
                joined,
                Err(RunError::Incomplete { .. }
                    | RunError::LimitExceeded { .. })
            ),
            "{joined:?}"
        );
        let apart = only(Some(false), || begin(&offers, text, limits()));
        assert_eq!(begin(&offers, text, limits()), apart);
        let exact = apart.unwrap();
        let least = RunLimits {
            nodes: exact.nodes,
            edges: exact.edges,
            members: exact.members,
            work: exact.work,
        };
        assert_eq!(begin(&offers, text, least), Ok(exact));
        let short = RunLimits {
            nodes: least.nodes - 1,
            ..least
        };
        let short = begin(&offers, text, short);
        assert!(
            matches!(
                short,
                Err(RunError::LimitExceeded { .. }
                    | RunError::Incomplete { .. })
            ),
            "{short:?}"
        );
    }
}

/// The refusal shown names the member to offer, if the second trace does.
#[test]
fn no_run_starts_on_a_trace_that_is_not_whole() {
    let none = offers(ALL, &[], None);
    for text in [BOXES, SORTS, PLAIN, SUM, ROUNDS] {
        let refused = begin(&none, text, limits());
        assert!(
            matches!(refused, Err(RunError::MissingMember { .. })),
            "{refused:?}"
        );
    }
    // Neither trace follows a call of a list made with `++`.
    let more = "more: Vec<Integer -> Integer> -> Vec<Integer -> Integer> = l => l ++ [(x => x + 1)]
run: Integer -> Integer = n => more [] | map (f => f n) | sum
";
    let some = offers(ALL, &["tcp"], None);
    for trace in [None, Some(true), Some(false)] {
        let refused = only(trace, || begin(&some, more, limits()));
        assert!(
            matches!(refused, Err(RunError::Incomplete { .. })),
            "{trace:?}: {refused:?}"
        );
    }
}

/// What a machine keeps of a proof.
type Kept = (Vec<(usize, usize)>, Vec<usize>, Vec<(usize, usize)>);

fn kept(owner: &Owner) -> Kept {
    let installed = owner.installed.as_ref().unwrap();
    let deferred = installed.deferred.iter();
    (
        installed.hosts.clone(),
        installed.natives.clone(),
        deferred.map(|d| (d.declaration, d.required)).collect(),
    )
}

/// The start, a reply that brings a function, new offers and a later line
/// keep the same as in a machine that never joins.
#[test]
fn nothing_after_the_start_is_from_the_refused_trace() {
    let offers = offers(ALL, &["tcp", "give"], None);
    for text in [BOXES, SORTS] {
        let text = text.replace("use net", "use net\nuse cb");
        let steps = |trace| {
            only(trace, || {
                let mut source = session(ALL);
                let mut owner = machine(&offers);
                let mut host = Host::default();
                let mut seen = Vec::new();
                let code = checked(&mut source, "n => net.tcp n");
                owner.begin(&code, limits()).unwrap();
                let (made, _) = drive_checked(&mut owner, &mut host);
                host.callback = Some(made.unwrap());
                let go = "go = () => { (f, n) = cb.give ()\n(run n) + (f n) }";
                for line in [&alloc::format!("{text}{go}"), "go ()", "run 3"] {
                    let code = checked(&mut source, line);
                    owner.begin(&code, limits()).unwrap();
                    seen.push((kept(&owner), None));
                    let same = Rc::clone(&offers);
                    owner.replace_offers(same, limits()).unwrap();
                    let (value, _) = drive_checked(&mut owner, &mut host);
                    let value = match value.unwrap() {
                        Value::Int(value) => Some(value),
                        _ => None,
                    };
                    seen.push((kept(&owner), value));
                }
                seen
            })
        };
        assert_eq!(steps(None), steps(Some(false)));
    }
}

/// The offer carries scalars only, and the kept `relay` leaves the type of
/// its call open. Each later call of the member is then checked as it is
/// made, whichever trace admitted the run, and refuses none that the other
/// trace would let through.
#[test]
fn a_check_left_to_the_call_is_the_same_by_either_trace() {
    let modules = &[("gen", GEN)];
    let offers = offers(modules, &["echo"], None);
    let text = "use gen
relay: a -> a = v => gen.echo v
b: Integer -> Integer -> Integer = n q => if n < 1 { gen.echo q } else { relay (b (n - 1) (q + 1)) }
(relay, b 2 0)";
    let code = checked(&mut session(modules), text);
    let run = |trace| {
        let mut owner = machine(&offers);
        only(trace, || owner.begin(&code, limits())).unwrap();
        let kept = kept(&owner);
        let mut host = Host::default();
        let (value, _) = drive_checked(&mut owner, &mut host);
        assert!(matches!(value, Ok(Value::Tuple(_))), "{value:?}");
        (kept, host.seen.len())
    };
    let joined = run(Some(true));
    assert!(!joined.0 .2.is_empty(), "a check is left to the call");
    assert_eq!(joined.1, 3);
    assert_eq!(run(Some(false)), joined);
}

/// `root` exported with the trace `from`, imported and called with `to`.
fn moved(
    owner: &Owner,
    root: &TransferRoot,
    offers: &Rows,
    (from, to): (Option<bool>, Option<bool>),
) -> Result<Result<Value, Fault>, TransferError> {
    let transfer = TransferLimits {
        allocations: 1 << 30,
        ..TransferLimits::default()
    };
    let packet = only(from, || owner.export(root, transfer))?;
    let mut there = only(to, || {
        let offers = Rc::clone(offers);
        let (mut there, root) =
            CheckedMachine::import(packet, offers, None, transfer)
                .map_err(|failure| failure.into_parts().1)?;
        there.begin_root(&root, Some(Value::Int(2)), limits())?;
        Ok::<_, TransferError>(there)
    })?;
    Ok(drive_checked(&mut there, &mut Host::default()).0)
}

/// A function goes to another machine and is called there, whichever trace
/// either machine makes. Without the offer the call is refused there.
#[test]
fn an_export_suffices_for_the_import_by_either_trace() {
    let some = offers(ALL, &["tcp"], None);
    let none = offers(ALL, &[], None);
    for (text, traces) in [
        (BOXES, &[None, Some(false)][..]),
        (SORTS, &[None, Some(false)]),
        (PLAIN, &[None, Some(true), Some(false)]),
        (SUM, &[None, Some(true), Some(false)]),
        (ROUNDS, &[None, Some(true)]),
    ] {
        let mut owner = machine(&some);
        owner.begin(&script(text, "run"), limits()).unwrap();
        drive_checked(&mut owner, &mut Host::default()).0.unwrap();
        let root = owner.retain_result().unwrap();
        owner
            .begin_root(&root, Some(Value::Int(2)), limits())
            .unwrap();
        let (here, _) = drive_checked(&mut owner, &mut Host::default());
        let ways = traces
            .iter()
            .flat_map(|from| traces.iter().map(move |to| (*from, *to)));
        for way in ways {
            let there = moved(&owner, &root, &some, way);
            assert_eq!(there.as_ref(), Ok(&here), "{way:?}");
            let refused = moved(&owner, &root, &none, way);
            assert!(
                matches!(
                    refused,
                    Err(TransferError::Run(RunError::MissingMember { .. }))
                ),
                "{way:?}: {refused:?}"
            );
        }
    }
}
