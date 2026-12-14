//! Qualification of the std host's `environment` rows on the Standard
//! profile: the cost matrix over entries, arguments, lookups and
//! enumerations, on the host `fipe run --host-profile standard` builds
//! and on an application environment that reads nothing from the
//! process; and the Legacy `cli`, `sys` and `with cwd` answers
//! unchanged beside them.
//!
//! The counters are measured, not derived: host calls dispatched, the
//! checked machine's charge units, and whether two replies share one
//! text (pointer identity). Timings are the ignored test at the end,
//! for a release build.
use fipe_admit::admit::{
    CheckedMachine, Executable, Limits as InterfaceLimits, ProducerLimits,
    Profile, RunBound, RunError, RunLimits,
};
use fipe_check::check;
use fipe_embed::embed::{Outcome, Reply};
use fipe_host::{
    EnvGrants, EnvScope, Environment, Host, Policy, SourceProfile,
};
use fipe_host_runner::{load, load_checked, HostRun, PrepareProfile};
use fipe_value::value::Value;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    rc::Rc,
    time::Instant,
};

type Provider = Rc<RefCell<BTreeMap<String, String>>>;

const ENTRIES: [usize; 5] = [0, 1, 16, 256, 4096];
const ARGS: [usize; 4] = [0, 1, 16, 4096];
const LOOKUPS: [usize; 2] = [1, 10_000];
const ENUMERATIONS: [usize; 2] = [1, 100];

/// Charge units of one `env.get` in [`GET`]: the call, the reply fit's
/// lookup of its two records and its match, a present value one `len`
/// more than an absent one or an error.
const GET_PRESENT: u64 = 17;
const GET_ABSENT: u64 = 15;
/// Charge units of one `env.vars` in [`VARS`] over no variables, the
/// reply fit's lookup of its record and vector included; each variable
/// adds [`VARS_ROW`], the lookup of its pair.
const VARS_CALL: u64 = 17;
const VARS_ROW: u64 = 1;
/// The least admission work quota an `env.vars` reply over no
/// variables fits in, the run after it included; each variable adds
/// [`VARS_REPLY_WORK_ROW`].
const VARS_REPLY_WORK: u64 = 152;
const VARS_REPLY_WORK_ROW: u64 = 71;

/// One lookup of `K0000`: its length, 0 when absent, 100 refused.
const GET: &str =
    "env.get \"K0000\" | { Ok (Just v) => len v, Ok Nothing => 0, Err _ => 100 }";
/// One enumeration: its length, 100000 refused.
const VARS: &str = "env.vars () | { Ok rows => len rows, Err _ => 100000 }";

/// A script checked against the Standard profile's prepared `std`.
fn checked(text: &str) -> Executable {
    let prepared = SourceProfile::Standard.prepared().unwrap();
    let report = Executable::check_prepared_script(
        text,
        "main",
        vec![],
        &prepared,
        check::Options::default(),
        InterfaceLimits::default(),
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

/// A script running `body` once per byte of a `times`-byte text, the
/// sum of its results the value.
fn repeated(body: &str, times: usize) -> Executable {
    checked(&format!(
        "use std.env\nfold 0 (n _ => n + ({body})) (bytes \"{}\")\n",
        "x".repeat(times)
    ))
}

/// The std host's Standard handler table, built once per thread, so a
/// run's time is the run's alone.
fn profile() -> Rc<Profile<'static, Host, Reply>> {
    thread_local! {
        static PROFILE: Rc<Profile<'static, Host, Reply>> = Rc::new(
            Host::profile(SourceProfile::Standard.checked_declarations(None)).unwrap(),
        );
    }
    PROFILE.with(Rc::clone)
}

/// What one run measured.
#[derive(Debug)]
struct Ran {
    value: Value,
    /// Host calls dispatched.
    calls: usize,
    /// The checked machine's charge units for the whole run.
    charged: u64,
}

/// Run `executable` to its end, each call answered by `host`, calling
/// `between` with the host and the call's number before each dispatch.
fn run_with(
    host: &mut Host,
    executable: &Executable,
    mut between: impl FnMut(&mut Host, usize),
) -> Ran {
    let mut machine = CheckedMachine::new(profile(), None);
    let limits = RunLimits::default();
    let mut outcome = machine.run(executable, limits).unwrap();
    let mut calls = 0;
    let value = loop {
        match outcome {
            Outcome::Done(result) => break result.unwrap(),
            Outcome::Request(_) => {
                between(host, calls);
                calls += 1;
                let (id, reply) =
                    machine.dispatch(host, limits).unwrap().into_parts();
                outcome = machine.reply(&id, reply, limits).unwrap();
            }
        }
    };
    Ran {
        value,
        calls,
        charged: machine.charged(),
    }
}

fn run(host: &mut Host, executable: &Executable) -> Ran {
    run_with(host, executable, |_, _| {})
}

/// The host `fipe run --host-profile standard -- ARGS` builds: the
/// arguments supplied and granted, nothing else supplied, no write
/// root.
fn standard(args: Vec<String>) -> Host {
    let mut environment = Environment::new().with_args(args).unwrap();
    environment.grants = EnvGrants {
        args: true,
        ..EnvGrants::default()
    };
    Host::new(Policy::none()).with_environment(environment)
}

/// An application's environment: every member supplied by the
/// embedder and granted, the variables read from `provider`.
fn custom(args: Vec<String>, provider: &Provider) -> Host {
    let mut environment = Environment::new()
        .with_args(args)
        .unwrap()
        .with_cwd("/app".into())
        .with_variables(Rc::clone(provider));
    environment.grants = EnvGrants {
        args: true,
        cwd: true,
        get: EnvScope::Everything,
        vars: EnvScope::Everything,
    };
    Host::new(Policy::none()).with_environment(environment)
}

/// `count` variables `K0000`.. each holding `v`.
fn provider(count: usize) -> Provider {
    Rc::new(RefCell::new(
        (0..count)
            .map(|n| (format!("K{n:04}"), "v".into()))
            .collect(),
    ))
}

fn args(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("a{n}")).collect()
}

/// The only field of a one-field record (`Ok`, `Just`).
fn inner(value: &Value) -> &Value {
    let Value::Record(record) = value else {
        panic!("not a record: {value:?}");
    };
    let [field] = record.fields.as_slice() else {
        panic!("not one field: {value:?}");
    };
    field
}

fn items(value: &Value) -> &[Value] {
    let (Value::Seq(items) | Value::Tuple(items)) = value else {
        panic!("not a vector or tuple: {value:?}");
    };
    items
}

fn text(value: &Value) -> &Rc<String> {
    let Value::Text(text) = value else {
        panic!("not text: {value:?}");
    };
    text
}

fn int(ran: &Ran) -> usize {
    let Value::Int(n) = ran.value else {
        panic!("not an integer: {:?}", ran.value);
    };
    usize::try_from(n).unwrap()
}

/// `charged(n) = base + per * n` over `runs` of `(n, charged)`.
fn assert_linear(runs: &[(usize, u64)], per: u64, what: &str) {
    let (first, base) = runs[0];
    for &(n, charged) in runs {
        let calls = u64::try_from(n - first).unwrap();
        assert_eq!(charged, base + per * calls, "{what}: {runs:?}");
    }
}

/// Every arguments size on both hosts: one call per `env.args`, one
/// charge whatever the size, and each reply in an invocation the one
/// vector built when the arguments were supplied, so a call copies no
/// argument text.
#[test]
fn args_share_one_vector_whatever_its_size() {
    let script = checked("use std.env\n[env.args (), env.args ()]\n");
    let mut charges = BTreeSet::new();
    for count in ARGS {
        for mut host in
            [standard(args(count)), custom(args(count), &provider(1))]
        {
            let ran = run(&mut host, &script);
            let [first, second] = items(&ran.value) else {
                panic!("{:?}", ran.value);
            };
            let (Value::Seq(first), Value::Seq(second)) =
                (inner(first), inner(second))
            else {
                panic!("{:?}", ran.value);
            };
            assert_eq!(first.len(), count);
            assert!(Rc::ptr_eq(first, second), "args {count}");
            assert_eq!(ran.calls, 2);
            charges.insert(ran.charged);
        }
    }
    assert_eq!(charges.len(), 1, "{charges:?}");
}

/// Every entries and lookups size: one call per lookup, and a charge
/// per lookup that the provider's size does not change. On the
/// Standard host nothing is supplied, so each lookup is refused.
#[test]
fn get_costs_one_call_and_a_fixed_charge_per_lookup() {
    let scripts = LOOKUPS.map(|lookups| (lookups, repeated(GET, lookups)));
    for entries in ENTRIES {
        let rows = provider(entries);
        let per = if entries == 0 {
            GET_ABSENT
        } else {
            GET_PRESENT
        };
        let mut charges = Vec::new();
        for (lookups, script) in &scripts {
            let ran = run(&mut custom(vec![], &rows), script);
            assert_eq!(int(&ran), lookups * usize::from(entries > 0));
            assert_eq!(ran.calls, *lookups);
            charges.push((*lookups, ran.charged));
        }
        assert_linear(&charges, per, &format!("get over {entries}"));
    }
    let mut charges = Vec::new();
    for (lookups, script) in &scripts {
        let ran = run(&mut standard(vec![]), script);
        assert_eq!(int(&ran), lookups * 100, "refused");
        assert_eq!(ran.calls, *lookups);
        charges.push((*lookups, ran.charged));
    }
    assert_linear(&charges, GET_ABSENT, "get on standard");
}

/// Every entries and enumerations size: one call per enumeration, and
/// a charge per enumeration linear in its length, so the run's budget
/// bounds the reply fit's work over the variables.
#[test]
fn vars_costs_one_call_and_a_charge_linear_in_its_length() {
    let scripts = ENUMERATIONS.map(|times| (times, repeated(VARS, times)));
    for entries in ENTRIES {
        let rows = provider(entries);
        let mut charges = Vec::new();
        for (times, script) in &scripts {
            let ran = run(&mut custom(vec![], &rows), script);
            assert_eq!(int(&ran), times * entries);
            assert_eq!(ran.calls, *times);
            charges.push((*times, ran.charged));
        }
        let per = VARS_CALL + VARS_ROW * u64::try_from(entries).unwrap();
        assert_linear(&charges, per, &format!("vars over {entries}"));
    }
    for (times, script) in &scripts {
        let ran = run(&mut standard(vec![]), script);
        assert_eq!(int(&ran), times * 100_000, "refused");
        assert_eq!(ran.calls, *times);
    }
}

/// `env.get` and `env.vars` build fresh text at each call, a copy of
/// the provider's bytes; `env.args` answers its shared vector.
#[test]
fn get_and_vars_copy_their_text_at_each_call() {
    let rows = provider(1);
    let ran = run(
        &mut custom(vec![], &rows),
        &checked(
            "use std.env\n\
             ([env.get \"K0000\", env.get \"K0000\"] | map (r => r | \
             { Ok (Just v) => v, _ => \"\" }), \
             [env.vars (), env.vars ()] | map (r => r | \
             { Ok rows => rows | map ((k, v) => v), _ => [] }) | flatten)\n",
        ),
    );
    for pair in items(&ran.value) {
        let [first, second] = items(pair) else {
            panic!("{:?}", ran.value);
        };
        assert_eq!(text(first).as_str(), "v");
        assert_eq!(text(first), text(second));
        assert!(!Rc::ptr_eq(text(first), text(second)), "{pair:?}");
    }
}

/// Within one invocation the arguments stay one snapshot while the
/// variables are live: a change the embedder makes between two calls
/// is seen by the next lookup, and the arguments are the same vector.
#[test]
fn args_are_a_snapshot_and_variables_live_within_one_invocation() {
    let rows = provider(0);
    let ran = run_with(
        &mut custom(args(2), &rows),
        &checked(
            "use std.env\n(env.args (), env.get \"K0000\", env.args (), \
             env.get \"K0000\")\n",
        ),
        |_, call| {
            if call == 2 {
                rows.borrow_mut().insert("K0000".into(), "w".into());
            }
        },
    );
    let [args1, before, args2, after] = items(&ran.value) else {
        panic!("{:?}", ran.value);
    };
    let (Value::Seq(args1), Value::Seq(args2)) = (inner(args1), inner(args2))
    else {
        panic!("{:?}", ran.value);
    };
    assert!(Rc::ptr_eq(args1, args2));
    let Value::Record(nothing) = inner(before) else {
        panic!("{:?}", ran.value);
    };
    assert!(nothing.fields.is_empty(), "{:?}", ran.value);
    assert_eq!(text(inner(inner(after))).as_str(), "w");
}

/// The grant is checked before the provider: 10,000 lookups outside
/// the scope, under a held `borrow_mut`, all answer `Denied`, where a
/// read would have answered `ProviderFailure`. So each call makes one
/// scope check and no provider read.
#[test]
fn refused_lookups_read_the_provider_zero_times() {
    let rows = provider(16);
    let mut host = custom(vec![], &rows);
    host.environment_mut().grants.get =
        EnvScope::Names(BTreeSet::from([String::from("OTHER")]));
    host.environment_mut().grants.vars = EnvScope::Nothing;
    let script = repeated(
        "[env.get \"K0000\", env.get \"OTHER\"] | map (r => r | \
         { Err env.Denied => 1, Err env.ProviderFailure => 1000, _ => 1000000 }) \
         | sum",
        10_000,
    );
    let held = rows.borrow_mut();
    let ran = run(&mut host, &script);
    drop(held);
    // `OTHER` is in scope, so its read meets the held borrow: proof the
    // borrow was held.
    assert_eq!(int(&ran), 10_000 * 1001);
    assert_eq!(ran.calls, 20_000);
    let vars = repeated(VARS, 100);
    let held = rows.borrow_mut();
    let ran = run(&mut host, &vars);
    drop(held);
    assert_eq!(int(&ran), 100 * 100_000);
}

/// The application environment reads nothing from the process: the
/// process has `PATH` and a working directory, yet `get` finds only
/// the supplied variables, `vars` lists them alone and `cwd` is the
/// supplied text. The Standard host supplies none of the three.
#[test]
fn no_member_reads_the_process() {
    assert!(std::env::var_os("PATH").is_some());
    let script = checked(
        "use std.env\nuse std.path\n\
         [show (env.get \"PATH\"), show (env.vars ()), \
         env.cwd () | { Ok p => path.text p, Err e => show e }]\n",
    );
    let shown = |host: &mut Host| {
        let ran = run(host, &script);
        items(&ran.value)
            .iter()
            .map(|value| text(value).to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        shown(&mut custom(vec![], &provider(1))),
        ["Ok Nothing", r#"Ok [("K0000", "v")]"#, "/app"]
    );
    assert_eq!(
        shown(&mut standard(vec![])),
        ["Err Unavailable", "Err Unavailable", "Unavailable"]
    );
}

/// The Legacy `cli`, `sys` and `with cwd` answers are byte-identical
/// on the trusted and checked paths, with or without an `environment`
/// beside them: `cli.args` is the Legacy arguments, `cli.env` the
/// process's variables, whatever the environment supplies.
#[test]
fn legacy_cli_sys_and_with_cwd_are_unchanged() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("env-qualification-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    fs::write(dir.join("sub/a"), "hello").unwrap();
    let path = dir.join("legacy.fipe");
    fs::write(
        &path,
        format!(
            "use cli\nuse fs\ncli.args\n\
             cli.env \"FIPE_HOST_UNSET_VARIABLE\" || \"unset\"\n\
             cli.env \"PATH\" |: (p => (len p) > 0) || False\n\
             with cwd ./sub {{ cat ./a }}\n\
             dir = sys.lookup root {} | Rd<fs>\nfs.list dir ./sub | map .name\n",
            dir.display()
        ),
    )
    .unwrap();
    let expected = "[\"a b\", \"c\"]\nunset\nTrue\nhello\n[\"a\"]\n";
    let legacy = |environment: Option<Environment>| {
        let host = Host::new(Policy::new(&dir, &[]).unwrap())
            .with_args(vec!["a b".into(), "c".into()]);
        match environment {
            Some(environment) => host.with_environment(environment),
            None => host,
        }
    };
    let supplied = || {
        let variables = Rc::new(RefCell::new(BTreeMap::from([(
            String::from("FIPE_HOST_UNSET_VARIABLE"),
            String::from("supplied"),
        )])));
        let mut environment = Environment::new()
            .with_args(vec!["x".into()])
            .unwrap()
            .with_variables(variables);
        environment.grants = EnvGrants {
            args: true,
            cwd: true,
            get: EnvScope::Everything,
            vars: EnvScope::Everything,
        };
        environment
    };
    let trusted = load(&path).unwrap();
    let checked = load_checked(&path).unwrap();
    for environment in [None, Some(supplied())] {
        let (ran, exit) = legacy(environment.clone()).run_trusted(
            &trusted,
            &mut &b""[..],
            None,
        );
        assert_eq!(
            (ran.success.as_slice(), ran.error.as_slice(), exit),
            (expected.as_bytes(), &b""[..], 0)
        );
        let (ran, exit) =
            legacy(environment).run(&checked, &mut &b""[..], None);
        let ran = ran.unwrap();
        assert_eq!(
            (ran.success.as_slice(), ran.error.as_slice(), exit),
            (expected.as_bytes(), &b""[..], 0)
        );
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// Whether one `env.vars` over `rows` ends when its reply, and the run
/// after it, have `work` admission units; refused only at that bound.
fn vars_reply_fits(rows: &Provider, script: &Executable, work: u64) -> bool {
    let mut host = custom(vec![], rows);
    let mut machine = CheckedMachine::new(profile(), None);
    let limits = RunLimits::default();
    let Outcome::Request(_) = machine.run(script, limits).unwrap() else {
        panic!("no call");
    };
    let (id, reply) = machine.dispatch(&mut host, limits).unwrap().into_parts();
    match machine.reply(&id, reply, RunLimits { work, ..limits }) {
        Ok(Outcome::Done(value)) => {
            value.unwrap();
            true
        }
        Err(RunError::LimitExceeded {
            bound: RunBound::Work,
            ..
        }) => false,
        other => panic!("{other:?}"),
    }
}

/// The least admission work a checked `env.vars` reply over `entries`
/// variables fits in is linear in them: its preflight scan pays one
/// lookup per allocation, not one comparison per allocation already
/// seen, so 4096 variables need no quadratic host work.
#[test]
fn vars_reply_admission_work_is_linear_in_its_length() {
    let script = repeated(VARS, 1);
    for entries in ENTRIES {
        let rows = provider(entries);
        let least = VARS_REPLY_WORK
            + VARS_REPLY_WORK_ROW * u64::try_from(entries).unwrap();
        assert!(vars_reply_fits(&rows, &script, least), "vars {entries}");
        assert!(!vars_reply_fits(&rows, &script, least - 1), "{entries}");
    }
}

/// The matrix's wall times, for a release build: `cargo test --release
/// -p fipe-host-runner --test env_qualification -- --ignored --nocapture`.
/// A record, not a threshold.
#[test]
#[ignore = "timings, for a release build"]
fn timings() {
    let time = |host: &mut Host, script: &Executable| {
        let _ = profile();
        let start = Instant::now();
        let ran = run(host, script);
        (start.elapsed().as_secs_f64() * 1e6, ran.calls)
    };
    let args_script = checked("use std.env\n[env.args (), env.args ()]\n");
    for count in ARGS {
        let (us, calls) = time(&mut standard(args(count)), &args_script);
        println!("args {count:>5}: {calls:>5} calls {us:>10.0} us");
    }
    for (body, sizes, what) in
        [(GET, LOOKUPS, "get"), (VARS, ENUMERATIONS, "vars")]
    {
        for times in sizes {
            let script = repeated(body, times);
            for entries in ENTRIES {
                let rows = provider(entries);
                let (us, calls) = time(&mut custom(vec![], &rows), &script);
                println!(
                    "{what} entries {entries:>4}: {calls:>5} calls \
                     {us:>10.0} us ({:.2} us per call)",
                    us / f64::from(u32::try_from(calls).unwrap())
                );
            }
        }
    }
    // `CheckedMachine::reply` alone, the preflight scan included.
    let script = repeated(VARS, 1);
    for entries in [256, 1024, 4096] {
        let mut host = custom(vec![], &provider(entries));
        let mut machine = CheckedMachine::new(profile(), None);
        let limits = RunLimits::default();
        let Outcome::Request(_) = machine.run(&script, limits).unwrap() else {
            panic!("no call");
        };
        let (id, reply) =
            machine.dispatch(&mut host, limits).unwrap().into_parts();
        let start = Instant::now();
        let Outcome::Done(value) = machine.reply(&id, reply, limits).unwrap()
        else {
            panic!("a second call");
        };
        let us = start.elapsed().as_secs_f64() * 1e6;
        value.unwrap();
        println!("vars reply entries {entries:>4}: {us:>10.0} us");
    }
}
