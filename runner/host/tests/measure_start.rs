//! Release timings of starting a script: preparing it cold, the parts of
//! a warm start, the gate again on a loaded machine, boot with several
//! prepared scripts, and the start of a session.
//!
//! Run by `scripts/measure.sh`, or by hand in release:
//! `cargo test --release -p fipe-host-runner --test measure_start --
//! --ignored --nocapture`. Each row is one line
//! `measure<TAB>name<TAB>samples<TAB>median<TAB>least<TAB>most<TAB>unit<TAB>first`
//! (`first` is the first timed sample; see `common/measure.rs`).
//! A debug build stops with an error message.
//!
//! The scripts are `short` (the text of `hello.fipe`) and `types-module`
//! (3 KB with one file module, not the `03-types` of the `cli` rows); see
//! `common/measure.rs`. The host declarations are the std
//! host's Legacy ones, which `fipe run` uses by default, unless a row
//! says Standard. Every row says what its clock covers: the work named,
//! and nothing made before it (inputs, clones, machines) or after it
//! (dropping the result).
//!
//! The key and the entry decode of a warm start sit inside the cache of
//! `fipe-admit` and are timed in its own test (`measure_warm.rs`).
mod common;

use common::measure::{
    print, release_only, row_each, row_with, scripts, timed, Memory, Script,
};
use fipe_admit::admit::{
    CheckedMachine, CheckedSession, Executable, Limits, Offers, ProducerLimits,
    RunLimits, Scripts,
};
use fipe_check::check;
use fipe_embed::embed::{run::Stop, Outcome, Reply};
use fipe_host::{Host, Policy, SourceProfile};
use fipe_host_runner::PrepareProfile;
use fipe_lex::lex;
use fipe_parse::parse;
use fipe_semantic::decl::Declarations;
use fipe_session::session::Session;
use fipe_value::value::Value;
use std::{hint::black_box, rc::Rc, thread};

type Machine = CheckedMachine<'static, Host, Reply>;

const SAMPLES: usize = 21;
/// Samples of a row that takes a few hundred milliseconds or more.
const SLOW: usize = 11;

fn options() -> check::Options {
    check::Options::default()
}

/// Check `script` cold on a new producer, as `fipe run` does with the
/// Legacy profile and no cache.
fn cold(
    script: &Script,
    files: Vec<(String, String)>,
    declarations: &Declarations,
) -> Executable {
    let report = Executable::check_script(
        black_box(&script.text),
        script.home,
        files,
        black_box(declarations),
        options(),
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

/// Rows 1: preparing one script cold.
///
/// - `prepare.guarded-cold`: `Executable::check_script` on a new
///   producer: the producer (prelude and host declarations checked), the
///   check, the compile and the publish. Outside: the file texts
///   (cloned beforehand) and the dropping of the result. The declarations
///   are built once beforehand and passed by reference; any copy that
///   `check_script` makes of them is inside the clock.
/// - `prepare.guarded-prepared`: `Executable::check_prepared_script`
///   over the Standard library prepared beforehand, with the Standard
///   host declarations. The preparation of the library is outside.
/// - `prepare.unguarded-check`: lex and parse of the script and its file,
///   then `check::check_at`; no producer, no compile. Outside: the
///   declarations.
/// - `prepare.unguarded-compile`: `check::program` of the checked unit.
///   Outside: lex, parse and check.
/// - `prepare.library-bound`: the first `prepared()` of a profile on a
///   thread, which selects and parses its sources and checks none. Each
///   sample is a new thread; the thread, and the host declarations of
///   the profile (built once beforehand), are outside the clock.
#[test]
#[ignore = "release timings of preparing a script cold"]
fn measure_prepare() {
    release_only();
    let declarations = SourceProfile::Legacy.declarations();
    let standard = SourceProfile::Standard.prepared().unwrap();
    for script in scripts() {
        let label = script.label;
        let name = |row: &str| format!("prepare.{row}/{label}");
        row_with(
            &name("guarded-cold"),
            "ms",
            SLOW,
            || script.files.clone(),
            |files| cold(&script, files, &declarations),
        );
        row_with(
            &name("guarded-prepared"),
            "ms",
            SLOW,
            || script.files.clone(),
            |files| {
                let report = Executable::check_prepared_script(
                    black_box(&script.text),
                    script.home,
                    files,
                    black_box(&standard),
                    options(),
                    Limits::default(),
                    ProducerLimits::default(),
                )
                .unwrap();
                assert!(
                    report.diagnostics().is_empty(),
                    "{:?}",
                    report.diagnostics()
                );
                report
            },
        );
        let check_text = || {
            let module = parse::parse(lex::lex(&script.text)).unwrap();
            let files: Vec<_> = script
                .files
                .iter()
                .map(|(stem, text)| {
                    (stem.clone(), parse::parse(lex::lex(text)).unwrap())
                })
                .collect();
            check::check_at(
                &module,
                black_box(&declarations),
                &files,
                options(),
                Some(script.home),
            )
            .unwrap()
        };
        row_with(
            &name("unguarded-check"),
            "ms",
            SAMPLES,
            || (),
            |()| check_text(),
        );
        row_with(
            &name("unguarded-compile"),
            "ms",
            SAMPLES,
            check_text,
            |unit| (check::program(black_box(&unit)), unit),
        );
    }
    for (label, profile) in [
        ("standard", SourceProfile::Standard),
        ("none", SourceProfile::None),
    ] {
        drop(profile.declarations());
        let on_new_thread = move || {
            thread::spawn(move || timed(|| profile.prepared()))
                .join()
                .unwrap()
        };
        on_new_thread();
        let figures = (0..SLOW).map(|_| on_new_thread()).collect();
        print(&format!("prepare.library-bound/{label}"), "ms", figures);
    }
}

/// Script `n` of the rows with many scripts.
fn one_line(n: usize) -> String {
    format!("[1, 2, 3] | map (n => n * 2) | fold {n} (a b => a + b)")
}

/// Row 1b: N one-line scripts checked cold, alone and through one value.
///
/// The scripts are the 100 of `boot` (they differ in one number), the
/// first N of them, each with no file. Each sample is the loop over N,
/// the executables kept until the clock stops.
///
/// - `prepare.alone/N`: `Executable::check_script` for each, on a
///   producer of its own, the Prelude and the host declarations checked
///   N times.
/// - `prepare.shared/N`: one `Scripts` made from the declarations, then
///   `check` for each; both are inside the clock. These scripts have no
///   files and no error, so the Prelude is checked on its own once, and
///   the host declarations, Prelude module included, once for all N, and
///   each Prelude type is compared with them once.
///   Outside: the declarations (built beforehand) and the script texts.
///
/// `prepare.alone/100` takes some tens of seconds a sample, so it has 3.
#[test]
#[ignore = "release timings of N one-line scripts checked cold"]
fn measure_prepare_many() {
    release_only();
    let declarations = SourceProfile::Legacy.declarations();
    let texts: Vec<String> = (0..100).map(one_line).collect();
    let one = |report: Result<_, _>| {
        let report: fipe_admit::admit::CheckedReport = report.unwrap();
        assert!(report.diagnostics().is_empty());
        report.into_executable().unwrap()
    };
    for count in [1, 10, 100] {
        let samples = if count == 100 { 3 } else { SLOW };
        let alone = || {
            let run = || {
                texts[..count]
                    .iter()
                    .map(|text| {
                        one(Executable::check_script(
                            black_box(text),
                            "root",
                            vec![],
                            black_box(&declarations),
                            options(),
                            Limits::default(),
                            ProducerLimits::default(),
                        ))
                    })
                    .collect::<Vec<_>>()
            };
            timed(run)
        };
        let shared = || {
            timed(|| {
                let scripts = Scripts::new(
                    black_box(&declarations).clone(),
                    Limits::default(),
                    ProducerLimits::default(),
                )
                .unwrap();
                texts[..count]
                    .iter()
                    .map(|text| {
                        one(scripts.check(
                            black_box(text),
                            "root",
                            vec![],
                            options(),
                        ))
                    })
                    .collect::<Vec<_>>()
            })
        };
        // One untimed pass of each loop first.
        alone();
        shared();
        let figures =
            |work: &dyn Fn() -> f64| (0..samples).map(|_| work()).collect();
        print(&format!("prepare.alone/{count}"), "ms", figures(&alone));
        print(&format!("prepare.shared/{count}"), "ms", figures(&shared));
    }
}

/// Run a begun machine to its result, answering each host call with
/// `host`.
fn finish(machine: &mut Machine, host: &mut Host) -> Value {
    let limits = RunLimits::default();
    let mut outcome = loop {
        match machine.next_stop(limits).unwrap() {
            Stop::Request(request) => break Outcome::Request(request),
            Stop::Done(result) => break Outcome::Done(result),
            Stop::Before(_) | Stop::After(..) => {}
        }
    };
    loop {
        match outcome {
            Outcome::Done(result) => return result.unwrap(),
            Outcome::Request(_) => {
                let (id, reply) =
                    machine.dispatch(host, limits).unwrap().into_parts();
                outcome = machine.reply(&id, reply, limits).unwrap();
            }
        }
    }
}

/// The script checked through `store`: cold the first time, then the
/// stored entries.
fn cached(
    store: &Memory,
    declarations: &Declarations,
    script: &Script,
) -> Executable {
    let report = Executable::check_script_cached(
        &script.text,
        script.home,
        script.files.clone(),
        declarations,
        options(),
        Limits::default(),
        ProducerLimits::default(),
        store,
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.into_executable().unwrap()
}

/// Rows 2 and 3: the parts of a warm start over an in-memory store, and
/// the gate again.
///
/// - `warm.hit-whole`: `check_script_cached` on a hit: key, three
///   entries read and decoded, checked against the limits, the report.
///   The clone of the file list and the assertion on the diagnostics, a
///   few microseconds, are inside (so too in `boot.*`).
///   The sum of the parts, with `warm.key` and `warm.decode-*` of the
///   cache test, is below it by what the validation and the report take.
/// - `warm.checked-declarations`: the host declarations from the store
///   (`PrepareProfile::checked_declarations` on a hit): their key and
///   decode. Same for both scripts.
/// - `warm.offers`: `Host::offers` of the checked declarations: one
///   offer per member and the comparison of each with its member. The
///   clone of the checked declarations is outside.
/// - `warm.machine-new`: `CheckedMachine::new` over the offers; a sample
///   is the mean of 1,000 (the inputs are made first, the machines dropped
///   after the clock).
/// - `warm.begin-fresh`: `begin` of the executable on a new machine:
///   the whole gate and the join of the program. The machine is made
///   outside the clock.
/// - `warm.run`: from a begun run to its result, the host calls and
///   their answers included (the two scripts make none). The begin is
///   outside.
/// - `gate.begin-again`: `begin` of the same executable on the machine
///   that has just run it, after its run ended. The run between two
///   samples is outside the clock.
/// - `gate.start-admitted`: `Admitted::start` of the value that
///   `Executable::admit` made once, outside the clock: the new machine
///   with the run begun, and no proof; a sample is the mean of 1,000
///   (the machines are dropped after the clock). Compare
///   `warm.begin-fresh`, which proves and joins the program on a
///   machine made outside the clock, in ms.
#[test]
#[ignore = "release timings of the parts of a warm start"]
fn measure_warm_start() {
    release_only();
    let store = Memory::default();
    let declarations = SourceProfile::Legacy.declarations();
    let checked = SourceProfile::Legacy.checked_declarations(Some(&store));
    row_with(
        "warm.checked-declarations",
        "ms",
        SAMPLES,
        || (),
        |()| SourceProfile::Legacy.checked_declarations(Some(&store)),
    );
    row_with(
        "warm.offers",
        "ms",
        SAMPLES,
        || checked.clone(),
        |checked| Host::offers(checked).unwrap(),
    );
    let offers: Rc<Offers<'static, Host, Reply>> =
        Rc::new(Host::offers(checked).unwrap());
    row_each(
        "warm.machine-new",
        "us",
        (SAMPLES, 1000),
        || Rc::clone(&offers),
        |offers| CheckedMachine::new(offers, None),
    );
    let limits = RunLimits::default();
    let mut host = Host::new(Policy::none());
    for script in scripts() {
        let label = script.label;
        let executable = cached(&store, &declarations, &script);
        row_with(
            &format!("warm.hit-whole/{label}"),
            "ms",
            SAMPLES,
            || (),
            |()| cached(&store, &declarations, &script),
        );
        let fresh = || CheckedMachine::new(Rc::clone(&offers), None);
        row_with(
            &format!("warm.begin-fresh/{label}"),
            "ms",
            SAMPLES,
            fresh,
            |mut machine| {
                machine.begin(black_box(&executable), limits).unwrap();
                machine
            },
        );
        row_with(
            &format!("warm.run/{label}"),
            "ms",
            SAMPLES,
            || {
                let mut machine = fresh();
                machine.begin(&executable, limits).unwrap();
                machine
            },
            |mut machine| {
                let value = finish(&mut machine, &mut host);
                (machine, value)
            },
        );
        let mut machine = fresh();
        machine.begin(&executable, limits).unwrap();
        finish(&mut machine, &mut host);
        let figures = (0..SAMPLES)
            .map(|_| {
                let begin = timed(|| {
                    machine.begin(black_box(&executable), limits).unwrap();
                });
                finish(&mut machine, &mut host);
                begin
            })
            .collect();
        print(&format!("gate.begin-again/{label}"), "ms", figures);
        let admitted = executable.admit(&offers, limits).unwrap();
        row_each(
            &format!("gate.start-admitted/{label}"),
            "us",
            (SAMPLES, 1000),
            || (),
            |()| admitted.start(None, limits).unwrap(),
        );
    }
}

/// Row 6: boot with N prepared scripts.
///
/// Each sample is the loop over the first N of 100 scripts that differ
/// in one number, each read from the store with `check_script_cached`
/// and turned into its `Executable`; the store was filled by a cold
/// check of every one beforehand. Inside the clock: N keys, N producers
/// and contexts and scripts decoded, N reports. Outside: the cold
/// checks, the offers and the machine (a boot that goes on to run
/// the scripts adds them), and dropping the executables.
/// `boot.per-script` is the same samples divided by N.
#[test]
#[ignore = "release timings of boot with prepared scripts"]
fn measure_boot() {
    release_only();
    let store = Memory::default();
    let declarations = SourceProfile::Legacy.declarations();
    let scripts: Vec<Script> = (0..100)
        .map(|n| Script {
            label: "boot",
            text: one_line(n),
            home: "root",
            files: vec![],
        })
        .collect();
    for script in &scripts {
        drop(cached(&store, &declarations, script));
    }
    for count in [1, 10, 100] {
        // One untimed pass of this loop first.
        for script in &scripts[..count] {
            drop(cached(&store, &declarations, script));
        }
        let figures: Vec<f64> = (0..SLOW)
            .map(|_| {
                timed(|| {
                    scripts[..count]
                        .iter()
                        .map(|script| cached(&store, &declarations, script))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let each = figures
            .iter()
            .map(|us| us / f64::from(u32::try_from(count).unwrap()))
            .collect();
        print(&format!("boot.whole/{count}"), "ms", figures);
        print(&format!("boot.per-script/{count}"), "ms", each);
    }
}

/// Row 6b: boot with N scripts through one value over a store.
///
/// The scripts are the first N of those of `boot.whole`. Each sample makes
/// one `Scripts` with `Scripts::with_store` and checks every script with
/// it; the executables are kept until the clock stops.
///
/// - `boot.shared-first/N`: over an empty store in memory: the checks of
///   `prepare.shared/N`, the keys, and the encoding of the entries.
/// - `boot.shared-second/N`: over the store such a start filled: the
///   Prelude and the declarations decoded once, and N scripts.
///
/// Outside: the declarations (built beforehand; their clone is inside)
/// and, as for `boot.whole`, the offers and the runs.
#[test]
#[ignore = "release timings of boot with many scripts over one store"]
fn measure_boot_shared() {
    release_only();
    let declarations = SourceProfile::Legacy.declarations();
    let texts: Vec<String> = (0..50).map(one_line).collect();
    for count in [1, 10, 50] {
        let boot = |store: Rc<Memory>| {
            let scripts = Scripts::with_store(
                black_box(&declarations).clone(),
                Limits::default(),
                ProducerLimits::default(),
                store,
            )
            .unwrap();
            texts[..count]
                .iter()
                .map(|text| {
                    scripts
                        .check(black_box(text), "root", vec![], options())
                        .unwrap()
                        .into_executable()
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        let row = |name| format!("boot.shared-{name}/{count}");
        row_with(&row("first"), "ms", SLOW, Rc::default, boot);
        let filled: Rc<Memory> = Rc::default();
        boot(Rc::clone(&filled));
        row_with(&row("second"), "ms", SLOW, || Rc::clone(&filled), boot);
    }
}

/// Row 7: session start.
///
/// - `session.checked-new`: `CheckedSession::new` over the declarations
///   of the profile: the producer, with the prelude and the declarations
///   checked.
/// - `session.unguarded-new`: `Session::new` over the same declarations;
///   a sample is the mean of 1,000 (inputs made first, sessions dropped
///   after the clock).
///
/// Outside: the declarations (made by the setup of each run) and the
/// dropping of the session.
#[test]
#[ignore = "release timings of the start of a session"]
fn measure_session() {
    release_only();
    for (label, profile) in [
        ("legacy", SourceProfile::Legacy),
        ("standard", SourceProfile::Standard),
    ] {
        row_with(
            &format!("session.checked-new/{label}"),
            "ms",
            SLOW,
            || profile.declarations(),
            |declarations| {
                CheckedSession::new(
                    declarations,
                    options(),
                    Limits::default(),
                    ProducerLimits::default(),
                )
                .unwrap()
            },
        );
        row_each(
            &format!("session.unguarded-new/{label}"),
            "us",
            (SAMPLES, 1000),
            || profile.declarations(),
            Session::new,
        );
    }
}
