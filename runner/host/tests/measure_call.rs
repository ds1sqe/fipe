//! Release timings of a call: into loaded code (a retained function
//! called again and again) and of one host call inside a run with
//! 10, 100 and 1,000 offers installed.
//!
//! Run by `scripts/measure.sh`, or by hand in release:
//! `cargo test --release -p fipe-host-runner --test measure_call --
//! --ignored --nocapture --test-threads=1`. Each row is one line
//! `measure<TAB>name<TAB>samples<TAB>median<TAB>least<TAB>most<TAB>unit`.
//! A debug build stops with an error message.
//!
//! The host here is the test's own: a module `host` of members
//! `pub mN: Integer -> Integer`, each offered with a handler that returns
//! the constant 1. The handler does no work, so the figures are of the
//! call path, not of any host function.
mod common;

use common::measure::{print, release_only, row_batch};
use fipe_admit::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, Executable, HostCall,
    Limits, Offer, OfferLimits, Offers, ProducerLimits, RunBound, RunError,
    RunLimits, Transport,
};
use fipe_check::check;
use fipe_embed::embed::{Outcome, Reply};
use fipe_semantic::decl::Declarations;
use fipe_value::value::Value;
use fipe_vm::vm::Fault;
use std::{hint::black_box, rc::Rc};

type Calls = Rc<Offers<'static, u64, Reply>>;

/// A header of `count` members `m0`, `m1`, ... and offers for all of them.
fn host(count: usize) -> (Declarations, Calls) {
    let text = (0..count)
        .map(|n| format!("pub m{n}: Integer -> Integer\n"))
        .collect::<Vec<_>>()
        .concat();
    let mut declarations = Declarations::new();
    declarations.module("host", &text).unwrap();
    let checked =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let rows = (0..count)
        .map(|n| {
            Offer::new(
                checked.declaration(n).unwrap(),
                Transport::Value,
                |calls: &mut u64, _: HostCall<'_>| {
                    *calls += 1;
                    Reply::Value(Ok(Value::Int(1)))
                },
            )
        })
        .collect();
    let offers = Offers::new(checked, rows, OfferLimits::default()).unwrap();
    (declarations, Rc::new(offers))
}

/// Run the begun or entered `outcome` to its result, answering each
/// host call with the offers' handler.
fn answer(
    machine: &mut CheckedMachine<'static, u64, Reply>,
    mut outcome: Outcome<Result<Value, Fault>>,
    calls: &mut u64,
) -> Value {
    let limits = RunLimits::default();
    loop {
        match outcome {
            Outcome::Done(result) => return result.unwrap(),
            Outcome::Request(_) => {
                let (id, reply) =
                    machine.dispatch(calls, limits).unwrap().into_parts();
                outcome = machine.reply(&id, reply, limits).unwrap();
            }
        }
    }
}

/// Row 4: a call into loaded code.
///
/// A session line defines `f: Integer -> Integer`; the machine runs it
/// and retains the result; each call is `run_root(root, Some(Int 1))`.
/// Inside the clock: `run_root`, that is the whole gate on the retained
/// root and the run to its result, and for the host row `dispatch` and
/// `reply` of the one call. Outside: the session, the first run,
/// `retain_result`.
/// - `call.root-identity`: `f n = n`, no host call.
/// - `call.root-plus`: `f n = n + 1`, no host call; the body reaches the
///   prelude's `+`, which the gate walks.
/// - `call.root-onehost`: `f n = host.m0 n`, answered by the constant
///   handler.
///
/// A sample is the mean of 1,000 calls on one machine.
#[test]
#[ignore = "release timings of a call into loaded code"]
fn measure_root_call() {
    release_only();
    let (declarations, offers) = host(1);
    for (name, line) in [
        ("call.root-identity", "f: Integer -> Integer = n => n\nf"),
        ("call.root-plus", "f: Integer -> Integer = n => n + 1\nf"),
        (
            "call.root-onehost",
            "use host\nf: Integer -> Integer = n => host.m0 n\nf",
        ),
    ] {
        let mut session = CheckedSession::new(
            declarations.clone(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report)) = session.line(line) else {
            panic!("{line}")
        };
        let executable = report.into_executable().unwrap();
        let mut machine = CheckedMachine::new(Rc::clone(&offers), None);
        let limits = RunLimits::default();
        let Ok(Outcome::Done(Ok(Value::Function(_)))) =
            machine.run(&executable, limits)
        else {
            panic!("{line}: no function")
        };
        let root = machine.retain_result().unwrap();
        let mut calls = 0;
        row_batch(name, "us", (11, 1000), || {
            let outcome = machine
                .run_root(&root, Some(black_box(Value::Int(1))), limits)
                .unwrap();
            answer(&mut machine, outcome, &mut calls)
        });
        assert_eq!(calls == 0, name != "call.root-onehost");
    }
}

/// A script that loops `count` times over `body`, a fold whose step is
/// `a => a + body`.
fn looped(declarations: &Declarations, body: &str, count: usize) -> Executable {
    let text = format!(
        "use host\nfold 0 (a _ => a + ({body})) (bytes \"{}\")\n",
        "x".repeat(count)
    );
    let report = Executable::check_script(
        &text,
        "root",
        vec![],
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.into_executable().unwrap()
}

/// Whether `executable` runs to its result with at most `work` units of
/// admission work in each of its entries, on a new machine.
fn fits(offers: &Calls, executable: &Executable, work: u64) -> bool {
    let limits = RunLimits {
        work,
        ..RunLimits::default()
    };
    let mut machine = CheckedMachine::new(Rc::clone(offers), None);
    let mut calls = 0;
    let mut outcome = match machine.run(executable, limits) {
        Ok(outcome) => outcome,
        Err(RunError::LimitExceeded {
            bound: RunBound::Work,
            ..
        }) => return false,
        Err(other) => panic!("{other:?}"),
    };
    while let Outcome::Request(_) = outcome {
        let step = machine.dispatch(&mut calls, limits).and_then(|sent| {
            let (id, reply) = sent.into_parts();
            machine.reply(&id, reply, limits)
        });
        match step {
            Ok(next) => outcome = next,
            Err(RunError::LimitExceeded {
                bound: RunBound::Work,
                ..
            }) => return false,
            Err(other) => panic!("{other:?}"),
        }
    }
    true
}

/// The least work quota under which `fits` holds, by bisection.
fn least_work(offers: &Calls, executable: &Executable) -> u64 {
    assert!(fits(offers, executable, 100_000_000));
    let (mut low, mut high) = (0, 100_000_000);
    while low < high {
        let middle = low + (high - low) / 2;
        if fits(offers, executable, middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

/// Row 5: one host call inside a run, with N offers installed.
///
/// - `call.in-run/N`: the time of one call. A sample runs four scripts on
///   new machines: a fold of 1,000 steps whose step calls `host.m0`, the
///   same fold of one step, and the two folds without the call. The
///   figure is `((with1000 - with1) - (loop1000 - loop1)) / 999`:
///   the gate, the join and the fold's own steps cancel, what is left
///   is the call: the VM's stop, the lookup among the N offers,
///   `dispatch`, the handler, `reply` and its checks. Inside each clock:
///   `run` and the loop of `dispatch` and `reply` to the result.
///   Outside: the checks of the scripts, the offers, the new machines.
/// - `call.work-quota/N` and `call.work-quota-nocall/N`: the least
///   `RunLimits::work` under which the script of one call, and the
///   same script without the call, run to their result (every entry of
///   a run has its own meter, so this is the largest entry, not a sum).
///   The difference is what the call and its proof add.
#[test]
#[ignore = "release timings of a host call inside a run"]
fn measure_host_call() {
    release_only();
    for count in [10, 100, 1000] {
        let (declarations, offers) = host(count);
        let steps = 1000;
        let scripts = [
            ("host.m0 1", steps),
            ("host.m0 1", 1),
            ("1", steps),
            ("1", 1),
        ]
        .map(|(body, times)| looped(&declarations, body, times));
        let run = |executable: &Executable| {
            let mut machine = CheckedMachine::new(Rc::clone(&offers), None);
            let mut calls = 0;
            let start = std::time::Instant::now();
            let outcome = machine
                .run(black_box(executable), RunLimits::default())
                .unwrap();
            black_box(answer(&mut machine, outcome, &mut calls));
            start.elapsed().as_secs_f64() * 1e6
        };
        let figures = (0..11)
            .map(|_| {
                let [with, with1, base, base1] = scripts.each_ref().map(run);
                ((with - with1) - (base - base1))
                    / f64::from(u32::try_from(steps - 1).unwrap())
            })
            .collect();
        print(&format!("call.in-run/{count}"), "us", figures);
        let single = looped(&declarations, "host.m0 1", 1);
        let none = looped(&declarations, "1", 1);
        for (name, executable) in [
            ("call.work-quota", &single),
            ("call.work-quota-nocall", &none),
        ] {
            let work = f64::from(
                u32::try_from(least_work(&offers, executable)).unwrap(),
            );
            print(&format!("{name}/{count}"), "work", vec![work]);
        }
    }
}
