//! No value is a NaN or an infinity. A host that hands one to a run, as an
//! input or as a reply, bare or at any depth, gets the refusal of a value of
//! another type; every finite value is taken bit for bit.

use fipe::admit::{
    AcquireError, CheckedDeclarations, CheckedMachine, CheckedSession,
    Executable, HostCall, Limits, Offer, OfferLimits, Offers, ProducerLimits,
    RunError, RunLimits, TransferRoot, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::{Closure, Packed, Record, Value},
};
use std::{fmt::Write as _, rc::Rc};

/// The places a host supplies: a type, and an expression with `W` for each
/// float of the width.
const PLACES: [(&str, &str); 15] = [
    ("W", "v"),
    ("net.Small", "v"),
    ("(Integer * W)", "(1, v)"),
    ("Vec<W>", "[1.0, v]"),
    ("[W; 2]", "[v, 1.0]"),
    ("Maybe<W>", "Just v"),
    ("net.Rec", "net.Rec v"),
    ("(W | String)", "{ x: W | String = v\nx }"),
    (
        "(Vec<W> | String)",
        "{ s: Vec<W> = [v]\nx: Vec<W> | String = s\nx }",
    ),
    ("Show", "{ x: Show = v\nx }"),
    ("Show", "{ s: Vec<W> = [v]\nx: Show = s\nx }"),
    ("Show", "{ x: Show = net.Rec v\nx }"),
    ("net.Op", "v"),
    ("net.Op", "[1.0, v]"),
    ("net.Op", "[(1, Just v)]"),
];

const LIMITS: RunLimits = RunLimits {
    nodes: 10_000_000,
    edges: 40_000_000,
    members: 65_536,
    work: 1_000_000_000,
};

type Ended = Result<Value, RunError>;

struct Run {
    source: CheckedSession,
    machine: CheckedMachine<'static, Value, Reply>,
    /// What every member replies.
    host: Value,
    at_call: bool,
}

impl Run {
    /// With a type of resources declared, values are compared at another
    /// price; `at_call` leaves out the proof before the run.
    fn new(width: &str, (resource, at_call): (bool, bool)) -> Self {
        let mut net = String::from(
            "pub type Op\npub type Rec: Show { pub f: W }\npub echo: a -> a
pub type Small: W where self != 0.25\n",
        );
        if resource {
            net += "pub type resource Rd\npub open: () -> Rd\n";
        }
        for (index, (ty, _)) in PLACES.iter().enumerate() {
            let ty = ty.replace("net.", "");
            writeln!(net, "pub give{index}: () -> {ty}").unwrap();
        }
        let mut declarations = Declarations::new();
        declarations
            .module("net", &net.replace('W', width))
            .unwrap();
        let checked =
            CheckedDeclarations::check(&declarations, &[], Limits::default())
                .unwrap();
        let rows = (0..checked.members().len())
            .filter_map(|index| {
                Some(Offer::new(
                    checked.declaration(index)?,
                    Transport::Value,
                    |host: &mut Value, _: HostCall<'_>| {
                        Reply::Value(Ok(host.clone()))
                    },
                ))
            })
            .collect();
        let offers =
            Offers::new(checked, rows, OfferLimits::default()).unwrap();
        let source = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut machine = CheckedMachine::new(Rc::new(offers), None);
        if at_call {
            machine = machine.at_call();
        }
        let mut run = Self {
            source,
            machine,
            host: Value::Unit,
            at_call,
        };
        run.line("use net").unwrap();
        run.line(&format!("v: {width} = 1.5")).unwrap();
        run
    }

    fn line(&mut self, text: &str) -> Ended {
        self.with_input(text, None)
    }

    fn code(&mut self, text: &str) -> Executable {
        let Outcome::Done(Ok(report)) = self.source.line(text) else {
            panic!("{text}: no file modules are used")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{text}: {:?}",
            report.diagnostics()
        );
        report.into_executable().unwrap()
    }

    fn with_input(&mut self, text: &str, input: Option<Value>) -> Ended {
        let code = self.code(text);
        let mut outcome = match input {
            Some(input) => self.machine.run_with_input(&code, input, LIMITS)?,
            None => self.machine.run(&code, LIMITS)?,
        };
        loop {
            match outcome {
                Outcome::Done(result) => return Ok(result.unwrap()),
                Outcome::Request(_) => {
                    let (call, reply) = self
                        .machine
                        .dispatch(&mut self.host, LIMITS)?
                        .into_parts();
                    outcome = self.machine.reply(&call, reply, LIMITS)?;
                }
            }
        }
    }

    /// `value` as the input of a run of `text`, as the argument of its kept
    /// result `root`, and as the input of a run by another engine.
    fn entered(
        &mut self,
        text: &str,
        root: &TransferRoot,
        value: &Value,
    ) -> Vec<Ended> {
        let input = || Some(value.clone());
        let kept = self.machine.run_root(root, input(), LIMITS);
        let kept = kept.map(|_| Value::Unit);
        let mut ended = vec![kept, self.with_input(text, input())];
        // Another engine needs the proof.
        if !self.at_call {
            let code = self.code(text);
            let read = |_| Ok::<_, ()>(value.clone());
            ended.push(
                match self.machine.begin_external(&code, LIMITS, read) {
                    Err(AcquireError::Refused(error)) => Err(error),
                    other => panic!("{text}: {value:?}: {other:?}"),
                },
            );
        }
        ended
    }

    /// `line` with `value` as the reply to every call.
    fn replied(&mut self, text: &str, value: &Value) -> Ended {
        self.host = value.clone();
        let ended = self.line(text);
        self.machine.abandon();
        ended
    }
}

/// `value` with `new` for each float that is 1.5.
fn changed(value: &Value, new: &Value) -> Value {
    let all = |parts: &[Value]| {
        parts
            .iter()
            .map(|part| changed(part, new))
            .collect::<Vec<_>>()
    };
    match value {
        Value::F32(1.5) | Value::F64(1.5) => new.clone(),
        Value::Seq(parts) => Value::seq(all(parts)),
        Value::Tuple(parts) => Value::Tuple(Rc::new(all(parts))),
        Value::Record(record) => Value::Record(Rc::new(Record {
            fields: all(&record.fields),
            ..Record::clone(record)
        })),
        Value::Packed(pack) => Value::Packed(Rc::new(
            Packed::from_data(
                pack.source_type().clone(),
                pack.target_type().clone(),
                &changed(pack.value(), new),
            )
            .unwrap(),
        )),
        other => other.clone(),
    }
}

/// The floats of a width that are values, and those that are not.
fn floats(width: &str) -> ([Value; 4], [Value; 3]) {
    if width == "F32" {
        let right = [f32::MAX, f32::MIN, f32::from_bits(1), -0.0];
        let wrong = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
        (right.map(Value::F32), wrong.map(Value::F32))
    } else {
        let right = [f64::MAX, f64::MIN, f64::from_bits(1), -0.0];
        let wrong = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
        (right.map(Value::F64), wrong.map(Value::F64))
    }
}

/// `check` with a run of each width, price and time of the check of calls.
fn each_setting(mut check: impl FnMut(&str, &mut Run)) {
    for width in ["F64", "F32"] {
        for setting in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            check(width, &mut Run::new(width, setting));
        }
    }
}

const fn refused(ended: &Ended) -> bool {
    matches!(
        ended,
        Err(RunError::InputMismatch { .. }
            | RunError::InvalidInputReference { .. })
    )
}

/// Equal, with the sign of a zero.
fn same(ended: &Ended, value: &Value) -> bool {
    matches!(ended, Ok(ended) if format!("{ended:?}") == format!("{value:?}"))
}

#[test]
fn an_input_holds_finite_floats_only() {
    each_setting(|width, run| {
        let (right, wrong) = floats(width);
        for (ty, text) in PLACES {
            let ty = ty.replace('W', width);
            let made = run.line(&text.replace('W', width)).unwrap();
            for text in [format!("q: {ty} -> {ty} = x => x\nq"), ECHO.into()] {
                run.line(&text).unwrap();
                let root = run.machine.retain_result().unwrap();
                for value in &wrong {
                    let value = changed(&made, value);
                    let ended = run.entered(&text, &root, &value);
                    assert!(
                        ended.iter().all(refused),
                        "{text}: {value:?}: {ended:?}"
                    );
                }
                for value in &right {
                    let value = changed(&made, value);
                    let ended = run.with_input(&text, Some(value.clone()));
                    assert!(same(&ended, &value), "{text}: {ended:?}");
                }
            }
        }
    });
}

const ECHO: &str = "e: a -> a = x => x\ne";

/// The walk over the data meets the fields of a record whose type declares
/// none, though nothing tells their types.
#[test]
fn a_record_of_an_undeclared_shape_holds_finite_floats_only() {
    each_setting(|width, run| {
        let text = "{ x = net.give12 ()\n1 }";
        assert_eq!(run.replied(text, &Value::Int(1)), Ok(Value::Int(1)));
        let meaning = {
            let view = run.machine.view().unwrap();
            let mut meanings = view.tables().meanings.iter();
            meanings.position(|meaning| meaning.label == "Op").unwrap()
        };
        let (right, wrong) = floats(width);
        let mut replied = |float: &Value| {
            let record = Value::Record(Rc::new(Record {
                meaning,
                constructor: 0,
                fields: vec![float.clone()],
            }));
            run.replied(text, &record)
        };
        assert_eq!(PLACES[12].0, "net.Op");
        assert_eq!(replied(&right[0]), Ok(Value::Int(1)));
        for float in &wrong {
            assert_eq!(replied(float), Err(RunError::InvalidReply));
        }
    });
}

/// A float that a function at a type parameter holds is met.
#[test]
fn a_function_at_a_type_parameter_holds_finite_floats_only() {
    each_setting(|width, run| {
        let (right, wrong) = floats(width);
        run.line("hold: a -> Integer -> a = x n => x").unwrap();
        let Value::Function(held) = run.line("hold v").unwrap() else {
            panic!("a function")
        };
        let mut with = |float: &Value| {
            let mut function = Closure::clone(&held);
            for part in function.captures.iter_mut().chain(&mut function.filled)
            {
                *part = changed(part, float);
            }
            let function = Value::Function(Rc::new(function));
            run.with_input("q: a -> Integer = f => 1\nq", Some(function))
        };
        assert_eq!(with(&right[0]), Ok(Value::Int(1)));
        for float in &wrong {
            assert!(refused(&with(float)), "{float:?}");
        }
    });
}

/// With a type of resources declared, the comparison of types opens no packed
/// value that comes in beside a function. The gate still looks at its floats.
#[test]
fn a_packed_float_beside_a_function_is_finite() {
    for at_call in [false, true] {
        let mut run = Run::new("F64", (true, at_call));
        let made = "{ x: Show = v\nf: Integer -> Integer = n => n\n(x, f) }";
        let made = run.line(made).unwrap();
        let text = "q: (Show * (Integer -> Integer)) -> Integer = _ => 1\nq";
        let mut with = |float| {
            let value = changed(&made, &Value::F64(float));
            run.with_input(text, Some(value))
        };
        assert_eq!(with(2.5), Ok(Value::Int(1)));
        assert!(refused(&with(f64::NAN)));
    }
}

#[test]
fn a_reply_holds_finite_floats_only() {
    each_setting(|width, run| {
        let (right, wrong) = floats(width);
        run.line("any: a -> a = x => net.echo x").unwrap();
        for (index, (_, text)) in PLACES.iter().enumerate() {
            let text = text.replace('W', width);
            let made = run.line(&text).unwrap();
            for text in [
                format!("{{ x = net.give{index} ()\n1 }}"),
                format!("{{ x = any ({text})\n1 }}"),
            ] {
                for value in &wrong {
                    let value = changed(&made, value);
                    let ended = run.replied(&text, &value);
                    assert_eq!(ended, Err(RunError::InvalidReply), "{value:?}");
                }
                for value in &right {
                    let value = changed(&made, value);
                    let ended = run.replied(&text, &value);
                    assert_eq!(ended, Ok(Value::Int(1)), "{value:?}");
                }
            }
        }
    });
}
