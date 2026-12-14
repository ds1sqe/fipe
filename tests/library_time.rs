use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, CheckedSession, Entry, Executable,
        Invocation, Limits as InterfaceLimits, ProducerLimits, Profile,
        ProfileLimits, RunError, RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    lex::lex,
    library::{self, time, Error, Limits},
    parse::parse,
    session::Session,
    value::Value,
    vm::Machine,
};
use std::rc::Rc;

const LIMITS: Limits = Limits {
    modules: 2,
    source_bytes: 16_384,
};
const DMAX: i128 = u64::MAX as i128;
const TMIN: i128 = i64::MIN as i128;
const TMAX: i128 = i64::MAX as i128;
const PREAMBLE: &str = "use std.time
use time_types
d: Integer -> time.Duration = n => time.duration n | { Ok v => v, Err _ => fault \"invalid test duration\" }
t: Integer -> time.Timestamp = n => time.timestamp n | { Ok v => v, Err _ => fault \"invalid test timestamp\" }
";

fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    for &(name, text) in time::DECLARATIONS {
        declarations.module(name, text).unwrap();
    }
    declarations
}

fn files(declarations: &Declarations) -> Vec<(String, fipe::ast::Module)> {
    library::prepare(time::SOURCES, &["std"], declarations, LIMITS).unwrap()
}

fn executable(text: &str, declarations: &Declarations) -> Executable {
    Executable::check_source(
        text,
        declarations.clone(),
        time::SOURCES
            .iter()
            .map(|s| (s.name.into(), s.text.into()))
            .collect(),
        check::Options::default(),
        InterfaceLimits::default(),
        ProducerLimits::default(),
    )
    .unwrap_or_else(|error| panic!("{text}: {error:?}"))
}

fn profile(
    declarations: &Declarations,
    names: &[&str],
) -> Rc<Profile<'static, usize, Reply>> {
    let checked_declarations = CheckedDeclarations::check(
        declarations,
        &[],
        InterfaceLimits::default(),
    )
    .unwrap();
    let entries = names
        .iter()
        .map(|name| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|member| member.member.name == *name)
                .unwrap();
            Entry::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Value,
                |calls: &mut usize, _: Invocation<'_>| {
                    *calls += 1;
                    Reply::Value(Err("test handler reached".into()))
                },
            )
        })
        .collect();
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    )
}

fn integer(n: i128) -> String {
    if n < 0 {
        format!("(0 - {})", n.unsigned_abs())
    } else {
        n.to_string()
    }
}

fn ok(n: i128) -> String {
    format!("Ok {}", integer(n))
}
fn error(name: &str) -> String {
    format!("Err time_types.{name}")
}

fn assert_results(
    outcome: Outcome<Result<Value, fipe::vm::Fault>>,
    cases: &[(String, String)],
) {
    let Outcome::Done(Ok(Value::Seq(results))) = outcome else {
        panic!("expected all comparisons to finish: {outcome:?}");
    };
    assert_eq!(results.len(), cases.len());
    for (result, (expression, expected)) in results.iter().zip(cases) {
        assert!(
            matches!(result, Value::Record(v) if v.constructor == 0 && v.fields.is_empty()),
            "{expression}: expected {expected}, comparison returned {result:?}"
        );
    }
}

fn assert_cases(cases: &[(String, String)]) {
    let comparisons = cases
        .iter()
        .map(|(expression, expected)| {
            format!("(({expression}) == ({expected}))")
        })
        .collect::<Vec<_>>()
        .join(",\n");
    let declarations = declarations();
    let files = files(&declarations);
    for phase in ["", "Compile "] {
        let text = format!("{PREAMBLE}{phase}[{comparisons}]");
        let module = parse(lex(&text)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &files,
            check::Options::default(),
        )
        .unwrap_or_else(|errors| panic!("{text}: {errors:?}"));
        assert_results(
            Machine::new(Some(10_000_000)).run(&check::program(&unit)),
            cases,
        );
        let code = executable(&text, &declarations);
        let mut machine =
            CheckedMachine::new(profile(&declarations, &[]), Some(10_000_000));
        let outcome = machine.run(&code, RunLimits::default()).unwrap();
        let mut calls = 0;
        if matches!(outcome, Outcome::Request(_)) {
            machine.dispatch(&mut calls, RunLimits::default()).unwrap();
        }
        assert_eq!(calls, 0, "pure arithmetic invoked a handler");
        assert_results(outcome, cases);
    }
}

#[test]
fn declaration_order_and_exact_source_closure() {
    assert_eq!(
        time::DECLARATIONS
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>(),
        ["time_types", "time_effects"]
    );
    // Core also accepts reverse registration; the list fixes the public order.
    let mut reversed = Declarations::new();
    for &(name, text) in time::DECLARATIONS.iter().rev() {
        reversed.module(name, text).unwrap();
    }
    files(&reversed);
    CheckedDeclarations::check(&reversed, &[], InterfaceLimits::default())
        .unwrap();
    let declarations = declarations();
    assert_eq!(
        declarations
            .modules
            .iter()
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>(),
        ["time_types", "time_effects"]
    );
    assert_eq!(time::SOURCES.len(), 2);
    assert_eq!(time::SOURCES[0].name, "std");
    assert_eq!(time::SOURCES[0].text, "pub use self.time");
    assert_eq!(time::SOURCES[0].dependencies, ["std.time"]);
    assert_eq!(time::TIME.name, "std.time");
    assert!(time::TIME.dependencies.is_empty());
    assert_eq!(time::SOURCES[1].text, time::TIME.text);
    assert_eq!(time::SOURCES[1].dependencies, time::TIME.dependencies);
    assert_eq!(time::SOURCES[1].name, time::TIME.name);
    assert!(time::TIME.text.starts_with(
        "## Checked integer nanosecond arithmetic with separately supplied time effects.\n\nuse time_types\npub use time_types.[Duration, Timestamp, Instant, Error]\npub use time_types.[Range, Overflow, Order, Domain, Retired, Denied, Unavailable, ClockRollback, Provider]\npub use time_effects.[monotonic_now, wall_now, elapsed, sleep]\npub use time_effects.monotonic_now as now\n"));
    let files = files(&declarations);
    assert_eq!(
        files
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["std.time", "std"]
    );
    let bytes = time::SOURCES.iter().map(|s| s.text.len()).sum();
    library::prepare(
        time::SOURCES,
        &["std"],
        &declarations,
        Limits {
            modules: 2,
            source_bytes: bytes,
        },
    )
    .unwrap();
    assert_eq!(
        library::prepare(
            time::SOURCES,
            &["std"],
            &declarations,
            Limits {
                modules: 2,
                source_bytes: bytes - 1
            }
        )
        .unwrap_err(),
        Error::SourceByteLimit
    );
}

#[test]
fn duration_constructor_limits_and_huge_integers() {
    let mut cases = Vec::new();
    for n in [
        -1,
        0,
        1,
        i128::from(i64::MAX),
        i128::from(i64::MAX) + 1,
        DMAX - 1,
        DMAX,
        DMAX + 1,
    ] {
        cases.push((
            format!("time.duration {} |: time.nanoseconds", integer(n)),
            if (0..=DMAX).contains(&n) {
                ok(n)
            } else {
                error("Range")
            },
        ));
    }
    // Appending a decimal zero makes this strictly larger than u128::MAX.
    let huge = format!("{}0", u128::MAX);
    for input in [huge.clone(), format!("(0 - {huge})")] {
        cases.push((
            format!("time.duration {input} |: time.nanoseconds"),
            error("Range"),
        ));
    }
    cases.push((
        "time.duration 340282366920938463463374607431768211456 |: time.nanoseconds".into(),
        error("Range"),
    ));
    assert_cases(&cases);
}

#[test]
fn duration_arithmetic_uses_independent_wide_integer_oracles() {
    let mut cases = Vec::new();
    for (a, b) in [
        (0, 0),
        (0, 1),
        (3, 4),
        (DMAX, 0),
        (DMAX - 1, 1),
        (DMAX, 1),
        (DMAX, DMAX),
    ] {
        let sum = a + b;
        cases.push((
            format!("time.add (d {a}) (d {b}) |: time.nanoseconds"),
            if sum <= DMAX {
                ok(sum)
            } else {
                error("Overflow")
            },
        ));
        cases.push((
            format!("time.subtract (d {a}) (d {b}) |: time.nanoseconds"),
            if b <= a { ok(a - b) } else { error("Order") },
        ));
    }
    for (a, factor) in [
        (3, -1),
        (0, -1),
        (3, 4),
        (0, DMAX),
        (DMAX, 0),
        (DMAX, 1),
        (DMAX, 2),
        (DMAX, DMAX),
    ] {
        let expected = if factor < 0 {
            error("Range")
        } else {
            let product = a.unsigned_abs() * factor.unsigned_abs();
            if product <= u128::from(u64::MAX) {
                format!("Ok {product}")
            } else {
                error("Overflow")
            }
        };
        cases.push((
            format!(
                "time.scale (d {a}) {} |: time.nanoseconds",
                integer(factor)
            ),
            expected,
        ));
    }
    let huge = format!("{}0", u128::MAX);
    for (a, expected) in [
        (0, ok(0)),
        (1, error("Overflow")),
        (DMAX, error("Overflow")),
    ] {
        cases.push((
            format!("time.scale (d {a}) {huge} |: time.nanoseconds"),
            expected,
        ));
    }
    cases.push((
        format!("time.scale (d 3) (0 - {huge}) |: time.nanoseconds"),
        error("Range"),
    ));
    assert_cases(&cases);
}

#[test]
fn timestamp_constructor_limits_and_pre_epoch_roundtrip() {
    let mut cases = Vec::new();
    for n in [TMIN - 1, TMIN, TMIN + 1, -1, 0, 1, TMAX - 1, TMAX, TMAX + 1] {
        cases.push((
            format!("time.timestamp {} |: time.unix_nanoseconds", integer(n)),
            if (TMIN..=TMAX).contains(&n) {
                ok(n)
            } else {
                error("Range")
            },
        ));
    }
    let huge = format!("{}0", u128::MAX);
    for input in [huge.clone(), format!("(0 - {huge})")] {
        cases.push((
            format!("time.timestamp {input} |: time.unix_nanoseconds"),
            error("Range"),
        ));
    }
    assert_cases(&cases);
}

#[test]
fn timestamp_arithmetic_limits_and_full_span() {
    let mut cases = Vec::new();
    for (timestamp, duration) in [
        (TMIN, 0),
        (TMIN, 1),
        (TMIN, DMAX),
        (-1, 1),
        (0, DMAX),
        (TMAX, 0),
        (TMAX, 1),
        (TMAX, DMAX),
    ] {
        for (member, value) in [
            ("shift", timestamp + duration),
            ("rewind", timestamp - duration),
        ] {
            cases.push((format!("time.{member} (t {}) (d {duration}) |: time.unix_nanoseconds", integer(timestamp)),
                if (TMIN..=TMAX).contains(&value) { ok(value) } else { error("Overflow") }));
        }
    }
    for (start, end) in [
        (TMIN, TMAX),
        (TMAX, TMIN),
        (0, 0),
        (1, 0),
        (-1, 1),
        (TMAX, TMAX),
    ] {
        cases.push((
            format!(
                "time.between (t {}) (t {}) |: time.nanoseconds",
                integer(start),
                integer(end)
            ),
            if end >= start {
                ok(end - start)
            } else {
                error("Order")
            },
        ));
    }
    assert_cases(&cases);
}

fn assert_missing_member(expression: &str, installed: &[&str]) {
    let declarations = declarations();
    let text = format!("use std.time\n{expression}");
    let code = executable(&text, &declarations);
    let mut machine = CheckedMachine::new(
        profile(&declarations, installed),
        Some(10_000_000),
    );
    let mut calls = 0;
    assert!(
        matches!(
            machine.run(&code, RunLimits::default()),
            Err(RunError::MissingMember { .. })
        ),
        "{expression}"
    );
    // There is no pending call to dispatch after admission refuses the run.
    assert!(machine.dispatch(&mut calls, RunLimits::default()).is_err());
    assert_eq!(calls, 0);
}

#[test]
fn absent_monotonic_group_refuses_before_any_call() {
    assert_missing_member("time.monotonic_now ()", &["wall_now", "sleep"]);
    assert_missing_member("time.now ()", &["wall_now", "sleep"]);
    assert_missing_member("start = time.monotonic_now ()\nstart | { Ok i => time.elapsed i i, Err e => Err e }", &["wall_now", "sleep", "monotonic_now"]);
}

#[test]
fn absent_wall_group_refuses_before_any_call() {
    assert_missing_member(
        "time.wall_now ()",
        &["monotonic_now", "elapsed", "sleep"],
    );
}

#[test]
fn absent_timer_group_refuses_before_any_call() {
    assert_missing_member(
        "time.sleep (time.Duration 0)",
        &["monotonic_now", "elapsed", "wall_now"],
    );
}

#[test]
fn now_dispatches_to_the_original_monotonic_entry() {
    let declarations = declarations();
    let profile = profile(&declarations, &["monotonic_now"]);
    for member in ["now", "monotonic_now"] {
        let text = format!("use std.time\ntime.{member} ()");
        let code = executable(&text, &declarations);
        let mut machine =
            CheckedMachine::new(Rc::clone(&profile), Some(10_000_000));
        assert!(matches!(
            machine.run(&code, RunLimits::default()).unwrap(),
            Outcome::Request(Request::Call { .. })
        ));
        let mut calls = 0;
        machine.dispatch(&mut calls, RunLimits::default()).unwrap();
        assert_eq!(calls, 1);
        let module = parse(lex(&text)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &files(&declarations),
            check::Options::default(),
        )
        .unwrap();
        let program = check::program(&unit);
        let outcome = Machine::new(Some(10_000_000)).run(&program);
        let Outcome::Request(Request::Call { declaration, .. }) = outcome
        else {
            panic!("expected monotonic call: {outcome:?}");
        };
        let tables = program.tables.borrow();
        let declaration = &tables.declarations[declaration];
        assert_eq!(tables.namespaces[declaration.namespace], "time_effects");
        assert_eq!(declaration.label, "monotonic_now");
    }
}

#[test]
fn missing_host_namespaces_and_source_collisions_refuse() {
    let mut declarations = Declarations::new();
    assert_eq!(
        library::prepare(time::SOURCES, &["std"], &declarations, LIMITS)
            .unwrap_err(),
        Error::Missing("time_types".into())
    );
    declarations
        .module(time::DECLARATIONS[0].0, time::DECLARATIONS[0].1)
        .unwrap();
    assert_eq!(
        library::prepare(time::SOURCES, &["std"], &declarations, LIMITS)
            .unwrap_err(),
        Error::Missing("time_effects".into())
    );
    for namespace in ["std", "std.time"] {
        let mut declarations = self::declarations();
        declarations
            .module(namespace, "pub sentinel: Integer")
            .unwrap();
        assert_eq!(
            library::prepare(time::SOURCES, &["std"], &declarations, LIMITS)
                .unwrap_err(),
            Error::Collision("std".into())
        );
    }
    let declarations = self::declarations();
    let mut duplicate = time::SOURCES.to_vec();
    duplicate.push(time::TIME);
    assert_eq!(
        library::prepare(&duplicate, &["std"], &declarations, LIMITS)
            .unwrap_err(),
        Error::Duplicate("std.time".into())
    );
}

#[test]
fn same_name_host_registration_replaces_the_previous_namespace() {
    let mut declarations = declarations();
    declarations
        .module("time_effects", "pub replacement: Integer")
        .unwrap();
    let namespace = declarations.get_module("time_effects").unwrap();
    assert!(namespace.value("replacement").is_some());
    assert!(namespace.value("monotonic_now").is_none());
    assert_eq!(
        declarations
            .modules
            .iter()
            .filter(|m| m.name == "time_effects")
            .count(),
        1
    );
    declarations
        .module("time_effects", time::DECLARATIONS[1].1)
        .unwrap();
    let namespace = declarations.get_module("time_effects").unwrap();
    assert!(namespace.value("monotonic_now").is_some());
    assert!(namespace.value("replacement").is_none());
}

#[test]
fn lookalike_duration_is_not_the_original_host_type() {
    let declarations = declarations();
    let files = files(&declarations);
    let module = parse(lex("use std.time\ntype Duration { ns: Integer }\ntime.sleep (Duration { ns: 0 })")).unwrap();
    let Err(errors) =
        check::check(&module, &declarations, &files, check::Options::default())
    else {
        panic!("nominal Duration must be refused");
    };
    assert!(
        errors
            .iter()
            .any(|error| matches!(error, check::Error::Type(_))),
        "{errors:?}"
    );
}

#[test]
fn lookalike_instant_and_error_cannot_replace_host_meanings() {
    let declarations = declarations();
    let files = files(&declarations);
    for text in [
        "use std.time\ntype Instant { ns: Integer }\nf: time.Instant -> Result<time.Duration, time.Error> = i => time.elapsed (Instant { ns: 0 }) i\nf",
        "use std.time\ntype Instant { ns: Integer }\nf: time.Instant -> Result<time.Duration, time.Error> = i => time.elapsed i (Instant { ns: 0 })\nf",
        "use std.time\ntype Instant: Integer where 0 <= self\nf: time.Instant -> Result<time.Duration, time.Error> = i => time.elapsed (Instant 0) i\nf",
        "use std.time\ntype Instant: Integer where 0 <= self\nf: time.Instant -> Result<time.Duration, time.Error> = i => time.elapsed i (Instant 0)\nf",
        "use std.time\ntype Error: Eq & Show { Range, Overflow, Order, Domain, Retired, Denied, Unavailable, ClockRollback, Provider }\nf: Error -> time.Error = e => e\nf Range",
    ] {
        let module = parse(lex(text)).unwrap();
        let Err(errors) = check::check(&module, &declarations, &files, check::Options::default()) else {
            panic!("nominal substitute must be refused");
        };
        assert!(errors.iter().any(|error| matches!(error, check::Error::Type(_))), "{text}: {errors:?}");
        assert!(executable_refused(text, &declarations));
    }
}

fn executable_refused(text: &str, declarations: &Declarations) -> bool {
    Executable::check_source(
        text,
        declarations.clone(),
        time::SOURCES
            .iter()
            .map(|s| (s.name.into(), s.text.into()))
            .collect(),
        check::Options::default(),
        InterfaceLimits::default(),
        ProducerLimits::default(),
    )
    .is_err()
}

#[test]
fn integer_refinements_keep_their_underlying_meaning() {
    // Refinements constrain Integer places; they do not create nominal meanings.
    let declarations = declarations();
    let files = files(&declarations);
    for (name, bounds, expression) in [
        ("Duration", "0 <= self, self <= 18446744073709551615", "(time.add (Duration 3) (Duration 4) |: time.nanoseconds) == (time.add (time.Duration 3) (time.Duration 4) |: time.nanoseconds)"),
        ("Duration", "-1 <= self, self <= 18446744073709551616", "(time.add (Duration 3) (Duration 4) |: time.nanoseconds) == (Ok 7)"),
        ("Duration", "1 <= self, self <= 10", "(time.add (Duration 3) (Duration 4) |: time.nanoseconds) == (Ok 7)"),
        ("Timestamp", "-9223372036854775808 <= self, self <= 9223372036854775807", "(time.unix_nanoseconds (Timestamp (0 - 1))) == (time.unix_nanoseconds (time.Timestamp (0 - 1)))"),
        ("Timestamp", "-9223372036854775809 <= self, self <= 9223372036854775808", "(time.unix_nanoseconds (Timestamp (0 - 1))) == (0 - 1)"),
        ("Timestamp", "-10 <= self, self <= 10", "(time.unix_nanoseconds (Timestamp (0 - 1))) == (0 - 1)"),
    ] {
        let text = format!("use std.time\ntype {name}: Integer where {bounds}\n{expression}");
        let module = parse(lex(&text)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &files,
            check::Options::default(),
        )
        .unwrap();
        let result =
            Machine::new(Some(10_000_000)).run(&check::program(&unit));
        assert!(
            matches!(result, Outcome::Done(Ok(Value::Record(v))) if v.constructor == 0 && v.fields.is_empty()),
            "{bounds}"
        );
        let code = executable(&text, &declarations);
        let mut machine =
            CheckedMachine::new(profile(&declarations, &[]), Some(10_000_000));
        let result = machine.run(&code, RunLimits::default()).unwrap();
        assert!(
            matches!(result, Outcome::Done(Ok(Value::Record(v))) if v.constructor == 0 && v.fields.is_empty()),
            "{bounds}"
        );
    }
}

#[test]
fn invalid_duration_refinement_is_refused() {
    let declarations = declarations();
    let module = parse(lex("use std.time\ntime.Duration (0 - 5)")).unwrap();
    assert!(check::check(
        &module,
        &declarations,
        &files(&declarations),
        check::Options::default()
    )
    .is_err());
}

fn supply_time_files<T>(
    mut outcome: Outcome<T>,
    mut reply: impl FnMut(Reply) -> Outcome<T>,
) -> T {
    loop {
        match outcome {
            Outcome::Done(report) => return report,
            Outcome::Request(Request::File { stem }) => {
                let source =
                    time::SOURCES.iter().find(|s| s.name == stem).unwrap();
                outcome = reply(Reply::File(Some(source.text.into())));
            }
            Outcome::Request(request) => panic!("unexpected {request:?}"),
        }
    }
}

#[test]
fn error_constructors_keep_their_identity_on_all_four_paths() {
    let entries = [
        "use std.time",
        "use time_types",
        "type Local { Range(n: Integer) }",
        "local: Local -> Integer = { Range n => n }",
        "code: time.Error -> Integer = {
            time.Range => 1, time.Overflow => 2, time.Order => 3,
            time.Domain => 4, time.Retired => 5, time.Denied => 6,
            time.Unavailable => 7, time.ClockRollback => 8, time.Provider => 9
        }",
        "[code time.Range, code time.Overflow, code time.Order,
          code time.Domain, code time.Retired, code time.Denied,
          code time.Unavailable, code time.ClockRollback, code time.Provider,
          code time_types.Range, code time_types.Overflow, code time_types.Order,
          code time_types.Domain, code time_types.Retired, code time_types.Denied,
          code time_types.Unavailable, code time_types.ClockRollback, code time_types.Provider,
          local (Range 42)]",
    ];
    let text = entries.join("\n");
    let expected =
        Value::seq((1..=9).chain(1..=9).chain([42]).map(Value::Int).collect());
    let assert_result = |path, outcome| {
        let Outcome::Done(Ok(value)) = outcome else {
            panic!("{path}: {outcome:?}");
        };
        assert_eq!(value, expected, "{path}");
    };
    let declarations = declarations();
    let profile = profile(&declarations, &[]);
    let module = parse(lex(&text)).unwrap();
    let unit = check::check(
        &module,
        &declarations,
        &files(&declarations),
        check::Options::default(),
    )
    .unwrap();
    assert_result(
        "script",
        Machine::new(Some(10_000_000)).run(&check::program(&unit)),
    );
    let code = executable(&text, &declarations);
    assert_result(
        "checked script",
        CheckedMachine::new(Rc::clone(&profile), Some(10_000_000))
            .run(&code, RunLimits::default())
            .unwrap(),
    );

    let mut session = Session::new(declarations.clone());
    let mut checked = CheckedSession::new(
        declarations,
        check::Options::default(),
        InterfaceLimits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = Machine::new(Some(10_000_000));
    let mut checked_machine = CheckedMachine::new(profile, Some(10_000_000));
    for (index, entry) in entries.iter().enumerate() {
        let report =
            supply_time_files(session.line(entry), |r| session.reply(r));
        assert!(
            report.diagnostics.is_empty(),
            "{entry}: {:?}",
            report.diagnostics
        );
        let outcome =
            machine.run(&check::program(report.unit.as_ref().unwrap()));
        let report = supply_time_files(checked.line(entry), |r| {
            checked.reply(r).unwrap()
        })
        .unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{entry}: {:?}",
            report.diagnostics()
        );
        let checked_outcome = checked_machine
            .run(&report.into_executable().unwrap(), RunLimits::default())
            .unwrap();
        if index + 1 == entries.len() {
            assert_result("session", outcome);
            assert_result("checked session", checked_outcome);
        } else {
            assert!(
                matches!(outcome, Outcome::Done(Ok(_))),
                "{entry}: {outcome:?}"
            );
            assert!(
                matches!(checked_outcome, Outcome::Done(Ok(_))),
                "{entry}: {checked_outcome:?}"
            );
        }
    }
}

#[test]
fn wider_user_refinements_do_not_bypass_host_bounds() {
    let declarations = declarations();
    let files = files(&declarations);
    for text in [
        "use std.time\ntype Duration: Integer where -1 <= self, self <= 18446744073709551616\nforward: Duration -> Integer = d => time.nanoseconds d\nforward (Duration (0 - 1))",
        "use std.time\ntype Duration: Integer where -1 <= self, self <= 18446744073709551616\nforward: Duration -> Integer = d => time.nanoseconds d\nforward (Duration 18446744073709551616)",
        "use std.time\ntype Timestamp: Integer where -9223372036854775809 <= self, self <= 9223372036854775808\nforward: Timestamp -> Integer = t => time.unix_nanoseconds t\nforward (Timestamp 9223372036854775808)",
    ] {
        let module = parse(lex(text)).unwrap();
        let unit = check::check(&module, &declarations, &files, check::Options::default()).unwrap();
        let outcome = Machine::new(Some(10_000_000)).run(&check::program(&unit));
        assert!(matches!(outcome, Outcome::Done(Err(fipe::vm::Fault { reason: fipe::value::Reason::Failed { .. }, .. }))), "{text}: {outcome:?}");
        let code = executable(text, &declarations);
        let mut machine = CheckedMachine::new(profile(&declarations, &[]), Some(10_000_000));
        let outcome = machine.run(&code, RunLimits::default()).unwrap();
        assert!(matches!(outcome, Outcome::Done(Err(fipe::vm::Fault { reason: fipe::value::Reason::Failed { .. }, .. }))), "{text}: {outcome:?}");
    }
}
