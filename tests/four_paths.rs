//! Compare script and session outcomes on the ordinary and checked
//! machines. Each case specifies any expected differences between the
//! four paths. Shared runners record host calls.

mod common;

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, Executable, HostCall,
    Limits, Offer, OfferLimits, Offers, ProducerLimits, RunLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    session::Session,
    value::Value,
    vm::Machine,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

thread_local! {
    /// Host calls made since the last `take`, on any path.
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static CALL_TRACE: RefCell<Option<Vec<Vec<Value>>>> = const { RefCell::new(None) };
    /// Whether the four paths run in a strict session.
    static STRICT: Cell<bool> = const { Cell::new(false) };
}

fn count_call(arguments: &[Value]) {
    CALLS.set(CALLS.get() + 1);
    CALL_TRACE.with_borrow_mut(|trace| {
        if let Some(trace) = trace {
            trace.push(arguments.to_vec());
        }
    });
}

const HOST: &str = "pub good: Integer -> Integer";

const FUEL: u64 = 10_000_000;

fn header() -> Declarations {
    common::host::header(HOST)
}

/// A member's answer on every path: `read` wraps its text in `Ok`, `name`
/// shows its integer after an `n`, `len` gives a text's length, and every
/// other member answers with its argument.
fn answer(
    tables: &fipe::hir::Tables,
    declaration: usize,
    arguments: &[Value],
) -> Reply {
    count_call(arguments);
    let argument = arguments[0].clone();
    Reply::Value(Ok(
        match (tables.declarations[declaration].label.as_str(), &argument) {
            ("read", _) => fipe::value::Prelude::new(tables).ok(argument),
            ("name", Value::Int(n)) => Value::text(&format!("n{n}")),
            ("len", Value::Text(text)) => {
                Value::Int(i64::try_from(text.len()).unwrap())
            }
            _ => argument,
        },
    ))
}

fn offers_for(declarations: &Declarations) -> Rc<Offers<'static, (), Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(declarations, &[], Limits::default())
            .unwrap();
    // Only external declarations need handlers.
    let offer_rows = (0..checked_declarations.members().len())
        .filter_map(|selector| checked_declarations.declaration(selector))
        .map(|declaration| {
            Offer::new(
                declaration,
                Transport::Value,
                |(): &mut (), call: HostCall<'_>| {
                    answer(call.tables(), call.declaration(), call.arguments())
                },
            )
        })
        .collect();
    Rc::new(
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .unwrap(),
    )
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
    ends_interrupted(entries, None)
}

#[derive(Clone, Copy)]
enum Interruption<'a> {
    Rejected(&'a str),
    Withdrawn(&'a str),
}

/// A rejected or faulted-and-withdrawn entry is absent from the script.
fn ends_interrupted(
    entries: &[&str],
    interruption: Option<(usize, Interruption<'_>)>,
) -> [End; 4] {
    ends_counted(entries, interruption).map(|(end, _)| end)
}

/// Each path's end with the host calls it made.
fn ends_counted(
    entries: &[&str],
    interruption: Option<(usize, Interruption<'_>)>,
) -> [(End, usize); 4] {
    ends_counted_with_header(entries, interruption, header)
}

fn ends_counted_with_header(
    entries: &[&str],
    interruption: Option<(usize, Interruption<'_>)>,
    header: impl Fn() -> Declarations,
) -> [(End, usize); 4] {
    CALLS.take();
    let text = entries.join("\n");
    let ast = fipe::parse::parse(fipe::lex::lex(&text)).unwrap();
    let options = || check::Options {
        strict: STRICT.get(),
        ..check::Options::default()
    };
    let script = match check::check(&ast, &header(), &[], options()) {
        Ok(unit) => ordinary(
            &mut Machine::new(Some(FUEL)),
            &fipe::check::program(&unit),
        ),
        Err(errors) => End::Diagnostics(format!("{errors:?}")),
    };
    let script = (script, CALLS.take());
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
            &mut CheckedMachine::new(offers_for(&header()), Some(FUEL)),
            &report.into_executable().unwrap(),
        )
    } else {
        End::Diagnostics(format!("{:?}", report.diagnostics()))
    };
    let checked_script = (checked_script, CALLS.take());

    let mut session = Session::new(header());
    session.strict(STRICT.get());
    let mut machine = Machine::new(Some(FUEL));
    let mut last = None;
    for (index, entry) in entries.iter().enumerate() {
        if let Some((_, text)) = interruption.filter(|(at, _)| *at == index) {
            interrupt_ordinary(&mut session, &mut machine, text);
        }
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no file modules are used")
        };
        last = Some(if report.diagnostics.is_empty() {
            let program = fipe::check::program(report.unit.as_ref().unwrap());
            ordinary(&mut machine, &program)
        } else {
            End::Diagnostics(format!("{:?}", report.diagnostics))
        });
        if !matches!(last, Some(End::Value(_))) {
            break;
        }
    }
    let session_end = (last.unwrap(), CALLS.take());

    let mut session = CheckedSession::new(
        header(),
        options(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(offers_for(&header()), Some(FUEL));
    let mut last = None;
    for (index, entry) in entries.iter().enumerate() {
        if let Some((_, text)) = interruption.filter(|(at, _)| *at == index) {
            interrupt_checked(&mut session, &mut machine, text);
        }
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
    [
        script,
        checked_script,
        session_end,
        (last.unwrap(), CALLS.take()),
    ]
}

fn interrupt_ordinary(
    session: &mut Session,
    machine: &mut Machine,
    interruption: Interruption<'_>,
) {
    let (Interruption::Rejected(text) | Interruption::Withdrawn(text)) =
        interruption;
    let Outcome::Done(report) = session.line(text) else {
        panic!("no file modules are used")
    };
    assert_eq!(
        report.diagnostics.is_empty(),
        matches!(interruption, Interruption::Withdrawn(_))
    );
    if let Interruption::Withdrawn(_) = interruption {
        let program = fipe::check::program(report.unit.as_ref().unwrap());
        assert!(matches!(ordinary(machine, &program), End::Fault(_)));
        machine.withdraw(&session.withdraw(report.accepted.unwrap()).unwrap());
    }
}

fn interrupt_checked(
    session: &mut CheckedSession,
    machine: &mut CheckedMachine<'static, (), Reply>,
    interruption: Interruption<'_>,
) {
    let (Interruption::Rejected(text) | Interruption::Withdrawn(text)) =
        interruption;
    let Outcome::Done(report) = session.line(text) else {
        panic!("no file modules are used")
    };
    let report = report.unwrap();
    assert_eq!(
        report.diagnostics().is_empty(),
        matches!(interruption, Interruption::Withdrawn(_))
    );
    if let Interruption::Withdrawn(_) = interruption {
        let accepted = report.accepted().unwrap().clone();
        assert!(matches!(
            checked(machine, &report.into_executable().unwrap()),
            End::Fault(_)
        ));
        machine
            .withdraw(&session.withdraw(&accepted).unwrap().unwrap())
            .unwrap();
    }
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

/// All four paths end with diagnostics, each naming every one of `parts`.
#[track_caller]
fn assert_diagnostic(entries: &[&str], parts: &[&str]) {
    for (path, end) in
        ["script", "checked script", "session", "checked session"]
            .iter()
            .zip(ends(entries))
    {
        let End::Diagnostics(text) = &end else {
            panic!("{path}: {entries:?}: {end:?}")
        };
        for part in parts {
            assert!(text.contains(part), "{path}: {entries:?}: {text}");
        }
    }
}

const fn int(value: i64) -> Value {
    Value::Int(value)
}

fn ints(values: &[i64]) -> Value {
    Value::seq(values.iter().copied().map(Value::Int).collect())
}

const WRITTEN_DEFAULT: [&str; 2] = [
    "type P: Default { x: Integer }",
    "impl P: Default { default = P 42 }",
];

/// Run `entries` as a checked script and as a session. The host declares
/// `sentinel` but does not offer it. Record the calls made on each path.
fn unbound_ends(entries: &[&str]) -> [(End, usize); 2] {
    let header = || {
        common::host::header(
            "pub good: Integer -> Integer\npub sentinel: Integer -> Integer",
        )
    };
    let checked_declarations =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let bound = (0..checked_declarations.members().len())
        .filter(|at| {
            checked_declarations.members()[*at].member.name != "sentinel"
        })
        .map(|at| {
            Offer::new(
                checked_declarations.declaration(at).unwrap(),
                Transport::Value,
                |(): &mut (), call: HostCall<'_>| {
                    count_call(call.arguments());
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    let offers = Rc::new(
        Offers::new(checked_declarations, bound, OfferLimits::default())
            .unwrap(),
    );
    CALLS.take();
    let report = Executable::check_script(
        &entries.join("\n"),
        "program",
        Vec::new(),
        &header(),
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
    let script = checked(
        &mut CheckedMachine::new(Rc::clone(&offers), Some(FUEL)),
        &report.into_executable().unwrap(),
    );
    let script = (script, CALLS.take());
    let mut session = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(offers, Some(FUEL));
    let mut last = None;
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no file modules are used")
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        last = Some(checked(&mut machine, &report.into_executable().unwrap()));
        if !matches!(last, Some(End::Value(_))) {
            break;
        }
    }
    [script, (last.unwrap(), CALLS.take())]
}

const DERIVED_LEAF: &str = "type Leaf: Default { n: Integer = 5 }";

/// All four paths Fault with a failed entry.
#[track_caller]
fn assert_failed(entries: &[&str]) {
    for (path, end) in
        ["script", "checked script", "session", "checked session"]
            .iter()
            .zip(ends(entries))
    {
        assert!(
            matches!(&end, End::Fault(fault) if fault.contains("Failed")),
            "{path}: {entries:?}: {end:?}"
        );
    }
}

#[path = "four_paths/ahead.rs"]
mod ahead;
#[path = "four_paths/bindings.rs"]
mod bindings;
#[path = "four_paths/chains.rs"]
mod chains;
#[path = "four_paths/charges.rs"]
mod charges;
#[path = "four_paths/derived.rs"]
mod derived;
#[path = "four_paths/dispatch.rs"]
mod dispatch;
#[path = "four_paths/entries.rs"]
mod entries;
#[path = "four_paths/gate_f.rs"]
mod gate_f;
#[path = "four_paths/gate_g.rs"]
mod gate_g;
#[path = "four_paths/generic.rs"]
mod generic;
#[path = "four_paths/global_after_native.rs"]
mod global_after_native;
#[path = "four_paths/host_limits.rs"]
mod limits_n3;
#[path = "four_paths/members.rs"]
mod members;
#[path = "four_paths/narrowed_entry.rs"]
mod narrowed_entry;
#[path = "four_paths/persistent.rs"]
mod persistent;
#[path = "four_paths/phantom_witness.rs"]
mod phantom_witness;
#[path = "four_paths/precedence.rs"]
mod precedence;
#[path = "four_paths/purity.rs"]
mod purity;
#[path = "four_paths/receivers.rs"]
mod receivers;
#[path = "four_paths/rigid_receiverless_member.rs"]
mod rigid_receiverless_member;
#[path = "four_paths/stored.rs"]
mod stored;
#[path = "four_paths/sum_spot_defaults.rs"]
mod sum_spot_defaults;
#[path = "four_paths/values.rs"]
mod values;
#[path = "four_paths/vec_opaque.rs"]
mod vec_opaque;
#[path = "four_paths/vec_purity.rs"]
mod vec_purity;
#[path = "four_paths/written_rows.rs"]
mod written_rows;
