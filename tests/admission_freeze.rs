//! `Profile::new` refuses an entry table it cannot prove, and keeps nothing;
//! a receiver-protocol adapter is admitted and ends as the ordinary Machine.

use fipe::admission::{
    Entry, Interface, Invocation, Limits, Profile, ProfileLimits, RunError,
    Transport,
};
use fipe::{decl::Declarations, embed::Reply};
use std::{cell::Cell, rc::Rc};

/// `good` is a host provider; `twice` is written code, not a provider.
const HOST: &str =
    "pub good: Integer -> Integer\npub twice: Integer -> Integer = x => x + x";

fn interface() -> Interface {
    let mut declarations = Declarations::new();
    declarations.module("methods", HOST).unwrap();
    Interface::check(&declarations, &[], Limits::default()).unwrap()
}

fn selector(interface: &Interface, name: &str) -> usize {
    interface
        .members()
        .iter()
        .position(|source| source.member.name == name)
        .unwrap()
}

/// `Profile::new` over entries at `selectors`, each handler counting into
/// one shared cell. Returns the result, the calls and the cell's owners
/// after the call (1 means no entry was kept).
fn build(selectors: &[usize]) -> (Result<(), RunError>, usize, usize) {
    let calls = Rc::new(Cell::new(0));
    let entries = selectors
        .iter()
        .map(|&selector| {
            let calls = Rc::clone(&calls);
            Entry::new(
                selector,
                Transport::Value,
                move |&mut (), _: Invocation<'_>| {
                    calls.set(calls.get() + 1);
                    Reply::Value(Ok(fipe::value::Value::Unit))
                },
            )
        })
        .collect();
    let result = Profile::<(), Reply>::new(
        interface(),
        entries,
        ProfileLimits::default(),
    )
    .map(drop);
    (result, calls.get(), Rc::strong_count(&calls))
}

#[test]
fn profile_new_accepts_distinct_providers() {
    let interface = interface();
    let good = selector(&interface, "good");
    assert_eq!(build(&[good]), (Ok(()), 0, 1));
}

#[test]
fn profile_new_refuses_a_selector_outside_the_interface() {
    let interface = interface();
    let good = selector(&interface, "good");
    let outside = interface.members().len();
    for selectors in [&[outside][..], &[good, outside][..]] {
        assert_eq!(
            build(selectors),
            (Err(RunError::InvalidProfile { selector: outside }), 0, 1)
        );
    }
}

#[test]
fn profile_new_refuses_a_member_that_is_not_a_provider() {
    let interface = interface();
    let good = selector(&interface, "good");
    let twice = selector(&interface, "twice");
    assert!(!interface.members()[twice].member.provider);
    for selectors in [&[twice][..], &[good, twice][..]] {
        assert_eq!(
            build(selectors),
            (Err(RunError::InvalidProfile { selector: twice }), 0, 1)
        );
    }
}

#[test]
fn profile_new_refuses_a_duplicate_entry() {
    let interface = interface();
    let good = selector(&interface, "good");
    assert_eq!(
        build(&[good, good]),
        (Err(RunError::DuplicateEntry { selector: good }), 0, 1)
    );
    // Entries are checked in order: the invalid second entry is reported
    // before the third would duplicate the first.
    let outside = interface.members().len();
    assert_eq!(
        build(&[good, outside, good]),
        (Err(RunError::InvalidProfile { selector: outside }), 0, 1)
    );
}

/// A receiver-first adapter with a protocol result: `m.op x` dispatches
/// through the adapter of a host row whose receiver is not its first spot.
const PROTOCOL: &str =
    "pub type M { pub n: Integer }\nimpl M { op: Integer -> (self: Self) -> Integer }";

#[test]
fn receiver_protocol_adapter_is_admitted_and_equals_the_ordinary_machine() {
    use fipe::admission::{
        CheckedMachine, CheckedSession, ProducerLimits, RunLimits,
    };
    use fipe::{
        check,
        embed::{Outcome, Request},
        value::Value,
        vm::Machine,
    };
    let header = || {
        let mut declarations = Declarations::new();
        declarations.module("methods", PROTOCOL).unwrap();
        declarations
    };
    let text = "use methods\napply = m x => m.op x\napply (methods.M 7) 3";
    let mut session = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = session.line(text) else {
        panic!("no file modules are used")
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.into_executable().unwrap();
    let interface =
        Interface::check(&header(), &[], Limits::default()).unwrap();
    let op = selector(&interface, "op");
    // Both machines reply with the call's first argument.
    let calls = Rc::new(Cell::new(0));
    let counted = Rc::clone(&calls);
    let entry = Entry::new(
        op,
        Transport::Value,
        move |&mut (), call: Invocation<'_>| {
            counted.set(counted.get() + 1);
            Reply::Value(Ok(call.arguments()[0].clone()))
        },
    );
    let profile =
        Profile::new(interface, vec![entry], ProfileLimits::default()).unwrap();
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(Rc::new(profile), Some(10_000_000));
    let mut outcome = machine.run(&code, limits).unwrap();
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut (), limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    assert_eq!(calls.get(), 1);

    let ast = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
    let unit =
        check::check(&ast, &header(), &[], check::Options::default()).unwrap();
    let program = fipe::compile::compile(&unit);
    let mut ordinary = Machine::new(Some(10_000_000));
    let mut expected = ordinary.run(&program);
    while let Outcome::Request(Request::Call { arguments, .. }) = expected {
        expected =
            ordinary.reply(&program, Reply::Value(Ok(arguments[0].clone())));
    }
    assert_eq!(expected, Outcome::Done(Ok(Value::Int(3))));
    assert_eq!(outcome, expected);
}

/// The ordinary Session and Machine over `lines`, each run to its end.
fn ordinary_lines(
    lines: &[&str],
) -> Vec<fipe::embed::Outcome<Result<fipe::value::Value, fipe::vm::Fault>>> {
    use fipe::{embed::Outcome, session::Session, vm::Machine};
    let mut session = Session::new(Declarations::new());
    let mut machine = Machine::new(Some(1_000_000));
    lines
        .iter()
        .map(|text| {
            let Outcome::Done(report) = session.line(text) else {
                panic!("no file modules are used")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            let program = fipe::compile::compile(report.unit.as_ref().unwrap());
            machine.run(&program)
        })
        .collect()
}

/// A line of declarations only has an empty main; before any line has made
/// a node, the compiler lowers it at the placeholder node 0. Its run ends in
/// `Unit` as on the ordinary Machine, also twice in a row, and later lines
/// run as before.
#[test]
fn declaration_only_lines_run_to_unit() {
    use fipe::admission::{
        CheckedMachine, CheckedSession, Executable, ProducerLimits, RunLimits,
    };
    use fipe::{check, embed::Outcome};
    for lines in [
        &["type A { n: Integer }", "(A 3).n"][..],
        &["type A { n: Integer }", "type C { m: Integer }", "(C 3).m"],
        &["type B: Eq { n: Integer }", "(B 1) == (B 1)"],
        &["1", "type A { n: Integer }", "(A 3).n"],
    ] {
        let mut session = CheckedSession::new(
            Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut line = |text: &str| -> Executable {
            let Outcome::Done(report) = session.line(text) else {
                panic!("no file modules are used")
            };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            report.into_executable().unwrap()
        };
        let profile = Profile::<(), Reply>::new(
            Interface::check(&Declarations::new(), &[], Limits::default())
                .unwrap(),
            Vec::new(),
            ProfileLimits::default(),
        )
        .unwrap();
        let mut machine =
            CheckedMachine::new(Rc::new(profile), Some(1_000_000));
        let limits = RunLimits::default();
        let checked = lines
            .iter()
            .map(|text| machine.run(&line(text), limits).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(checked, ordinary_lines(lines), "{lines:?}");
    }
}

/// A `use` line alone is declaration-only too.
#[test]
fn use_only_line_runs_to_unit() {
    use fipe::admission::{
        CheckedMachine, CheckedSession, ProducerLimits, RunLimits,
    };
    use fipe::{check, embed::Outcome, value::Value};
    let mut declarations = Declarations::new();
    declarations.module("methods", HOST).unwrap();
    let mut session = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = session.line("use methods") else {
        panic!("no file modules are used")
    };
    let code = report.unwrap().into_executable().unwrap();
    let profile = Profile::<(), Reply>::new(
        interface(),
        Vec::new(),
        ProfileLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(Rc::new(profile), Some(1_000_000));
    assert_eq!(
        machine.run(&code, RunLimits::default()),
        Ok(Outcome::Done(Ok(Value::Unit)))
    );
}

const FORGED: &str = "pub type M { pub n: Integer }\nimpl M { op: Integer -> (self: Self) -> Integer }\npub good: Integer -> Integer";

/// The Host calls and the result of one forged run, or its refusal.
type ForgedRun = Result<
    (
        Vec<&'static str>,
        fipe::embed::Outcome<Result<fipe::value::Value, fipe::vm::Fault>>,
    ),
    RunError,
>;

/// An input closure at the receiver adapter of `m.op x`, with the hidden
/// witnesses `meanings` (receiver, then callable), applied after a `good`
/// call. The Host calls and the result, or the refusal.
fn forged_adapter(meanings: Vec<fipe::ir::Type>) -> ForgedRun {
    use fipe::admission::{
        CheckedMachine, CheckedSession, ProducerLimits, RunLimits,
    };
    use fipe::{
        check,
        embed::Outcome,
        value::{Closure, Value},
    };
    use std::cell::RefCell;
    let header = || {
        let mut declarations = Declarations::new();
        declarations.module("methods", FORGED).unwrap();
        declarations
    };
    let text = "use methods\nf = m x => m.op x\napply: (methods.M -> Integer -> Integer) -> Integer = g => { a = methods.good 1\nmethods.good (g (methods.M 7) a) }\napply";
    let mut session = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = session.line(text) else {
        panic!("no file modules are used")
    };
    let code = report.unwrap().into_executable().unwrap();
    let interface =
        Interface::check(&header(), &[], Limits::default()).unwrap();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let entries = ["good", "op"]
        .into_iter()
        .map(|name| {
            let calls = Rc::clone(&calls);
            Entry::new(
                selector(&interface, name),
                Transport::Value,
                move |&mut (), call: Invocation<'_>| {
                    calls.borrow_mut().push(name);
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    let profile =
        Profile::new(interface, entries, ProfileLimits::default()).unwrap();
    // Body 2 is the `m.op` adapter.
    let input = Value::Function(Rc::new(Closure {
        body: 2,
        captures: Vec::new(),
        meanings,
        filled: Vec::new(),
        guards: Vec::new(),
    }));
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(Rc::new(profile), Some(10_000_000));
    let mut outcome = machine.run_with_input(&code, input, limits)?;
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut (), limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    let calls = calls.borrow().clone();
    Ok((calls, outcome))
}

/// The run projects each adapter call's context from the closure's hidden
/// witnesses: the receiver and the callable's peeled result. Either one
/// unresolved, anywhere in it, is refused before the `good` call.
#[test]
fn adapter_input_with_an_unresolved_receiver_is_refused_before_effect() {
    use fipe::{embed::Outcome, ir::Type, value::Value};
    // Integer and M are meanings 0 and 1.
    let integer = Type::Meaning {
        index: 0,
        arguments: Vec::new(),
    };
    let m = Type::Meaning {
        index: 1,
        arguments: Vec::new(),
    };
    let p = Type::Parameter(9);
    let session = Type::Session(0);
    let arrow = |parameter: Type, result: Type| Type::Function {
        parameter: Box::new(parameter),
        result: Box::new(result),
    };
    let callable = |first: &Type, receiver: &Type, result: &Type| {
        arrow(first.clone(), arrow(receiver.clone(), result.clone()))
    };
    let good = callable(&integer, &m, &integer);
    let admitted = [
        vec![m.clone(), good.clone()],
        // The peeled formals are not projected.
        vec![m.clone(), callable(&p, &m, &integer)],
        vec![m.clone(), callable(&integer, &p, &integer)],
    ];
    for meanings in admitted {
        assert_eq!(
            forged_adapter(meanings.clone()),
            Ok((vec!["good", "op", "good"], Outcome::Done(Ok(Value::Int(1))))),
            "{meanings:?}"
        );
    }
    let refused = [
        vec![m.clone(), callable(&integer, &m, &p)],
        vec![m.clone(), callable(&integer, &m, &session)],
        vec![m.clone(), p.clone()],
        vec![m.clone(), session.clone()],
        vec![
            Type::Meaning {
                index: 1,
                arguments: vec![p.clone()],
            },
            good.clone(),
        ],
        vec![Type::Tuple(vec![p.clone()]), good.clone()],
        vec![arrow(p.clone(), p.clone()), good.clone()],
        vec![integer.clone(), good.clone()],
        vec![Type::Unit, good.clone()],
        vec![Type::Parameter(0), good.clone()],
        vec![p.clone(), good.clone()],
        vec![session, good.clone()],
        vec![m.clone(), good, p],
        vec![m],
        vec![],
    ];
    for meanings in refused {
        assert!(
            matches!(
                forged_adapter(meanings.clone()),
                Err(RunError::InvalidInputReference { .. })
            ),
            "{meanings:?}"
        );
    }
}
