//! Host input and reply limits, calls and fuel.

use super::*;

// Host input and host replies pass their declared type's own limit at run
// time (09-host): the input at application, once the modules have run,
// a reply where its call returns. Every path ends alike, with the same
// host calls and the same fuel.
const LIMITED: &str = "pub good: Integer -> Integer\n\
                           pub small: Integer -> U8\npub id: a -> a";

fn limited() -> Declarations {
    crate::common::host::header(LIMITED)
}

fn ordinary_run(
    machine: &mut Machine,
    program: &fipe::mir::Program,
    input: Option<i64>,
) -> End {
    let mut outcome = match input {
        Some(input) => machine.run_with_input(program, int(input)).unwrap(),
        None => machine.run(program),
    };
    while let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = &outcome
    {
        let reply = answer(&program.tables.borrow(), *declaration, arguments);
        outcome = machine.reply(program, reply);
    }
    match outcome {
        Outcome::Done(Ok(value)) => End::Value(value),
        Outcome::Done(Err(fault)) => End::Fault(format!("{fault:?}")),
        Outcome::Request(request) => panic!("unexpected {request:?}"),
    }
}

fn checked_run(
    machine: &mut CheckedMachine<'static, (), Reply>,
    code: &Executable,
    input: Option<i64>,
) -> End {
    let limits = RunLimits::default();
    let started = match input {
        Some(input) => machine.run_with_input(code, int(input), limits),
        None => machine.run(code, limits),
    };
    let mut outcome = match started {
        Ok(outcome) => outcome,
        Err(refusal) => return End::Refused(format!("{refusal:?}")),
    };
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut (), limits).unwrap().into_parts();
        outcome = match machine.reply(&call, reply, limits) {
            Ok(outcome) => outcome,
            Err(refusal) => return End::Refused(format!("{refusal:?}")),
        };
    }
    match outcome {
        Outcome::Done(Ok(value)) => End::Value(value),
        Outcome::Done(Err(fault)) => End::Fault(format!("{fault:?}")),
        Outcome::Request(_) => unreachable!(),
    }
}

/// Each path's end, host calls and fuel (a session's summed over its
/// lines); `input` goes to the last line.
pub fn ends(entries: &[&str], input: Option<i64>) -> [(End, usize, u64); 4] {
    ends_with(entries, input, limited)
}

/// [`ends`] under the Host `header`.
pub fn ends_with(
    entries: &[&str],
    input: Option<i64>,
    header: impl Fn() -> Declarations,
) -> [(End, usize, u64); 4] {
    CALLS.take();
    let text = entries.join("\n");
    let options = check::Options::default;
    let ast = fipe::parse::parse(fipe::lex::lex(&text)).unwrap();
    let unit = check::check(&ast, &header(), &[], options()).unwrap();
    let mut machine = Machine::new(Some(FUEL));
    let end = ordinary_run(&mut machine, &fipe::check::program(&unit), input);
    let script = (end, CALLS.take(), machine.charged());
    let report = Executable::check_script(
        &text,
        "program",
        Vec::new(),
        &header(),
        options(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(report.diagnostics().is_empty(), "{entries:?}");
    let mut machine = CheckedMachine::new(offers_for(&header()), Some(FUEL));
    let end =
        checked_run(&mut machine, &report.into_executable().unwrap(), input);
    let checked_script = (end, CALLS.take(), machine.charged());

    let last = entries.len() - 1;
    let mut session = Session::new(header());
    let mut machine = Machine::new(Some(FUEL));
    let (mut end, mut fuel) = (None, 0);
    for (index, entry) in entries.iter().enumerate() {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no file modules are used")
        };
        assert!(report.diagnostics.is_empty(), "{entry}");
        let program = fipe::check::program(report.unit.as_ref().unwrap());
        let input = input.filter(|_| index == last);
        end = Some(ordinary_run(&mut machine, &program, input));
        fuel += machine.charged();
        if !matches!(end, Some(End::Value(_))) {
            break;
        }
    }
    let session_end = (end.unwrap(), CALLS.take(), fuel);

    let mut session = CheckedSession::new(
        header(),
        options(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(offers_for(&header()), Some(FUEL));
    let (mut end, mut fuel) = (None, 0);
    for (index, entry) in entries.iter().enumerate() {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no file modules are used")
        };
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty(), "{entry}");
        let code = report.into_executable().unwrap();
        let input = input.filter(|_| index == last);
        end = Some(checked_run(&mut machine, &code, input));
        fuel += machine.charged();
        if !matches!(end, Some(End::Value(_))) {
            break;
        }
    }
    [
        script,
        checked_script,
        session_end,
        (end.unwrap(), CALLS.take(), fuel),
    ]
}

/// Every path ends as `expect` says, with `calls` host calls; each
/// checked path pays the fuel of its ordinary twin (a session stops
/// at a faulting line, so it may skip a later line's fuel).
#[track_caller]
pub fn assert_ends(
    entries: &[&str],
    input: Option<i64>,
    calls: usize,
    expect: impl Fn(&End) -> bool,
) {
    let ends = ends(entries, input);
    let twins = [ends[0].2, ends[0].2, ends[2].2, ends[2].2];
    for ((path, (end, made, charged)), fuel) in
        ["script", "checked script", "session", "checked session"]
            .iter()
            .zip(ends)
            .zip(twins)
    {
        assert!(expect(&end), "{path}: {entries:?} {input:?}: {end:?}");
        assert_eq!(made, calls, "{path}: {entries:?} {input:?}");
        assert_eq!(charged, fuel, "{path}: {entries:?} {input:?}");
    }
}

fn failed(value: &str) -> impl Fn(&End) -> bool + '_ {
    move |end| {
        matches!(end, End::Fault(fault)
            if fault.contains("Failed")
                && fault.contains(&format!("value: \"{value}\"")))
    }
}

#[test]
fn host_input_passes_its_spots_limit_before_the_body() {
    let program = ["f: U8 -> Integer = y => host.good y", "f"];
    assert_ends(&program, Some(300), 0, failed("300"));
    assert_ends(&program, Some(7), 1, |end| *end == End::Value(int(7)));
    let natural = ["f: Natural -> Integer = y => host.good y", "f"];
    assert_ends(&natural, Some(-1), 0, failed("-1"));
}

#[test]
fn a_host_reply_passes_its_declared_results_limit() {
    for program in [
        &["x = host.small 300", "x"][..],
        &["x: U8 = host.small 300", "x"],
        &["f: U8 -> Integer = y => y", "f (host.small 300)"],
        &["g = host.small", "g 300"],
    ] {
        assert_ends(program, None, 1, failed("300"));
    }
    assert_ends(&["x = host.small 7", "x"], None, 1, |end| {
        *end == End::Value(int(7))
    });
    // The reply's test, then the place's own entry.
    let positive = "type Pos: Integer where self > 0";
    assert_ends(&[positive, "p: Pos = host.small 7", "p"], None, 1, |end| {
        *end == End::Value(int(7))
    });
}

#[test]
fn a_generic_host_result_stays_untested() {
    let program = ["a: U8 = host.id 5", "b = host.id 300", "b"];
    assert_ends(&program, None, 2, |end| *end == End::Value(int(300)));
}
