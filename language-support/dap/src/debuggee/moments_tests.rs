use super::*;
use crate::{lines::Files, replay::Replay, run::Host};
use fipe_admit::admit::{CheckedDeclarations, Executable, Limits};
use fipe_host::{Host as StdHost, Policy, TimeGroups};
use fipe_semantic::decl::Declarations;
use serde_json::json;

/// `text` to be run live, with nothing permitted, with a checkpoint at every
/// line.
fn launched(text: &str) -> Debuggee {
    let host = Host::Live(
        Box::new(StdHost::new(Policy::none())),
        fipe_host::checked_declarations(),
    );
    launched_with(text, &fipe_host::declarations(), host)
}

fn launched_with(
    text: &str,
    declarations: &Declarations,
    host: Host,
) -> Debuggee {
    let code = Executable::check_script(
        text,
        "owner",
        vec![],
        declarations,
        fipe_check::check::Options::default(),
        Limits::default(),
        fipe_admit::admit::ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap();
    let mut files = Files::default();
    files.push("main", Some("owner.fipe".into()), text.into());
    let mut run = Debuggee::new(&code, files, host, None, None).unwrap();
    run.checkpoint_each(1);
    run.start(false);
    run
}

#[test]
fn checkpoints_stay_spread_over_the_time_the_run_worked() {
    let part = |lines: usize, each: u64| vec![each; lines];
    // What each line takes.
    for run in [
        part(10_000, 9),
        // A last hundredth that takes most of the time.
        [part(9_900, 9), part(100, 5_000)].concat(),
        // Two unlike parts.
        [part(5_000, 1), part(5_000, 60)].concat(),
        [part(5_000, 60), part(5_000, 1)].concat(),
    ] {
        let mut kept = vec![Duration::ZERO];
        // Behind it steps by hand, then a `continue` from hit to hit.
        for lines in [run, part(200, 1), part(300, 3)] {
            for line in lines {
                let newest =
                    *kept.last().unwrap() + Duration::from_micros(line);
                kept.push(newest);
                if kept.len() > KEPT {
                    kept.remove(closest(&kept));
                }
                assert_eq!(
                    (kept[0], kept.last()),
                    (Duration::ZERO, Some(&newest))
                );
            }
            assert_eq!(kept.len(), KEPT);
            // The promise of `closest`; no line here takes longer.
            let limit =
                *kept.last().unwrap() * 2 / u32::try_from(KEPT - 1).unwrap();
            let widest = kept
                .windows(2)
                .map(|two| two[1].saturating_sub(two[0]))
                .max()
                .unwrap();
            assert!(widest <= limit, "{widest:?}, at most {limit:?}");
        }
    }
}

#[test]
fn a_run_goes_back_to_a_line_whose_checkpoint_is_gone() {
    let program = "spin = n => if n == 0 { 0 } else { spin (n - 1) }\n";
    let mut run = launched(&format!("{program}spin 200\n1 + 1\n"));
    run.set_breakpoints("owner.fipe".as_ref(), &[json!({ "line": 3 })]);
    run.advance(usize::MAX, &mut Outgoing::default());
    let kept: Vec<_> = run.moments.iter().map(|kept| kept.arrival).collect();
    assert_eq!((kept.len(), kept[0]), (KEPT, 1));
    assert_eq!(kept.last(), Some(&run.arrivals));
    let gone = (1..run.arrivals).find(|line| !kept.contains(line)).unwrap();
    for line in (gone..run.arrivals).rev() {
        run.back("stepBack").unwrap();
        run.advance(usize::MAX, &mut Outgoing::default());
        assert!(matches!(run.phase, Phase::Stopped));
        assert_eq!(run.arrivals, line);
    }
}

#[test]
fn a_kept_reply_is_not_given_to_another_member() {
    let program = "append ./never (bytes \"a\")\n";
    let mut run = launched(program);
    run.advance(usize::MAX, &mut Outgoing::default());
    assert_eq!(run.effects.len(), 2);
    run.effects.swap(0, 1);
    run.back("reverseContinue").unwrap();
    let mut out = Outgoing::default();
    run.advance(usize::MAX, &mut out);
    run.resume("continue").unwrap();
    out.take();
    run.advance(usize::MAX, &mut out);
    let sent = out.take();
    assert_eq!(
        sent[0]["body"]["output"],
        "the run cannot continue: error[CLI109] cli.dap.defect: the run \
         went back and came to another host call\n"
    );
    assert_eq!(sent.last().unwrap()["event"], "terminated");
}

/// No `Drop` is between the layers of a list of itself. The adapter keeps
/// such a value after the run let it go. A debug build has no room here for
/// a call for each of the 10,000 layers.
#[test]
fn a_list_of_itself_is_let_go_on_a_small_stack() {
    const DEEP: &str = "\
type Nest: Vec<Nest> where (len self) < 5
ten: Vec<Integer> = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
more: Nest -> Nest = l => ten | fold l (a i => [a])
deep: () -> Nest = () =>
    ten | fold [] (a i => ten | fold a (b j => ten | fold b (c k => more c)))
one: a -> Integer = x => 1
";
    let in_a_pipe = || {
        let text = "f: Integer -> Integer = i => [deep ()] | one\nf 1\n1 + 1";
        let mut run = launched(&format!("{DEEP}{text}\n"));
        run.checkpoint_each(usize::MAX);
        run.advance(usize::MAX, &mut Outgoing::default());
        assert!(matches!(run.phase, Phase::Ended));
        run
    };
    let in_a_variable = || {
        let text = "f: Integer -> Integer = i => {\n    d = deep ()\n    one d\n}\nf 1";
        let mut run = launched(&format!("{DEEP}{text}\n"));
        run.checkpoint_each(usize::MAX);
        run.set_breakpoints("owner.fipe".as_ref(), &[json!({ "line": 9 })]);
        run.advance(usize::MAX, &mut Outgoing::default());
        assert!(matches!(run.phase, Phase::Stopped));
        assert_eq!(run.scopes(0)[0]["name"], "Locals");
        run
    };
    let in_a_call = || {
        let mut declarations = Declarations::new();
        declarations
            .module("net", "pub give: a -> Integer")
            .unwrap();
        let checked =
            CheckedDeclarations::check(&declarations, &[], Limits::default());
        // The reply does not fit, so the run ends at the call.
        let trace = Replay::parse("call net.give (()) -> \"a\"").unwrap();
        let host = Host::Replay(trace, checked.unwrap());
        let text = format!("use net\n{DEEP}net.give (deep ())\n");
        let mut run = launched_with(&text, &declarations, host);
        run.checkpoint_each(usize::MAX);
        run.advance(usize::MAX, &mut Outgoing::default());
        assert!(matches!(run.phase, Phase::Faulted(_)));
        run
    };
    let waiting_in_a_with = || {
        let call = "time_effects.sleep (time_types.Duration 9000000000)";
        let host = StdHost::new(Policy::none()).with_time(TimeGroups {
            timer: true,
            ..TimeGroups::default()
        });
        let host =
            Host::Live(Box::new(host), fipe_host::checked_declarations());
        let text = format!("{DEEP}with k (deep ()) {{ {call} }}\n");
        let mut run = launched_with(&text, &fipe_host::declarations(), host);
        run.checkpoint_each(usize::MAX);
        run.advance(usize::MAX, &mut Outgoing::default());
        assert!(run.parked.is_some());
        run
    };
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || {
            drop(in_a_pipe());
            drop(in_a_variable());
            let mut run = in_a_variable();
            run.back("reverseContinue").unwrap();
            drop(in_a_call());
            drop(waiting_in_a_with());
        })
        .unwrap()
        .join()
        .unwrap();
}
