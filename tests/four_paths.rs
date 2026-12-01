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
    let mut declarations = Declarations::new();
    declarations.module("host", HOST).unwrap();
    declarations
}

/// A member's answer on every path: `read` wraps its text in `Ok`, `name`
/// shows its integer after an `n`, `len` gives a text's length, and every
/// other member answers with its argument.
fn answer(
    tables: &fipe::ir::Tables,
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

fn profile_for(declarations: &Declarations) -> Rc<Profile<'static, (), Reply>> {
    let interface =
        Interface::check(declarations, &[], Limits::default()).unwrap();
    // A member with a written body has no provider.
    let entries = (0..interface.members().len())
        .filter_map(|selector| interface.provider(selector))
        .map(|provider| {
            Entry::new(
                provider,
                Transport::Value,
                |(): &mut (), call: Invocation<'_>| {
                    answer(call.tables(), call.declaration(), call.arguments())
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
            &fipe::compile::compile(&unit),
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
            &mut CheckedMachine::new(profile_for(&header()), Some(FUEL)),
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
            let program = fipe::compile::compile(report.unit.as_ref().unwrap());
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
    let mut machine = CheckedMachine::new(profile_for(&header()), Some(FUEL));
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
        let program = fipe::compile::compile(report.unit.as_ref().unwrap());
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

// The dot fills `self` with the value before it (04-members §The dot):
// that value enters the member's `self`, the access itself enters nothing.

#[test]
fn a_member_of_a_sized_array_runs() {
    // The reference's own value (05-containers).
    assert_value(&["rgb: [U8; 3] = [255, 128, 0]", "rgb.len"], &int(3));
    let a = "a: [U16; 2] = [1, 2]";
    assert_value(&[a, "a.map (x => x * 3)"], &ints(&[3, 6]));
    assert_value(&[a, "a.fold 0 (n x => n + x)"], &int(3));
    assert_value(&[a, "a.concat a"], &ints(&[1, 2, 1, 2]));
    assert_value(&[a, "show (a.eq a)"], &Value::text("True"));
    assert_value(&[a, "a.show"], &Value::text("[1, 2]"));
    assert_value(&[a, "m = a.map", "m (x => x + 1)"], &ints(&[2, 3]));
    assert_value(&[a, "g = v => v.len", "g a"], &int(2));
    assert_value(
        &["a: [Natural; 2] = [1, 2]", "a.map (x => x)"],
        &ints(&[1, 2]),
    );
    assert_value(&["a: [[U16; 1]; 2] = [[1], [2]]", "a.len"], &int(2));
    assert_value(&["a: [U8 * U16; 1] = [(1, 2)]", "a.len"], &int(1));
    assert_value(
        &["xs: Vec<[U8; 2]> = [[1, 2]]", "xs | map .len"],
        &ints(&[2]),
    );
}

#[test]
fn a_member_of_a_field_holding_a_sized_array_runs() {
    let r = ["type R { xs: [U8; 2] }", "r = R [1, 2]"];
    assert_value(&[r[0], r[1], "r.xs.len"], &int(2));
    assert_value(&[r[0], r[1], "r.xs.map (x => x + 1)"], &ints(&[2, 3]));
}

#[test]
fn a_member_of_a_vector_of_a_refined_type_runs() {
    assert_value(
        &[
            "type Pos: Integer where self > 0",
            "xs: Vec<Pos> = [1, 2]",
            "xs.fold 0 (n x => n + x)",
        ],
        &int(3),
    );
}

#[test]
fn an_array_that_enters_a_sized_place_is_still_checked() {
    assert_diagnostic(
        &["f: [U8; 2] -> Natural = a => a.len", "f [1, 300]"],
        &["U8"],
    );
    for end in ends(&[
        "use host",
        "n = host.good 300",
        "a: [U8; 2] = [1, n]",
        "a.len",
    ]) {
        assert!(
            matches!(&end, End::Fault(fault) if fault.contains("Failed")),
            "{end:?}"
        );
    }
}

#[test]
fn the_access_of_a_member_enters_nothing() {
    let text = "a: [U16; 2] = [1, 2]\na.map (x => x * 3)";
    let ast = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
    let unit =
        check::check(&ast, &header(), &[], check::Options::default()).unwrap();
    let tables = unit.tables();
    let start = text.find("a.map").unwrap();
    let access = (start, start + "a.map".len());
    for node in &tables.nodes {
        if let fipe::ir::Kind::Enter { value, .. } = node.kind {
            let span = tables.nodes[value].span;
            assert_ne!((span.start, span.end), access, "{node:?}");
        }
    }
    for entry in &unit.plan {
        assert_ne!((entry.span.start, entry.span.end), access, "{entry:?}");
    }
}

// A session answers a member as the script does (04-members §The dot),
// whichever accepted line holds the type's impl.

#[test]
fn a_member_without_self_is_no_member_of_a_value_in_a_session() {
    let no_field = &["NoField"];
    assert_diagnostic(
        &[
            "type P { x: Integer }",
            "impl P { origin = P 0 }",
            "p = P 3",
            "p.origin",
        ],
        no_field,
    );
    // The impl in the entry of the use.
    assert_diagnostic(
        &[
            "type T { n: Integer }",
            "impl T { zero = T 0 }\n((T 1).zero).n",
        ],
        no_field,
    );
    // A function member, an annotated one, and a type whose fields have
    // defaults.
    assert_diagnostic(
        &[
            "type T { n: Integer }",
            "impl T { make = k => T k }",
            "((T 1).make 3).n",
        ],
        no_field,
    );
    assert_diagnostic(
        &[
            "type T { n: Integer }",
            "impl T { size: Integer = 3 }",
            "(T 1).size",
        ],
        no_field,
    );
    assert_diagnostic(
        &[
            "type T { a: Integer = 1, b: Integer = 2 }",
            "impl T { one = 1 }",
            "(T 5 6).one",
        ],
        no_field,
    );
}

#[test]
fn members_of_impls_on_separate_lines_are_reached_as_in_a_script() {
    let lines = [
        "type T { n: Integer }",
        "impl T { inc = self => T (self.n + 1) }",
        "impl T { zero = T 0 }",
    ];
    let with = |last| [lines[0], lines[1], lines[2], last];
    assert_value(&with("((T 1).inc).n"), &int(2));
    assert_value(&with("(T.zero).n"), &int(0));
    assert_diagnostic(&with("((T 1).zero).n"), &["NoField"]);
}

#[test]
fn a_written_default_is_reached_through_a_value_in_a_session() {
    let ty = "type T: Default { n: Integer }";
    let default = "impl T: Default { default = T 7 }";
    assert_value(&[ty, default, "((T 1).default).n"], &int(7));
    assert_value(&[ty, &format!("{default}\n((T 1).default).n")], &int(7));
}

#[test]
fn dispatched_defaults_require_a_receiver_slot() {
    for entries in [
        vec!["mk = v => v.default", "mk True"],
        vec!["mk = .default", "mk True"],
        vec!["[True] | map .default"],
        vec![
            "type P: Default { x: Integer = 0 }",
            "mk = v => v.default",
            "mk (P 1)",
        ],
        vec![
            "type P: Default { x: Integer }",
            "impl P: Default { default = P 2 }",
            "mk = .default",
            "mk (P 1)",
        ],
    ] {
        assert_diagnostic(&entries, &["MissingMember", "default"]);
    }
}

const WRITTEN_DEFAULT: [&str; 2] = [
    "type P: Default { x: Integer }",
    "impl P: Default { default = P 42 }",
];

#[test]
fn session_dispatch_reaches_the_default_of_an_earlier_global() {
    assert_value(
        &[
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "p = P 8",
            "(p.default).x",
        ],
        &int(42),
    );
}

#[test]
fn session_dispatch_stores_a_written_default_for_a_later_entry() {
    assert_value(
        &[
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "p = P 8",
            "q = p.default",
            "q.x",
        ],
        &int(42),
    );
}

#[test]
fn session_dispatch_reaches_a_default_inside_a_derived_default() {
    assert_value(
        &[
            "type T: Default { n: Integer }",
            "impl T: Default { default = T 7 }",
            "type H: Default { t: T }",
            "v = H (T 1)",
            "(v.default).t.n",
        ],
        &int(7),
    );
}

#[test]
fn session_dispatch_reaches_the_default_of_an_earlier_field() {
    assert_value(
        &[
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "type H { p: P }",
            "h = H (P 8)",
            "(h.p.default).x",
        ],
        &int(42),
    );
}

#[test]
fn session_dispatch_reaches_the_default_of_an_earlier_array_element() {
    assert_value(
        &[
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "ps: [P; 1] = [P 8]",
            "[p] = ps",
            "(p.default).x",
        ],
        &int(42),
    );
}

#[test]
fn session_dispatch_reaches_defaults_from_a_previously_used_map() {
    assert_value(
        &[
            "warm = [1] | map (x => x)",
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "ps = [P 8]",
            "ps | map (p => (p.default).x)",
        ],
        &ints(&[42]),
    );
}

#[test]
fn session_dispatch_reaches_the_default_of_a_captured_value() {
    assert_value(
        &[
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "make: P -> (() -> P) = p => (u => p)",
            "g = make (P 8)",
            "((g ()).default).x",
        ],
        &int(42),
    );
}

#[test]
fn session_dispatch_reaches_written_equality_inside_derived_equality() {
    for end in ends(&[
        "warm = 1 == 2",
        "type P: Eq { x: Integer }",
        "impl P: Eq { eq = self other => True }",
        "type H: Eq { p: P }",
        "a = H (P 8)",
        "b = H (P 9)",
        "a == b",
    ]) {
        // Bool's meaning index differs across paths; True is its first case.
        assert!(
            matches!(&end, End::Value(Value::Record(value))
                if value.constructor == 0 && value.fields.is_empty()),
            "{end:?}"
        );
    }
}

#[test]
fn session_row_precedence_show_holder_warm() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "type H: Show { p: P }",
            "h = H (P 8)",
            "h.show",
        ],
        &Value::text("H written"),
    );
}

#[test]
fn session_row_precedence_default_own_warm() {
    assert_value(
        &[
            "type P: Default { x: Integer = 0 }",
            "p = P 8",
            "warm = p.default",
            "impl P: Default { default = P 42 }",
            "type H: Default { p: P }",
            "h = H (P 8)",
            "(h.default).p.x",
        ],
        &int(42),
    );
}

#[test]
fn session_row_precedence_default_warm() {
    assert_value(
        &[
            "type W: Default { n: Integer = 1 }",
            "w = (W 2).default",
            "type P: Default { x: Integer = 0 }",
            "impl P: Default { default = P 42 }",
            "type H: Default { p: P }",
            "h = H (P 8)",
            "(h.default).p.x",
        ],
        &int(42),
    );
}

#[test]
fn session_row_precedence_show_array() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "ps: [P; 2] = [P 8, P 9]",
            "ps.show",
        ],
        &Value::text("[written, written]"),
    );
}

#[test]
fn session_row_precedence_show_deep() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "type H: Show { p: P }",
            "type Outer: Show { h: H }",
            "o = Outer (H (P 8))",
            "o.show",
        ],
        &Value::text("Outer (H written)"),
    );
}

#[test]
fn session_row_precedence_show_generic_holder() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "type H<T: Show>: Show { p: T }",
            "h: H<P> = H (P 8)",
            "h.show",
        ],
        &Value::text("H written"),
    );
}

#[test]
fn session_row_precedence_show_late_impl() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "p = P 8",
            "old = p.show",
            "gap = 1",
            "impl P: Show { show = self => \"written\" }",
            "type H: Show { p: P }",
            "h = H (P 8)",
            "h.show",
        ],
        &Value::text("H written"),
    );
}

#[test]
fn session_row_precedence_show_other_type() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "type Q: Show { x: Integer }",
            "impl Q: Show { show = self => \"Q written\" }",
            "type H: Show { p: P, q: Q }",
            "h = H (P 8) (Q 9)",
            "h.show",
        ],
        &Value::text("H (P 8) (Q written)"),
    );
}

#[test]
fn session_row_precedence_show_tuple() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "ps = (P 8, P 9)",
            "ps.show",
        ],
        &Value::text("(written, written)"),
    );
}

#[test]
fn session_row_precedence_show_vec() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "ps = [P 8, P 9]",
            "ps.show",
        ],
        &Value::text("[written, written]"),
    );
}

#[test]
fn session_row_precedence_eq_holder_preexisting() {
    for end in ends(&[
        "warm = (1, 2) == (1, 2)",
        "type P: Eq { x: Integer }",
        "impl P: Eq { eq = self other => True }",
        "type H: Eq { p: P }",
        "a = H (P 8)",
        "b = H (P 9)",
        "a == b",
    ]) {
        // Bool/Ordering meaning indices differ between the four paths.
        assert!(
            matches!(&end, End::Value(Value::Record(value))
                if value.constructor == 0 && value.fields.is_empty()),
            "{end:?}"
        );
    }
}

#[test]
fn session_row_precedence_cmp_holder_warm_simple() {
    for end in ends(&[
        "warm = (1).cmp 2",
        "type P: Ord { x: Integer }",
        "impl P: Ord { cmp = self other => Equal }",
        "type H: Ord { p: P }",
        "a = H (P 8)",
        "b = H (P 9)",
        "a.cmp b",
    ]) {
        // Bool/Ordering meaning indices differ between the four paths.
        assert!(
            matches!(&end, End::Value(Value::Record(value))
                if value.constructor == 1 && value.fields.is_empty()),
            "{end:?}"
        );
    }
}

#[test]
fn session_row_precedence_after_a_failed_line() {
    for end in ends_interrupted(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "type H: Show { p: P }",
            "h = H (P 8)",
            "h.show",
        ],
        Some((
            2,
            Interruption::Rejected("impl P: Show { show = self => 1 }"),
        )),
    ) {
        assert_eq!(end, End::Value(Value::text("H written")));
    }
}

#[test]
fn session_row_precedence_after_a_withdrawn_line() {
    for end in ends_interrupted(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "type H: Show { p: P }",
            "h = H (P 8)",
            "h.show",
        ],
        Some((2, Interruption::Withdrawn("impl P: Show { show = self => \"withdrawn\" }\n(P 8).show\nfault \"rollback\""))),
    ) {
        assert_eq!(end, End::Value(Value::text("H written")));
    }
}

const IMPURE_EQ: [&str; 4] = [
    "use host",
    "type K: Eq { n: Integer }",
    "impl K: Eq { eq = self other => (host.good self.n) == other.n }",
    "type W: Eq { inner: K }",
];

#[test]
fn a_derived_limit_test_is_rejected_even_for_a_runtime_value() {
    for argument in ["1", "(host.good 1)"] {
        let call = format!("f {argument}");
        let mut entries = IMPURE_EQ.to_vec();
        entries.extend([
            "chk: Integer -> Bool = x => (W (K x)) == (W (K x))",
            "type Pos: Integer where chk self",
            "f: Pos -> Integer = n => n",
            &call,
        ]);
        assert_diagnostic(&entries, &["a limit test must be pure"]);
    }
}

#[test]
fn both_compile_demands_reject_impure_derived_members() {
    for demand in [
        "x = Compile ((W (K 1)) == (W (K 1)))",
        "x: Compile & Bool = (W (K 1)) == (W (K 1))",
    ] {
        let mut entries = IMPURE_EQ.to_vec();
        entries.push(demand);
        assert_diagnostic(
            &entries,
            &["timing requires compile", "is not pure"],
        );
    }
}

#[test]
fn a_host_request_during_literal_evaluation_names_the_host_and_literal() {
    let entries = [
        "use host",
        "type M: Literal { n: Integer }",
        "impl M: Literal { literal = f => M (host.good 3) }",
        "m: M = 5",
        "m.n",
    ];
    assert_diagnostic(
        &entries,
        &["the compile phase reached the host at host.good", "Literal"],
    );
    let text = entries.join("\n");
    let ast = fipe::parse::parse(fipe::lex::lex(&text)).unwrap();
    let errors = check::check(&ast, &header(), &[], check::Options::default())
        .unwrap_err();
    let start = text.rfind('5').unwrap();
    assert_eq!(
        errors,
        [check::Error::Compile {
            origin: fipe::resolve::Origin::This,
            span: fipe::token::Span {
                start,
                end: start + 1
            },
            what: check::Evaluated::Literal {
                meaning: String::from("M")
            },
            reason: fipe::value::Reason::Host(String::from(
                "the compile phase reached the host at host.good"
            )),
        }]
    );
}

// A constructor is a value of its type (03-types §Constructors), so a
// member chain it heads reads the members of that value, as
// `(True).show` does (04-members §The dot).

#[test]
fn a_nullary_constructor_heads_a_member_chain() {
    assert_value(&["True.show"], &Value::text("True"));
    assert_value(&["True.default.show"], &Value::text("False"));
    assert_value(&["warm = True.default", "warm.show"], &Value::text("False"));
    assert_value(&["Equal.show"], &Value::text("Equal"));
    assert_value(&["True.show.len"], &int(4));
    assert_value(&["True.show | len"], &int(4));
    assert_value(&["type C: Show { A, B }", "A.show"], &Value::text("A"));
}

#[test]
fn a_constructor_heads_a_member_chain_inside_code() {
    assert_value(&["f = x => True.show", "f 1"], &Value::text("True"));
    assert_value(
        &["h = b => b.show", "h True.default"],
        &Value::text("False"),
    );
    assert_value(
        &[
            "g: String -> Integer = { s if s == True.show => 1, _ => 2 }",
            "g \"True\"",
        ],
        &int(1),
    );
}

#[test]
fn a_member_chain_head_fills_its_defaults() {
    assert_value(
        &["type S: Show { A(x: Integer = 1), B }", "A.show"],
        &Value::text("A 1"),
    );
    assert_value(
        &[
            "type T { n: Integer }",
            "impl T { make = (k = 2) => T k }",
            "T.make.n",
        ],
        &int(2),
    );
}

#[test]
fn a_constructor_member_before_a_written_default_keeps_its_row() {
    assert_value(
        &[
            "warm = True.default",
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "p = P 8",
            "(p.default).x",
        ],
        &int(42),
    );
}

// The head of a chain, each inner step and the whole chain each fill
// their own defaults, as the parenthesised form does.

/// `dotted` and its parenthesised twin both end with `value` on all four
/// paths.
#[track_caller]
fn assert_twins(entries: &[&str], dotted: &str, twin: &str, value: &Value) {
    for last in [dotted, twin] {
        let mut program = entries.to_vec();
        program.push(last);
        assert_value(&program, value);
    }
}

const PLUS: [&str; 2] = [
    "type S { A(x: Integer = 1), B }",
    "impl S { plus = (k = 10) self => k + (self | { A x => x, B => 0 }) }",
];

const MAKE: [&str; 2] = [
    "type T { n: Integer }",
    "impl T { make = (k = 2) => T k, again = (i = 30) self => T (self.n + i), \
     get = (j = 500) self => self.n + j }",
];

#[test]
fn a_defaulted_head_keeps_its_defaults_beside_the_next_member() {
    assert_twins(&PLUS, "A.plus", "(A).plus", &int(11));
    assert_twins(&MAKE, "T.make.get", "(T.make).get", &int(502));
    assert_twins(
        &[
            PLUS[0],
            "impl S { lab = (k = \"hello\") self => self | { A x => x, B => 0 } }",
        ],
        "A.lab + 1",
        "(A).lab + 1",
        &int(2),
    );
}

#[test]
fn every_defaulted_step_of_a_chain_keeps_its_defaults() {
    assert_twins(&MAKE, "T.make.again.get", "((T.make).again).get", &int(532));
    assert_twins(&MAKE, "T.make.again.n", "((T.make).again).n", &int(32));
}

#[test]
fn a_head_that_fills_two_spots_keeps_both() {
    assert_twins(
        &[
            "type S { A(x: Integer = 1, y: Integer = 20), B }",
            "impl S { plus = (k = 300) (m = 4000) self => \
             k + m + (self | { A { x, y } => x + y, B => 0 }) }",
        ],
        "A.plus",
        "(A).plus",
        &int(4321),
    );
    assert_twins(
        &[
            "type T { n: Integer }",
            "impl T { make = (a = 1) (b = 20) => T (a + b), \
             get = (j = 300) (i = 4000) self => self.n + j + i }",
        ],
        "T.make.get",
        "(T.make).get",
        &int(4321),
    );
}

// The head's binding leaves the chain's site: a call's arguments go to
// the whole chain, not to the head.
#[test]
fn a_defaulted_head_in_a_call_leaves_the_call_its_arguments() {
    assert_twins(&PLUS, "A.plus 100", "(A).plus 100", &int(101));
    assert_twins(&MAKE, "T.make.get 100", "(T.make).get 100", &int(102));
}

#[test]
fn a_defaulted_head_calls_the_host_once() {
    for (make, get) in [("(host.good 2)", "5"), ("2", "(host.good 5)")] {
        let entries = [
            "use host",
            "type T { n: Integer }",
            &format!(
                "impl T {{ make = (k = {make}) => T k, \
                 get = (j = {get}) self => self.n + j }}"
            ),
        ];
        for last in ["T.make.get", "(T.make).get"] {
            let mut program = entries.to_vec();
            program.push(last);
            for (path, (end, calls)) in
                ["script", "checked script", "session", "checked session"]
                    .iter()
                    .zip(ends_counted(&program, None))
            {
                assert_eq!(
                    (end, calls),
                    (End::Value(int(7)), 1),
                    "{path}: {program:?}"
                );
            }
        }
    }
}

/// The checked script and session of `entries` against a host whose
/// `sentinel` the profile leaves unbound, each with the host calls it
/// made.
fn unbound_ends(entries: &[&str]) -> [(End, usize); 2] {
    let header = || {
        let mut declarations = Declarations::new();
        declarations
            .module("host", "pub good: Integer -> Integer\npub sentinel: Integer -> Integer")
            .unwrap();
        declarations
    };
    let interface =
        Interface::check(&header(), &[], Limits::default()).unwrap();
    let bound = (0..interface.members().len())
        .filter(|at| interface.members()[*at].member.name != "sentinel")
        .map(|at| {
            Entry::new(
                interface.provider(at).unwrap(),
                Transport::Value,
                |(): &mut (), call: Invocation<'_>| {
                    count_call(call.arguments());
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    let profile = Rc::new(
        Profile::new(interface, bound, ProfileLimits::default()).unwrap(),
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
        &mut CheckedMachine::new(Rc::clone(&profile), Some(FUEL)),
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
    let mut machine = CheckedMachine::new(profile, Some(FUEL));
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

#[test]
fn a_defaulted_head_that_reaches_an_unbound_member_is_refused() {
    for (make, get) in [("(host.sentinel 2)", "5"), ("2", "(host.sentinel 5)")]
    {
        let entries = [
            "use host",
            "type T { n: Integer }",
            &format!(
                "impl T {{ make = (k = {make}) => T k, \
                 get = (j = {get}) self => self.n + j }}"
            ),
        ];
        for last in ["T.make.get", "(T.make).get"] {
            let mut program = entries.to_vec();
            program.push(last);
            for (path, (end, calls)) in ["checked script", "checked session"]
                .iter()
                .zip(unbound_ends(&program))
            {
                assert!(
                    matches!(&end, End::Refused(text) if text.starts_with("MissingMember")),
                    "{path}: {program:?}: {end:?}"
                );
                assert_eq!(calls, 0, "{path}: {program:?}");
            }
        }
    }
}

const DERIVED_LEAF: &str = "type Leaf: Default { n: Integer = 5 }";

#[test]
fn persistent_default_generated_bodies_follow_later_inner_members() {
    for last in ["(item.default).n", "item.default.n", "A.default.n"] {
        assert_value(
            &[
                DERIVED_LEAF,
                "type A: Default { n: Integer = (Leaf.default).n }",
                "item = A 13",
                "warm = (item.default).n",
                "impl Leaf: Default { default = Leaf 73 }",
                last,
            ],
            &int(73),
        );
    }
}

#[test]
fn persistent_default_closures_follow_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "g = u => (Leaf.default).n",
            "impl Leaf: Default { default = Leaf 73 }",
            "g ()",
        ],
        &int(73),
    );
}

#[test]
fn persistent_default_global_alias_follows_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "g = u => (Leaf.default).n",
            "h = g",
            "impl Leaf: Default { default = Leaf 73 }",
            "h ()",
        ],
        &int(73),
    );
}

#[test]
fn persistent_default_captured_closure_follows_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "g: () -> Integer = u => (Leaf.default).n",
            "keep: (() -> Integer) -> (() -> Integer) = h => (u => h ())",
            "k = keep g",
            "impl Leaf: Default { default = Leaf 73 }",
            "k ()",
        ],
        &int(73),
    );
}

#[test]
fn persistent_default_returned_closure_follows_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "mkf = u => (v => (Leaf.default).n)",
            "k = mkf ()",
            "impl Leaf: Default { default = Leaf 73 }",
            "k ()",
        ],
        &int(73),
    );
}

#[test]
fn persistent_default_folded_closures_follows_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "g: () -> Integer = u => (Leaf.default).n",
            "fs = [g, g]",
            "impl Leaf: Default { default = Leaf 73 }",
            "fs.fold 0 (n f => n + (f ()))",
        ],
        &int(146),
    );
}

#[test]
fn persistent_default_aliased_generated_body_follows_later_members() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type A: Default { n: Integer = (Leaf.default).n }",
            "g = u => (A.default).n",
            "h = g",
            "impl Leaf: Default { default = Leaf 73 }",
            "h ()",
        ],
        &int(73),
    );
}

fn assert_written_default_uses_current_member(
    before: &[&str],
    written: &[&str],
    expression: &str,
) {
    let callable = format!("g: () -> Integer = u => {expression}");
    for stored in [false, true] {
        let mut entries = before.to_vec();
        if stored {
            entries.extend([callable.as_str(), "h = g"]);
        }
        entries.extend_from_slice(written);
        entries.push(if stored { "h ()" } else { expression });
        assert_value(&entries, &int(73));
    }
}

#[test]
fn persistent_default_written_members_follow_later_members() {
    assert_written_default_uses_current_member(
        &[
            DERIVED_LEAF,
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Leaf.default).n) }",
        ],
        &["impl Leaf: Default { default = Leaf 73 }"],
        "(B.default).m",
    );
}

#[test]
fn persistent_default_written_member_chains_follow_later_members() {
    assert_written_default_uses_current_member(
        &[
            DERIVED_LEAF,
            "type Mid: Default { m: Integer = (Leaf.default).n }",
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Mid.default).m) }",
        ],
        &[
            "impl Mid: Default { default = Mid ((Leaf.default).n) }",
            "impl Leaf: Default { default = Leaf 73 }",
        ],
        "(B.default).m",
    );
}

#[test]
fn persistent_default_generic_written_members_follow_later_members() {
    assert_written_default_uses_current_member(
        &[
            DERIVED_LEAF,
            "type B<T>: Default { m: Integer }",
            "impl B<a>: Default { default = B ((Leaf.default).n) }",
        ],
        &["impl Leaf: Default { default = Leaf 73 }"],
        "((B<Integer> 0).default).m",
    );
}

#[test]
fn persistent_default_written_members_prove_the_current_host_call() {
    let entries = [
        "use host",
        DERIVED_LEAF,
        "type B: Default { m: Integer }",
        "impl B: Default { default = B ((Leaf.default).n) }",
        "g = u => (B.default).m",
        "h = g",
        "impl Leaf: Default { default = Leaf (host.good 73) }",
        "h ()",
    ];
    for (end, calls) in ends_counted(&entries, None) {
        assert_eq!(end, End::Value(int(73)));
        assert_eq!(calls, 1);
    }
    let mut entries = entries;
    entries[6] = "impl Leaf: Default { default = Leaf (host.sentinel 73) }";
    for (end, calls) in unbound_ends(&entries[..7]) {
        assert!(matches!(end, End::Value(_)), "{end:?}");
        assert_eq!(calls, 0);
    }
    for (end, calls) in unbound_ends(&entries) {
        assert!(
            matches!(&end, End::Refused(text) if text.starts_with("MissingMember")),
            "{end:?}"
        );
        assert_eq!(calls, 0);
    }
}

#[test]
fn persistent_default_dependencies_close_three_levels_deep() {
    let entries = [
        DERIVED_LEAF,
        "type A: Default { n: Integer = (Leaf.default).n }",
        "type B: Default { n: Integer = (A.default).n }",
        "item = B 13",
        "warm = (item.default).n",
    ];
    let mut program = entries.to_vec();
    program.push("(item.default).n");
    assert_value(&program, &int(5));
    program.pop();
    program.extend([
        "impl Leaf: Default { default = Leaf 73 }",
        "(item.default).n",
    ]);
    assert_value(&program, &int(73));
}

#[test]
fn persistent_default_fold_keeps_the_default_admission_quota() {
    let entries = [
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "type Iter { units: [(); 100000] }",
        "items = (Iter).units",
        "items.fold 0 (n u => g ())",
    ];
    assert_value(&entries, &int(5));
    let mut session = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut last = None;
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no file modules")
        };
        last = Some(report.unwrap().into_executable().unwrap());
    }
    assert!(last.unwrap().preparation_charges().work < 25_000);
}

#[test]
fn persistent_default_catalog_work_is_per_shared_body() {
    fn work(definitions: usize, sites: usize, dynamic: bool) -> i64 {
        let mut session = CheckedSession::new(
            header(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let selected = if dynamic { "Leaf.default" } else { "Leaf 5" };
        let uses = vec![format!("({selected}).n"); sites].join(" + ");
        let entries = core::iter::once(DERIVED_LEAF.to_owned())
            .chain((0..definitions).map(|i| format!("k{i} = {i}")))
            .chain([format!("g = u => {uses}"), "g ()".to_owned()]);
        let mut charged = 0;
        for entry in entries {
            let Outcome::Done(report) = session.line(&entry) else {
                panic!("no file modules")
            };
            charged = report
                .unwrap()
                .into_executable()
                .unwrap()
                .preparation_charges()
                .work;
        }
        i64::try_from(charged).unwrap()
    }

    for sites in [1, 2] {
        let overhead = |n| work(n, sites, true) - work(n, sites, false);
        // One shared body adds one source-owner search, regardless of sites.
        assert_eq!(overhead(100) - overhead(0), 200, "{sites} sites");
    }
}

#[test]
fn persistent_default_structural_rows_keep_deferred_children() {
    let entries = [
        DERIVED_LEAF,
        "type Outer: Default { inner: Leaf }",
        "item = Outer (Leaf 13)",
    ];
    let mut program = entries.to_vec();
    program.push("item.default.inner.n");
    assert_value(&program, &int(5));
    program.pop();
    program.extend([
        "impl Leaf: Default { default = Leaf 73 }",
        "item.default.inner.n",
    ]);
    assert_value(&program, &int(73));
}

#[test]
fn persistent_default_type_preparation_has_only_the_catalog_term() {
    for count in [10, 20] {
        let mut declarations = Declarations::new();
        declarations.module("host", "pub good: Integer -> Integer\npub sentinel: Integer -> Integer").unwrap();
        let mut session = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut entries = Vec::new();
        for i in 0..count {
            entries.push(format!("type L{i}: Default {{ n: Integer = {i} }}"));
            entries.push(format!("g{i} = u => (L{i}.default).n"));
        }
        entries.push(
            (0..count)
                .map(|i| format!("(g{i} ())"))
                .collect::<Vec<_>>()
                .join(" + "),
        );
        let mut last = None;
        for entry in entries {
            let Outcome::Done(report) = session.line(&entry) else {
                panic!("no file modules")
            };
            last = Some(report.unwrap().into_executable().unwrap());
        }
        let charged = last.unwrap().preparation_charges();
        assert_eq!(charged.nodes, 255 * count + 84, "{count} types");
        assert_eq!(
            charged.edges,
            count * (count + 749) / 2 + 193,
            "{count} types"
        );
        // Base: 10K² + 981K + 15618; shared bodies add their catalog search.
        let base = 10 * count * count + 981 * count + 15_618;
        let catalog = 4 * count * count + 106 * count - 20;
        assert_eq!(
            charged.work,
            u64::try_from(base + catalog).unwrap(),
            "{count} types"
        );
    }
}

#[test]
fn persistent_default_calls_and_admission_follow_the_current_member() {
    for written in ["Leaf 73", "Leaf (host.good 73)"] {
        for last in ["f ()", "(item.default).n"] {
            let block = format!("impl Leaf: Default {{ default = {written} }}");
            let entries = [
                "use host",
                "type Leaf: Default { n: Integer = (host.sentinel 5) }",
                "type A: Default { n: Integer = (Leaf.default).n }",
                "item = A 13",
                "f = u => (item.default).n",
                &block,
                last,
            ];
            let calls = usize::from(written.contains("host.good"));
            let header = || {
                let mut declarations = Declarations::new();
                declarations.module("host", "pub good: Integer -> Integer\npub sentinel: Integer -> Integer").unwrap();
                declarations
            };
            for actual in ends_counted_with_header(&entries, None, header) {
                assert_eq!(actual, (End::Value(int(73)), calls), "{entries:?}");
            }
            for actual in unbound_ends(&entries) {
                assert_eq!(actual, (End::Value(int(73)), calls), "{entries:?}");
            }
        }
    }
    let entries = [
        "use host",
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "impl Leaf: Default { default = Leaf (host.sentinel 73) }",
        "g ()",
    ];
    for (end, calls) in unbound_ends(&entries) {
        assert!(
            matches!(end, End::Refused(text) if text.starts_with("MissingMember"))
        );
        assert_eq!(calls, 0);
    }
}

#[test]
fn persistent_default_members_restore_after_rejection_or_withdrawal() {
    let entries = [
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "type A: Default { n: Integer = (Leaf.default).n }",
        "item = A 13",
        "warm = (item.default).n",
        "(g ()) + (item.default).n",
    ];
    for interruption in [
        Interruption::Rejected(
            "impl Leaf: Default { default = Leaf unknown_name }",
        ),
        Interruption::Withdrawn(
            "impl Leaf: Default { default = Leaf 73 }\n1.0 / 0.0",
        ),
    ] {
        for end in ends_interrupted(&entries, Some((5, interruption))) {
            assert_eq!(end, End::Value(int(10)));
        }
        let mut replaced = entries[..5].to_vec();
        replaced.extend([
            "impl Leaf: Default { default = Leaf 73 }",
            "(g ()) + (item.default).n",
        ]);
        for end in ends_interrupted(&replaced, Some((5, interruption))) {
            assert_eq!(end, End::Value(int(146)));
        }
    }
}

#[test]
fn persistent_default_rejects_a_second_written_block() {
    assert_diagnostic(
        &[
            DERIVED_LEAF,
            "g = u => (Leaf.default).n",
            "impl Leaf: Default { default = Leaf 73 }",
            "impl Leaf: Default { default = Leaf 97 }",
            "g ()",
        ],
        &["ClaimBlock", "has a second block"],
    );
}

#[test]
fn persistent_default_closures_keep_the_original_type_after_redeclaration() {
    for (path, end) in ends(&[
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "type Leaf: Default { n: Integer = 97 }",
        "impl Leaf: Default { default = Leaf 73 }",
        "(g (), (Leaf.default).n)",
    ])
    .into_iter()
    .enumerate()
    {
        if path < 2 {
            assert!(
                matches!(end, End::Diagnostics(text) if text.contains("Duplicate"))
            );
        } else {
            assert_eq!(
                end,
                End::Value(Value::Tuple(Rc::new(vec![int(5), int(73)])))
            );
        }
    }
}

#[test]
fn a_derived_default_keeps_declared_fields_through_a_value() {
    for expression in ["(Leaf {}).n", "(Leaf.default).n", "(item.default).n"] {
        assert_value(&[DERIVED_LEAF, "item = Leaf 13", expression], &int(5));
    }
}

#[test]
fn a_derived_default_keeps_declared_fields_through_a_parameter() {
    assert_value(
        &[
            DERIVED_LEAF,
            "f: Leaf -> Leaf = item => item.default",
            "(f (Leaf 13)).n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_through_a_capture() {
    assert_value(
        &[
            DERIVED_LEAF,
            "make: Leaf -> (() -> Leaf) = item => (u => item.default)",
            "f = make (Leaf 13)",
            "(f ()).n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_inside_an_outer_record() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type Outer: Default { leaf: Leaf }",
            "item = Outer (Leaf 13)",
            "(item.default).leaf.n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_inside_nested_records() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type Outer: Default { leaf: Leaf }",
            "type Deep: Default { outer: Outer }",
            "item = Deep (Outer (Leaf 13))",
            "(item.default).outer.leaf.n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_in_a_collection() {
    assert_value(
        &[
            DERIVED_LEAF,
            "items = [Leaf 13]",
            "items | map (item => (item.default).n)",
        ],
        &ints(&[5]),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_inside_an_array_field() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type Outer: Default { leaves: [Leaf; 1] }",
            "item = Outer [Leaf 13]",
            "[l] = (item.default).leaves",
            "l.n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_reads_an_earlier_field() {
    assert_value(
        &[
            "type Leaf: Default { n: Integer = 5, next: Integer = (n + 2) }",
            "item = Leaf 13 99",
            "(item.default).next",
        ],
        &int(7),
    );
}

#[test]
fn a_derived_default_combines_declared_and_type_defaults() {
    assert_value(
        &[
            "type Leaf: Default { flag: Bool, n: Integer = 5 }",
            "item = Leaf { flag: True, n: 13 }",
            "(item.default).n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_can_be_stored_for_a_later_entry() {
    assert_value(
        &[
            DERIVED_LEAF,
            "item = Leaf 13",
            "copy = item.default",
            "copy.n",
        ],
        &int(5),
    );
}

#[test]
fn a_written_default_replaces_a_previously_selected_derived_definition() {
    assert_value(
        &[
            DERIVED_LEAF,
            "item = Leaf 13",
            "warm = item.default",
            "impl Leaf: Default { default = Leaf 73 }",
            "(item.default).n",
        ],
        &int(73),
    );
}

#[test]
fn a_derived_default_keeps_a_declared_tuple_field() {
    assert_value(
        &[
            "type Leaf: Default { pair: (Integer * Bool) = (5, True) }",
            "item = Leaf (13, False)",
            "(n, flag) = (item.default).pair",
            "n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_calls_a_host_from_its_declared_field() {
    assert_value(
        &[
            "use host",
            "type Leaf: Default { n: Integer = (host.good 5) }",
            "item = Leaf 13",
            "(item.default).n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_proves_its_host_call_before_any_effect() {
    use fipe::admission::RunError;
    use std::cell::Cell;

    let entries = [
        "use host",
        "type Leaf: Default { n: Integer = (host.good 5) }",
        "item = Leaf 13",
        "first = item.default",
        "(item.default).n",
    ];
    for session in [false, true] {
        for bound in [false, true] {
            let calls = Rc::new(Cell::new(0));
            let interface =
                Interface::check(&header(), &[], Limits::default()).unwrap();
            let handlers = if bound {
                let calls = Rc::clone(&calls);
                vec![Entry::new(
                    interface.provider(0).unwrap(),
                    Transport::Value,
                    move |(): &mut (), call: Invocation<'_>| {
                        calls.set(calls.get() + 1);
                        Reply::Value(Ok(call.arguments()[0].clone()))
                    },
                )]
            } else {
                Vec::new()
            };
            let profile = Rc::new(
                Profile::new(interface, handlers, ProfileLimits::default())
                    .unwrap(),
            );
            let mut machine = CheckedMachine::new(profile, Some(FUEL));
            let mut producer = CheckedSession::new(
                header(),
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap();
            let script = entries.join("\n");
            let inputs: Vec<&str> = if session {
                entries.to_vec()
            } else {
                vec![&script]
            };
            for (index, input) in inputs.iter().enumerate() {
                let code = if session {
                    let Outcome::Done(report) = producer.line(input) else {
                        panic!("no file")
                    };
                    let report = report.unwrap();
                    assert!(
                        report.diagnostics().is_empty(),
                        "{:?}",
                        report.diagnostics()
                    );
                    report.into_executable().unwrap()
                } else {
                    Executable::check_script(
                        input,
                        "default",
                        Vec::new(),
                        &header(),
                        check::Options::default(),
                        Limits::default(),
                        ProducerLimits::default(),
                    )
                    .unwrap()
                    .into_executable()
                    .unwrap()
                };
                let reaches_default = !session || index >= 3;
                if !bound && reaches_default {
                    assert!(matches!(
                        machine.run(&code, RunLimits::default()),
                        Err(RunError::MissingMember { .. })
                    ));
                    assert_eq!(calls.get(), 0);
                    assert!(machine
                        .dispatch(&mut (), RunLimits::default())
                        .is_err());
                    break;
                }
                let end = checked(&mut machine, &code);
                assert!(matches!(end, End::Value(_)), "{end:?}");
            }
            assert_eq!(calls.get(), if bound { 2 } else { 0 });
        }
    }
}

#[test]
fn a_written_default_replaces_the_inner_member_of_an_earlier_derived_default() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type Outer: Default { leaf: Leaf, flag: Bool = True }",
            "item = Outer (Leaf 13)",
            "warm = item.default",
            "impl Leaf: Default { default = Leaf 73 }",
            "(item.default).leaf.n",
        ],
        &int(73),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_in_a_member_chain() {
    assert_value(&[DERIVED_LEAF, "Leaf.default.n"], &int(5));
}

#[test]
fn a_derived_default_keeps_an_unclaimed_records_declared_fields() {
    assert_value(
        &[
            "type Leaf { n: Integer = 5 }",
            "type Outer: Default { leaf: Leaf }",
            "item = Outer (Leaf 13)",
            "(item.default).leaf.n",
        ],
        &int(5),
    );
}

#[test]
fn session_default_chains_keep_earlier_receivers() {
    for written in [false, true] {
        let mut entries = vec![DERIVED_LEAF];
        if written {
            entries.push("impl Leaf: Default { default = Leaf 73 }");
        }
        entries.push("item = Leaf 13");
        for last in ["item.default.n", "(item.default).n"] {
            let mut program = entries.clone();
            program.push(last);
            let expected = int(if written { 73 } else { 5 });
            assert_value(&program, &expected);
            assert_value(&[&program.join("\n")], &expected);
        }
    }
}

#[test]
fn session_default_on_a_written_members_result_keeps_nested_written_rows() {
    assert_value(
        &[
            "type Leaf: Default { n: Integer = 5 }",
            "impl Leaf: Default { default = Leaf 73 }",
            "type W: Default { l: Leaf }",
            "type P { x: Integer }",
            "impl P { mk = self => W (Leaf self.x) }",
            "p = P 1",
            "p.mk.default.l.n",
        ],
        &int(73),
    );
}

#[test]
fn session_default_on_a_written_members_result_proves_nested_host_calls() {
    for bound in [true, false] {
        let body = if bound {
            "host.good 73"
        } else {
            "(host.good 1) + (host.sentinel 72)"
        };
        let written =
            format!("impl Leaf: Default {{ default = Leaf ({body}) }}");
        let entries = [
            "use host",
            "type Leaf: Default { n: Integer = 5 }",
            &written,
            "type W: Default { l: Leaf }",
            "type P { x: Integer }",
            "impl P { mk = self => W (Leaf self.x) }",
            "p = P 1",
            "p.mk.default.l.n",
        ];
        if bound {
            for (end, calls) in ends_counted(&entries, None) {
                assert_eq!((end, calls), (End::Value(int(73)), 1));
            }
        } else {
            for (end, calls) in unbound_ends(&entries) {
                assert!(
                    matches!(&end, End::Refused(text) if text.starts_with("MissingMember")),
                    "{end:?}"
                );
                assert_eq!(calls, 0);
            }
        }
    }
}

#[test]
fn session_field_head_keeps_written_default_receiver() {
    assert_value(
        &[
            DERIVED_LEAF,
            "impl Leaf: Default { default = Leaf 73 }",
            "type H: Default { leaf: Leaf }",
            "h = H (Leaf 1)",
            "h.leaf.default.n",
        ],
        &int(73),
    );
}

#[test]
fn session_field_head_keeps_written_default_receiver_two_fields_deep() {
    assert_value(
        &[
            DERIVED_LEAF,
            "impl Leaf: Default { default = Leaf 73 }",
            "type H: Default { leaf: Leaf }",
            "type Outer: Default { h: H }",
            "o = Outer (H (Leaf 1))",
            "o.h.leaf.default.n",
        ],
        &int(73),
    );
}

#[test]
fn session_field_head_keeps_generated_default_receiver() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type H: Default { leaf: Leaf }",
            "h = H (Leaf 1)",
            "h.leaf.default.n",
        ],
        &int(5),
    );
}

#[test]
fn session_field_head_keeps_written_show_receiver() {
    assert_value(
        &[
            "type Leaf: Show { n: Integer }",
            "impl Leaf: Show { show = self => \"written\" }",
            "type H { leaf: Leaf }",
            "h = H (Leaf 1)",
            "h.leaf.show.len",
        ],
        &int(7),
    );
}

#[test]
fn session_field_head_keeps_nested_written_show_parts() {
    assert_value(
        &[
            "type Part: Show { n: Integer }",
            "impl Part: Show { show = self => \"written\" }",
            "type Leaf: Show { part: Part }",
            "type H { leaf: Leaf }",
            "h = H (Leaf (Part 1))",
            "h.leaf.show.len",
        ],
        &int(12),
    );
}

#[test]
fn session_default_chains_keep_captures_parameters_and_elements() {
    let routes = [
        ("item = Leaf 13", "get = u => item.default.n", "get ()"),
        (
            "get: Leaf -> Integer = item => item.default.n",
            "item = Leaf 13",
            "get item",
        ),
        ("items = [Leaf 13]", "[item] = items", "item.default.n"),
    ];
    for (first, second, last) in routes {
        assert_value(&[DERIVED_LEAF, first, second, last], &int(5));
    }
    assert_value(
        &[
            DERIVED_LEAF,
            "type Inner: Default { leaf: Leaf }",
            "type Outer: Default { inner: Inner }",
            "item = Outer (Inner (Leaf 13))",
            "item.default.inner.leaf.n",
        ],
        &int(5),
    );
}

#[test]
fn session_default_generated_body_beats_an_earlier_type_only_row() {
    for use_site in ["(item.default).n", "item.default.n"] {
        let entries = [
            DERIVED_LEAF,
            "t = True",
            "item = Leaf 13\nb = t.default",
            use_site,
        ];
        assert_value(&entries, &int(5));
        assert_value(&[&entries.join("\n")], &int(5));
        for block in [3, 4] {
            let mut program = entries.to_vec();
            program.insert(block, "impl Leaf: Default { default = Leaf 73 }");
            program.push(use_site);
            assert_value(&program, &int(73));
        }
    }
}

#[test]
fn session_default_inside_a_field_expression_keeps_its_body() {
    for inner in ["(Leaf.default).n", "Leaf.default.n", "((Leaf 0).default).n"]
    {
        for last in ["(item.default).n", "item.default.n"] {
            let outer =
                format!("type Outer: Default {{ n: Integer = {inner} }}");
            let entries = [DERIVED_LEAF, &outer, "item = Outer 1", last];
            assert_value(&entries, &int(5));
            assert_value(&[&entries.join("\n")], &int(5));
            assert_value(
                &[
                    DERIVED_LEAF,
                    "impl Leaf: Default { default = Leaf 73 }",
                    &outer,
                    "item = Outer 1",
                    last,
                ],
                &int(73),
            );
        }
    }
}

#[test]
fn session_default_static_chain_inside_a_nested_field_keeps_its_rows() {
    for value in ["Leaf.default.n", "(Leaf.default).n"] {
        let inner = format!("type Inner: Default {{ n: Integer = {value} }}");
        for written in [false, true] {
            let mut program = vec![
                DERIVED_LEAF,
                &inner,
                "type Outer: Default { inner: Inner }",
                "Outer.default.inner.n",
            ];
            if written {
                program.insert(1, "impl Leaf: Default { default = Leaf 73 }");
            }
            assert_value(&program, &int(if written { 73 } else { 5 }));
        }
    }
}

#[test]
fn session_default_chains_survive_rejected_and_withdrawn_entries() {
    for interruption in [
        Interruption::Rejected("unknown_session_default_name"),
        Interruption::Withdrawn("fault \"rollback\""),
    ] {
        for entries in session_default_effect_programs("good") {
            let entries: Vec<_> = entries.iter().map(String::as_str).collect();
            for end in ends_interrupted(
                &entries,
                Some((entries.len() - 1, interruption)),
            ) {
                assert_eq!(end, End::Value(int(5)), "{entries:?}");
            }
        }
    }
}

#[test]
fn session_default_of_a_redeclared_type_uses_the_new_receiver() {
    let results = ends(&[
        DERIVED_LEAF,
        "item = Leaf 13",
        "warm = (item.default).n",
        "type Leaf: Default { n: Integer = 6 }",
        "item2 = Leaf 13",
        "item2.default.n",
    ]);
    for (path, end) in results.into_iter().enumerate() {
        if path < 2 {
            assert!(
                matches!(&end, End::Diagnostics(text) if text.contains("Duplicate")),
                "{end:?}"
            );
        } else {
            assert_eq!(end, End::Value(int(6)));
        }
    }
}

#[test]
fn session_default_receiver_collection_also_keeps_derived_show_parts() {
    for last in ["item.show.len", "(item.show).len"] {
        assert_value(
            &[
                "type Leaf: Show { n: Integer }",
                "impl Leaf: Show { show = self => \"written\" }",
                "type Outer: Show { leaf: Leaf }",
                "item = Outer (Leaf 13)",
                last,
            ],
            &int(13),
        );
    }
}

/// The four session gaps, with the effect in the innermost field default.
fn session_default_effect_programs(member: &str) -> Vec<Vec<String>> {
    let leaf =
        format!("type Leaf: Default {{ n: Integer = (host.{member} 5) }}");
    [
        vec![
            leaf.clone(),
            "item = Leaf 13".into(),
            "item.default.n".into(),
        ],
        vec![
            leaf.clone(),
            "t = True".into(),
            "item = Leaf 13\nb = t.default".into(),
            "(item.default).n".into(),
        ],
        vec![
            leaf.clone(),
            "type Outer: Default { n: Integer = (Leaf.default).n }".into(),
            "item = Outer 1".into(),
            "(item.default).n".into(),
        ],
        vec![
            leaf,
            "type Inner: Default { n: Integer = Leaf.default.n }".into(),
            "type Outer: Default { inner: Inner }".into(),
            "Outer.default.inner.n".into(),
        ],
    ]
    .into_iter()
    .map(|mut entries| {
        entries.insert(0, "use host".into());
        entries
    })
    .collect()
}

#[test]
fn session_default_repairs_execute_bound_host_calls_on_every_path() {
    for entries in session_default_effect_programs("good") {
        let entries: Vec<_> = entries.iter().map(String::as_str).collect();
        for (end, calls) in ends_counted(&entries, None) {
            assert_eq!((end, calls), (End::Value(int(5)), 1), "{entries:?}");
        }
    }
}

#[test]
fn session_default_repairs_refuse_unbound_calls_before_any_effect() {
    for entries in session_default_effect_programs("sentinel") {
        let entries: Vec<_> = entries
            .iter()
            .map(|entry| {
                entry.replace(
                    "(host.sentinel 5)",
                    "((host.good 1) + (host.sentinel 4))",
                )
            })
            .collect();
        let entries: Vec<_> = entries.iter().map(String::as_str).collect();
        for (end, calls) in unbound_ends(&entries) {
            assert!(
                matches!(&end, End::Refused(text) if text.starts_with("MissingMember")),
                "{entries:?}: {end:?}"
            );
            assert_eq!(calls, 0, "{entries:?}");
        }
    }
}

// Oracles from the isolated parent before chain receiver collection.
type PreparationCharge = (usize, usize, usize, u64);
type FieldChargeCase = (
    &'static [&'static str],
    &'static [PreparationCharge],
    PreparationCharge,
);
const FIELD_ACCESS_CHARGES: &[FieldChargeCase] = &[
    (
        &[
            "type P { x: Integer, y: Integer }",
            "p = P 3 4",
            "p.x + p.y",
        ],
        &[
            (140_259, 140_395, 294, 2_603_362),
            (12_884, 13_072, 17, 164_496),
            (248, 422, 0, 16_503),
        ],
        (153_160, 153_380, 311, 2_752_716),
    ),
    (
        &[
            "type I { n: Integer }",
            "type O { i: I }",
            "o = O (I 7)",
            "o.i.n",
        ],
        &[
            (140_257, 140_392, 294, 2_603_294),
            (43, 176, 0, 15_500),
            (11_228, 11_408, 14, 133_082),
            (220, 367, 0, 16_372),
        ],
        (151_464, 151_655, 308, 2_721_132),
    ),
    (
        &[
            "type P: Eq { x: Integer }",
            "impl P: Eq { eq = self other => True }",
            "type H: Eq { p: P }",
            "a = H (P 8)",
            "b = H (P 9)",
            "a.p == b.p",
        ],
        &[
            (140_262, 140_395, 294, 2_603_341),
            (4760, 4896, 5, 58_483),
            (116, 250, 0, 15_916),
            (11_286, 11_473, 14, 133_402),
            (334, 528, 0, 17_026),
            (385, 594, 0, 17_146),
        ],
        (157_958, 158_250, 316, 2_796_210),
    ),
    (
        &["type P: Show { x: Integer }", "p = P 8", "p.show.len"],
        &[
            (140_262, 140_395, 294, 2_603_353),
            (11_197, 11_367, 14, 132_924),
            (9714, 9941, 10, 102_355),
        ],
        (162_660, 162_939, 321, 2_838_594),
    ),
    (
        &[
            "use host",
            "type Leaf: Default { n: Integer = (host.sentinel 5) }",
            "type H: Default { leaf: Leaf, k: Integer = 2 }",
            "h = H (Leaf 1) 3",
            "t = True",
            "(h.leaf.n, t.default)",
        ],
        &[
            (140_212, 140_351, 293, 2_603_051),
            (9516, 9652, 12, 101_598),
            (151, 286, 0, 16_387),
            (3575, 3770, 6, 79_595),
            (4918, 5069, 5, 59_242),
            (320, 491, 0, 16_990),
        ],
        (157_926, 158_185, 316, 2_796_287),
    ),
    (
        &[
            "type P { x: Integer, y: Integer }",
            "p = P 3 4",
            "(p.x, p.y)",
        ],
        &[
            (140_259, 140_395, 294, 2_603_362),
            (12_884, 13_072, 17, 164_496),
            (227, 396, 0, 16_438),
        ],
        (153_139, 153_354, 311, 2_752_651),
    ),
    (
        &[
            "type Leaf { n: Integer }",
            "type Inner { leaf: Leaf }",
            "type Outer { inner: Inner }",
            "o = Outer (Inner (Leaf 7))",
            "o.inner.leaf.n",
        ],
        &[
            (140_257, 140_392, 294, 2_603_315),
            (43, 176, 0, 15_570),
            (53, 184, 0, 15_666),
            (11_259, 11_449, 14, 133_356),
            (254, 407, 0, 16_634),
        ],
        (151_500, 151_707, 308, 2_721_630),
    ),
    (
        &[
            "type P { x: Integer }",
            "p = P 7",
            "get = u => p.x",
            "get ()",
        ],
        &[
            (140_257, 140_392, 294, 2_603_294),
            (11_197, 11_367, 14, 132_917),
            (228, 404, 0, 16_432),
            (273, 465, 0, 16_541),
        ],
        (151_513, 151_746, 308, 2_721_277),
    ),
    (
        &[
            "type P { x: Integer }",
            "items = [P 7]",
            "[p] = items",
            "p.x",
        ],
        &[
            (140_257, 140_392, 294, 2_603_294),
            (11_212, 11_398, 14, 133_030),
            (226, 397, 0, 16_430),
            (218, 368, 0, 16_365),
        ],
        (151_482, 151_702, 308, 2_721_211),
    ),
    (
        &[
            "type P { default: Integer, x: Integer }",
            "p = P 13 7",
            "p.default + p.x",
        ],
        &[
            (140_259, 140_395, 294, 2_603_398),
            (12_884, 13_072, 17, 164_513),
            (248, 422, 0, 16_546),
        ],
        (153_160, 153_380, 311, 2_752_787),
    ),
];

const UNAFFECTED_DEFAULT_CHARGES: &[FieldChargeCase] = &[
    (
        &["a = 3", "b = a * 4 + 1", "b - 2"],
        &[
            (151_391, 151_547, 308, 2_720_591),
            (284, 507, 0, 16_776),
            (302, 500, 0, 16_750),
        ],
        (156_558, 156_838, 317, 2_815_816),
    ),
    (
        &["k = 3", "f = x => x + k", "f 4"],
        &[
            (151_391, 151_547, 308, 2_720_591),
            (305, 618, 0, 16_840),
            (369, 740, 0, 17_836),
        ],
        (153_255, 153_647, 311, 2_753_627),
    ),
    (
        &["t = True", "t.default"],
        &[(144_925, 145_064, 298, 2_645_894), (102, 234, 0, 15_709)],
        (144_952, 145_099, 298, 2_646_039),
    ),
];

#[test]
fn session_field_access_keeps_preparation_charges() {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "host",
            "pub good: Integer -> Integer\npub sentinel: Integer -> Integer",
        )
        .unwrap();
    for &(entries, expected_session, expected_script) in FIELD_ACCESS_CHARGES
        .iter()
        .chain(UNAFFECTED_DEFAULT_CHARGES)
    {
        let mut session = CheckedSession::new(
            declarations.clone(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let charges = |code: &Executable| {
            let c = code.preparation_charges();
            (c.nodes, c.edges, c.members, c.work)
        };
        for (entry, expected) in entries.iter().zip(expected_session) {
            let Outcome::Done(report) = session.line(entry) else {
                panic!("no file modules")
            };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            assert_eq!(
                charges(&report.into_executable().unwrap()),
                *expected,
                "{entry}"
            );
        }
        let report = Executable::check_script(
            &entries.join("\n"),
            "audit",
            Vec::new(),
            &declarations,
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
        assert_eq!(
            charges(&report.into_executable().unwrap()),
            expected_script,
            "{entries:?}"
        );
    }
}

#[test]
fn session_field_access_does_not_add_unrequested_default_receivers() {
    let mut session = Session::new(header());
    let entries = [
        "type Leaf: Default { n: Integer = 5 }",
        "type H: Default { leaf: Leaf, k: Integer = 2 }",
        "h = H (Leaf 1) 3",
        "t = True",
        "(h.leaf.n, t.default)",
    ];
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no file modules")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        if entry != entries[entries.len() - 1] {
            continue;
        }
        let tables = report.unit.as_ref().unwrap().tables();
        let member = tables
            .dispatch
            .iter()
            .find(|member| member.label == "default")
            .unwrap();
        assert_eq!(member.rows.len(), 1, "{:?}", member.rows);
        let fipe::ir::Type::Meaning { index, .. } = &member.rows[0].receiver
        else {
            panic!("Bool receiver")
        };
        assert_eq!(tables.meanings[*index].label, "Bool");
    }
}

#[test]
fn session_default_chains_keep_concrete_nested_type_arguments() {
    let results = ends(&[
        "type Inner: Default { n: Integer = 5 }",
        "type Box<T: Default>: Default { t: T, i: Inner = (Inner 9) }",
        "t = True",
        "bb = Box t (Inner 3)\nz = t.default",
        "a = Box (Inner 1) (Inner 2)",
        "w = (a.default).i.n",
        "type O: Default { b: Box<Bool> }",
        "o = O bb",
        "(o.default).b.i.n",
    ]);
    for end in results {
        assert_eq!(end, End::Value(int(9)));
    }
}

// The annotations keep the capture and collection script twins within the
// current gate's admitted shapes; unannotated twins have a separate limitation.
fn written_member_routes(
    claim: &str,
    ty: &str,
    expression: &str,
    member: &str,
) {
    let declaration = format!("type P: {claim} {{ n: Integer }}");
    let callable = format!("g: () -> {ty} = u => {expression}");
    let implementation = format!("impl P: {claim} {{ {member} }}");
    let generated = format!("type Box {{ n: {ty} = ({expression}) }}");
    let captured =
        format!("keep: (() -> {ty}) -> (() -> {ty}) = f => (u => f ())");
    let returned = format!("mkf = u => (v => {expression})");
    let initial = match ty {
        "String" => "\"\"",
        "Bool" => "True",
        _ => "Less",
    };
    let fold = format!("fs.fold {initial} (s f => f ())");
    let routes = [
        vec![
            declaration.as_str(),
            &callable,
            "h = g",
            &implementation,
            "h ()",
        ],
        vec![
            &declaration,
            &callable,
            &captured,
            "k = keep g",
            &implementation,
            "k ()",
        ],
        vec![
            &declaration,
            &returned,
            "h = mkf ()",
            &implementation,
            "h ()",
        ],
        vec![
            &declaration,
            &callable,
            "fs = [g, g]",
            &implementation,
            &fold,
        ],
        vec![
            &declaration,
            &generated,
            "g = u => (Box).n",
            "h = g",
            &implementation,
            "h ()",
        ],
    ];
    for (route, entries) in routes.iter().enumerate() {
        let [script, checked_script, session, checked_session] = ends(entries);
        let expected = match ty {
            "String" => End::Value(Value::text("written")),
            // Prelude meaning indices differ between scripts and sessions.
            "Bool" | "Ordering" => {
                let constructor = usize::from(ty == "Ordering");
                for end in [&script, &checked_script, &session] {
                    assert!(
                        matches!(end, End::Value(Value::Record(value))
                        if value.constructor == constructor && value.fields.is_empty()),
                        "{claim} route {route}: {end:?}"
                    );
                }
                checked_script.clone()
            }
            _ => unreachable!(),
        };
        if ty == "String" {
            for end in [&script, &checked_script, &session] {
                assert_eq!(end, &expected, "{claim} route {route}");
            }
        }
        if ty == "String" {
            assert_eq!(checked_session, expected, "{claim} route {route}");
        } else {
            assert!(
                matches!(&checked_session, End::Value(Value::Record(value))
                if value.constructor == usize::from(ty == "Ordering") && value.fields.is_empty()),
                "{claim} route {route}: {checked_session:?}"
            );
        }
    }
}

#[test]
fn stored_show_routes_receive_later_written_bodies() {
    written_member_routes(
        "Show",
        "String",
        "(P 1).show",
        "show = self => \"written\"",
    );
}

#[test]
fn stored_eq_routes_receive_later_written_bodies() {
    written_member_routes(
        "Eq",
        "Bool",
        "(P 1) == (P 2)",
        "eq = other self => True",
    );
}

#[test]
fn stored_cmp_routes_receive_later_written_bodies() {
    written_member_routes(
        "Ord",
        "Ordering",
        "(P 1).cmp (P 2)",
        "cmp = other self => Equal",
    );
}

#[test]
fn stored_callable_uses_previous_member_after_withdrawal() {
    let entries = [
        "type P: Show { n: Integer }",
        "g: () -> String = u => (P 1).show",
        "h = g",
        "h ()",
    ];
    for end in ends_interrupted(&entries, Some((3, Interruption::Withdrawn(
        "impl P: Show { show = self => \"withdrawn\" }\nfault \"rollback\""
    )))) {
        assert_eq!(end, End::Value(Value::text("P 1")));
    }
}

#[test]
fn delivered_host_body_is_proved_at_stored_use() {
    let entries = [
        "use host",
        "type P: Show { n: Integer }",
        "g: () -> String = u => (P 1).show",
        "h = g",
        "impl P: Show { show = self => show (host.good 73) }",
        "h ()",
    ];
    for (end, calls) in ends_counted(&entries, None) {
        assert_eq!(end, End::Value(Value::text("73")));
        assert_eq!(calls, 1);
    }
    let mut entries = entries;
    entries[4] = "impl P: Show { show = self => show (host.sentinel 73) }";
    // Every preceding line, including impl, runs without requiring the handler.
    for (end, calls) in unbound_ends(&entries[..5]) {
        assert!(matches!(end, End::Value(_)), "{end:?}");
        assert_eq!(calls, 0);
    }
    for (end, calls) in unbound_ends(&entries) {
        assert!(
            matches!(&end, End::Refused(text) if text.starts_with("MissingMember")),
            "{end:?}"
        );
        assert_eq!(calls, 0);
    }
}

#[test]
fn stored_callable_uses_rewritten_member_after_withdrawal() {
    let entries = [
        "type P: Show { n: Integer }",
        "g: () -> String = u => (P 1).show",
        "h = g",
        "impl P: Show { show = self => \"latest\" }",
        "h ()",
    ];
    for end in ends_interrupted(&entries, Some((3, Interruption::Withdrawn(
        "impl P: Show { show = self => \"withdrawn\" }\nfault \"rollback\""
    )))) {
        assert_eq!(end, End::Value(Value::text("latest")));
    }
}

#[test]
fn delivered_member_keeps_second_claim_block_refused() {
    assert_diagnostic(
        &[
            "type P: Show { n: Integer }",
            "impl P: Show { show = self => \"first\" }",
            "impl P: Show { show = self => \"second\" }",
        ],
        &["ClaimBlock", "has a second block"],
    );
}

#[test]
fn written_delivery_is_paid_by_the_writer_and_not_the_stored_use() {
    // Oracles from the recorded base, with this target's one-member header.
    for (count, base_writer, base_use) in [
        (10, (2_364, 3_024, 0, 25_847), (2_534, 3_264, 0, 26_392)),
        (80, (16_294, 20_034, 0, 87_801), (16_464, 20_274, 0, 88_348)),
    ] {
        let mut session = CheckedSession::new(
            header(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut entries = vec![
            "type P: Show { n: Integer }".to_owned(),
            "g: () -> String = u => (P 1).show".to_owned(),
            "h = g".to_owned(),
            "impl P: Show { show = self => \"written\" }".to_owned(),
        ];
        for i in 0..count {
            entries.extend([
                format!("type Q{i}: Show {{ n: Integer }}"),
                format!("impl Q{i}: Show {{ show = self => \"q\" }}"),
                format!("x{i} = Q{i} {i}"),
            ]);
        }
        entries.push("h ()".to_owned());
        for (index, entry) in entries.iter().enumerate() {
            let Outcome::Done(report) = session.line(entry) else {
                panic!("no files")
            };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            let charges = report.executable().unwrap().preparation_charges();
            let actual =
                (charges.nodes, charges.edges, charges.members, charges.work);
            if index == 3 {
                assert_eq!(actual, (2_047, 2_310, 3, 45_588));
            } else if index == 3 * count + 2 {
                // The member follows 2*count+1 definitions. Source-owner
                // discovery contributes two work per preceding definition.
                let delta = 76 + 2 * u64::try_from(2 * count + 1).unwrap();
                assert_eq!(
                    actual,
                    (
                        base_writer.0 + 24,
                        base_writer.1 + 49,
                        base_writer.2,
                        base_writer.3 + delta
                    )
                );
            } else if index == entries.len() - 1 {
                assert_eq!(actual, base_use);
            }
        }
    }
}

#[test]
fn other_written_members_deliver_through_stored_aliases() {
    for (declaration, stored, implementation, use_alias, expected) in [
        ("type P: Read { n: Integer }", "g: Read a => String -> Result<a, ParseError> = s => read s", "impl P: Read { read = s => Ok (P 7) }", "result: Result<P, ParseError> = h \"p\"\nresult | { Ok p => p.n, Err e => 0 }", 7),
        ("type P: Add { n: Integer }", "g: Add a => a -> a -> a = x y => x + y", "impl P: Add { add = self other => P (self.n + other.n) }", "(h (P 1) (P 2)).n", 3),
        ("type P: Add & Zero { n: Integer }\nimpl P: Add { add = self other => P (self.n + other.n) }", "g: Add a, Zero a => Vec<a> -> a = xs => sum xs", "impl P: Zero { zero = P 7 }", "xs: Vec<P> = []\n(h xs).n", 7),
        ("type Get where self.get: Integer\ntype P: Get { n: Integer }", "g: Get a => a -> Integer = x => x.get", "impl P: Get { get = self => self.n }", "h (P 1)", 1),
    ] {
        assert_value(&[declaration, stored, "h = g", implementation, use_alias], &Value::Int(expected));
    }
}

#[test]
fn stored_len_receives_body_on_every_path() {
    assert_value(
        &[
            "type P: Len { n: Integer }",
            "g: Len a => a -> Natural = x => len x",
            "h = g",
            "impl P: Len { len = self => 7 }",
            "h (P 1)",
        ],
        &Value::Int(7),
    );
}

#[test]
fn repeated_stored_claim_calls_keep_the_global_preservation_refusal() {
    for (tail, expected) in [
        ("(hs (), hs ())", "ss"),
        ("(hs (), he ())", "se"),
        ("(hs (), hc ())", "sc"),
        ("(he (), hc ())", "ec"),
        ("(hs (), he (), hc ())", "sec"),
        ("(gs (), hs ())", "ss"),
    ] {
        for impl_first in [false, true] {
            let declaration = "type P: Show & Ord { n: Integer }";
            let implementation = "impl P: Show { show = self => \"written\" }\nimpl P: Eq { eq = other self => True }\nimpl P: Ord { cmp = other self => Equal }";
            let mut entries = vec![declaration];
            if impl_first {
                entries.push(implementation);
            }
            entries.extend([
                "gs: () -> String = u => (P 1).show",
                "ge: () -> Bool = u => (P 1) == (P 2)",
                "gc: () -> Ordering = u => (P 1).cmp (P 2)",
                "hs = gs",
                "he = ge",
                "hc = gc",
            ]);
            if !impl_first {
                entries.push(implementation);
            }
            entries.push(tail);
            for (path, (end, calls)) in
                ends_counted(&entries, None).into_iter().enumerate()
            {
                assert_eq!(calls, 0);
                if path == 3 && !impl_first {
                    // A completed derived walk still cannot preserve the alias
                    // global through the preceding call on this ordinary run.
                    assert!(
                        matches!(&end, End::Refused(text) if text.starts_with("Incomplete")),
                        "{tail}: {end:?}"
                    );
                    continue;
                }
                let End::Value(Value::Tuple(fields)) = end else {
                    panic!("{tail}: {end:?}")
                };
                assert_eq!(fields.len(), expected.len());
                for (field, kind) in fields.iter().zip(expected.chars()) {
                    if kind == 's' {
                        assert_eq!(field, &Value::text("written"));
                    } else {
                        assert!(
                            matches!(field, Value::Record(record) if record.constructor == usize::from(kind == 'c') && record.fields.is_empty()),
                            "{field:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn generic_written_show_keeps_the_walk_instance_refusal() {
    for tail in ["g1 ()", "h1 ()", "(h1 (), h2 ())"] {
        let [script, checked_script, session, checked_session] = ends(&[
            "type B<T: Show>: Show { v: T }",
            "g1: () -> String = u => (B 1).show",
            "g2: () -> String = u => (B \"s\").show",
            "h1 = g1",
            "h2 = g2",
            "impl B<a>: Show { show = self => \"b\" }",
            tail,
        ]);
        let expected = if tail.starts_with('(') {
            End::Value(Value::Tuple(Rc::new(vec![Value::text("b"); 2])))
        } else {
            End::Value(Value::text("b"))
        };
        for end in [script, checked_script, session] {
            assert_eq!(end, expected, "{tail}");
        }
        // Structural written walks do not select rows at generic instances.
        assert!(
            matches!(&checked_session, End::Refused(text) if text.starts_with("Incomplete")),
            "{tail}: {checked_session:?}"
        );
    }
}

#[test]
fn unbounded_generic_show_is_not_selected() {
    let [script, checked_script, session, checked_session] = ends(&[
        "type B<T>: Show { v: T }",
        "g1: () -> String = u => (B 1).show",
        "g1 ()",
    ]);
    // Without a written block, a script rejects the claim.
    let whole = End::Diagnostics(
        r#"[Type(Error { span: Span { start: 11, end: 15 }, reason: ClaimBlock { claim: Named { name: TypeName { origin: Prelude, name: "Show" }, arguments: [] }, problem: "cannot derive this member from the type parameter bounds" } }), Type(Error { span: Span { start: 49, end: 59 }, reason: NoField { ty: Named { name: TypeName { origin: This, name: "B" }, arguments: [Var(Var(0))] }, other: Span { start: 49, end: 59 } } })]"#
            .to_owned(),
    );
    // A session keeps the claim pending and refuses only the selection.
    let pending = End::Diagnostics(
        r#"[Type(Error { span: Span { start: 24, end: 34 }, reason: NoField { ty: Named { name: TypeName { origin: Line(0), name: "B" }, arguments: [Var(Var(0))] }, other: Span { start: 50, end: 60 } } })]"#
            .to_owned(),
    );
    assert_eq!(script, whole);
    assert_eq!(checked_script, whole);
    assert_eq!(session, pending);
    assert_eq!(checked_session, pending);
}

fn ahead_header() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "host",
            "pub good: Integer -> Integer\npub sentinel: Integer -> Integer",
        )
        .unwrap();
    declarations
}

fn ahead_profile() -> Rc<Profile<'static, (), Reply>> {
    let interface =
        Interface::check(&ahead_header(), &[], Limits::default()).unwrap();
    let entries = (0..interface.members().len())
        .filter(|index| interface.members()[*index].member.name != "sentinel")
        .map(|index| {
            Entry::new(
                interface.provider(index).unwrap(),
                Transport::Value,
                |(): &mut (), call: Invocation<'_>| {
                    count_call(call.arguments());
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}

/// Delay a writer and up to three following lines, then run in source order.
fn written_ahead(
    entries: &[&str],
    writer: usize,
    ahead: usize,
    query: bool,
    withdrawal: bool,
) -> [(End, usize); 2] {
    CALLS.take();
    let mut source = Session::new(ahead_header());
    let mut machine = Machine::new(Some(FUEL));
    let mut pending = Vec::new();
    let mut last = None;
    for (index, text) in entries.iter().enumerate() {
        let Outcome::Done(report) = source.line(text) else {
            panic!("no files")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        pending.push(fipe::compile::compile(report.unit.as_ref().unwrap()));
        if index == writer && query {
            let Outcome::Done(report) =
                source.query("type Queried: Show { n: Integer }\nimpl Queried: Show { show = self => \"query\" }")
            else {
                panic!("no files")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        }
        if index == writer + 1 && withdrawal {
            let Outcome::Done(report) = source.line("type Removed: Show { n: Integer }\nimpl Removed: Show { show = self => \"removed\" }") else { panic!("no files") };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            source.withdraw(report.accepted.unwrap()).unwrap();
        }
        if index < writer || index >= writer + ahead {
            for program in std::mem::take(&mut pending) {
                last = Some(ordinary(&mut machine, &program));
                assert!(matches!(last, Some(End::Value(_))), "{last:?}");
            }
        }
    }
    assert!(pending.is_empty());
    let legacy = (last.unwrap(), CALLS.take());

    let mut source = CheckedSession::new(
        ahead_header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(ahead_profile(), Some(FUEL));
    let mut pending = Vec::new();
    let mut last = None;
    for (index, text) in entries.iter().enumerate() {
        let Outcome::Done(report) = source.line(text) else {
            panic!("no files")
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        pending.push(report.into_executable().unwrap());
        if index == writer && query {
            let Outcome::Done(report) =
                source.query("type Queried: Show { n: Integer }\nimpl Queried: Show { show = self => \"query\" }")
            else {
                panic!("no files")
            };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
        }
        if index == writer + 1 && withdrawal {
            let Outcome::Done(report) = source.line("type Removed: Show { n: Integer }\nimpl Removed: Show { show = self => \"removed\" }") else { panic!("no files") };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            source
                .withdraw(report.accepted().unwrap())
                .unwrap()
                .unwrap();
        }
        if index < writer || index >= writer + ahead {
            for code in std::mem::take(&mut pending) {
                last = Some(checked(&mut machine, &code));
                if !matches!(last, Some(End::Value(_))) {
                    return [legacy, (last.unwrap(), CALLS.take())];
                }
            }
        }
    }
    assert!(pending.is_empty());
    [legacy, (last.unwrap(), CALLS.take())]
}

#[test]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn written_members_survive_checking_ahead() {
    for (claim, result, expression, member, expected) in [
        (
            "Show",
            "String",
            "(P 1).show",
            "show = self => \"written\"",
            Value::text("written"),
        ),
        (
            "Eq",
            "Bool",
            "(P 1) == (P 2)",
            "eq = other self => True",
            Value::Unit,
        ),
        (
            "Ord",
            "Ordering",
            "(P 1).cmp (P 2)",
            "cmp = other self => Equal",
            Value::Unit,
        ),
        (
            "Default",
            "Integer",
            "(P.default).n",
            "default = P 73",
            Value::Int(73),
        ),
    ] {
        let declaration = format!("type P: {claim} {{ n: Integer = 5 }}\ntype Q: Show {{ n: Integer }}");
        let callable = format!("g: () -> {result} = u => {expression}");
        let implementation = format!("impl P: {claim} {{ {member} }}");
        let immediate_use = [
            declaration.as_str(),
            &callable,
            "h = g",
            &implementation,
            "h ()",
        ];
        let reference = ends_counted(&immediate_use, None);
        let delayed = written_ahead(&immediate_use, 3, 1, false, false);
        for actual in delayed {
            assert_eq!(actual.1, 0);
            assert_eq!(actual.0, reference[2].0);
        }
        let mut entries =
            vec![declaration.as_str(), &callable, "h = g", &implementation];
        // Another writer grows the catalog while the first is delayed.
        entries.extend(["impl Q: Show { show = self => \"q\" }", "0", "1"]);
        entries.push("h ()");
        let [script, checked_script, _, _] = ends_counted(&entries, None);
        for ahead in 1..=3 {
            for query in [false, true] {
                for withdrawal in [false, true] {
                    let [legacy, checked] =
                        written_ahead(&entries, 3, ahead, query, withdrawal);
                    for (end, calls) in [
                        script.clone(),
                        checked_script.clone(),
                        legacy,
                        checked,
                    ] {
                        assert_eq!(calls, 0);
                        if matches!(claim, "Eq" | "Ord") {
                            assert!(matches!(&end, End::Value(Value::Record(value)) if value.constructor == usize::from(claim == "Ord") && value.fields.is_empty()), "{claim}, ahead={ahead}, query={query}, withdrawal={withdrawal}: {end:?}");
                        } else {
                            assert_eq!(end, End::Value(expected.clone()), "{claim}, ahead={ahead}, query={query}, withdrawal={withdrawal}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn retargeted_written_body_proves_host_before_calling() {
    for member in ["good", "sentinel"] {
        let implementation = format!(
            "impl P: Show {{ show = self => show (host.{member} 73) }}"
        );
        let entries = [
            "use host",
            "type P: Show { n: Integer }",
            "g: () -> String = u => (P 1).show",
            "h = g",
            &implementation,
            "0",
            "h ()",
        ];
        let [legacy, checked] = written_ahead(&entries, 4, 1, false, false);
        assert_eq!(legacy, (End::Value(Value::text("73")), 1));
        if member == "good" {
            assert_eq!(checked, legacy);
            for end in ends_counted_with_header(&entries, None, ahead_header) {
                assert_eq!(end, legacy);
            }
        } else {
            assert_eq!(checked.1, 0);
            assert!(
                matches!(&checked.0, End::Refused(text) if text.starts_with("MissingMember")),
                "{checked:?}"
            );
        }
    }
}

const WRITTEN_LEAF: &str =
    "impl Leaf: Default { default = Leaf (host.good 73) }";

/// Older closures, retained folds and generated bodies, plus static controls.
fn written_value_programs() -> Vec<Vec<&'static str>> {
    let g = "g = u => (Leaf.default).n";
    let h = "h = u => (Leaf.default).n";
    vec![
        vec![WRITTEN_LEAF, "(Leaf.default).n + (Leaf.default).n"],
        vec![
            WRITTEN_LEAF,
            "item = Leaf 13",
            "(item.default).n + item.default.n",
        ],
        vec![
            WRITTEN_LEAF,
            "item = Leaf 13",
            "(item.default).n + (Leaf.default).n",
        ],
        vec![
            WRITTEN_LEAF,
            "item = Leaf 13",
            "(Leaf.default).n + (item.default).n",
        ],
        vec![g, WRITTEN_LEAF, "(g ()) + (g ())"],
        vec![WRITTEN_LEAF, g, "(g ()) + (g ())"],
        vec![
            "g: () -> Integer = u => (Leaf.default).n",
            "fs = [g, g]",
            WRITTEN_LEAF,
            "fs.fold 0 (n f => n + (f ()))",
        ],
        vec![g, WRITTEN_LEAF, "a = g ()", "g ()"],
        vec![WRITTEN_LEAF, g, "a = g ()", "g ()"],
        vec![
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Leaf.default).n) }",
            WRITTEN_LEAF,
            "(B.default).m + (B.default).m",
        ],
        vec![
            "type A: Default { n: Integer = (Leaf.default).n }",
            "g = u => (A.default).n",
            WRITTEN_LEAF,
            "(g ()) + (g ())",
        ],
        vec![
            "type A: Default { n: Integer = (Leaf.default).n }",
            "item = A 13",
            "warm = (item.default).n",
            WRITTEN_LEAF,
            "(item.default).n + (item.default).n",
        ],
        vec![
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Leaf.default).n) }",
            "g = u => (B.default).m",
            WRITTEN_LEAF,
            "(g ()) + (g ())",
        ],
        vec![
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Leaf.default).n) }",
            "g = u => (B.default).m",
            WRITTEN_LEAF,
            "a = g ()",
            "g ()",
        ],
        vec![g, h, WRITTEN_LEAF, "(h ()) + (g ())"],
        vec![g, h, WRITTEN_LEAF, "(g ()) + (h ())"],
        vec![
            g,
            h,
            "choose = b => if b == 1 { g () } else { h () }",
            WRITTEN_LEAF,
            "(choose 1) + (choose 0)",
        ],
        vec![
            g,
            h,
            "choose = b => if b == 1 { g () } else { h () }",
            WRITTEN_LEAF,
            "(choose 0) + (choose 1)",
        ],
    ]
    .into_iter()
    .map(|tail| {
        let mut entries = vec!["use host", DERIVED_LEAF];
        entries.extend(tail);
        entries
    })
    .collect()
}

#[test]
fn written_value_members_store_once_on_every_call_route() {
    for entries in written_value_programs() {
        let expected = if entries.last() == Some(&"g ()") {
            73
        } else {
            146
        };
        CALL_TRACE.with_borrow_mut(|trace| *trace = Some(Vec::new()));
        for (end, calls) in ends_counted(&entries, None) {
            assert_eq!(
                (end, calls),
                (End::Value(int(expected)), 1),
                "{entries:?}"
            );
        }
        assert_eq!(
            CALL_TRACE.take().unwrap(),
            vec![vec![int(73)]; 4],
            "{entries:?}"
        );
    }
}

#[test]
fn written_value_untyped_fold_keeps_the_script_gate_limitation() {
    let entries = [
        "use host",
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "fs = [g, g]",
        WRITTEN_LEAF,
        "fs.fold 0 (n f => n + (f ()))",
    ];
    for (path, (end, calls)) in
        ends_counted(&entries, None).into_iter().enumerate()
    {
        if path == 1 {
            assert!(
                matches!(end, End::Refused(text) if text.contains("ValueProof"))
            );
            assert_eq!(calls, 0);
        } else {
            assert_eq!((end, calls), (End::Value(int(146)), 1));
        }
    }
}

#[test]
fn every_possible_first_value_member_call_is_proved() {
    let mut programs = written_value_programs();
    programs.push(vec![
        "use host",
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "fs = [g, g]",
        WRITTEN_LEAF,
        "fs.fold 0 (n f => n + (f ()))",
    ]);
    for entries in programs {
        let owned: Vec<_> = entries
            .iter()
            .map(|entry| entry.replace("host.good", "host.sentinel"))
            .collect();
        let entries: Vec<_> = owned.iter().map(String::as_str).collect();
        for (end, calls) in unbound_ends(&entries) {
            // The untyped script fold is refused before its value proof.
            assert!(
                matches!(&end, End::Refused(text) if text.starts_with("MissingMember") || text.contains("ValueProof")),
                "{entries:?}: {end:?}"
            );
            assert_eq!(calls, 0, "{entries:?}");
        }
    }
}

#[test]
fn generic_value_members_keep_each_uses_witnesses_and_effects() {
    let entries = [
        "use host",
        DERIVED_LEAF,
        "type B<T>: Default { m: Integer }",
        "impl B<a>: Default { default = B (host.good 73) }",
        "g = v => ((B v).default).m",
        "(g 0) + (g 1)",
    ];
    for (end, calls) in ends_counted(&entries, None) {
        assert_eq!((end, calls), (End::Value(int(146)), 2));
    }
}

#[test]
fn type_qualified_generic_value_without_witnesses_keeps_its_global() {
    let entries = [
        "use host",
        "type B<T>: Default { m: Integer }",
        "impl B<a>: Default { default = B (host.good 73) }",
        "x: B<Integer> = B.default",
        "y: B<Integer> = B.default",
        "x.m + y.m",
    ];
    for (end, calls) in ends_counted(&entries, None) {
        assert_eq!((end, calls), (End::Value(int(146)), 1));
    }
}

#[test]
fn withdrawing_a_first_use_keeps_the_earlier_members_value() {
    for before in [false, true] {
        let mut entries = vec!["use host", DERIVED_LEAF];
        if before {
            entries.push("g = u => (Leaf.default).n");
        }
        entries.push(WRITTEN_LEAF);
        if !before {
            entries.push("g = u => (Leaf.default).n");
        }
        let at = entries.len();
        entries.push("g ()");
        for (end, calls) in ends_counted(
            &entries,
            Some((at, Interruption::Withdrawn("x = g ()\nfault \"rollback\""))),
        ) {
            assert_eq!((end, calls), (End::Value(int(73)), 1));
        }
    }
}

#[test]
fn withdrawing_a_receiver_read_keeps_the_earlier_members_value() {
    let entries = [
        "use host",
        DERIVED_LEAF,
        WRITTEN_LEAF,
        "item = Leaf 13",
        "(Leaf.default).n",
    ];
    let abandoned = "x = host.good ((item.default).n + 1)\nfault \"rollback\"";
    CALL_TRACE.with_borrow_mut(|trace| *trace = Some(Vec::new()));
    for (path, (end, calls)) in
        ends_counted(&entries, Some((4, Interruption::Withdrawn(abandoned))))
            .into_iter()
            .enumerate()
    {
        assert_eq!(end, End::Value(int(73)));
        assert_eq!(calls, if path < 2 { 1 } else { 2 });
    }
    // The sessions finish the initializer before calling the host with 74.
    assert_eq!(
        CALL_TRACE.take().unwrap(),
        [73, 73, 73, 74, 73, 74].map(|n| vec![int(n)])
    );
}

#[test]
fn withdrawing_an_evaluated_member_clears_its_reused_global_slot() {
    let entries = [
        "use host",
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        "impl Leaf: Default { default = Leaf (host.good 81) }",
        "g ()",
    ];
    let abandoned = "impl Leaf: Default { default = Leaf (host.good 73) }\nx = g ()\nfault \"rollback\"";
    for (path, (end, calls)) in
        ends_counted(&entries, Some((3, Interruption::Withdrawn(abandoned))))
            .into_iter()
            .enumerate()
    {
        assert_eq!(end, End::Value(int(81)));
        assert_eq!(calls, if path < 2 { 1 } else { 2 });
    }
    let entries = &entries[..3];
    let mut entries = entries.to_vec();
    entries.push("g ()");
    for (path, (end, calls)) in
        ends_counted(&entries, Some((3, Interruption::Withdrawn(abandoned))))
            .into_iter()
            .enumerate()
    {
        assert_eq!(end, End::Value(int(5)));
        assert_eq!(calls, usize::from(path >= 2));
    }
}

#[test]
fn stored_written_member_results_keep_their_original_line_history() {
    for closure in [false, true] {
        let mut entries = vec![
            "use host",
            DERIVED_LEAF,
            "type B: Default { m: Integer }",
            "impl B: Default { default = B ((Leaf.default).n) }",
        ];
        if closure {
            entries.push("g = u => (B.default).m");
        }
        entries.push(if closure {
            "x = g ()"
        } else {
            "x = (B.default).m"
        });
        entries.push(WRITTEN_LEAF);
        entries.push(if closure { "g ()" } else { "(B.default).m" });
        for (path, (end, calls)) in
            ends_counted(&entries, None).into_iter().enumerate()
        {
            assert_eq!(
                (end, calls),
                (
                    End::Value(int(if path < 2 { 73 } else { 5 })),
                    usize::from(path < 2)
                )
            );
        }
    }
}

/// Retry the same script and two session lines on each machine. Queries between
/// session uses exercise producer work without resetting the runtime globals.
fn repeated_written_member_ends(body: &str, fuel: u64) -> Vec<(End, usize)> {
    let implementation = format!("impl Leaf: Default {{ default = {body} }}");
    let entries = [
        "use host",
        DERIVED_LEAF,
        "g = u => (Leaf.default).n",
        &implementation,
    ];
    let text = [entries.join("\n"), "g ()".into()].join("\n");
    let ast = fipe::parse::parse(fipe::lex::lex(&text)).unwrap();
    let unit =
        check::check(&ast, &header(), &[], check::Options::default()).unwrap();
    let program = fipe::compile::compile(&unit);
    let mut machine = Machine::new(Some(fuel));
    let mut ends = Vec::new();
    CALLS.take();
    for _ in 0..2 {
        ends.push((ordinary(&mut machine, &program), CALLS.take()));
    }
    let code = Executable::check_script(
        &text,
        "program",
        Vec::new(),
        &header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap();
    let mut machine = CheckedMachine::new(profile_for(&header()), Some(fuel));
    for _ in 0..2 {
        ends.push((checked(&mut machine, &code), CALLS.take()));
    }
    let mut session = Session::new(header());
    let mut machine = Machine::new(Some(fuel));
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no imports")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(
            ordinary(
                &mut machine,
                &fipe::compile::compile(report.unit.as_ref().unwrap())
            ),
            End::Value(Value::Unit)
        );
    }
    for _ in 0..2 {
        let Outcome::Done(report) = session.line("g ()") else {
            panic!("no imports")
        };
        assert!(report.diagnostics.is_empty());
        ends.push((
            ordinary(
                &mut machine,
                &fipe::compile::compile(report.unit.as_ref().unwrap()),
            ),
            CALLS.take(),
        ));
    }
    let mut session = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(profile_for(&header()), Some(fuel));
    for entry in entries {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no imports")
        };
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty());
        assert_eq!(
            checked(&mut machine, &report.into_executable().unwrap()),
            End::Value(Value::Unit)
        );
    }
    for _ in 0..2 {
        let Outcome::Done(query) = session.query("g ()") else {
            panic!("no imports")
        };
        assert!(query.unwrap().diagnostics().is_empty());
        let Outcome::Done(report) = session.line("g ()") else {
            panic!("no imports")
        };
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty());
        ends.push((
            checked(&mut machine, &report.into_executable().unwrap()),
            CALLS.take(),
        ));
    }
    ends
}

#[test]
fn written_value_first_evaluation_survives_later_lines_and_queries() {
    for (at, (end, calls)) in
        repeated_written_member_ends("Leaf (host.good 73)", FUEL)
            .into_iter()
            .enumerate()
    {
        assert_eq!(end, End::Value(int(73)));
        assert_eq!(calls, usize::from(at % 2 == 0));
    }
}

#[test]
fn written_value_faults_leave_the_global_unset_for_retry() {
    for (end, calls) in
        repeated_written_member_ends("Leaf (73 / (host.good 0))", FUEL)
    {
        assert!(matches!(end, End::Fault(_)), "{end:?}");
        assert_eq!(calls, 1);
    }
}

#[test]
fn reentrant_written_values_never_publish_an_unfinished_result() {
    for body in ["Leaf ((Leaf.default).n)", "Leaf (g ())"] {
        for (end, calls) in repeated_written_member_ends(body, 1_000) {
            assert!(
                matches!(&end, End::Fault(text) if text.contains("Budget")),
                "{body}: {end:?}"
            );
            assert_eq!(calls, 0);
        }
    }
}

#[test]
fn unused_written_value_members_have_no_effects() {
    for (end, calls) in
        ends_counted(&["use host", DERIVED_LEAF, WRITTEN_LEAF, "9"], None)
    {
        assert_eq!((end, calls), (End::Value(int(9)), 0));
    }
}

#[test]
fn generic_derived_members_use_the_declared_bounds() {
    assert_value(
        &[
            "seed = (3).cmp 4",
            "type Leaf: Ord { n: Integer }",
            "impl Leaf: Ord { cmp = self other => Greater }",
            "type Box<T: Ord>: Ord { leaf: T }",
            "item: Box<Leaf> = Box (Leaf 13)",
            "other: Box<Leaf> = Box (Leaf 17)",
            "(item.cmp other).show",
        ],
        &Value::text("Greater"),
    );
    assert_value(
        &[
            "type Box<T: Default>: Default { leaf: T }",
            "item: Box<Bool> = Box.default",
            "item.leaf.show",
        ],
        &Value::text("False"),
    );
    assert_value(
        &[
            DERIVED_LEAF,
            "type Box<T: Default>: Default { leaf: T }",
            "item: Box<Leaf> = Box.default",
            "item.leaf.n",
        ],
        &int(5),
    );
    assert_diagnostic(
        &[
            DERIVED_LEAF,
            "type Box<T: Default>: Default { leaf: T }",
            "item = Box.default",
            "known: Box<Leaf> = item",
            "known.leaf.n",
        ],
        &["Default"],
    );
    assert_diagnostic(
        &[
            "type Box<T: Default>: Default { leaf: T }",
            "item: Box<Integer> = Box.default",
        ],
        &["Default"],
    );
    assert_value(
        &[
            DERIVED_LEAF,
            "impl Leaf: Default { default = Leaf 73 }",
            "type Box<T: Default>: Default { leaf: T }",
            "item: Box<Leaf> = Box (Leaf 13)",
            "(item.default).leaf.n",
        ],
        &int(73),
    );
    assert_value(
        &[
            "type Box<T: Eq>: Eq { leaf: [T; 1] }",
            "item = Box [13]",
            "same = item.eq",
            "(same item).show",
        ],
        &Value::text("True"),
    );
}

#[test]
fn generic_derived_selection_refuses_a_concrete_accidental_match() {
    for (class, selection) in [
        ("Eq", "fun = item.eq"),
        ("Eq", "same = a => a == a\nsame item"),
        ("Ord", "item.cmp item"),
        ("Show", "item.show"),
        ("Default", "item.default"),
    ] {
        let declaration = format!("type Box<T>: {class} {{ leaf: T }}");
        let item = "item: Box<Bool> = Box True";
        let [script, checked_script, session, checked_session] =
            ends(&[&declaration, item]);
        for end in [script, checked_script] {
            assert!(
                matches!(end, End::Diagnostics(ref text) if text.contains("ClaimBlock")),
                "{class}: {end:?}"
            );
        }
        for end in [session, checked_session] {
            assert!(matches!(end, End::Value(_)), "{class}: {end:?}");
        }
        assert_diagnostic(&[&declaration, item, selection], &[]);
    }
}

#[test]
fn a_written_block_supplies_a_pending_generic_claim() {
    let declaration = "type Box<T>: Eq { leaf: T }";
    let block = "impl Box<a>: Eq { eq = other self => True }";
    let item = "item: Box<Bool> = Box True";
    let read = "(item.eq (Box False)).show";
    assert_value(
        &[&format!("{declaration}\n{block}"), item, read],
        &Value::text("True"),
    );
    for end in ends_interrupted(
        &[declaration, item, block, read],
        Some((2, Interruption::Rejected("fun = item.eq"))),
    ) {
        assert_eq!(end, End::Value(Value::text("True")));
    }
    let withdrawn = format!("{block}\n1.0 / 0.0");
    for end in ends_interrupted(
        &[declaration, item, "fun = item.eq"],
        Some((2, Interruption::Withdrawn(&withdrawn))),
    ) {
        assert!(matches!(end, End::Diagnostics(_)), "{end:?}");
    }
}

#[test]
fn a_nested_pending_owner_cannot_supply_a_derived_member() {
    for (class, read) in [("Eq", "item.eq item"), ("Default", "item.default")] {
        let inner = format!("type Inner<T>: {class} {{ leaf: T }}");
        let outer =
            format!("type Outer<T: {class}>: {class} {{ leaf: Inner<T> }}");
        assert_diagnostic(
            &[&inner, &outer, "item = Outer (Inner True)", read],
            &[],
        );
    }
    assert_diagnostic(
        &[
            "type Box<T: Eq>: Eq { leaf: T, f: Integer -> Integer }",
            "item = Box True (x => x)",
            "fun = item.eq",
        ],
        &[],
    );
}

#[test]
fn a_later_block_preserves_the_result_of_a_ready_generic_derivation() {
    let [script, checked_script, session, checked_session] = ends(&[
        "type Box<T: Eq>: Eq { value: T }",
        "item: Box<Integer> = Box 1",
        "earlier = (item.eq (Box 2)).show",
        "impl Box<a>: Eq { eq = other self => True }",
        "(earlier, (item.eq (Box 2)).show)",
    ]);
    for (end, earlier) in [
        (script, "True"),
        (checked_script, "True"),
        (session, "False"),
        (checked_session, "False"),
    ] {
        assert_eq!(
            end,
            End::Value(Value::Tuple(Rc::new(vec![
                Value::text(earlier),
                Value::text("True")
            ])))
        );
    }
}

#[test]
fn a_derived_default_at_a_generic_function_parameter_is_refused() {
    const BOX: &str =
        "type Box<T: Default>: Default { leaf: T, k: Integer = 7 }";
    const DIRECT: &str = "direct: Box<Bool> = Box.default";
    // Without a dictionary, the run-time default of `Box<a>` would lose the
    // declared `k = 7`; each form is refused before lowering instead.
    for (generic, read, script, session) in [
        (
            "mk: Default a => a -> Box<a> = v => Box.default",
            "((mk True).k, direct.k)",
            r#"[Type(Error { span: Span { start: 94, end: 105 }, reason: MissingClaim { ty: Named { name: TypeName { origin: This, name: "Box" }, arguments: [Var(Var(0))] }, claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] } } })]"#,
            r#"[Type(Error { span: Span { start: 36, end: 47 }, reason: MissingClaim { ty: Named { name: TypeName { origin: Line(0), name: "Box" }, arguments: [Var(Var(0))] }, claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] } } })]"#,
        ),
        (
            "mk: Default a => Box<a> -> Box<a> = b => b.default",
            "((mk (Box True)).k, direct.k)",
            r#"[Type(Error { span: Span { start: 99, end: 108 }, reason: NoField { ty: Named { name: TypeName { origin: This, name: "Box" }, arguments: [Rigid("a")] }, other: Span { start: 99, end: 108 } } })]"#,
            r#"[Type(Error { span: Span { start: 41, end: 50 }, reason: NoField { ty: Named { name: TypeName { origin: Line(0), name: "Box" }, arguments: [Rigid("a")] }, other: Span { start: 100, end: 109 } } })]"#,
        ),
        (
            "mk: Default a => a -> Box<Box<a>> = v => Box.default",
            "((mk True).k, direct.k)",
            r#"[Type(Error { span: Span { start: 80, end: 91 }, reason: ClaimBlock { claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] }, problem: "has no type default" } }), Type(Error { span: Span { start: 99, end: 110 }, reason: MissingClaim { ty: Named { name: TypeName { origin: This, name: "Box" }, arguments: [Var(Var(0))] }, claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] } } })]"#,
            r#"[Type(Error { span: Span { start: 22, end: 33 }, reason: ClaimBlock { claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] }, problem: "has no type default" } }), Type(Error { span: Span { start: 41, end: 52 }, reason: MissingClaim { ty: Named { name: TypeName { origin: Line(0), name: "Box" }, arguments: [Var(Var(0))] }, claim: Named { name: TypeName { origin: Prelude, name: "Default" }, arguments: [] } } })]"#,
        ),
    ] {
        let [ls, cs, ll, cl] = ends(&[BOX, generic, DIRECT, read]);
        let script = End::Diagnostics(script.to_owned());
        let session = End::Diagnostics(session.to_owned());
        assert_eq!(ls, script, "{generic}");
        assert_eq!(cs, script, "{generic}");
        assert_eq!(ll, session, "{generic}");
        assert_eq!(cl, session, "{generic}");
        // A concrete selection beside the refused one keeps its field default.
        for end in ends_interrupted(
            &[BOX, DIRECT, "direct.k"],
            Some((1, Interruption::Rejected(generic))),
        ) {
            assert_eq!(end, End::Value(int(7)), "{generic}");
        }
    }
}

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

// A record's test that is not proved at its construction enters the
// constructed value at run time (06-limits §Gates), whatever form the
// test takes; it once lowered as a divisor test and panicked.
#[test]
fn an_unproved_record_test_enters_the_constructed_value() {
    for (test, refuted) in [
        ("self.n == 5", "refuted entry against R"),
        ("(u => u.n == 5) self", "Failed"),
    ] {
        let ty = format!("type R {{ n: Integer }} where {test}");
        assert_value(&[&ty, "b = R 5", "b.n"], &int(5));
        assert_value(&[&ty, "b = R (host.good 5)", "b.n"], &int(5));
        assert_failed(&[&ty, "b = R (host.good 4)", "b.n"]);
        assert_failed(&[&ty, "b = R { n: host.good 4 }", "b.n"]);
        assert_diagnostic(&[&ty, "b = R 4", "b.n"], &[refuted]);
        let make = "mk: Integer -> R = x => R x";
        assert_value(&[&ty, make, "(mk 5).n"], &int(5));
        assert_failed(&[&ty, make, "(mk 4).n"]);
    }
}

#[test]
fn a_record_test_applying_a_function_to_self_runs() {
    let phantom = "type P<T>: Default { n: Integer = 5 } where \
                   (u => u.n == 5) self";
    assert_value(&[phantom, "b: P<Bool> = P 5", "b.n"], &int(5));
    assert_failed(&[phantom, "b: P<Bool> = P (host.good 4)", "b.n"]);
    assert_diagnostic(&[phantom, "b: P<Bool> = P 4", "b.n"], &["Failed"]);
    // These tests read only the default, so every value enters.
    for (ty, place) in [
        (
            "type P<T>: Default { n: Integer = 5 } where \
             (u => u.n == 5) self.default",
            "b: P<Bool>",
        ),
        (
            "type P: Default { n: Integer = 5 } where \
             (u => u.n == 5) self.default",
            "b",
        ),
    ] {
        assert_value(&[ty, &format!("{place} = P 5"), "b.n"], &int(5));
        let line = format!("{place} = P (host.good 4)");
        assert_value(&[ty, &line, "b.n"], &int(4));
    }
    let generic = "type P<T: Eq> { n: T, m: T } where (u => u.n == u.m) self";
    assert_value(&[generic, "b = P (host.good 4) 4", "b.n"], &int(4));
    assert_failed(&[generic, "b = P (host.good 4) 3", "b.n"]);
    assert_value(&[generic, "mk = x y => P x y", "(mk 3 3).n"], &int(3));
    assert_failed(&[generic, "mk = x y => P x y", "(mk 3 4).n"]);
}

// A type default is its constructor applied to nothing (03-types
// §Defaults), so it tests as a construction (06-limits §Gates): a
// failing default is refused as `R {}` is, a passing one enters.
#[test]
fn a_derived_default_tests_as_a_construction() {
    let field = |n: u8| {
        format!("type R: Default {{ n: Integer = {n} }} where self.n == 5")
    };
    let lambda = |n: u8| {
        format!(
            "type R: Default {{ n: Integer = {n} }} where \
             (u => u.n == 5) self"
        )
    };
    for ty in [field(5), lambda(5)] {
        assert_value(&[&ty, "b = R.default", "b.n"], &int(5));
        assert_value(&[&ty, "b = R", "b.n"], &int(5));
    }
    for (ty, refuted) in
        [(field(4), "refuted entry against R"), (lambda(4), "Failed")]
    {
        assert_diagnostic(&[&ty, "b = R.default", "b.n"], &[refuted]);
        assert_diagnostic(&[&ty, "b = R {}", "b.n"], &[refuted]);
        assert_diagnostic(&[&ty, "b = R", "b.n"], &[refuted]);
    }
    // Unknown until run time: a field default read from a host value.
    // A default selected inside a function is refuted as braces are.
    let late = "type R: Default { n: Integer = k } where self.n == 5";
    assert_value(&["k = host.good 5", late, "R.default.n"], &int(5));
    assert_failed(&["k = host.good 4", late, "b = R.default", "b.n"]);
    let ty = field(4);
    assert_diagnostic(
        &[&ty, "mk = u => R.default", "(mk ()).n"],
        &["refuted entry against R"],
    );
    assert_value(&[&field(5), "mk = u => R.default", "(mk ()).n"], &int(5));
    let ty = "type R: Default { b: Bool } where self.b";
    assert_failed(&[ty, "x = R.default", "x.b"]);
}

#[test]
fn a_written_default_tests_its_own_construction() {
    let ty = "type R: Default { n: Integer } where self.n == 5";
    for (n, good) in [(5, true), (4, false)] {
        let written = format!("impl R: Default {{ default = R {n} }}");
        let entries = [ty, &written, "b = R.default", "b.n"];
        if good {
            assert_value(&entries, &int(5));
        } else {
            assert_diagnostic(&entries, &["refuted entry against R"]);
        }
    }
}

// A record field left to its type's default constructs that default,
// which tests at its field of the outer value.
#[test]
fn a_nested_field_default_tests_its_own_record() {
    let outer = "type W: Default { m: Integer = 1, r: R }";
    let ty = "type R: Default { n: Integer = 4 } where self.n == 5";
    for line in ["b = W.default", "b = W {}", "b = W 2", "b = W"] {
        assert_diagnostic(
            &[ty, outer, line, "b.r.n"],
            &["refuted entry against R"],
        );
    }
    let array = "type W: Default { xs: [R; 2] }";
    assert_diagnostic(
        &[ty, array, "b = W.default", "b.xs.len"],
        &["refuted entry against R"],
    );
    let late = "type R: Default { n: Integer = k } where self.n == 5";
    for line in ["b = W.default", "b = W {}", "b = W 2"] {
        assert_value(&["k = host.good 5", late, outer, line, "b.r.n"], &int(5));
        assert_failed(&["k = host.good 4", late, outer, line, "b.r.n"]);
    }
}

// A default with no site of its own, selected in a member chain or
// built at run time as an untested record's field, meets its record's
// test: refused when its declared defaults refute it, entered by the
// derived body otherwise.
#[test]
fn a_default_without_a_site_meets_its_test() {
    let bad = "type R: Default { n: Integer = 4 } where self.n == 5";
    let good = "type R: Default { n: Integer = 5 } where self.n == 5";
    let outer = "type W: Default { r: R }";
    let array = "type W: Default { xs: [R; 2] }";
    let mk = "mk = u => W.default";
    for entries in [
        &[bad, "R.default.n"][..],
        &[bad, "x = R.default.n", "x"],
        &[bad, "R.default.n + 1"],
        &[bad, "x = R 5", "x.default.n"],
        &[bad, outer, "b = W.default.r", "b.n"],
        &[bad, outer, "W.default.r.n"],
        &[bad, outer, mk, "(mk ()).r.n"],
        &[bad, outer, mk, "b = (mk ()).r", "b.n"],
        &[bad, array, mk, "(mk ()).xs.len"],
    ] {
        assert_diagnostic(entries, &["refuted entry against R"]);
    }
    assert_value(&[good, "R.default.n"], &int(5));
    assert_value(&[good, "x = R 5", "x.default.n"], &int(5));
    assert_value(&[good, outer, "W.default.r.n"], &int(5));
    assert_value(&[good, outer, mk, "(mk ()).r.n"], &int(5));
    assert_value(&[good, array, mk, "(mk ()).xs.len"], &int(2));
    // Known only at run time: the body tests what it builds.
    let late = "type R: Default { n: Integer = k } where self.n == 5";
    for lines in [
        &["R.default.n"][..],
        &["x = R 5", "x.default.n"],
        &[outer, mk, "(mk ()).r.n"],
    ] {
        for (k, good) in [("k = host.good 5", true), ("k = host.good 4", false)]
        {
            let entries: Vec<&str> =
                [k, late].into_iter().chain(lines.iter().copied()).collect();
            if good {
                assert_value(&entries, &int(5));
            } else {
                assert_failed(&entries);
            }
        }
    }
    let lambda = |n: u8| {
        format!(
            "type R: Default {{ n: Integer = {n} }} where \
             (u => u.n == 5) self"
        )
    };
    assert_value(&[&lambda(5), "R.default.n"], &int(5));
    assert_failed(&[&lambda(4), "R.default.n"]);
    // A test reading its own type's default does not enter itself.
    let own = |n: u8| {
        format!(
            "type R: Default {{ n: Integer = {n} }} where \
             self.default.n == 5"
        )
    };
    assert_value(&[&own(5), "x = R 5", "x.n"], &int(5));
    assert_diagnostic(&[&own(4), "x = R 5", "x.n"], &["Failed"]);
}

// A default selected inside a function is proved or refuted from its
// declared field defaults, as braces there are: a strict session takes
// a passing one, and a failing one is refused before any host call.
#[test]
fn a_deferred_default_is_proved_as_braces_are() {
    let good = "type R: Default { n: Integer = 5 } where self.n == 5";
    let lambda = "type R: Default { n: Integer = 5 } where \
                  (u => u.n == 5) self";
    STRICT.set(true);
    for ty in [good, lambda] {
        for mk in ["mk = u => R.default", "mk = u => R {}"] {
            assert_value(&[ty, mk, "(mk ()).n"], &int(5));
        }
    }
    let late = "type R: Default { n: Integer = k } where self.n == 5";
    assert_diagnostic(
        &["k = host.good 5", late, "mk = u => R.default", "(mk ()).n"],
        &["open entry against R in strict session"],
    );
    STRICT.set(false);
    let bad = "type R: Default { n: Integer = 4 } where self.n == 5";
    for mk in ["mk = u => R.default", "mk = u => R {}"] {
        let entries = [bad, "k = host.good 1", mk, "(mk ()).n + k"];
        let [script, checked_script, session, checked_session] =
            ends_counted(&entries, None);
        for (path, (end, calls)) in [
            ("script", script),
            ("checked script", checked_script),
            ("session", session),
            ("checked session", checked_session),
        ] {
            let End::Diagnostics(text) = &end else {
                panic!("{path}: {mk}: {end:?}")
            };
            assert!(text.contains("refuted entry against R"), "{path}: {text}");
            // A session ran the host call's own earlier entry.
            let expected = usize::from(path.ends_with("session"));
            assert_eq!(calls, expected, "{path}: {mk}");
        }
    }
}

// A test is decided in the compile phase only when its value is ready
// then (07-checks §The plan). A host value narrowed to one value by a
// test or a condition is exact but not ready: its test runs when the
// value exists, and the compile phase never reaches the host.
mod narrowed_entry {
    use super::{assert_diagnostic, assert_value, ends_counted, int, End};

    const R: &str = "type R { n: Integer } where self.n == 5";

    /// All four paths Fault at a failed entry of `value`, each after the
    /// one host call that made it.
    #[track_caller]
    fn assert_failed_at(entries: &[&str], value: &str) {
        let paths = ["script", "checked script", "session", "checked session"];
        for (path, (end, calls)) in
            paths.iter().zip(ends_counted(entries, None))
        {
            let End::Fault(fault) = &end else {
                panic!("{path}: {entries:?}: {end:?}")
            };
            assert!(
                fault.contains("Failed")
                    && fault.contains(&format!("value: \"{value}\"")),
                "{path}: {entries:?}: {fault}"
            );
            assert_eq!(calls, 1, "{path}: {entries:?}");
        }
    }

    #[test]
    fn a_record_of_a_narrowed_host_value_is_tested_when_it_runs() {
        let w = "type W { r: R } where (w => w.r.n == 5) self";
        assert_value(&[R, w, "b = W (R (host.good 5))", "b.r.n"], &int(5));
        assert_value(
            &[R, w, "r = R (host.good 5)", "b = W r", "b.r.n"],
            &int(5),
        );
        assert_failed_at(&[R, w, "b = W (R (host.good 4))", "b.r.n"], "R 4");
        // W refutes the 5 R's test narrowed the reply to, at run time.
        let six = "type W { r: R } where (w => w.r.n == 6) self";
        assert_failed_at(
            &[R, six, "b = W (R (host.good 5))", "b.r.n"],
            "W (R 5)",
        );
        // A pure value is still decided before anything runs.
        assert_value(&[R, w, "b = W (R 5)", "b.r.n"], &int(5));
        assert_diagnostic(
            &[R, six, "r = R 5", "b = W r", "b.r.n"],
            &["Failed"],
        );
    }

    #[test]
    fn a_host_value_narrowed_by_a_condition_is_tested_when_it_runs() {
        let w = "type W { n: Integer } where (w => w.n == 5) self";
        let entries = [
            w,
            "h = host.good 5",
            "b = if h == 5 { (W h).n } else { 0 }",
            "b",
        ];
        assert_value(&entries, &int(5));
        let annotated = "b: W = if h == 5 { W h } else { W 5 }";
        assert_value(&[w, "h = host.good 5", annotated, "b.n"], &int(5));
        let f = "f: W -> Integer = w => w.n";
        assert_value(
            &[w, f, "h = host.good 5", "if h == 5 { f (W h) } else { 0 }"],
            &int(5),
        );
    }

    // A deferred default whose field reads a host value: R's test
    // narrows it to 5, which leaves W's lambda test for run time.
    #[test]
    fn a_deferred_default_of_a_host_value_is_tested_when_it_runs() {
        let types = "type R: Default { n: Integer = k } where self.n == 5\n\
                     type W: Default { r: R } where (w => w.r.n == 5) self";
        let entries = |k| {
            [
                format!("k = host.good {k}"),
                types.to_owned(),
                "mk = u => W.default".to_owned(),
                "(mk ()).r.n".to_owned(),
            ]
        };
        let good = entries(5);
        let good: Vec<_> = good.iter().map(String::as_str).collect();
        assert_value(&good, &int(5));
        let bad = entries(4);
        let bad: Vec<_> = bad.iter().map(String::as_str).collect();
        assert_failed_at(&bad, "R 4");
    }
}

// A bound's `Self` member (`Self.default`, `Self.read`) is not reached
// through a value of a type parameter (04-members §Prelude): a check error
// at the dot on all four paths, where it once Faulted or was refused as
// incomplete. A bound's `self` member and the bare `read` word still run.
mod rigid_receiverless_member {
    use super::*;

    const GET: &str = "get: Default a => a -> a = v => v.default";

    #[test]
    fn a_self_member_of_a_bound_is_no_member_of_a_value() {
        for (entries, name) in [
            (
                vec![
                    "type Leaf: Default & Show { n: Integer = 5 }",
                    "type Box<T: Default>: Default { leaf: T }",
                    GET,
                    "(get (Box (Leaf 1))).leaf.show",
                ],
                "default",
            ),
            (
                vec![
                    "type T: Default { n: Integer }",
                    "impl T: Default { default = T 7 }",
                    GET,
                    "(get (T 1)).n",
                ],
                "default",
            ),
            (vec![GET, "get True"], "default"),
            (
                vec![
                    "type Leaf: Default { n: Integer = 5 }",
                    GET,
                    "(get (Leaf 1)).n",
                ],
                "default",
            ),
            (
                vec![
                    "type Leaf: Default { n: Integer = 5 }",
                    "f: Default a => Vec<a> -> Vec<a> = xs => xs | map .default",
                    "(f [Leaf 1]).len",
                ],
                "default",
            ),
            // Never called: the body alone is refused.
            (vec![GET, "3"], "default"),
            (
                vec![
                    "mk: Read a => a -> String -> Result<a, ParseError> = \
                     v s => v.read s",
                    "mk 1 \"4\"",
                ],
                "read",
            ),
        ] {
            let name = format!("{name:?}");
            assert_diagnostic(&entries, &["MissingMember", "Rigid", &name]);
        }
    }

    #[test]
    fn self_members_and_the_read_word_still_run() {
        let leaf = "type Leaf: Default { n: Integer = 5 }";
        assert_value(&[leaf, "v: Leaf = Leaf 1", "v.default.n"], &int(5));
        assert_value(
            &[
                "type P: Read { n: Integer }",
                "g: Read a => String -> Result<a, ParseError> = s => read s",
                "impl P: Read { read = s => Ok (P 7) }",
                "result: Result<P, ParseError> = g \"p\"\n\
                 result | { Ok p => p.n, Err e => 0 }",
            ],
            &int(7),
        );
        assert_value(
            &[
                "type P: Add & Zero { n: Integer }\n\
                 impl P: Add { add = self other => P (self.n + other.n) }",
                "g: Add a, Zero a => Vec<a> -> a = xs => sum xs",
                "impl P: Zero { zero = P 7 }",
                "xs: Vec<P> = []\n(g xs).n",
            ],
            &int(7),
        );
        assert_value(&["f: Number a => a -> a = x => x + 1", "f 2"], &int(3));
        assert_value(
            &[
                "type L: Show { n: Integer }",
                "f: Show a => a -> String = v => v.show",
                "f (L 1)",
            ],
            &Value::text("L 1"),
        );
    }
}

// A host value entering a limited field, local, argument or element is
// tested where it enters; the checked paths once refused these with
// `InvalidContract` because the entry moved the call's node away from
// its recorded host use.
mod limits_n3 {
    use super::*;

    const POS: &str = "type Pos: Integer where self > 0";

    #[test]
    fn a_host_value_entering_a_limited_place_runs_on_every_path() {
        for (entries, value, calls) in [
            (vec![POS, "p: Pos = host.good 7", "p"], int(7), 1),
            (
                vec![
                    POS,
                    "f: Pos -> Integer = y => host.good y",
                    "f (host.good 11)",
                ],
                int(11),
                2,
            ),
            (
                vec![POS, "type R { n: Pos }", "b = R (host.good 5)", "b.n"],
                int(5),
                1,
            ),
            (
                vec![
                    "type Small: Integer where self < 10",
                    "v: Vec<Small> = [host.good 3, host.good 4]",
                    "v",
                ],
                ints(&[3, 4]),
                2,
            ),
        ] {
            for (path, end) in
                ["script", "checked script", "session", "checked session"]
                    .iter()
                    .zip(ends_counted(&entries, None))
            {
                assert_eq!(
                    end,
                    (End::Value(value.clone()), calls),
                    "{path}: {entries:?}"
                );
            }
        }
    }

    #[test]
    fn a_refuted_host_value_fails_its_entry_on_every_path() {
        for (path, (end, calls)) in
            ["script", "checked script", "session", "checked session"]
                .iter()
                .zip(ends_counted(
                    &[POS, "p: Pos = host.good (0 - 7)", "p"],
                    None,
                ))
        {
            assert!(
                matches!(&end, End::Fault(fault)
                    if fault.contains("Failed") && fault.contains("\"-7\"")),
                "{path}: {end:?}"
            );
            assert_eq!(calls, 1, "{path}");
        }
    }

    // A pipe's grouped or block left side enters the callee's
    // parameter limit by its last value, as `8 | take` does.
    #[test]
    fn a_grouped_pipe_input_enters_the_parameter_limit_on_every_path() {
        const ODD: &str = "type Odd: Integer where self % 2 == 1";
        const TAKE: &str = "take: Odd -> Integer = n => n";
        for entries in [
            vec![ODD, TAKE, "(8) | take"],
            vec![ODD, TAKE, "{\n    y = 1\n    8\n} | take"],
            vec!["f: U8 -> Integer = n => n", "k = n => n", "(k 300) | f"],
        ] {
            assert_diagnostic(&entries, &["refuted entry"]);
        }
        for (entries, fault) in [
            (vec![ODD, TAKE, "(host.good 8) | take"], "\"8\""),
            (
                vec![
                    ODD,
                    TAKE,
                    "{\n    y = host.good 1\n    host.good 8\n} | take",
                ],
                "\"8\"",
            ),
        ] {
            for (path, (end, _)) in
                ["script", "checked script", "session", "checked session"]
                    .iter()
                    .zip(ends_counted(&entries, None))
            {
                assert!(
                    matches!(&end, End::Fault(text)
                        if text.contains("Failed") && text.contains(fault)),
                    "{path}: {entries:?}: {end:?}"
                );
            }
        }
        for (path, end) in
            ["script", "checked script", "session", "checked session"]
                .iter()
                .zip(ends_counted(&[ODD, TAKE, "(host.good 7) | take"], None))
        {
            assert_eq!(end, (End::Value(int(7)), 1), "{path}");
        }
    }

    // A cast adapter moves the call node as an entry does.
    #[test]
    fn a_host_value_through_a_cast_runs_on_every_path() {
        let f64s = |values: &[f64]| {
            Value::seq(values.iter().copied().map(Value::F64).collect())
        };
        for (entries, value, calls) in [
            (vec!["x: F64 = host.good 3", "x"], Value::F64(3.0), 1),
            (
                vec!["f: F64 -> F64 = y => y", "f (host.good 3)"],
                Value::F64(3.0),
                1,
            ),
            (
                vec!["xs: Vec<F64> = [1.5, host.good 2]", "xs"],
                f64s(&[1.5, 2.0]),
                1,
            ),
            (
                vec![
                    "type PF: F64 where 1.0 < self",
                    "x: PF = host.good 3",
                    "x",
                ],
                Value::F64(3.0),
                1,
            ),
        ] {
            for (path, end) in
                ["script", "checked script", "session", "checked session"]
                    .iter()
                    .zip(ends_counted(&entries, None))
            {
                assert_eq!(
                    end,
                    (End::Value(value.clone()), calls),
                    "{path}: {entries:?}"
                );
            }
        }
    }

    // A host type's `read` is the cast's own host use, kept beside the
    // call uses on the same and on enclosing nodes.
    #[test]
    fn a_host_member_cast_runs_on_every_path() {
        let header = || {
            let mut declarations = Declarations::new();
            declarations
                .module(
                    "host",
                    "pub type P\n\
                     impl P: Read { read: String -> Result<Self, ParseError> }\n\
                     pub name: Integer -> String\n\
                     pub take: P -> String\npub len: P -> Integer",
                )
                .unwrap();
            declarations
        };
        for (entries, value, calls) in [
            (vec![r#"host.take "abc""#], Value::text("abc"), 2),
            (vec!["host.take (host.name 3)"], Value::text("n3"), 3),
            (
                vec!["x: F64 = host.len (host.name 3)", "x"],
                Value::F64(2.0),
                3,
            ),
        ] {
            for (path, end) in
                ["script", "checked script", "session", "checked session"]
                    .iter()
                    .zip(ends_counted_with_header(&entries, None, header))
            {
                assert_eq!(
                    end,
                    (End::Value(value.clone()), calls),
                    "{path}: {entries:?}"
                );
            }
        }
    }
}

// Host input and host replies pass their declared type's own limit at run
// time (09-host): the input at application, once the modules have run,
// a reply where its call returns. Every path ends alike, with the same
// host calls and the same fuel.
mod gate_g {
    use super::*;

    const LIMITED: &str = "pub good: Integer -> Integer\n\
                           pub small: Integer -> U8\npub id: a -> a";

    fn limited() -> Declarations {
        let mut declarations = Declarations::new();
        declarations.module("host", LIMITED).unwrap();
        declarations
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
            let reply =
                answer(&program.tables.borrow(), *declaration, arguments);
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
    pub fn ends(
        entries: &[&str],
        input: Option<i64>,
    ) -> [(End, usize, u64); 4] {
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
        let end =
            ordinary_run(&mut machine, &fipe::compile::compile(&unit), input);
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
        let mut machine =
            CheckedMachine::new(profile_for(&header()), Some(FUEL));
        let end = checked_run(
            &mut machine,
            &report.into_executable().unwrap(),
            input,
        );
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
            let program = fipe::compile::compile(report.unit.as_ref().unwrap());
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
        let mut machine =
            CheckedMachine::new(profile_for(&header()), Some(FUEL));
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
        assert_ends(
            &[positive, "p: Pos = host.small 7", "p"],
            None,
            1,
            |end| *end == End::Value(int(7)),
        );
    }

    #[test]
    fn a_generic_host_result_stays_untested() {
        let program = ["a: U8 = host.id 5", "b = host.id 300", "b"];
        assert_ends(&program, None, 2, |end| *end == End::Value(int(300)));
    }
}

// Each element of a list literal enters the element place (07-checks),
// so an element out of range Faults wherever it stands; once only the
// first element was tested and the rest entered the first's type.
#[test]
fn every_element_of_a_list_literal_enters_its_limit() {
    const K: &str = "k: Integer -> Integer = x => x";
    for place in ["v: Vec<U8>", "v: [U8; 3]"] {
        for items in ["k 300, k 3, k 4", "k 3, k 300, k 4", "k 3, k 4, k 300"] {
            assert_failed(&[K, &format!("{place} = [{items}]"), "v"]);
        }
        let line = format!("{place} = [k 3, k 4, k 5]");
        assert_value(&[K, &line, "v"], &ints(&[3, 4, 5]));
    }
    let nested = "v: Vec<Vec<U8>> = [[k 3], [k 4, k 300]]";
    assert_failed(&[K, nested, "v"]);
    let nested = "v: Vec<Vec<U8>> = [[k 3], [k 4, k 5]]";
    let value = Value::seq(vec![ints(&[3]), ints(&[4, 5])]);
    assert_value(&[K, nested, "v"], &value);
    // The same literal at a call argument, a field and a payload.
    let f = "f: Vec<U8> -> Vec<U8> = v => v";
    assert_failed(&[K, f, "f [k 3, k 300]"]);
    assert_value(&[K, f, "f [k 3, k 4]"], &ints(&[3, 4]));
    let r = "type R { v: Vec<U8> }";
    assert_failed(&[K, r, "(R [k 3, k 300]).v"]);
    assert_value(&[K, r, "(R [k 3, k 4]).v"], &ints(&[3, 4]));
    assert_failed(&[K, "m: Maybe<Vec<U8>> = Just [k 3, k 300]", "m"]);
    // A literal element proved out of range is refuted wherever it stands.
    let line = "v: Vec<U8> = [k 3, 300]";
    assert_diagnostic(&[K, line, "v"], &["refuted entry against U8"]);
    // An element that fails stops the line before a later element's call.
    let line = "v: Vec<U8> = [k 3, k 300, host.good 4]";
    for (end, calls) in ends_counted(&[K, line, "v"], None) {
        assert!(!matches!(end, End::Value(_)), "{end:?}");
        assert_eq!(calls, 0, "{end:?}");
    }
}

// A sum constructor's field defaults are typed at the type's entry, as a
// record's are (05-types); once they were never typed, and any default
// that needed a selection panicked at its first use.
mod sum_spot_defaults {
    use super::*;

    const MATCH: &str = "x | { A n => n, B => 0 }";

    /// All four paths end with `value` after `calls` host calls.
    #[track_caller]
    fn assert_counted(entries: &[&str], value: i64, calls: usize) {
        let paths = ["script", "checked script", "session", "checked session"];
        for (path, end) in paths.iter().zip(ends_counted(entries, None)) {
            assert_eq!(end, (End::Value(int(value)), calls), "{path}");
        }
    }

    #[test]
    fn a_default_reading_a_global_runs() {
        let ty = "type S { A(n: Integer = k), B }";
        assert_counted(&["k = 5", ty, "x: S = A", MATCH], 5, 0);
    }

    #[test]
    fn a_default_calling_a_host_runs_once() {
        let ty = "type S { A(n: Integer = (host.good 3)), B }";
        assert_counted(&[ty, "x: S = A", MATCH], 3, 1);
    }

    #[test]
    fn a_derived_default_runs_and_its_refuted_limit_is_reported() {
        let r = "type R: Default { n: Integer = 4 }";
        let ty = "type S { A(r: R = R.default), B }";
        let read = "x | { A r => r.n, B => 0 }";
        assert_counted(&[r, ty, "x: S = A", read], 4, 0);
        let r = "type R: Default { n: Integer = 4 } where self.n == 5";
        let record = ["type T { r: R = R.default }", "(T {}).r.n"];
        let sum = [ty, "x: S = A", read];
        for twin in [&record[..], &sum[..]] {
            let entries = [&[r][..], twin].concat();
            assert_diagnostic(&entries, &["refuted entry against R"]);
        }
    }

    #[test]
    fn a_default_reads_an_earlier_field_of_its_constructor_only() {
        let ty = "type S { A(a: Integer = 1, b: Integer = (a + 1)), B }";
        let read = "x | { A { a, b } => a * 10 + b, B => 0 }";
        assert_counted(&[ty, "x: S = A", read], 12, 0);
        let other = "type S { A(a: Integer = 1), B(b: Integer = a) }";
        assert_diagnostic(&[other, "1"], &["UnknownName"]);
    }

    #[test]
    fn a_generic_sum_types_its_defaults() {
        let ty = "type S<T> { A(n: Integer = k, t: Maybe<T> = Nothing), B }";
        let read = "x | { A { n, t } => n, B => 0 }";
        assert_counted(&["k = 6", ty, "x: S<Bool> = A", read], 6, 0);
    }

    // A file module's sum carries its typed defaults through its
    // interface to the importing script.
    #[test]
    fn a_file_module_sum_default_runs_in_a_checked_script() {
        let module = "k = 7\npub type S { A(n: Integer = (host.good k)), B }";
        let report = Executable::check_script(
            "use self.m\nx: m.S = m.A\nx | { m.A n => n, m.B => 0 }",
            "app",
            vec![("app.m".into(), module.into())],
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
        CALLS.take();
        let end = checked(
            &mut CheckedMachine::new(profile_for(&header()), Some(FUEL)),
            &report.into_executable().unwrap(),
        );
        assert_eq!((end, CALLS.take()), (End::Value(int(7)), 1));
    }

    #[test]
    fn an_ill_typed_unused_default_is_refused_at_its_declaration() {
        for ty in [
            "type S { A(n: Integer = True), B }",
            "type T { n: Integer = True }",
        ] {
            assert_diagnostic(&[ty, "1"], &["Mismatch", "Bool"]);
        }
    }
}

// A Prelude container's `show`, `eq` and `cmp` enter the element's
// written row, so a limit test through them is as pure as that row.
mod vec_purity {
    use super::*;

    fn entries(row: &str, test: &str, ty: &str) -> Vec<String> {
        vec![
            "use host".into(),
            format!(
                "type K: {} {{ n: Integer }}",
                row.split(' ').next().unwrap()
            ),
            format!("impl K: {row}"),
            format!("v: Integer -> {ty} = n => [K n]"),
            format!("type Gate: Integer where {test}"),
            "f: Gate -> Integer = n => n".into(),
            "n = host.good 9".into(),
            "f n".into(),
        ]
    }

    #[test]
    fn an_element_row_decides_the_container_purity_on_every_path() {
        for (impure, pure, test, ty) in [
            (
                "Show { show = self => (host.good self.n).show }",
                "Show { show = self => self.n.show }",
                "(len (show (v self))) > 0",
                "Vec<K>",
            ),
            (
                "Show { show = self => (host.good self.n).show }",
                "Show { show = self => self.n.show }",
                "(len (show (v self))) > 0",
                "Deque<K>",
            ),
            (
                "Eq { eq = other self => (host.good self.n) == other.n }",
                "Eq { eq = other self => self.n == other.n }",
                "(v self) == (v self)",
                "Vec<K>",
            ),
            (
                "Ord { cmp = other self => (host.good self.n).cmp other.n }",
                "Ord { cmp = other self => self.n.cmp other.n }",
                "(v self) <= (v self)",
                "Deque<K>",
            ),
        ] {
            let refused = entries(impure, test, ty);
            let refused: Vec<&str> =
                refused.iter().map(String::as_str).collect();
            assert_diagnostic(&refused, &["a limit test must be pure"]);
            let kept = entries(pure, test, ty);
            let kept: Vec<&str> = kept.iter().map(String::as_str).collect();
            for (end, calls) in ends_counted(&kept, None) {
                assert_eq!((end, calls), (End::Value(int(9)), 1), "{kept:?}");
            }
        }
    }

    // A member word handed on as a value enters the rows a call would.
    #[test]
    fn a_member_word_passed_as_a_value_is_judged_on_every_path() {
        let entries = |show: &str, value: &str, test: &str| {
            vec![
                String::from("use host"),
                String::from("type K: Show { n: Integer }"),
                format!("impl K: Show {{ show = self => {show} }}"),
                String::from(value),
                String::from("ap: (K -> String) -> K -> String = g k => g k"),
                format!("type Gate: Integer where {test}"),
                String::from("f: Gate -> Integer = n => n"),
                String::from("n = host.good 9"),
                String::from("f n"),
            ]
        };
        for (value, test) in [
            (
                "v: Integer -> Maybe<K> = n => Just (K n)",
                "(v self | map show) != Nothing",
            ),
            (
                "v: Integer -> Vec<K> = n => [K n]",
                "(len (v self | map show)) > 0",
            ),
            (
                "v: Integer -> Vec<K> = n => [K n]",
                "(len (ap show (K self))) > 0",
            ),
        ] {
            let refused = entries("(host.good self.n).show", value, test);
            let refused: Vec<&str> =
                refused.iter().map(String::as_str).collect();
            assert_diagnostic(&refused, &["a limit test must be pure"]);
            let kept = entries("self.n.show", value, test);
            let kept: Vec<&str> = kept.iter().map(String::as_str).collect();
            for (end, calls) in ends_counted(&kept, None) {
                assert_eq!((end, calls), (End::Value(int(9)), 1), "{kept:?}");
            }
        }
    }
}

// A type parameter no field uses and nothing fixes settles to `Unit`
// on the line that leaves it free, so a construction's test has a
// witness on every path; in a session that line fixes it for the lines
// after. A limited type's constructor takes fresh parameters, as a
// record's does.
mod phantom_witness {
    use super::*;

    const RECORD: &str = "type P<T> { n: Integer } where self.n == 5";
    const LIMITED: &str = "type Q<T>: Integer where self > 0";

    #[track_caller]
    fn assert_once(entries: &[&str], value: i64) {
        for (end, calls) in ends_counted(entries, None) {
            assert_eq!(
                (end, calls),
                (End::Value(int(value)), 1),
                "{entries:?}"
            );
        }
    }

    #[test]
    fn an_unfixed_phantom_parameter_settles_to_unit() {
        assert_once(&[RECORD, "(P (host.good 5)).n"], 5);
        assert_once(&[RECORD, "f = u => (P (host.good 5)).n", "f 1"], 5);
        assert_once(&[LIMITED, "b = Q (host.good 5)", "b"], 5);
        assert_once(&[LIMITED, "Q (host.good 5)"], 5);
        assert_failed(&[RECORD, "(P (host.good 4)).n"]);
    }

    #[test]
    fn a_fixed_or_generalized_phantom_parameter_is_unchanged() {
        assert_once(&[RECORD, "b: P<Bool> = P (host.good 5)", "b.n"], 5);
        assert_once(&[LIMITED, "b: Q<Bool> = Q (host.good 5)", "b"], 5);
        let generic = "mk = x => P x";
        assert_once(
            &[RECORD, generic, "c: P<Bool> = mk (host.good 5)", "c.n"],
            5,
        );
        assert_once(&[RECORD, generic, "(mk (host.good 5)).n"], 5);
        assert_value(&[RECORD, "b = P 5", "c: P<Bool> = b", "c.n"], &int(5));
    }

    #[test]
    fn a_session_settles_on_the_line_that_leaves_it() {
        let entries = [
            RECORD,
            "(b, c) = (P (host.good 5), 1)",
            "d: P<Bool> = b",
            "d.n",
        ];
        let [script, checked_script, session, checked_session] =
            ends_counted(&entries, None);
        assert_eq!(script, (End::Value(int(5)), 1));
        assert_eq!(checked_script, (End::Value(int(5)), 1));
        for (end, _) in [session, checked_session] {
            assert!(
                matches!(&end, End::Diagnostics(text)
                    if text.contains("Mismatch") && text.contains("[Unit]")),
                "{end:?}"
            );
        }
    }

    const HOLDER: &str = "type R<U> { p: P<U> }";

    /// Every path refuses `entries` with one check error, located at
    /// the binding's name `name`, before any host call.
    #[track_caller]
    fn assert_generic_value(entries: &[&str], name: &str) {
        let script = entries.join("\n");
        for (index, (end, calls)) in
            ends_counted(entries, None).iter().enumerate()
        {
            let End::Diagnostics(text) = end else {
                panic!("{entries:?}: {end:?}")
            };
            assert!(
                text.contains(&format!("GenericValue {{ name: {name:?} }}"))
                    && text.matches("Error {").count() == 1,
                "{entries:?}: {text}"
            );
            assert_eq!(*calls, 0, "{entries:?}");
            // A session locates it in its own line; a script in the
            // whole text.
            let number = |key: &str| -> usize {
                let at = text.find(key).unwrap() + key.len();
                let digits: String = text[at..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                digits.parse().unwrap()
            };
            let span = number("start: ")..number("end: ");
            if index < 2 {
                assert_eq!(&script[span], name, "{entries:?}: {text}");
            } else {
                assert_eq!(span.len(), name.len(), "{entries:?}: {text}");
            }
        }
    }

    #[test]
    fn a_generic_value_that_runs_a_test_is_a_check_error() {
        assert_generic_value(&[RECORD, "b = P (host.good 5)", "b.n"], "b");
        assert_generic_value(
            &[RECORD, "b: P<a> = P (host.good 5)", "b.n"],
            "b",
        );
        assert_generic_value(
            &[RECORD, "g = x => x", "b = g (P (host.good 5))", "b.n"],
            "b",
        );
        assert_generic_value(
            &[RECORD, "f = u => {\n  b = P (host.good u)\n  b.n\n}\nf 5"],
            "b",
        );
        assert_generic_value(
            &[RECORD, HOLDER, "b = R (P (host.good 5))", "b.p.n"],
            "b",
        );
    }

    #[test]
    fn a_fixed_or_proved_generic_value_still_runs() {
        assert_value(&[RECORD, "b = P 5", "b.n"], &int(5));
        assert_value(&[RECORD, "b = P 5", "c: P<Bool> = b", "c.n"], &int(5));
        assert_once(&[RECORD, "b: P<Bool> = P (host.good 5)", "b.n"], 5);
        assert_once(&[RECORD, "(P (host.good 5)).n"], 5);
        assert_once(&[RECORD, "mk = x => P x", "(mk (host.good 5)).n"], 5);
        assert_once(
            &[RECORD, "mk = (x => P x)", "b = mk", "(b (host.good 5)).n"],
            5,
        );
        assert_once(
            &[RECORD, "r = {\n  c: P<Bool> = P (host.good 5)\n  c.n\n}\nr"],
            5,
        );
        assert_once(&[LIMITED, "b = Q (host.good 5)", "b"], 5);
    }

    #[test]
    fn a_parameter_held_only_by_phantom_fields_settles_to_unit() {
        assert_once(&[RECORD, HOLDER, "(R (P (host.good 5))).p.n"], 5);
        assert_once(
            &[
                RECORD,
                "type S<U> { f: Integer -> P<U> }",
                "((S (x => P (host.good x))).f 5).n",
            ],
            5,
        );
        assert_once(
            &[
                RECORD,
                "type L<U> { p: P<U> } where self.p.n == 5",
                "(L (P (host.good 5))).p.n",
            ],
            5,
        );
        assert_once(
            &[RECORD, HOLDER, "b: R<Bool> = R (P (host.good 5))", "b.p.n"],
            5,
        );
        assert_value(
            &[RECORD, HOLDER, "b = R (P 5)", "c: R<Bool> = b", "c.p.n"],
            &int(5),
        );
    }

    #[test]
    fn a_recursive_holder_settles_its_phantom_parameter() {
        let list = "type L<U> { Cons(p: P<U>, rest: L<U>), Nil }";
        assert_once(
            &[RECORD, list, "f = l => 1", "f (Cons (P (host.good 5)) Nil)"],
            1,
        );
        // One entry, so a session declares both types at once.
        let mutual = "type A<U> { b: B<U> }\n\
                      type B<U> { Wrap(a: A<U>), Leaf(p: P<U>) }";
        assert_once(
            &[
                RECORD,
                mutual,
                "f = l => 1",
                "f (A (Leaf (P (host.good 5))))",
            ],
            1,
        );
        assert_once(
            &[
                RECORD,
                mutual,
                "(A (Leaf (P (host.good 5)))).b | { Leaf p => p.n, Wrap _ => 0 }",
            ],
            5,
        );
        // A session settles a phantom parameter on the line that leaves
        // it, so a later line cannot fix it; a used one stays open.
        let leave = ["(b, c) = (Nil, 1)", "d: L<Bool> = b", "c"];
        let [script, checked_script, session, checked_session] =
            ends_counted(&[&[RECORD, list][..], &leave].concat(), None);
        assert_eq!(script, (End::Value(int(1)), 0));
        assert_eq!(checked_script, (End::Value(int(1)), 0));
        for (end, _) in [session, checked_session] {
            assert!(
                matches!(&end, End::Diagnostics(text)
                    if text.contains("Mismatch") && text.contains("[Unit]")),
                "{end:?}"
            );
        }
        let used = "type L<U> { Cons(v: U, rest: L<U>), Nil }";
        for end in ends_counted(&[&[used][..], &leave].concat(), None) {
            assert_eq!(end, (End::Value(int(1)), 0));
        }
    }

    #[test]
    fn a_test_inside_a_nested_lambda_waits_for_its_call() {
        assert_once(
            &[
                RECORD,
                "g = x => x",
                "mk = g (x => P x)",
                "(mk (host.good 5)).n",
            ],
            5,
        );
        assert_generic_value(&[RECORD, "b = P (host.good 5)", "b.n"], "b");
        // A lambda the value calls runs its test while the value is
        // built.
        assert_generic_value(
            &[RECORD, "b = (x => P x) (host.good 5)", "b.n"],
            "b",
        );
        let curried = "mk = (x => (y => P x)) (host.good 5)";
        assert_once(&[RECORD, curried, "(mk 1).n"], 5);
        let applied = "mk = (f => f) (x => P x)";
        assert_once(&[RECORD, applied, "(mk (host.good 5)).n"], 5);
        // A local function value is not given its call's meanings, so
        // the same shapes bound in a block keep the check.
        let local =
            |lines: &[&str]| format!("r = {{\n  {}\n}}", lines.join("\n  "));
        for (outer, inner) in [
            ("", [applied, "(mk (host.good 5)).n"].as_slice()),
            (
                "",
                &["g = x => x", "mk = g (x => P x)", "(mk (host.good 5)).n"],
            ),
            ("g = x => x", &["mk = g (x => P x)", "(mk (host.good 5)).n"]),
            ("", &[curried, "(mk 1).n"]),
            (
                "g = x => x",
                &["mk = g (x => P x)", "c: P<Bool> = mk (host.good 5)", "c.n"],
            ),
        ] {
            let block = local(inner);
            let program: Vec<&str> = [RECORD, outer, &block, "r"]
                .into_iter()
                .filter(|line| !line.is_empty())
                .collect();
            assert_generic_value(&program, "mk");
        }
        assert_once(
            &[
                RECORD,
                &local(&["mk = x => P x", "(mk (host.good 5)).n"]),
                "r",
            ],
            5,
        );
    }

    #[test]
    fn a_refuted_phantom_assumption_is_computed_again() {
        // The first pass assumes `S` phantom in both parameters, which
        // reads `U` as phantom; the swap in `S<V, U>` refutes that.
        let swapped = "type S<U, V> { Mk(v: V, s: S<V, U>), End }";
        let leave = ["(b, c) = (End, 1)", "d: S<Bool, Integer> = b", "c"];
        for end in ends_counted(&[&[swapped][..], &leave].concat(), None) {
            assert_eq!(end, (End::Value(int(1)), 0));
        }
        // `B` settles while reading `A`'s refuted assumption, so it is
        // computed again with `A`.
        let mutual = "type A<U> { Mk(v: U, b: B<U>), AEnd }\n\
                      type B<U> { Wrap(a: A<U>), BEnd }";
        let leave = ["(a, b, c) = (AEnd, BEnd, 1)", "d: B<Bool> = b", "c"];
        for end in ends_counted(&[&[mutual][..], &leave].concat(), None) {
            assert_eq!(end, (End::Value(int(1)), 0));
        }
    }
}

// A source of only a doc comment has nothing to document; a session
// takes it as a script does (W3), and a doc before code still attaches.
#[test]
fn a_comment_only_source_runs_as_a_script_does() {
    assert_value(&["## only a comment"], &Value::Unit);
    assert_value(&["## only a comment", "x = 1", "x + 1"], &int(2));
    assert_value(&["## a note\nx = 1", "x + 1"], &int(2));
}

// A program's `Concat` or `Len` row is what the Prelude's `concat` and
// `len` enter for its value, called, piped or handed on as a value: the
// row's answer on every path, each checked path at its ordinary fuel.
mod written_rows {
    use super::*;

    const CONCAT: &str = "type K: Concat { n: Integer }";
    const LEN: &str = "type K: Len { n: Integer }";

    #[test]
    fn a_written_concat_row_answers_the_prelude_word() {
        for row in [
            "impl K: Concat { concat = other self => K (self.n + other.n) }",
            "impl K: Concat { concat = other self => \
             K ((host.good self.n) + other.n) }",
        ] {
            let calls = usize::from(row.contains("host"));
            for (tail, value, calls) in [
                (&["(concat (K 1) (K 2)).n"][..], int(3), calls),
                (&["(K 1 | concat (K 2)).n"], int(3), calls),
                (
                    &[
                        "ap: (K -> K -> K) -> K = g => g (K 1) (K 2)",
                        "(ap concat).n",
                    ],
                    int(3),
                    calls,
                ),
                // Text and sequences still join without a member.
                (&["\"a\" | concat \"b\""], Value::text("ab"), 0),
                (&["[1] | concat [2]"], ints(&[1, 2]), 0),
            ] {
                let mut entries = vec!["use host", CONCAT, row];
                entries.extend(tail);
                gate_g::assert_ends(&entries, None, calls, |end| {
                    *end == End::Value(value.clone())
                });
            }
        }
    }

    #[test]
    fn a_written_len_row_answers_the_prelude_word() {
        let row = "impl K: Len { len = self => 7 }";
        for (tail, value) in [
            (&["Just (K 1) | map len"][..], None),
            (&["[K 1] | map len"], Some(ints(&[7]))),
            (&["len (K 1)"], Some(int(7))),
            (
                &["ap: (K -> Integer) -> Integer = g => g (K 1)", "ap len"],
                Some(int(7)),
            ),
        ] {
            let mut entries = vec!["use host", LEN, row];
            entries.extend(tail);
            gate_g::assert_ends(&entries, None, 0, |end| {
                value.as_ref().map_or_else(
                    // `Just 7`: the session's meaning index differs.
                    || {
                        matches!(end, End::Value(Value::Record(record))
                            if record.constructor == 0
                                && record.fields == [int(7)])
                    },
                    |value| end == &End::Value(value.clone()),
                )
            });
        }
    }

    #[test]
    fn an_impure_concat_row_is_refused_in_a_limit_test() {
        let entries = |concat: &str, test: &str| {
            vec![
                String::from("use host"),
                String::from(CONCAT),
                format!("impl K: Concat {{ concat = other self => {concat} }}"),
                String::from("cc: (K -> K -> K) -> Integer -> Integer = g n => (g (K n) (K 1)).n"),
                format!("type Gate: Integer where {test}"),
                String::from("f: Gate -> Integer = n => n"),
                String::from("n = host.good 9"),
                String::from("f n"),
            ]
        };
        for test in [
            "(cc concat self) > 0",
            "(concat (K self) (K 1)).n > 0",
            "(K self | concat (K 1)).n > 0",
        ] {
            let refused = entries("K ((host.good self.n) + other.n)", test);
            let refused: Vec<&str> =
                refused.iter().map(String::as_str).collect();
            assert_diagnostic(&refused, &["a limit test must be pure"]);
            let kept = entries("K (self.n + other.n)", test);
            let kept: Vec<&str> = kept.iter().map(String::as_str).collect();
            for (end, calls) in ends_counted(&kept, None) {
                assert_eq!((end, calls), (End::Value(int(9)), 1), "{kept:?}");
            }
        }
    }
}

// A `Vec` of a host opaque type runs alike on every path: an opaque
// value holds no callable code can apply, so a reader needs no source.
// A walk over it still selects its row by the tag the Host built, so the
// checked paths keep refusing one.
mod vec_opaque {
    use super::*;

    fn header(rows: &str) -> Declarations {
        let mut declarations = Declarations::new();
        declarations
            .module(
                "host",
                &format!(
                    "pub type P\n\
                     impl P: Read {{ read: String -> Result<Self, ParseError> }}\n\
                     {rows}\n\
                     pub take: P -> String\npub mk: Integer -> P"
                ),
            )
            .unwrap();
        declarations
    }

    const SHOW: &str = "impl P: Show { show: (self: Self) -> String }";
    const WRITTEN_ORD: &str = "impl P: Eq { eq: Self -> (self: Self) -> Bool \
                               = other self => True }\n\
                               impl P: Ord { cmp: Self -> (self: Self) \
                               -> Ordering = other self => Equal }";

    #[test]
    fn a_vec_of_a_host_opaque_type_runs_on_every_path() {
        let p = r#"p: host.P = "a""#;
        for (entries, value, calls) in [
            (vec![p, "[p] | len"], int(1), 1),
            (
                vec![p, "f: host.P -> Integer = q => [q] | len", "f p"],
                int(1),
                1,
            ),
            (
                vec![p, "[p] | map host.take"],
                Value::Seq(Rc::new(vec![Value::text("a")])),
                2,
            ),
        ] {
            for (path, end) in
                ["script", "checked script", "session", "checked session"]
                    .iter()
                    .zip(ends_counted_with_header(&entries, None, || {
                        header(SHOW)
                    }))
            {
                assert_eq!(
                    end,
                    (End::Value(value.clone()), calls),
                    "{path}: {entries:?}"
                );
            }
        }
    }

    #[test]
    fn a_walk_into_a_host_opaque_type_stays_refused() {
        let p = r#"p: host.P = "a""#;
        let written_show =
            "impl P: Show { show: (self: Self) -> String = self => take self }";
        let written_sum = "impl P: Add { add: Self -> (self: Self) -> Self \
                           = other self => self }\n\
                           impl P: Zero { zero: Self = mk 0 }";
        // `len` selects its written row by the tag too.
        let written_len =
            "impl P: Len { len: (self: Self) -> Natural = self => 7 }";
        // `sort` orders its keys by their tags, not by `P`'s `cmp` row.
        let written_ord = WRITTEN_ORD;
        for (rows, walk) in [
            (SHOW, vec![p, "[p] | show"]),
            (SHOW, vec![p, "[p] | map show"]),
            (written_show, vec![p, "[p] | show"]),
            (written_show, vec![p, "[p] | map show"]),
            (written_sum, vec![p, "s = [p] | sum", "1"]),
            (written_len, vec![p, "len p"]),
            (written_len, vec![p, "[p] | map len"]),
            (written_ord, vec![p, "[host.mk 2, host.mk 1] | sort | len"]),
            // A derived walk meets whatever the Host built at `Q`.
            (
                "pub type Q: Show\npub launder: a -> Q",
                vec![p, "[host.launder [1]] | show"],
            ),
        ] {
            let [script, checked_script, session, checked_session] =
                ends_counted_with_header(&walk, None, || header(rows));
            for (path, (end, _)) in [("script", script), ("session", session)] {
                assert!(
                    matches!(end, End::Value(_)),
                    "{path}: {walk:?} {rows:?}: {end:?}"
                );
            }
            for (path, (end, calls), expected) in [
                ("checked script", checked_script, 0),
                ("checked session", checked_session, 1),
            ] {
                assert!(
                    matches!(&end, End::Refused(refusal)
                        if refusal.starts_with("Incomplete")),
                    "{path}: {walk:?} {rows:?}: {end:?}"
                );
                assert_eq!(calls, expected, "{path}: {walk:?} {rows:?}");
            }
        }
    }

    /// A Host may not hand a script's record back as its opaque `P`,
    /// bare or packed to a claim other than `P`: the reply fit refuses
    /// it, so no walk can select the record's rows by its tag where `P`
    /// names none. The ordinary machine Faults at the call, the checked
    /// one refuses the reply, each after the one call, on the plain fit
    /// and on the resource-charging one alike.
    #[test]
    fn a_script_record_does_not_fit_a_host_opaque_reply() {
        for resource in ["", "pub type resource Handle\npub h: Handle\n"] {
            a_script_record_does_not_fit_a_host_opaque_reply_under(resource);
        }
    }

    fn a_script_record_does_not_fit_a_host_opaque_reply_under(resource: &str) {
        let rows = format!(
            "{resource}{SHOW}\n{WRITTEN_ORD}\n\
             impl P: Len {{ len: (self: Self) -> Natural = self => 7 }}\n\
             pub type R {{ pub x: Integer }}\n\
             pub launder: a -> P\npub secret: Integer -> Integer"
        );
        let k = "type K: Ord & Show & Len { n: Integer }\n\
                 impl K: Eq { eq = other self => True }\n\
                 impl K: Ord { cmp = other self => { x = host.secret 8\nEqual } }\n\
                 impl K: Show { show = self => \"k\" }\n\
                 impl K: Len { len = self => 9 }";
        let laundered = "q = host.launder (K 1)";
        // A checked script still refuses a walk over `P` before it runs.
        for (entries, walk) in [
            (vec![k, laundered], false),
            (vec![k, "q = host.launder (2, [K 1])"], false),
            // Script and session disagreed here: K's row by tag, or a
            // Fault for a row the session's `P` lacks.
            (vec![k, laundered, "[q] | show"], true),
            (vec![k, laundered, "len q"], true),
            // The checked session admitted this sort at another fuel.
            (vec![k, laundered, "[q, q] | sort | len"], true),
            // Packed to a Prelude claim first, the record ran its own
            // rows at `P` on the ordinary paths.
            (vec![k, "x: Show = K 1", "q = host.launder x"], false),
            (
                vec![k, "x: Show = K 1", "q = host.launder x", "show q"],
                true,
            ),
            (vec![k, "x: Len = K 1", "q = host.launder x", "len q"], true),
            (
                vec![
                    k,
                    "x: Ord = K 1",
                    "q = host.launder x",
                    "[q, q] | sort | len",
                ],
                true,
            ),
        ] {
            let ends =
                super::gate_g::ends_with(&entries, None, || header(&rows));
            for (path, (end, calls, _)) in
                ["script", "checked script", "session", "checked session"]
                    .iter()
                    .zip(ends)
            {
                let (refused, made) = match *path {
                    "checked script" if walk => (
                        matches!(&end, End::Refused(r)
                            if r.starts_with("Incomplete")),
                        0,
                    ),
                    "checked script" | "checked session" => (
                        matches!(&end, End::Refused(r) if r == "InvalidReply"),
                        1,
                    ),
                    _ => (
                        matches!(&end, End::Fault(f)
                            if f.contains("the reply is not a P")),
                        1,
                    ),
                };
                assert!(refused, "{path}: {entries:?}: {end:?}");
                assert_eq!(calls, made, "{path}: {entries:?}");
            }
        }
        // What the Host can build still fits: a Prelude record, its own
        // record, a scalar.
        for value in ["Just 1", "host.R 1", "3"] {
            let entries = [format!("q = host.launder ({value})"), "1".into()];
            let entries: Vec<&str> =
                entries.iter().map(String::as_str).collect();
            let ends =
                super::gate_g::ends_with(&entries, None, || header(&rows));
            for (path, end) in
                ["script", "checked script", "session", "checked session"]
                    .iter()
                    .zip(&ends)
            {
                assert_eq!(end.0, End::Value(int(1)), "{path}: {entries:?}");
                assert_eq!(end.1, 1, "{path}: {entries:?}");
            }
            assert_eq!(ends[0].2, ends[1].2, "{entries:?}");
            assert_eq!(ends[2].2, ends[3].2, "{entries:?}");
        }
    }
}

// 01.2 gate f: a global read before the line that stores it ran to its
// end, and a written `Items` claim at a prelude list function, end in a
// diagnostic or a Fault on every path, never a crash.
mod gate_f {
    use super::*;

    const UNSET: &str =
        "has no value: the line that stores it did not run to its end";
    const WRITTEN: &str =
        "a written `Items` value reached a prelude list function";
    const BAG: [&str; 2] = [
        "type Bag<T>: Items<T> { value: T }",
        "impl Bag<T>: Items<T> { fold = seed f self => f seed self.value }",
    ];

    /// Every path Faults with `message` at `span` of the program's text,
    /// each checked path at its ordinary twin's fuel.
    #[track_caller]
    fn assert_fault(entries: &[&str], message: &str, span: Option<&str>) {
        let located = span.map(|read| {
            let text = entries.join("\n");
            let start = text.rfind(read).unwrap();
            let end = start + read.len();
            format!("span: Span {{ start: {start}, end: {end} }}")
        });
        super::gate_g::assert_ends(entries, None, 0, |end| {
            matches!(end, End::Fault(fault) if fault.contains(message)
                && located.as_ref().is_none_or(|at| fault.contains(at)))
        });
    }

    #[test]
    fn an_impl_member_reading_a_value_bound_below_its_use_faults() {
        // Use, then the value binding, then the impl naming it: the
        // read is checked, but runs before `k` is stored.
        for program in [
            "type P {}\ny = P.id 1\nk = \"s\"\nimpl P { id = x => k }\ny",
            "type P {}\ny = P.n\nk = 1\nimpl P { n = k }\ny",
        ] {
            assert_fault(&[program], &format!("`k` {UNSET}"), Some("k"));
        }
    }

    #[test]
    fn a_session_line_after_one_that_ended_early_faults_reading_its_name() {
        let entries = ["m: Maybe<Integer> = Nothing", "Just x = m", "x"];
        let ends = super::gate_g::ends(&entries, None);
        // A script ends at the failed binding with its failure value.
        for (end, _, _) in &ends[..2] {
            assert!(matches!(end, End::Value(_)), "{end:?}");
        }
        for (end, _, _) in &ends[2..] {
            assert!(
                matches!(end, End::Fault(fault)
                    if fault.contains(&format!("`x` {UNSET}"))),
                "{end:?}"
            );
        }
        assert_eq!(ends[0].2, ends[1].2);
        assert_eq!(ends[2].2, ends[3].2);
    }

    /// Each prelude list function over `xs`, the meaning it gives, and
    /// a `Bag` it can walk.
    const WORDS: [(&str, &str, &str, &str); 18] = [
        ("fold 0 (n x => n + x)", "Integer", "Integer", "2"),
        ("filter (x => True)", "Integer", "Vec<Integer>", "2"),
        ("first", "Integer", "Maybe<Integer>", "2"),
        ("head", "Integer", "Integer", "2"),
        ("take 1", "Integer", "Vec<Integer>", "2"),
        ("drop 1", "Integer", "Vec<Integer>", "2"),
        ("last", "Integer", "Maybe<Integer>", "2"),
        ("nth 0", "Integer", "Maybe<Integer>", "2"),
        ("reverse", "Integer", "Vec<Integer>", "2"),
        ("enumerate", "Integer", "Vec<Natural * Integer>", "2"),
        ("sum", "Integer", "Integer", "2"),
        ("count", "Integer", "Vec<Count<Integer>>", "2"),
        ("sort", "Integer", "Vec<Integer>", "2"),
        ("sort -by (x => 0 - x)", "Integer", "Vec<Integer>", "2"),
        ("zip [1]", "Integer", "Vec<Integer * Integer>", "2"),
        ("flatten", "Vec<Integer>", "Vec<Integer>", "([1] | take 1)"),
        (
            "collect",
            "Result<Integer, String>",
            "Result<Vec<Integer>, String>",
            "(Ok 1)",
        ),
        ("join \",\"", "String", "String", "\"a\""),
    ];

    #[test]
    fn a_prelude_list_function_over_a_written_items_claim_is_refused() {
        for (call, _, _, element) in WORDS {
            let word = call.split(' ').next().unwrap();
            let line = format!("(Bag {element}) | {call}");
            assert_diagnostic(
                &[BAG[0], BAG[1], &line],
                &[
                    "prelude list functions run over arrays, Vec and Deque",
                    &format!("`Bag`'s written `Items` claim is not walked by `{word}`"),
                ],
            );
        }
        // `zip` over a written claim on its other side.
        assert_diagnostic(
            &[BAG[0], BAG[1], "[1] | zip (Bag 2)"],
            &["not walked by `zip`"],
        );
    }

    #[test]
    fn a_written_items_claim_through_a_generic_function_faults() {
        for (call, element, result, value) in WORDS {
            let walk = format!(
                "walk: Items<{element}> c => c -> {result} = xs => xs | {call}"
            );
            assert_fault(
                &[BAG[0], BAG[1], &walk, &format!("walk (Bag {value})")],
                WRITTEN,
                None,
            );
        }
    }

    #[test]
    fn the_items_member_and_sequences_still_walk() {
        assert_value(
            &[BAG[0], BAG[1], "(Bag 2).fold 0 (n x => n + x)"],
            &int(2),
        );
        for over in ["[1, 2]", "v", "d"] {
            assert_value(
                &[
                    "v: Vec<Integer> = [1, 2]",
                    "d: Deque<Integer> = [1, 2]",
                    &format!("({over} | fold 0 (a b => a + b)) + ({over} | take 1 | sum)"),
                ],
                &int(4),
            );
        }
    }
}

// A global callable read after a native call on the same line: the call
// entered every written row it runs, none of which writes the global, so
// each checked path runs it at its ordinary twin's fuel. A written row
// the call does not enter keeps the checked paths refused.
mod global_after_native {
    use super::*;

    const TABLE: [&str; 4] = [
        "type Row { x: I64, sq: I64 }",
        "table: Vec<Row> = [Row 10 100, Row 20 400, Row 30 900, Row 40 1600]",
        "score: I64 -> Natural -> I64 = k t => \
         table | filter (r => r.x > t) | map (r => r.sq * k) | sum",
        "doubled = score 2",
    ];
    const KEY: &str = "type K: Ord { n: Integer }\n\
                       impl K: Ord { cmp = self other => \
                       if self.n < other.n { Less } else { Greater } }";
    const SORTED: &str = "(xs | sort --by key | { [a, b, c] => \
                          a * 100 + b * 10 + c, _ => 0 }) + (f (inc 1))";

    fn sorted<'a>(key: &[&'a str]) -> Vec<&'a str> {
        let mut entries = vec![
            KEY,
            "inc: Integer -> Integer = x => x + 1",
            "xs: Vec<Integer> = [3, 1, 2]",
            "step: (Integer -> Integer) -> Integer -> (Integer -> Integer) \
             = acc item => acc",
            "f: Integer -> Integer = xs | fold (x => x + 10) step",
        ];
        entries.extend(key);
        entries.push(SORTED);
        entries
    }

    #[test]
    fn a_global_callable_read_after_a_native_call_runs() {
        for (line, value) in [
            (
                "(table | filter (r => r.x > 15) | map (r => r.sq) | sum, \
                 doubled 15)",
                (2900, 5800),
            ),
            ("(doubled 15, doubled 25)", (5800, 5000)),
        ] {
            let mut entries = TABLE.to_vec();
            entries.push(line);
            let value = Value::Tuple(Rc::new(vec![int(value.0), int(value.1)]));
            gate_g::assert_ends(&entries, None, 0, |end| {
                *end == End::Value(value.clone())
            });
        }
        let entries = sorted(&[
            "type W: Ord { inner: K }",
            "key: Integer -> W = x => W (K x)",
        ]);
        gate_g::assert_ends(&entries, None, 0, |end| {
            *end == End::Value(int(135))
        });
    }

    #[test]
    fn a_written_row_the_native_does_not_enter_stays_refused() {
        let entries = sorted(&[
            "type W: Ord { items: Vec<K> }",
            "key: Integer -> W = x => { items: Vec<K> = [K x]\nW items }",
        ]);
        let [script, checked_script, session, checked_session] =
            gate_g::ends(&entries, None);
        assert_eq!(script.0, End::Value(int(135)));
        assert_eq!(session.0, End::Value(int(135)));
        for end in [checked_script.0, checked_session.0] {
            assert!(
                matches!(&end, End::Refused(r) if r.starts_with("Incomplete")),
                "{end:?}"
            );
        }
    }

    /// The sorted key's written `cmp` row reads a global, asks the host,
    /// or forces `f`'s own initializer inside the sort.
    #[test]
    fn a_written_cmp_row_with_effects_runs_or_is_refused() {
        for (global, cmp, calls, early) in [
            (
                "g: Integer = xs | fold 0 (a b => a + b)",
                "self.n + g < other.n + g",
                0,
                false,
            ),
            (
                "g: Integer = host.good 0",
                "self.n + g < other.n + g",
                1,
                false,
            ),
            ("g: Integer = 0", "(host.good self.n) < other.n", 3, false),
            // The script stores `f` inside the sort; the checked script
            // refuses that read before its store. A session stored `f`
            // on an earlier line.
            ("g: Integer = 0", "(f self.n) < (f other.n)", 0, true),
        ] {
            let key = format!(
                "type K: Ord {{ n: Integer }}\nimpl K: Ord {{ cmp = self other \
                 => if {cmp} {{ Less }} else {{ Greater }} }}"
            );
            let mut entries = sorted(&[
                global,
                "type W: Ord { inner: K }",
                "key: Integer -> W = x => W (K x)",
            ]);
            // `K`'s row names `global` and `f`, so it follows them.
            entries.remove(0);
            entries.insert(entries.len() - 3, &key);
            entries.insert(0, "use host");
            let ends = gate_g::ends(&entries, None);
            for (path, (end, made, charged)) in
                ["script", "checked script", "session", "checked session"]
                    .iter()
                    .zip(&ends)
            {
                if early && *path == "checked script" {
                    assert!(
                        matches!(end, End::Refused(r)
                            if r.starts_with("Incomplete")),
                        "{cmp}: {end:?}"
                    );
                    continue;
                }
                assert_eq!(*end, End::Value(int(135)), "{path}: {cmp}");
                assert_eq!(*made, calls, "{path}: {cmp}");
                let twin = if path.contains("script") { 0 } else { 2 };
                assert_eq!(*charged, ends[twin].2, "{path}: {cmp}");
            }
        }
    }
}

/// `sort`'s Prelude default `by = (x => x)` runs at the script's
/// own generic type, which it names as the script does, never as a
/// `prelude` meaning of that label (one undeclared, or the
/// Prelude's own `Ordering`, whose layout a written `by` met).
#[test]
fn a_prelude_default_at_a_generic_script_type_runs_on_every_path() {
    for (ty, rows, values) in [
        ("B<T>", "B<a>", "B 2, B 1"),
        ("B<T, U>", "B<a, b>", "B 2 \"a\", B 1 \"b\""),
        ("Ordering<T>", "Ordering<a>", "Ordering 2, Ordering 1"),
    ] {
        let fields = if ty.contains(',') {
            "v: T, w: U"
        } else {
            "v: T"
        };
        let declaration = format!("type {ty}: Ord {{ {fields} }}");
        let eq = format!("impl {rows}: Eq {{ eq = other self => True }}");
        let ord = format!("impl {rows}: Ord {{ cmp = other self => Equal }}");
        for walk in ["sort", "sort -by (x => x)"] {
            let line = format!("[{values}] | {walk} | len");
            gate_g::assert_ends(
                &[&declaration, &eq, &ord, &line],
                None,
                0,
                |end| *end == End::Value(int(2)),
            );
        }
    }
}
