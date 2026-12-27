use super::*;
use crate::{lines::Files, run::Host};
use fipe_admit::admit::Executable;
use fipe_host::{Host as StdHost, Policy};
use serde_json::json;

/// `text` to be run live, with nothing permitted, with a checkpoint at every
/// line.
fn launched(text: &str) -> Debuggee {
    let code = Executable::check_script(
        text,
        "owner",
        vec![],
        &fipe_host::declarations(),
        fipe_check::check::Options::default(),
        fipe_admit::admit::Limits::default(),
        fipe_admit::admit::ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap();
    let host = Host::Live(
        Box::new(StdHost::new(Policy::none())),
        fipe_host::checked_declarations(),
    );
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
