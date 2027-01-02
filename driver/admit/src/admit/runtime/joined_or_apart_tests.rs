//! An operation that proves joins the calls of a recursion, and when it
//! refuses, is made again with each call traced apart. The second try is the
//! operation of a gate that never joins.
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
/// In these two the joined trace holds, and costs more than the other one: of
/// `EACH` in a start, of `WALKS` where the function goes to another machine.
const EACH: &str = "use net
each: Integer -> ((Integer -> Integer) -> Integer) -> (Integer -> Integer) -> Integer = n c f => if n < 1 { c f } else { [1] | map (z => each (n - 1) c f) | sum }
run: Integer -> Integer = n => (each n (g => g 3) net.tcp) + (each n (g => g 3) (y => y + 1)) + (each n (g => g 3) (y => y + 2))
";
const WALKS: &str = "use net
type T { v: Integer, kids: Vec<T> }
total: T -> (Integer -> Integer) -> Integer = t f => (f t.v) + (t.kids | map (k => total k f) | sum)
run: Integer -> Integer = n => (total (T n [T 2 []]) net.tcp) + (total (T n [T 2 []]) (y => y * 2)) + (total (T n [T 2 []]) (y => y + 3))
";
/// The joined trace of it ends at a limit, the other one at a place.
const NESTED: &str = "use net
plus: Integer -> Integer = n => n + 1
addf: (Integer -> Integer) -> Integer -> Integer -> Integer = f a b => (f a) + b
pick: Integer -> (Integer -> Integer) -> (Integer -> Integer) -> (Integer -> Integer) = n f g => if n < 1 { f } else { g }
h1: (Vec<Integer -> Integer> -> Integer) -> Vec<Integer -> Integer> -> Integer = body e => body (e | drop 1)
h5: (Vec<Integer -> Integer> -> Integer) -> Vec<Integer -> Integer> -> Integer = body e => body (e | map (g => (x => g x)))
run = n => (h1 (a23 => (h1 (a24 => (h1 (a25 => (a25 | map (g => g 1) | sum)) [(pick 0 (z18 => (h5 (a19 => (h5 (a20 => ((a20 | map (g => g 1) | sum) + (a19 | map (g => g 1) | sum))) a19)) [(addf plus 3)]) + z18) (z18 => (h5 (a19 => (h5 (a20 => ((a20 | map (g => g 1) | sum) + (a19 | map (g => g 1) | sum))) a19)) [(addf plus 3)]) + z18))])) a23)) [(pick 3 (z18 => (h5 (a19 => (h5 (a20 => ((a20 | map (g => g 1) | sum) + (a19 | map (g => g 1) | sum))) a19)) [(addf plus 3)]) + z18) (z18 => (h5 (a19 => (h5 (a20 => ((a20 | map (g => g 1) | sum) + (a19 | map (g => g 1) | sum))) a19)) [(addf plus 3)]) + z18))]) + (net.tcp n)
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

/// `text` on the machine that made its function, and the function.
fn made(offers: &Rows, text: &str) -> (Owner, TransferRoot) {
    let mut owner = machine(offers);
    owner.begin(&script(text, "run"), limits()).unwrap();
    drive_checked(&mut owner, &mut Host::default()).0.unwrap();
    let root = owner.retain_result().unwrap();
    (owner, root)
}

/// The joined trace fits the limit and what the start charges after it does
/// not. The start is then the one of a gate that never joins.
#[test]
fn a_start_refused_after_its_joined_trace_is_tried_again() {
    let offers = offers(ALL, &["tcp"], None);
    let joined = begin(&offers, EACH, limits()).unwrap();
    let apart = only(Some(false), || begin(&offers, EACH, limits())).unwrap();
    for short in [
        RunLimits {
            nodes: joined.nodes - 1,
            ..limits()
        },
        RunLimits {
            edges: joined.edges - 1,
            ..limits()
        },
        RunLimits {
            work: joined.work - 1,
            ..limits()
        },
    ] {
        let refused = only(Some(true), || begin(&offers, EACH, short));
        assert!(
            matches!(refused, Err(RunError::LimitExceeded { .. })),
            "{refused:?}"
        );
        assert_eq!(begin(&offers, EACH, short), Ok(apart));
    }
    let exact = RunLimits {
        nodes: apart.nodes,
        edges: apart.edges,
        members: apart.members,
        work: apart.work,
    };
    assert_eq!(begin(&offers, EACH, exact), Ok(apart));
}

/// The same for a function that is started, and for new offers in its run.
#[test]
fn a_root_and_new_offers_are_tried_again() {
    let offers = offers(ALL, &["tcp"], None);
    for replaced in [false, true] {
        let step = |trace, short| {
            let (mut owner, root) = made(&offers, EACH);
            let input = Some(Value::Int(2));
            if replaced {
                owner.begin_root(&root, input, limits()).unwrap();
                owner.peak.set(Charges::default());
                let same = Rc::clone(&offers);
                only(trace, || owner.replace_offers(same, short))?;
            } else {
                owner.peak.set(Charges::default());
                only(trace, || owner.begin_root(&root, input, short))?;
            }
            Ok::<_, RunError>(owner.peak.get())
        };
        let joined = step(None, limits()).unwrap();
        let apart = step(Some(false), limits()).unwrap();
        let short = RunLimits {
            nodes: joined.nodes - 1,
            ..limits()
        };
        let refused = step(Some(true), short);
        assert!(
            matches!(refused, Err(RunError::LimitExceeded { .. })),
            "{refused:?}"
        );
        assert_eq!(step(None, short), Ok(apart), "{replaced}");
    }
}

/// An export is tried again as a whole, its packet included: each of its
/// counts is then that of a gate that never joins.
#[test]
fn an_export_refused_after_its_joined_trace_is_tried_again() {
    let (owner, root) = made(&offers(ALL, &["tcp"], None), WALKS);
    let wide = TransferLimits {
        allocations: 1 << 30,
        ..TransferLimits::default()
    };
    let export = |trace, limits| {
        only(trace, || owner.export(&root, limits))
            .map(|packet| packet.charges())
    };
    let joined = export(None, wide).unwrap();
    let apart = export(Some(false), wide).unwrap();
    for short in [
        TransferLimits {
            allocations: joined.allocations - 1,
            ..wide
        },
        TransferLimits {
            run: RunLimits {
                nodes: joined.run.nodes - 1,
                ..wide.run
            },
            ..wide
        },
    ] {
        let refused = export(Some(true), short);
        assert!(
            matches!(
                refused,
                Err(TransferError::LimitExceeded { .. }
                    | TransferError::Run(RunError::LimitExceeded { .. }))
            ),
            "{refused:?}"
        );
        assert_eq!(export(None, short), Ok(apart));
    }
    let exact = TransferLimits {
        run: RunLimits {
            nodes: apart.run.nodes,
            edges: apart.run.edges,
            members: apart.run.members,
            work: apart.run.work,
        },
        bytes: apart.bytes,
        payload: apart.payload,
        allocations: apart.allocations,
        depth: apart.depth,
        roots: apart.roots,
    };
    assert_eq!(export(None, exact), Ok(apart));
}

/// A joined trace that stops short does not choose what an export takes.
#[test]
fn an_export_by_a_joined_trace_is_whole() {
    let offers = offers(ALL, &["tcp"], None);
    let (owner, root) = made(&offers, BOXES);
    let export = |trace| {
        only(trace, || owner.export(&root, TransferLimits::default()))
            .map(|packet| packet.charges())
    };
    let joined = export(Some(true));
    assert!(
        matches!(joined, Err(TransferError::Run(RunError::Incomplete { .. }))),
        "{joined:?}"
    );
    assert_eq!(export(None), export(Some(false)));
}

/// An import charges three edges after its proof. With a limit that leaves
/// two, the packet is read and proved again, and runs.
#[test]
fn an_import_refused_after_its_joined_trace_is_tried_again() {
    let offers = offers(ALL, &["tcp"], None);
    let (owner, root) = made(&offers, WALKS);
    let sent = || owner.export(&root, TransferLimits::default()).unwrap();
    let mut packet = Some(sent());
    let mut import = |trace, edges| {
        let limits = TransferLimits {
            allocations: 1 << 30,
            run: RunLimits {
                edges,
                ..RunLimits::default()
            },
            ..TransferLimits::default()
        };
        let next = packet.take().unwrap_or_else(sent);
        only(trace, || {
            CheckedMachine::import(next, Rc::clone(&offers), None, limits)
                .map_err(|failure| {
                    // A refusal gives the packet back.
                    let (given, error) = failure.into_parts();
                    packet = Some(given);
                    error
                })
        })
    };
    let mut least = |trace| {
        let (mut refused, mut enough) = (0, RunLimits::default().edges);
        while refused + 1 < enough {
            let edges = refused.midpoint(enough);
            if import(trace, edges).is_ok() {
                enough = edges;
            } else {
                refused = edges;
            }
        }
        enough
    };
    let (joined, apart) = (least(Some(true)), least(Some(false)));
    assert!(apart < joined, "{apart} {joined}");
    assert!(import(None, apart - 1).is_err());
    import(None, apart).unwrap();
    let (mut there, root) = import(None, joined - 1).unwrap();
    there
        .begin_root(&root, Some(Value::Int(2)), limits())
        .unwrap();
    let (value, _) = drive_checked(&mut there, &mut Host::default());
    assert!(matches!(value, Ok(Value::Int(_))), "{value:?}");
}

/// The gate before an input is read traces what the run does up to there.
#[test]
fn an_input_is_read_if_the_second_try_admits_the_run() {
    let offers = offers(ALL, &["tcp"], None);
    for text in [BOXES, SORTS] {
        let code = script(text, "before = run 2\nrun");
        let read = |trace| {
            let mut read = false;
            let end = only(trace, || {
                machine(&offers).begin_with_input_from(&code, limits(), |_| {
                    read = true;
                    Err::<Value, ()>(())
                })
            });
            assert!(end.is_err());
            read
        };
        assert!(!read(Some(true)));
        assert!(read(None));
    }
}

/// `reply` tries the proof of a function again, as `answer` does.
#[test]
fn a_function_in_a_reply_is_taken_by_the_second_try() {
    let offers = offers(ALL, &["tcp", "give"], None);
    for text in [BOXES, SORTS] {
        let text = text.replace("use net", "use net\nuse cb");
        let reply = |trace| {
            let mut source = session(ALL);
            let mut owner = machine(&offers);
            let code = checked(&mut source, &alloc::format!("{text}run"));
            owner.begin(&code, limits()).unwrap();
            let mut host = Host::default();
            host.callback = drive_checked(&mut owner, &mut host).0.ok();
            let code =
                checked(&mut source, "use cb\ncb.give () | ((f, n) => f n)");
            owner.begin(&code, limits()).unwrap();
            super::test_host::request(&mut owner);
            let given = owner.dispatch(&mut host, limits()).unwrap();
            let (call, value) = given.into_parts();
            only(trace, || owner.reply(&call, value, limits())).map(|_| ())
        };
        assert!(reply(Some(true)).is_err());
        reply(None).unwrap();
    }
}

/// A restored session at a limit that only the second try keeps.
#[test]
fn a_restore_refused_after_its_joined_trace_is_tried_again() {
    let offers = offers(ALL, &["tcp"], None);
    let mut source = session(ALL);
    let code = checked(&mut source, &alloc::format!("{EACH}g = run"));
    let mut owner = machine(&offers);
    owner.begin(&code, limits()).unwrap();
    drive_checked(&mut owner, &mut Host::default()).0.unwrap();
    let wide = TransferLimits {
        allocations: 1 << 30,
        ..TransferLimits::default()
    };
    let mut capture = owner.capture(wide).unwrap();
    let mut restored = |trace, work| {
        let mut short = wide;
        short.run.work = work;
        only(trace, || {
            CheckedMachine::restore(&mut capture, &code, &offers, None, short)
        })
        .is_ok()
    };
    let (mut refused, mut enough) = (0, wide.run.work);
    while refused + 1 < enough {
        let work = refused.midpoint(enough);
        if restored(Some(false), work) {
            enough = work;
        } else {
            refused = work;
        }
    }
    assert!(!restored(Some(true), enough));
    assert!(restored(None, enough));
}

/// Of two refusals the second is shown, unless it ends at a limit and the
/// first does not.
#[test]
fn the_refusal_shown_names_a_place_where_one_try_does() {
    let offers = offers(ALL, &["tcp"], None);
    let both = |text, limits| {
        let run = |trace| only(trace, || begin(&offers, text, limits));
        (run(Some(true)), run(Some(false)), run(None))
    };
    let limit = |refused: &Result<Charges, RunError>| match refused {
        Err(RunError::LimitExceeded { bound, .. }) => Some(*bound),
        _ => None,
    };

    let (first, second, shown) = both(NESTED, RunLimits::default());
    assert_eq!(limit(&first), Some(RunBound::Nodes), "{first:?}");
    assert!(
        matches!(second, Err(RunError::Incomplete { .. })),
        "{second:?}"
    );
    assert_eq!(shown, second);

    // The joined trace does not follow the boxes, and the other one does not
    // end in the rounds.
    let text = alloc::format!(
        "{}{}",
        BOXES.replace("run: ", "boxes: "),
        "rounds: Integer -> (Integer -> Integer) -> Integer = n k => if n < 1 { k 0 } else { rounds (n - 1) (r => k (r + n)) }
run: Integer -> Integer = n => (boxes n) + (rounds n net.tcp)
"
    );
    let (first, second, shown) = both(&text, limits());
    assert!(
        matches!(first, Err(RunError::Incomplete { .. })),
        "{first:?}"
    );
    assert_eq!(limit(&second), Some(RunBound::Nodes), "{second:?}");
    assert_eq!(shown, first);

    let short = RunLimits {
        nodes: 7_000,
        edges: 8_000,
        work: 60_000,
        ..limits()
    };
    let (first, second, shown) = both(SORTS, short);
    assert_eq!(limit(&first), Some(RunBound::Edges), "{first:?}");
    assert_eq!(limit(&second), Some(RunBound::Nodes), "{second:?}");
    assert_eq!(shown, second);
}

/// The same for a transfer, which has limits of its own beside those of a run.
#[test]
fn a_transfer_refused_twice_at_limits_shows_the_second() {
    let (owner, root) = made(&offers(ALL, &["tcp"], None), WALKS);
    let wide = TransferLimits {
        allocations: 1 << 30,
        ..TransferLimits::default()
    };
    let export = |trace, limits| {
        only(trace, || owner.export(&root, limits))
            .map(|packet| packet.charges())
    };
    let apart = export(Some(false), wide).unwrap();
    let short = TransferLimits {
        allocations: apart.allocations / 100 * 99,
        run: RunLimits {
            nodes: apart.run.nodes / 10 * 9,
            ..wide.run
        },
        ..wide
    };
    let first = export(Some(true), short);
    assert!(
        matches!(first, Err(TransferError::LimitExceeded { .. })),
        "{first:?}"
    );
    let second = export(Some(false), short);
    assert!(
        matches!(
            second,
            Err(TransferError::Run(RunError::LimitExceeded { .. }))
        ),
        "{second:?}"
    );
    assert_eq!(export(None, short), second);
}
