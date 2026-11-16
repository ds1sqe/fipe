//! One program, four ways to run it: as a script or entry by entry in a
//! session, on the ordinary Machine or on the checked one. Each ends the
//! same way on all four: the value the reference gives, or the same
//! diagnostic.

use fipe::admission::{
    CheckedMachine, CheckedSession, Entry, Executable, Interface, Invocation,
    Limits, ProducerLimits, Profile, ProfileLimits, RunLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    session::Session,
    value::Value,
    vm::Machine,
};
use std::rc::Rc;

const HOST: &str = "pub good: Integer -> Integer";

const FUEL: u64 = 10_000_000;

fn header() -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("host", HOST).unwrap();
    declarations
}

/// Every member answers with its argument.
fn profile() -> Rc<Profile<'static, (), Reply>> {
    let interface =
        Interface::check(&header(), &[], Limits::default()).unwrap();
    let entries = (0..interface.members().len())
        .map(|selector| {
            Entry::new(
                interface.provider(selector).unwrap(),
                Transport::Value,
                |(): &mut (), call: Invocation<'_>| {
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}

/// How a program, or a session's last entry, ended.
#[derive(Clone, Debug, PartialEq)]
enum End {
    Value(Value),
    Fault(String),
    /// The diagnostics, as text.
    Diagnostics(String),
    /// The checked machine did not run it.
    Refused(String),
}

fn ordinary(machine: &mut Machine, program: &fipe::mir::Program) -> End {
    let mut outcome = machine.run(program);
    while let Outcome::Request(Request::Call { arguments, .. }) = &outcome {
        let reply = Reply::Value(Ok(arguments[0].clone()));
        outcome = machine.reply(program, reply);
    }
    match outcome {
        Outcome::Done(Ok(value)) => End::Value(value),
        Outcome::Done(Err(fault)) => End::Fault(format!("{fault:?}")),
        Outcome::Request(request) => panic!("unexpected {request:?}"),
    }
}

fn checked(
    machine: &mut CheckedMachine<'static, (), Reply>,
    code: &Executable,
) -> End {
    let limits = RunLimits::default();
    let mut outcome = match machine.run(code, limits) {
        Ok(outcome) => outcome,
        Err(refusal) => return End::Refused(format!("{refusal:?}")),
    };
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut (), limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    match outcome {
        Outcome::Done(Ok(value)) => End::Value(value),
        Outcome::Done(Err(fault)) => End::Fault(format!("{fault:?}")),
        Outcome::Request(_) => unreachable!(),
    }
}

/// The four ends of `entries`: script then session, each on the ordinary
/// then on the checked machine. A script is the entries, one per line; a
/// session ends at its first entry that gives no value.
fn ends(entries: &[&str]) -> [End; 4] {
    let text = entries.join("\n");
    let ast = fipe::parse::parse(fipe::lex::lex(&text)).unwrap();
    let options = check::Options::default;
    let script = match check::check(&ast, &header(), &[], options()) {
        Ok(unit) => ordinary(
            &mut Machine::new(Some(FUEL)),
            &fipe::compile::compile(&unit),
        ),
        Err(errors) => End::Diagnostics(format!("{errors:?}")),
    };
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
    let checked_script = if report.diagnostics().is_empty() {
        checked(
            &mut CheckedMachine::new(profile(), Some(FUEL)),
            &report.into_executable().unwrap(),
        )
    } else {
        End::Diagnostics(format!("{:?}", report.diagnostics()))
    };

    let mut session = Session::new(header());
    let mut machine = Machine::new(Some(FUEL));
    let mut last = None;
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no file modules are used")
        };
        last = Some(if report.diagnostics.is_empty() {
            let program = fipe::compile::compile(report.unit.as_ref().unwrap());
            ordinary(&mut machine, &program)
        } else {
            End::Diagnostics(format!("{:?}", report.diagnostics))
        });
        if !matches!(last, Some(End::Value(_))) {
            break;
        }
    }
    let session_end = last.unwrap();

    let mut session = CheckedSession::new(
        header(),
        options(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(profile(), Some(FUEL));
    let mut last = None;
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no file modules are used")
        };
        let report = report.unwrap();
        last = Some(if report.diagnostics().is_empty() {
            checked(&mut machine, &report.into_executable().unwrap())
        } else {
            End::Diagnostics(format!("{:?}", report.diagnostics()))
        });
        if !matches!(last, Some(End::Value(_))) {
            break;
        }
    }
    [script, checked_script, session_end, last.unwrap()]
}

/// All four paths end with `value`.
#[track_caller]
fn assert_value(entries: &[&str], value: &Value) {
    for (path, end) in
        ["script", "checked script", "session", "checked session"]
            .iter()
            .zip(ends(entries))
    {
        assert_eq!(end, End::Value(value.clone()), "{path}: {entries:?}");
    }
}

const fn int(value: i64) -> Value {
    Value::Int(value)
}

// A binding pattern is total and never a runtime panic (08-evaluation
// §Bindings): its parts are read from whatever value it is given.

#[test]
fn a_composite_pattern_binds_the_parts_of_a_global() {
    assert_value(&["p = (1, 2)", "(a, _) = p", "a"], &int(1));
    // The reference's own lines (05-containers).
    assert_value(
        &[
            "pair: Integer * String = (1, \"one\")",
            "(n, name) = pair",
            "name",
        ],
        &Value::text("one"),
    );
    assert_value(
        &[
            "type R { x: Integer, y: Integer }",
            "p = R 1 2",
            "R { x, .. } = p",
            "x",
        ],
        &int(1),
    );
    assert_value(&["p: [Integer; 2] = [1, 2]", "[_, b] = p", "b"], &int(2));
    assert_value(&["p = ((1, 2), 3)", "((_, b), c) = p", "b + c"], &int(5));
    assert_value(
        &[
            "type Pos: Integer where self > 0",
            "k: Pos * Pos = (1, 2)",
            "(a, _) = k",
            "a",
        ],
        &int(1),
    );
}

#[test]
fn a_composite_pattern_binds_a_global_inside_code() {
    let p = "p = (1, 2)";
    for (body, value) in [
        ("f = n => {\n  (a, _) = p\n  a + n\n}\nf 1", 2),
        ("r = {\n  (a, _) = p\n  a\n}\nr", 1),
        ("f = { 0 => 0, n => {\n  (a, _) = p\n  a + n\n} }\nf 1", 2),
        ("f = n => (m => {\n  (a, b) = p\n  a + b + n + m\n})\n(f 1) 2", 6),
        (
            "type T { v: Integer }\nimpl T { get = self => {\n  (a, _) = p\n  a + self.v\n} }\n(T 1).get",
            2,
        ),
    ] {
        assert_value(&[p, body], &int(value));
    }
    assert_value(
        &[
            "type R { x: Integer, y: Integer }",
            "p = R 1 2",
            "f = n => {\n  R { x, .. } = p\n  x + n\n}",
            "f 1",
        ],
        &int(2),
    );
    assert_value(
        &[
            "p: [Integer; 2] = [1, 2]",
            "f = n => {\n  [a, _] = p\n  a + n\n}",
            "f 1",
        ],
        &int(2),
    );
}

#[test]
fn a_composite_pattern_binds_the_parts_of_a_captured_variable() {
    assert_value(
        &[
            "f = p => (n => {\n  (a, _) = p\n  a + n\n})",
            "(f (1, 2)) 1",
        ],
        &int(2),
    );
    assert_value(
        &[
            "type R { x: Integer, y: Integer }",
            "f = p => (n => {\n  R { x, .. } = p\n  x + n\n})",
            "(f (R 1 2)) 1",
        ],
        &int(2),
    );
}

#[test]
fn a_unit_pattern_binds_nothing() {
    assert_value(&["() = ()", "1"], &int(1));
    assert_value(&["u = ()", "() = u", "1"], &int(1));
    assert_value(&["(a, ()) = (1, ())", "a"], &int(1));
    assert_value(&["p = ((), 2)", "((), b) = p", "b"], &int(2));
    assert_value(&["f = n => {\n  (a, ()) = (n, ())\n  a\n}", "f 1"], &int(1));
}
