//! Release timings of the steps of `fipe run hello.fipe` with a warm
//! cache, each taken once in a new process: the first build of the host
//! declarations, the open of the cache directory, the read of the script
//! file (with its lex and parse), the script from the cache files on disk,
//! the checked host declarations from disk, the offers, the machine, the
//! gate and the run. The order is the command's, except that in the
//! command the first build of the host declarations happens inside the
//! graph read, while the child takes it before the cache open.
//!
//! The other rows repeat their work in one process, after the host
//! declarations were built and the heap was touched; these do not. Run by
//! `scripts/measure.sh`, or by hand in release with `TMPDIR` set:
//! `cargo test --release -p fipe-host-runner --test measure_fresh --
//! --ignored --nocapture --test-threads=1 measure_fresh_parts`.
//! Each row is
//! `measure<TAB>name<TAB>samples<TAB>median<TAB>least<TAB>most<TAB>unit<TAB>first`.
//!
//! How: `measure_fresh_parts` fills a cache directory below `TMPDIR`
//! once, then starts this same test binary eleven times (after one
//! unprinted start), each time on `measure_fresh_child`, which does the
//! steps once and prints one line per step. A child started without the
//! directory in its environment does nothing, so an ordinary run of all
//! ignored tests is not changed by it.
//!
//! Each step's clock covers only that step's call; the glue between
//! steps (a few `println!` and `black_box`) is outside. `fresh.total`
//! covers from before the first step to after the last, glue included.
//! The directory is made by `Cache::at`, as `fipe run` does with its
//! cache directory, so its open, its checks and its daily prune test are
//! inside `fresh.cache-open`. The script is `Documentation/examples/
//! hello.fipe`, the `cli.*/hello` script, with the home `hello`. The
//! graph read is a read of the file and its lex and parse, as
//! `Graph::read_in` does; the script then is checked from the text, so
//! the step `fresh.script-from-disk` does not read the file again.
#![cfg(unix)]
mod common;

use common::measure::{print, release_only};
use fipe_admit::admit::{
    CheckedMachine, Executable, Limits, ProducerLimits, RunLimits,
};
use fipe_check::check;
use fipe_embed::embed::{run::Stop, Outcome, Reply};
use fipe_host::{Host, Policy, SourceProfile};
use fipe_host_runner::{cache::Cache, Graph, PrepareProfile};
use std::{
    env, fs,
    hint::black_box,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    time::Instant,
};

const DIRECTORY: &str = "FIPE_MEASURE_FRESH_DIR";
const CHILDREN: usize = 11;

fn hello() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Documentation/examples/hello.fipe")
}

/// Run `work`, record its time in microseconds under `name`, and keep
/// its result alive until the caller drops it.
fn step<T>(
    times: &mut Vec<(&'static str, f64)>,
    name: &'static str,
    work: impl FnOnce() -> T,
) -> T {
    let start = Instant::now();
    let value = black_box(work());
    times.push((name, start.elapsed().as_secs_f64() * 1e6));
    value
}

/// The steps of a warm `fipe run hello.fipe`, once, each timed.
fn sequence(directory: &Path) -> Vec<(&'static str, f64)> {
    let mut times = Vec::new();
    let begin = Instant::now();
    let declarations = step(&mut times, "host-declarations", || {
        SourceProfile::Legacy.declarations()
    });
    let cache =
        step(&mut times, "cache-open", || Cache::at(directory).unwrap());
    let path = hello();
    let graph = step(&mut times, "graph-read", || {
        Graph::read_in(&path, SourceProfile::Legacy).unwrap()
    });
    let text = fs::read_to_string(&path).unwrap();
    let report = step(&mut times, "script-from-disk", || {
        Executable::check_script_cached(
            &text,
            "hello",
            vec![],
            &declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
            &cache,
        )
        .unwrap()
    });
    let executable = report.into_executable().unwrap();
    let checked = step(&mut times, "checked-declarations-disk", || {
        SourceProfile::Legacy.checked_declarations(Some(&cache))
    });
    let offers = step(&mut times, "host-offers", || {
        Rc::new(Host::offers(checked).unwrap())
    });
    let mut machine: CheckedMachine<'static, Host, Reply> =
        step(&mut times, "machine-new", || {
            CheckedMachine::new(offers, None)
        });
    let limits = RunLimits::default();
    step(&mut times, "begin", || {
        machine.begin(&executable, limits).unwrap();
    });
    let mut host = Host::new(Policy::none());
    step(&mut times, "run", || {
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
                    let (id, reply) = machine
                        .dispatch(&mut host, limits)
                        .unwrap()
                        .into_parts();
                    outcome = machine.reply(&id, reply, limits).unwrap();
                }
            }
        }
    });
    times.push(("total", begin.elapsed().as_secs_f64() * 1e6));
    black_box(&graph);
    times
}

/// The child of `measure_fresh_parts`: the steps once, one line each.
#[test]
#[ignore = "child of measure_fresh_parts; does nothing alone"]
fn measure_fresh_child() {
    let Some(directory) = env::var_os(DIRECTORY) else {
        return;
    };
    release_only();
    for (name, microseconds) in sequence(Path::new(&directory)) {
        println!("fresh\t{name}\t{microseconds:.1}");
    }
}

/// The steps of a warm `fipe run hello.fipe`, each once in a new process.
///
/// Rows `fresh.<step>`, unit `ms`, 11 samples (11 processes). Inside the
/// clock of a step: the call named (see the header). Outside: the other
/// steps, the start of the process, its exit and everything the command
/// does besides (argument parsing, output). Their account against
/// `cli.run-warm/legacy/hello` is in the report.
#[test]
#[ignore = "release timings of each step of a warm run in a new process"]
fn measure_fresh_parts() {
    release_only();
    let temporary =
        env::var_os("TMPDIR").expect("set TMPDIR to a directory outside /tmp");
    let directory = PathBuf::from(temporary)
        .join(format!("measure-fresh-{}", std::process::id()));
    // Fills the cache: the first run in this process is cold.
    sequence(&directory);
    let child = || {
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "--nocapture",
                "--test-threads=1",
                "measure_fresh_child",
            ])
            .env(DIRECTORY, &directory)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once("fresh\t"))
            .map(|(_, rest)| {
                let (name, us) = rest.split_once('\t').unwrap();
                (name.to_owned(), us.parse::<f64>().unwrap())
            })
            .collect::<Vec<_>>()
    };
    child();
    let runs: Vec<_> = (0..CHILDREN).map(|_| child()).collect();
    for (at, (name, _)) in runs[0].iter().enumerate() {
        let figures = runs.iter().map(|run| run[at].1).collect();
        print(&format!("fresh.{name}"), "ms", figures);
    }
    fs::remove_dir_all(&directory).unwrap();
}
