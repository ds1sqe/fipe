//! `Offer::function`: a Rust function compared with its declaration when the
//! offer is built, and run.
use fipe::{
    admit::{
        CheckedDeclaration, CheckedDeclarations, CheckedMachine, Executable,
        ExternalCall, HandlerMismatch, HostValue, Limits, Offer, OfferLimits,
        Offers, ProducerLimits, RunError, RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    hir,
    mir::Terminator,
    resolve::Origin,
    types::Type,
    value::{Record, Value},
    vm::{Frame, Machine},
};
use std::rc::Rc;

const HEADER: &str = "\
pub type Small: Integer where self < 10
pub type Yes: Bool where self
pub type Name: String where self.len > 0
pub type Ratio: F64 where self < 1.0
pub type Entry { pub name: String, pub size: Integer }
pub zero: () -> ()
pub version: String
pub one: Integer -> Integer
pub two: (n: Integer) -> (upper: Bool = False) -> String
pub three: (s: String) -> (x: F64) -> (up: Bool = False) -> F64
pub four: Integer -> Integer -> Integer -> Integer -> Integer
pub five: Integer -> Integer -> Integer -> Integer -> Integer -> Integer
pub half: F64 -> F64
pub flip: (on: Bool = False) -> Bool
pub small: U8 -> Small
pub yes: (on: Yes = True) -> Yes
pub name: Name -> Name
pub ratio: Ratio -> Ratio
pub entry: Entry -> Entry
pub echo: a -> a
pub names: () -> Vec<String>
pub make: Integer -> (Integer -> Integer)";

type Row = Offer<'static, usize, Reply>;

fn declarations(header: &str) -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("h", header).unwrap();
    declarations
}

fn checked(header: &str) -> CheckedDeclarations {
    CheckedDeclarations::check(&declarations(header), &[], Limits::default())
        .unwrap()
}

fn get(checked: &CheckedDeclarations, name: &str) -> CheckedDeclaration {
    let at = checked
        .members()
        .iter()
        .position(|source| source.member.name == name)
        .unwrap();
    checked.declaration(at).unwrap()
}

/// A host's own record.
struct Entry {
    name: String,
    size: i64,
}

impl HostValue for Entry {
    fn declared() -> Type {
        Type::named(Origin::Host("h".into()), "Entry", vec![])
    }
    fn from_value(value: &Value) -> Result<Self, String> {
        let Value::Record(record) = value else {
            return Err("not an entry".into());
        };
        Ok(Self {
            name: HostValue::from_value(&record.fields[0])?,
            size: HostValue::from_value(&record.fields[1])?,
        })
    }
    fn into_value(self, ty: &hir::Type) -> Result<Value, String> {
        let hir::Type::Meaning { index, .. } = ty else {
            return Err("not an entry".into());
        };
        Ok(Value::Record(Rc::new(Record {
            meaning: *index,
            constructor: 0,
            fields: vec![Value::text(&self.name), Value::Int(self.size)],
        })))
    }
}

/// A host type that states a function type.
struct Step;

impl HostValue for Step {
    fn declared() -> Type {
        Type::function(i64::declared(), i64::declared())
    }
    fn from_value(_: &Value) -> Result<Self, String> {
        Ok(Self)
    }
    fn into_value(self, _: &hir::Type) -> Result<Value, String> {
        Err("no value".into())
    }
}

fn rows(checked: &CheckedDeclarations) -> Vec<Row> {
    let get = |name| get(checked, name);
    [
        Offer::function(get("zero"), |calls: &mut usize, (): ()| {
            *calls += 1;
            Ok(())
        }),
        Offer::function(get("version"), |_: &mut usize| Ok(String::from("1"))),
        Offer::function(get("one"), |_: &mut usize, n: i64| {
            if n < 0 {
                return Err(format!("no line {n}"));
            }
            Ok(n)
        }),
        Offer::function(get("two"), |_: &mut usize, n: i64, upper: bool| {
            Ok(format!("{n} {upper}"))
        }),
        Offer::function(
            get("three"),
            |_: &mut usize, text: String, x: f64, up: bool| {
                Ok(if up { x } else { f64::from(text == "a") })
            },
        ),
        Offer::function(
            get("four"),
            |_: &mut usize, a: i64, b: i64, c: i64, d: i64| {
                Ok(a * 1000 + b * 100 + c * 10 + d)
            },
        ),
        Offer::function(get("half"), |_: &mut usize, x: f64| {
            Ok(if x == 0.0 {
                f64::NAN
            } else if x < 0.0 {
                f64::INFINITY
            } else {
                x / 2.0
            })
        }),
        Offer::function(get("flip"), |_: &mut usize, b: bool| Ok(!b)),
        Offer::function(get("small"), |_: &mut usize, n: i64| Ok(n)),
        Offer::function(get("yes"), |_: &mut usize, b: bool| Ok(b)),
        Offer::function(get("name"), |_: &mut usize, s: String| Ok(s + "!")),
        Offer::function(get("ratio"), |_: &mut usize, x: f64| Ok(x / 2.0)),
        Offer::function(get("entry"), |_: &mut usize, e: Entry| {
            Ok(Entry {
                name: e.name + "!",
                size: e.size + 1,
            })
        }),
    ]
    .into_iter()
    .map(Result::unwrap)
    .collect()
}

fn offers(
    checked: CheckedDeclarations,
    rows: Vec<Row>,
) -> Rc<Offers<'static, usize, Reply>> {
    Rc::new(Offers::new(checked, rows, OfferLimits::default()).unwrap())
}

/// What a script ends with: its value, or the reason of its fault.
fn run(
    header: &str,
    offers: &Rc<Offers<'static, usize, Reply>>,
    text: &str,
    at_call: bool,
) -> String {
    let code = Executable::check_script(
        &format!("use h\n{text}"),
        "main",
        vec![],
        &declarations(header),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap_or_else(|| panic!("{text} has diagnostics"));
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(Rc::clone(offers), Some(1_000_000));
    if at_call {
        machine = machine.at_call();
    }
    let mut host = 0;
    let refused = |error: RunError| -> ! {
        panic!("{text}, at_call {at_call}: {}", error.diagnostic())
    };
    let mut outcome = machine
        .run(&code, limits)
        .unwrap_or_else(|error| refused(error));
    while let Outcome::Request(_) = outcome {
        let (call, reply) = machine
            .dispatch(&mut host, limits)
            .unwrap_or_else(|error| refused(error))
            .into_parts();
        outcome = machine
            .reply(&call, reply, limits)
            .unwrap_or_else(|error| refused(error));
    }
    let Outcome::Done(result) = outcome else {
        unreachable!("all requests were answered")
    };
    match result {
        Ok(value) => format!("{value:?}"),
        Err(fault) => format!("{:?}", fault.reason),
    }
}

fn shown(value: &Value) -> String {
    format!("{value:?}")
}

fn fault(text: &str) -> String {
    format!("Host({text:?})")
}

#[test]
fn a_function_runs_with_its_types() {
    let checked = checked(HEADER);
    let rows = rows(&checked);
    assert!(rows[..12]
        .iter()
        .all(|row| row.transport() == Transport::Scalar));
    assert_eq!(rows[12].transport(), Transport::Value);
    let offers = offers(checked, rows);
    for (text, expected) in [
        ("h.zero ()", shown(&Value::Unit)),
        ("h.version", shown(&Value::text("1"))),
        ("h.one 9223372036854775807", shown(&Value::Int(i64::MAX))),
        ("h.one 0", shown(&Value::Int(0))),
        ("h.one (0 - 1)", fault("no line -1")),
        (
            "h.one 9223372036854775808",
            fault("an integer does not fit 64 bits"),
        ),
        (
            "h.one (0 - 9223372036854775809)",
            fault("an integer does not fit 64 bits"),
        ),
        // The least `Integer` of 64 bits arrives, and the handler names it.
        (
            "h.one (0 - 9223372036854775808)",
            fault("no line -9223372036854775808"),
        ),
        ("h.two 1", shown(&Value::text("1 false"))),
        ("h.two 2 -upper", shown(&Value::text("2 true"))),
        ("h.three \"a\" 0.5", shown(&Value::F64(1.0))),
        ("h.three \"a\" 0.5 -up", shown(&Value::F64(0.5))),
        ("h.four 1 2 3 4", shown(&Value::Int(1234))),
        ("h.half 3.0", shown(&Value::F64(1.5))),
        ("h.half 0.0", fault("NaN is not a finite number")),
        ("h.half (0.0 - 1.0)", fault("inf is not a finite number")),
        ("h.small 3", shown(&Value::Int(3))),
        ("h.name \"a\"", shown(&Value::text("a!"))),
        ("h.ratio 0.5", shown(&Value::F64(0.25))),
        (
            "(h.entry (h.Entry { name: \"a\", size: 1 })).size",
            shown(&Value::Int(2)),
        ),
    ] {
        assert_eq!(run(HEADER, &offers, text, false), expected, "{text}");
        assert_eq!(run(HEADER, &offers, text, true), expected, "{text}");
    }
    // A `Bool` reply is built from the call's result type, and a `Bool`
    // argument arrives as it was given.
    for (text, expected) in [
        ("show h.flip", "True"),
        ("show (h.flip -on)", "False"),
        ("show h.yes", "True"),
        ("show ((h.flip -on) == h.yes)", "False"),
    ] {
        for at_call in [false, true] {
            assert_eq!(
                run(HEADER, &offers, text, at_call),
                shown(&Value::text(expected)),
                "{text}"
            );
        }
    }
    // The program's own check of a limit, as for any handler.
    let over = run(HEADER, &offers, "h.small 200", false);
    assert!(over.contains("200") && !over.starts_with("Host("), "{over}");
}

/// The text of a refused offer.
fn text(row: Result<Row, HandlerMismatch>) -> String {
    let error = row.err().expect("refused");
    assert_eq!(
        error.entry().label().to_string(),
        "error[ADM037] admission.handler-type"
    );
    error.to_string()
}

fn expected(member: &str, declared: &str, handler: &str) -> String {
    format!(
        "`{member}` is declared `{declared}`, but its handler is \
         `{handler}`; change one of the two, or use `Offer::new`"
    )
}

#[test]
fn a_function_of_other_types_is_refused() {
    let checked = checked(HEADER);
    let get = |name| get(&checked, name);
    let two = "Integer -> Bool -> String";
    // Too few, too many, swapped and a wrong result.
    assert_eq!(
        text(Offer::function(get("two"), |_: &mut usize, _: i64| Ok(
            String::new()
        ))),
        expected("two", two, "Integer -> String")
    );
    assert_eq!(
        text(Offer::function(
            get("two"),
            |_: &mut usize, _: i64, _: bool, _: i64| Ok(String::new())
        )),
        expected("two", two, "Integer -> Bool -> Integer -> String")
    );
    assert_eq!(
        text(Offer::function(
            get("two"),
            |_: &mut usize, _: bool, _: i64| Ok(String::new())
        )),
        expected("two", two, "Bool -> Integer -> String")
    );
    assert_eq!(
        text(Offer::function(
            get("two"),
            |_: &mut usize, _: i64, _: bool| Ok(())
        )),
        expected("two", two, "Integer -> Bool -> ()")
    );
    // `() -> T` and a member that is no function are not the same.
    assert_eq!(
        text(Offer::function(get("version"), |_: &mut usize, (): ()| Ok(
            String::new()
        ))),
        expected("version", "String", "() -> String")
    );
    assert_eq!(
        text(Offer::function(get("zero"), |_: &mut usize| Ok(()))),
        expected("zero", "() -> ()", "()")
    );
    assert_eq!(
        text(Offer::function(get("echo"), |_: &mut usize, n: i64| Ok(n))),
        expected("echo", "a -> a", "Integer -> Integer")
    );
    assert_eq!(
        text(Offer::function(
            get("entry"),
            |_: &mut usize, s: String| Ok(s)
        )),
        expected("entry", "Entry -> Entry", "String -> String")
    );
    assert_eq!(
        text(Offer::function(get("names"), |_: &mut usize, (): ()| Ok(
            String::new()
        ))),
        expected("names", "() -> Vec<String>", "() -> String")
    );
}

#[test]
fn a_limit_is_stripped_and_every_arrow_is_an_argument() {
    let checked = checked(HEADER);
    let get = |name| get(&checked, name);
    // A limited type is the type below it and no other.
    for (name, declared) in [
        ("yes", "Yes -> Yes"),
        ("name", "Name -> Name"),
        ("ratio", "Ratio -> Ratio"),
        ("small", "U8 -> Small"),
    ] {
        assert_eq!(
            text(Offer::function(get(name), |_: &mut usize, (): ()| Ok(()))),
            expected(name, declared, "() -> ()")
        );
    }
    // A function that returns a function: the call passes both arguments,
    // so neither form of one Rust argument fits.
    let make = "Integer -> Integer -> Integer";
    assert_eq!(
        text(Offer::function(get("make"), |_: &mut usize, n: i64| Ok(n))),
        expected("make", make, "Integer -> Integer")
    );
    assert_eq!(
        text(Offer::function(get("make"), |_: &mut usize, _: i64| Ok(
            Step
        ))),
        expected("make", make, make)
    );
    assert!(Offer::<usize, Reply>::function(
        get("make"),
        |_: &mut usize, n: i64, _: i64| Ok(n)
    )
    .is_ok());
    assert_eq!(
        text(Offer::function(
            get("five"),
            |_: &mut usize, a: i64, _: i64, _: i64, _: i64| Ok(a)
        )),
        expected(
            "five",
            "Integer -> Integer -> Integer -> Integer -> Integer -> Integer",
            "Integer -> Integer -> Integer -> Integer -> Integer"
        )
    );
}

#[test]
fn a_host_type_with_a_prelude_name_is_another_type() {
    let header = "\
pub type String { pub len: Integer }
pub take: String -> ()";
    let checked = checked(header);
    let error = Offer::<usize, Reply>::function(
        get(&checked, "take"),
        |_: &mut usize, _: std::string::String| Ok(()),
    )
    .err()
    .expect("refused");
    assert_eq!(
        error.to_string(),
        "`take` is declared `h.String -> ()`, but its handler is \
         `prelude.String -> ()`; change one of the two, or use `Offer::new`"
    );
}

/// A host's record of one `Integer`, named `String` or `R`.
struct One<const AS_STRING: bool>(Value);

impl<const AS_STRING: bool> HostValue for One<AS_STRING> {
    fn declared() -> Type {
        let name = if AS_STRING { "String" } else { "R" };
        Type::named(Origin::Host("h".into()), name, vec![])
    }
    fn from_value(value: &Value) -> Result<Self, std::string::String> {
        Ok(Self(value.clone()))
    }
    fn into_value(self, ty: &hir::Type) -> Result<Value, std::string::String> {
        let hir::Type::Meaning { index, .. } = ty else {
            return Err("not a record".into());
        };
        let Value::Record(record) = self.0 else {
            return Err("not a record".into());
        };
        Ok(Value::Record(Rc::new(Record {
            meaning: *index,
            constructor: 0,
            fields: record.fields.clone(),
        })))
    }
}

#[test]
fn a_host_type_at_any_place_takes_the_value_transport() {
    let header = "\
pub type R { pub v: Integer }
pub type String { pub v: Integer }
pub mk: Integer -> R
pub rd: R -> Integer
pub f: String -> String";
    let checked = checked(header);
    let rows = [
        // A host type as the result alone.
        Offer::function(get(&checked, "mk"), |_: &mut usize, n: i64| {
            Ok(One::<false>(Value::Record(Rc::new(Record {
                meaning: 0,
                constructor: 0,
                fields: vec![Value::Int(n)],
            }))))
        }),
        // A host type as an argument alone.
        Offer::function(get(&checked, "rd"), |_: &mut usize, r: One<false>| {
            match r.0 {
                Value::Record(record) => i64::from_value(&record.fields[0]),
                _ => Err("not a record".into()),
            }
        }),
        // A host type with the name of a prelude type.
        Offer::function(get(&checked, "f"), |_: &mut usize, s: One<true>| {
            Ok(s)
        }),
    ]
    .into_iter()
    .map(Result::unwrap)
    .collect();
    let offers = offers(checked, rows);
    for (text, expected) in [
        ("(h.mk 1).v", 1),
        ("h.rd (h.R { v: 2 })", 2),
        ("(h.f (h.String { v: 3 })).v", 3),
    ] {
        for at_call in [false, true] {
            assert_eq!(
                run(header, &offers, text, at_call),
                shown(&Value::Int(expected)),
                "{text}, at_call {at_call}"
            );
        }
    }
}

#[test]
fn a_function_and_a_handler_of_values_serve_one_script() {
    let header = "pub double: Integer -> Integer\npub next: Integer -> Integer";
    let checked = checked(header);
    let rows = vec![
        Offer::function(get(&checked, "double"), |_: &mut usize, n: i64| {
            Ok(n * 2)
        })
        .unwrap(),
        Offer::new(
            get(&checked, "next"),
            Transport::Scalar,
            |_: &mut usize, call| {
                let [Value::Int(n)] = call.arguments() else {
                    return Reply::Value(Err("one Integer".into()));
                };
                Reply::Value(Ok(Value::Int(n + 1)))
            },
        ),
    ];
    let offers = offers(checked, rows);
    assert_eq!(
        run(header, &offers, "h.next (h.double 20)", false),
        shown(&Value::Int(41))
    );
}

#[test]
fn an_external_engine_reaches_a_function() {
    let checked = checked(HEADER);
    let rows = rows(&checked);
    let offers = offers(checked, rows);
    let code = Executable::check_script(
        "use h\nh.four 1 2 3 (h.one 4)",
        "",
        vec![],
        &declarations(HEADER),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap();
    let limits = RunLimits::default();
    let mut owner = CheckedMachine::new(offers, None);
    owner
        .begin_external(&code, limits, |_| Err::<Value, _>(()))
        .unwrap();
    let program = owner.external_program().unwrap();
    let mut machine = Machine::new(None);
    let mut outcome = machine.run(program);
    let mut host = 0;
    while let Outcome::Request(Request::Call {
        declaration,
        arguments,
        environment,
    }) = outcome
    {
        let Some(Frame::Body(frame)) = machine.frames().last() else {
            panic!("a Host call waits in a body frame")
        };
        let body = &program.bodies[frame.body];
        let block = &body.blocks[frame.block];
        let Terminator::Call { dest, .. } = &block.terminator else {
            panic!("the frame waits at a call")
        };
        let result = body.locals[*dest].ty.clone();
        let call = ExternalCall::new(
            declaration,
            *block.nodes.last().unwrap(),
            &arguments,
            &environment,
            &[],
            &result,
            &[],
        );
        let reply = owner.dispatch_external(&mut host, call, limits);
        outcome = machine.reply(program, reply.unwrap());
    }
    let Outcome::Done(result) = outcome else {
        unreachable!("all requests were answered")
    };
    assert_eq!(result.unwrap(), Value::Int(1234));
}
