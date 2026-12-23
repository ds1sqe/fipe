//! The three times of the check of host calls: before each run, once with the
//! result kept (`Executable::admit`), and at the call
//! (`CheckedMachine::at_call`). The last starts a run that may reach a member
//! with no offer, refuses the call itself, and checks every value that comes
//! from outside as the others do.

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, Executable, HostCall,
    Limits, Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits,
    TransferLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::{Closure, Packed, Record, Value},
    vm::{Fault, Stop},
};
use std::rc::Rc;

const NET: &str = "\
pub tcp: Integer -> Integer
pub udp: Integer -> Integer
pub echo: a -> a
pub pair: Integer -> (Integer * Integer)
pub one: () -> Show
pub load: () -> ((Integer -> String) * ())
pub ltwo: () -> ((Integer -> Integer -> String) * ())
pub type Key<T>: Show
pub type Stamp: Show
pub stamp: () -> Stamp
impl Stamp: Show { show: (self: Self) -> String }";

/// `T` packs as `Show`, and its row asks the host.
const T: &str = "\
type T: Show { n: Integer }
impl T: Show { show = self => show (net.tcp self.n) }
";

/// `F` holds a function, and its row calls it.
const F: &str = "\
type F: Show { f: Integer -> String }
impl F: Show { show = self => self.f 1 }
";

/// `h` asks the host; `w` is of another type.
const H: &str = "\
h: Integer -> String = n => show (net.tcp n)
w: String -> String = s => s
";

const LIMITS: RunLimits = RunLimits {
    nodes: 1_000_000,
    edges: 4_000_000,
    members: 65_536,
    work: 100_000_000,
};

type Machine = CheckedMachine<'static, Host, Reply>;
type Ended = Outcome<Result<Value, Fault>>;

#[derive(Default)]
struct Host {
    calls: Vec<String>,
    /// What `one` and `load` give back.
    kept: Option<Value>,
    /// What `ltwo` gives back.
    two: Option<Value>,
}

fn header(net: &str) -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("net", net).unwrap();
    declarations
}

fn offers_of(
    net: &str,
    names: &[&str],
    transport: Transport,
) -> Rc<Offers<'static, Host, Reply>> {
    let checked =
        CheckedDeclarations::check(&header(net), &[], Limits::default())
            .unwrap();
    let rows = checked
        .members()
        .iter()
        .enumerate()
        .filter(|(_, source)| names.contains(&source.member.name.as_str()))
        .map(|(index, source)| {
            let name = source.member.name.clone();
            Offer::new(
                checked.declaration(index).unwrap(),
                transport,
                move |host: &mut Host, call: HostCall<'_>| {
                    host.calls.push(name.clone());
                    Reply::Value(Ok(match (name.as_str(), call.arguments()) {
                        ("load" | "one", _) => host.kept.clone().unwrap(),
                        ("ltwo", _) => host.two.clone().unwrap(),
                        ("stamp", _) => Value::Unit,
                        ("show", _) => Value::text("stamp"),
                        ("echo", [value]) => value.clone(),
                        (_, [Value::Int(n)]) => Value::Int(n + 1000),
                        other => panic!("no answer for {other:?}"),
                    }))
                },
            )
        })
        .collect();
    Rc::new(Offers::new(checked, rows, OfferLimits::default()).unwrap())
}

fn offers(names: &[&str]) -> Rc<Offers<'static, Host, Reply>> {
    offers_of(NET, names, Transport::Value)
}

fn script(text: &str, files: &[(&str, &str)]) -> Executable {
    let files = files
        .iter()
        .map(|(name, text)| ((*name).into(), (*text).into()))
        .collect();
    let report = Executable::check_script(
        text,
        "main",
        files,
        &header(NET),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    report.into_executable().unwrap()
}

/// Drive a started run to its value.
fn finish(
    machine: &mut Machine,
    host: &mut Host,
    mut outcome: Ended,
) -> Result<Value, RunError> {
    loop {
        match outcome {
            Outcome::Done(result) => return Ok(result.unwrap()),
            Outcome::Request(_) => {
                let (call, reply) =
                    machine.dispatch(host, LIMITS)?.into_parts();
                outcome = machine.reply(&call, reply, LIMITS)?;
            }
        }
    }
}

/// One script under the three settings, with the members in `names` offered.
fn settings(
    code: &Executable,
    names: &[&str],
) -> [(Result<Value, RunError>, Vec<String>); 3] {
    let each_run = |mut machine: Machine| {
        let mut host = Host::default();
        let ended = machine
            .run(code, LIMITS)
            .and_then(|outcome| finish(&mut machine, &mut host, outcome));
        (ended, host.calls)
    };
    let kept = || {
        let mut host = Host::default();
        let ended = code.admit(&offers(names), LIMITS).and_then(|admitted| {
            let mut machine = admitted.start(None, LIMITS)?;
            let outcome = loop {
                match machine.next_stop(LIMITS)? {
                    Stop::Request(request) => break Outcome::Request(request),
                    Stop::Done(result) => break Outcome::Done(result),
                    Stop::Before(_) | Stop::After(..) => {}
                }
            };
            finish(&mut machine, &mut host, outcome)
        });
        (ended, host.calls)
    };
    [
        each_run(CheckedMachine::new(offers(names), None)),
        kept(),
        each_run(CheckedMachine::new(offers(names), None).at_call()),
    ]
}

/// A session, its machine and the host both use.
struct Run {
    source: CheckedSession,
    machine: Machine,
    host: Host,
}

impl Run {
    fn new(machine: Machine) -> Self {
        Self {
            source: CheckedSession::new(
                header(NET),
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap(),
            machine,
            host: Host::default(),
        }
    }

    fn at_call(names: &[&str]) -> Self {
        Self::new(CheckedMachine::new(offers(names), None).at_call())
    }

    fn proved(names: &[&str]) -> Self {
        Self::new(CheckedMachine::new(offers(names), None))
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

    fn line(&mut self, text: &str) -> Result<Value, RunError> {
        let code = self.code(text);
        let outcome = self.machine.run(&code, LIMITS)?;
        finish(&mut self.machine, &mut self.host, outcome)
    }

    fn dispatch(&mut self) -> Result<Reply, RunError> {
        self.machine
            .dispatch(&mut self.host, LIMITS)
            .map(|dispatched| dispatched.into_parts().1)
    }
}

const fn missing<T: std::fmt::Debug>(ended: &Result<T, RunError>) -> bool {
    matches!(ended, Err(RunError::MissingMember { .. }))
}

const fn unsupported<T: std::fmt::Debug>(ended: &Result<T, RunError>) -> bool {
    matches!(ended, Err(RunError::UnsupportedTransport { .. }))
}

#[test]
fn a_call_with_no_offer_is_refused_before_the_run_or_at_the_call() {
    let code = script("use net\n(net.udp 1) + (net.tcp 2)", &[]);
    let [each_run, kept, at_call] = settings(&code, &["udp"]);
    for (ended, calls) in [&each_run, &kept] {
        assert!(missing(ended), "{ended:?}");
        assert!(calls.is_empty(), "{calls:?}");
    }
    assert!(missing(&at_call.0), "{:?}", at_call.0);
    assert_eq!(at_call.1, ["udp"], "the call before it was made");
    for (ended, calls) in settings(&code, &["udp", "tcp"]) {
        assert_eq!(ended, Ok(Value::Int(2003)));
        assert_eq!(calls, ["udp", "tcp"]);
    }
}

#[test]
fn a_helper_file_and_a_packed_value_give_one_result() {
    let helper = format!(
        "use net\npub {T}pub k = net.udp 1\npub of: Integer -> T = T\n"
    );
    let code = script(
        "use helper\nx: Show = helper.of helper.k\nshow x",
        &[("helper", &helper)],
    );
    for (ended, calls) in settings(&code, &["udp", "tcp"]) {
        assert_eq!(ended, Ok(Value::text("2001")));
        assert_eq!(calls, ["udp", "tcp"]);
    }
}

#[test]
fn a_refused_call_waits_and_the_run_can_be_abandoned() {
    let mut run = Run::at_call(&["udp"]);
    let first = run.line("use net\n(net.udp 1) + (net.tcp 2)");
    let Err(RunError::MissingMember { at, .. }) = first else {
        panic!("{first:?}")
    };
    assert_eq!((at.span.start, at.span.end), (23, 32), "the call itself");
    assert_eq!(run.dispatch().unwrap_err(), first.unwrap_err());
    assert_eq!(run.host.calls, ["udp"]);
    assert!(run.machine.abandon());
    assert_eq!(run.dispatch(), Err(RunError::InvalidCall));
    assert_eq!(run.line("net.udp 5"), Ok(Value::Int(1005)));
}

#[test]
fn an_offer_of_another_declaration_is_refused_at_the_call() {
    let net = NET.replace("pub tcp: Integer ->", "pub tcp: String ->");
    let offers = offers_of(&net, &["tcp"], Transport::Value);
    let mut run = Run::new(CheckedMachine::new(offers, None).at_call());
    for ended in [
        run.line("use net\nnet.tcp 1").map(drop),
        run.dispatch().map(drop),
    ] {
        assert!(
            matches!(ended, Err(RunError::IncompatibleDeclaration { .. })),
            "{ended:?}"
        );
    }
    assert!(run.host.calls.is_empty());
}

#[test]
fn a_scalar_offer_carries_scalars_only() {
    let scalar = || {
        let names = ["echo", "pair", "tcp"];
        let offers = offers_of(NET, &names, Transport::Scalar);
        let mut run = Run::new(CheckedMachine::new(offers, None).at_call());
        run.line("use net").unwrap();
        run
    };
    for text in [
        // The argument, the result, and an argument after one that fits.
        "net.echo (1, 2)",
        "{ (a, b) = net.pair 1\na }",
        "{ a = net.echo 1\n(b, c) = net.echo (a, 2)\nb }",
    ] {
        let mut run = scalar();
        let ended = run.line(text);
        assert!(unsupported(&ended), "{text}: {ended:?}");
        let served = run.host.calls.len();
        assert_eq!(served, usize::from(text.contains("a = net")), "{text}");
        assert_eq!(run.dispatch().unwrap_err(), ended.unwrap_err());
        assert_eq!(run.host.calls.len(), served, "no handler ran");
    }
    let mut run = scalar();
    assert_eq!(run.line("net.echo (net.tcp 1)"), Ok(Value::Int(1001)));
    assert_eq!(run.line("net.echo True | show"), Ok(Value::text("True")));
}

#[test]
fn a_row_of_the_host_is_looked_up_at_the_call() {
    let mut run = Run::at_call(&["stamp", "show"]);
    let text = "use net\nx: Show = net.stamp ()\nshow x";
    assert_eq!(run.line(text), Ok(Value::text("stamp")));
    assert_eq!(run.host.calls, ["stamp", "show"]);
    let mut run = Run::at_call(&["stamp"]);
    assert!(missing(&run.line(text)));
}

/// `ld` gets `mk` from the host and calls what `mk` makes, so no proof at a
/// reply sees the call of `tcp`.
#[test]
fn a_function_of_an_earlier_reply_may_call_the_host() {
    let text = "use net
type D: Read { n: Integer }
impl D: Read { read = t => Ok (D (net.tcp 1)) }
reads: Integer -> String = n => { r: Result<D, ParseError> = read \"1\"
r | { Ok d => show d.n, Err e => \"e\" } }
mk: Integer -> Integer -> String = n => (m => reads m)
ld: Integer -> String = n => { (g, w) = net.ltwo ()
g 1 2 }";
    let with = |machine: Machine, names: &[&str]| {
        let mut run = Run::new(machine);
        run.line(text).unwrap();
        run.host.kept = Some(run.line("(ld, ())").unwrap());
        run.host.two = Some(run.line("(mk, ())").unwrap());
        run.machine.replace_offers(offers(names), LIMITS).unwrap();
        (run.line("(f, u) = net.load ()\nf 1"), run.host.calls)
    };
    let all = ["tcp", "load", "ltwo"];
    let new = || CheckedMachine::new(offers(&all), None);
    let (ended, calls) = with(new().at_call(), &all);
    assert_eq!(ended, Ok(Value::text("1001")));
    assert_eq!(calls, ["load", "ltwo", "tcp"]);
    let (ended, calls) = with(new().at_call(), &all[1..]);
    assert!(missing(&ended), "{ended:?}");
    assert_eq!(calls, ["load", "ltwo"]);
}

/// `value` with each function in it changed by `change`.
fn changed(value: &Value, change: &dyn Fn(&mut Closure)) -> Value {
    let each = |values: &[Value]| {
        values.iter().map(|value| changed(value, change)).collect()
    };
    match value {
        Value::Tuple(parts) => Value::Tuple(Rc::new(each(parts))),
        Value::Record(record) => Value::Record(Rc::new(Record {
            meaning: record.meaning,
            constructor: record.constructor,
            fields: each(&record.fields),
        })),
        Value::Packed(packed) => Value::Packed(Rc::new(Packed::checked(
            packed.source_type().clone(),
            packed.target_type().clone(),
            changed(packed.value(), change),
            packed.association().unwrap().bindings.clone(),
        ))),
        Value::Function(function) => {
            let mut function = Closure {
                body: function.body,
                captures: function.captures.clone(),
                meanings: function.meanings.clone(),
                filled: function.filled.clone(),
                guards: vec![],
            };
            change(&mut function);
            Value::Function(Rc::new(function))
        }
        other => other.clone(),
    }
}

/// A function in a reply, alone and inside a packed value: one that fits is
/// taken, and one whose parts do not is refused, with a proof and without.
#[test]
fn a_reply_with_a_function_whose_parts_do_not_fit_is_refused() {
    let names = ["tcp", "load", "one"];
    for (made, text) in [
        ("(h, ())", "{ (f, u) = net.load ()\nf 1 }"),
        ("{ x: Show = F h\nx }", "{ x = net.one ()\n\"1001\" }"),
        // Only a run that looks calls up may walk a packed reply.
        ("{ x: Show = F h\nx }", "show (net.one ())"),
    ] {
        for mut run in [Run::proved(&names), Run::at_call(&names)] {
            run.line(&format!("use net\n{F}{H}")).unwrap();
            let fits = run.line(made).unwrap();
            let Ok(Value::Function(other)) = run.line("w") else {
                panic!("a function")
            };
            let other = other.body;
            let mut ends = |value: Value| {
                run.host.kept = Some(value);
                let ended = run.line(text);
                run.machine.abandon();
                ended
            };
            let whole = ends(fits.clone());
            if matches!(whole, Err(RunError::Incomplete { .. })) {
                continue;
            }
            assert_eq!(whole, Ok(Value::text("1001")), "{text}");
            let changes: [&dyn Fn(&mut Closure); 4] = [
                &|function| function.body = 9999,
                &|function| function.body = other,
                &|function| function.captures.push(Value::Int(1)),
                &|function| function.filled.push(Value::text("x")),
            ];
            for (index, change) in changes.into_iter().enumerate() {
                assert_eq!(
                    ends(changed(&fits, change)),
                    Err(RunError::InvalidReply),
                    "{text}: change {index}"
                );
            }
        }
    }
}

/// A packed reply is walked by a run without a proof only; its content has the
/// type it states, below the first layer too.
#[test]
fn a_packed_reply_holds_what_it_states() {
    let holding = |like: &Value, content: &Value| {
        let Value::Packed(like) = like else {
            panic!("a packed value")
        };
        let (source, target) = (like.source_type(), like.target_type());
        let pack = Packed::from_data(source.clone(), target.clone(), content);
        Value::Packed(Rc::new(pack.unwrap()))
    };
    let fields = |like: &Value, fields: Vec<Value>| {
        let Value::Packed(pack) = like else {
            panic!("a packed value")
        };
        let Value::Record(record) = pack.value() else {
            panic!("a record")
        };
        let content = Value::Record(Rc::new(Record {
            meaning: record.meaning,
            constructor: record.constructor,
            fields,
        }));
        holding(like, &content)
    };
    let mut run = Run::at_call(&["tcp", "one"]);
    run.line(&format!(
        "use net\n{T}{F}{H}type N: Show {{ next: Show }}\n"
    ))
    .unwrap();
    let mut show =
        |text: &str| run.line(&format!("{{ x: Show = {text}\nx }}")).unwrap();
    let (t, f, n) = (show("T 1"), show("F h"), show("{ x: Show = T 1\nN x }"));
    let other = run.line("w").unwrap();
    let wrong_t = fields(&t, vec![Value::text("no")]);
    let mut ends = |value: &Value| {
        run.host.kept = Some(value.clone());
        let ended = run.line("show (net.one ())");
        run.machine.abandon();
        ended
    };
    for value in [&t, &f] {
        assert_eq!(ends(value), Ok(Value::text("1001")));
    }
    assert!(ends(&n).is_ok());
    for value in [
        fields(&f, vec![other]),
        fields(&f, vec![Value::Int(1)]),
        fields(&t, vec![]),
        fields(&n, vec![wrong_t.clone()]),
        holding(&t, &Value::Int(4)),
        wrong_t,
    ] {
        let ended = ends(&value);
        assert_eq!(ended, Err(RunError::InvalidReply), "{value:?}");
    }
}

/// A claim with a length that is a sum is compared beside it: a record that
/// makes no claim at the opaque type does not get its own row called there.
#[test]
fn a_claim_beside_a_sum_is_compared_at_the_call() {
    let mut run = Run::at_call(&["tcp", "one"]);
    run.line(&format!(
        "use net
{T}type R: net.Key<[Integer; 3]> & Show {{ r: Integer }}
impl R: Show {{ show = self => \"r\" }}
type H<n>: Show {{ h: net.Key<[Integer; n + 1]>, v: [Integer; n] }}
impl H<n>: Show {{ show = self => show self.h }}
mk: net.Key<[Integer; n + 1]> -> [Integer; n] -> H<n> = k v => H k v
k: net.Key<[Integer; 3]> = R 5"
    ))
    .unwrap();
    let mut show =
        |text: &str| run.line(&format!("{{ x: Show = {text}\nx }}")).unwrap();
    let (right, t) = (show("mk k [1, 2]"), show("T 1"));
    let Value::Packed(pack) = &right else {
        panic!("a packed value")
    };
    let Value::Record(record) = pack.value() else {
        panic!("a record")
    };
    let mut other = Record::clone(record);
    other.fields[0] = t;
    let (source, target) = (pack.source_type(), pack.target_type());
    let other = Value::Record(Rc::new(other));
    let wrong = Packed::from_data(source.clone(), target.clone(), &other);
    let wrong = Value::Packed(Rc::new(wrong.unwrap()));
    for (value, ends) in [
        (right.clone(), Ok(Value::text("r"))),
        (wrong, Err(RunError::InvalidReply)),
    ] {
        run.host.calls.clear();
        run.host.kept = Some(value);
        assert_eq!(run.line("show (net.one ())"), ends);
        assert_eq!(run.host.calls, ["one"]);
        run.machine.abandon();
    }
}

/// The reply of a data offer is checked by the offer that serves the call, so
/// at the first call of a member and at a later one.
#[test]
fn a_data_offer_replies_with_data_only() {
    let first = "{ x = net.one ()\n\"unused\" }";
    let later = "{ a = net.echo 1\nf = net.echo h\nf a }";
    let names = ["tcp", "echo", "one"];
    let machine = |transport| {
        CheckedMachine::new(offers_of(NET, &names, transport), None)
    };
    let ends = |machine: Machine, text: &str| {
        let mut run = Run::new(machine);
        run.line(&format!("use net\n{T}{H}")).unwrap();
        run.host.kept = Some(run.line("{ x: Show = T 1\nx }").unwrap());
        run.line(text)
    };
    for text in [first, later] {
        // A session's run is never known to reach data offers only.
        for machine in [
            machine(Transport::Data),
            machine(Transport::Value),
            machine(Transport::Value).at_call(),
        ] {
            let ended = ends(machine, text);
            assert!(ended.is_ok(), "{text}: {ended:?}");
        }
        let ended = ends(machine(Transport::Data).at_call(), text);
        assert_eq!(ended, Err(RunError::InvalidReply), "{text}");
    }
    let ended = ends(machine(Transport::Data).at_call(), "net.echo (1, [2])");
    assert!(ended.is_ok(), "{ended:?}");
}

/// A kept function runs with an input whose own parts are compared, with a
/// proof and at the call.
#[test]
fn a_kept_function_takes_only_a_function_that_fits() {
    let names = ["tcp"];
    for mut run in [Run::proved(&names), Run::at_call(&names)] {
        run.line(&format!("use net\n{H}")).unwrap();
        let fits = run.line("h").unwrap();
        let Ok(Value::Function(other)) = run.line("w") else {
            panic!("a function")
        };
        run.line("take: (Integer -> String) -> String = f => f 1\ntake")
            .unwrap();
        let root = run.machine.retain_result().unwrap();
        let outcome = run
            .machine
            .run_root(&root, Some(fits.clone()), LIMITS)
            .unwrap();
        let ended = finish(&mut run.machine, &mut run.host, outcome);
        assert_eq!(ended, Ok(Value::text("1001")));
        let changes: [&dyn Fn(&mut Closure); 3] = [
            &|function| function.body = other.body,
            &|function| function.captures.push(Value::Int(1)),
            &|function| function.body = 9999,
        ];
        for (index, change) in changes.into_iter().enumerate() {
            let input = Some(changed(&fits, change));
            let ended = run.machine.run_root(&root, input, LIMITS);
            assert!(
                matches!(ended, Err(RunError::InvalidInputReference { .. })),
                "change {index}: {ended:?}"
            );
        }
    }
}

#[test]
fn a_value_of_another_type_is_refused_as_with_a_proof() {
    for mut run in [
        Run::proved(&["tcp", "load"]),
        Run::at_call(&["tcp", "load"]),
    ] {
        run.line(&format!("use net\n{H}")).unwrap();
        run.host.kept = Some(Value::Int(3));
        let ended = run.line("(f, u) = net.load ()\nf 1");
        assert_eq!(ended, Err(RunError::InvalidReply));
        run.machine.abandon();

        let code = run.code("h");
        let mut input = |value| {
            run.machine
                .run_with_input(&code, value, LIMITS)
                .and_then(|out| finish(&mut run.machine, &mut run.host, out))
        };
        assert_eq!(input(Value::Int(1)), Ok(Value::text("1001")));
        let ended = input(Value::Unit);
        assert!(
            matches!(ended, Err(RunError::InputMismatch { .. })),
            "{ended:?}"
        );

        let function = run.line("h").unwrap();
        let code =
            run.code("apply: (Integer -> String) -> String = f => f 1\napply");
        let wrong = changed(&function, &|function| {
            function.captures.push(Value::Int(1));
        });
        let ended = run.machine.run_with_input(&code, wrong, LIMITS);
        assert!(
            matches!(ended, Err(RunError::InvalidInputReference { .. })),
            "{ended:?}"
        );
        let outcome =
            run.machine.run_with_input(&code, function, LIMITS).unwrap();
        assert_eq!(
            finish(&mut run.machine, &mut run.host, outcome),
            Ok(Value::text("1001"))
        );
    }
}

#[test]
fn replaced_offers_serve_the_calls_after_the_one_that_waits() {
    let mut run = Run::at_call(&["tcp", "udp"]);
    let code = run.code("use net\n(net.tcp 1) + (net.tcp 2)");
    let _ = run.machine.run(&code, LIMITS).unwrap();
    // The waiting call keeps the offers it was made under.
    run.machine
        .replace_offers(offers(&["udp"]), LIMITS)
        .unwrap();
    let dispatched = run.machine.dispatch(&mut run.host, LIMITS).unwrap();
    let (call, reply) = dispatched.into_parts();
    let _ = run.machine.reply(&call, reply, LIMITS).unwrap();
    assert!(missing(&run.dispatch()));
    // So does one that was refused, though the member is offered again.
    run.machine
        .replace_offers(offers(&["tcp"]), LIMITS)
        .unwrap();
    assert!(missing(&run.dispatch()));
    assert_eq!(run.host.calls, ["tcp"]);
}

#[test]
fn replaced_offers_forget_what_was_found() {
    let mut run = Run::at_call(&["tcp", "udp"]);
    let code = run.code("use net\n(net.tcp 1) + (net.tcp 2)");
    let _ = run.machine.run(&code, LIMITS).unwrap();
    let dispatched = run.machine.dispatch(&mut run.host, LIMITS).unwrap();
    run.machine
        .replace_offers(offers(&["udp"]), LIMITS)
        .unwrap();
    let (call, reply) = dispatched.into_parts();
    let _ = run.machine.reply(&call, reply, LIMITS).unwrap();
    assert!(missing(&run.dispatch()));
}

/// The code that an import leaves out is noticed by the proof only, so an
/// imported machine keeps it.
#[test]
fn an_imported_machine_proves_its_runs() {
    let limits = TransferLimits {
        allocations: 1 << 30,
        ..TransferLimits::default()
    };
    let mut run = Run::at_call(&["tcp"]);
    run.line(&format!("use net\n{H}")).unwrap();
    run.line("h").unwrap();
    let root = run.machine.retain_result().unwrap();
    // A kept function runs on this machine and is looked up at the call.
    run.machine
        .replace_offers(offers(&["udp"]), LIMITS)
        .unwrap();
    let input = || Some(Value::Int(1));
    let started = run.machine.run_root(&root, input(), LIMITS);
    assert!(matches!(started, Ok(Outcome::Request(_))));
    assert!(missing(&run.dispatch()));
    run.machine.abandon();
    let ended = run.machine.run_root(&root, Some(Value::Unit), LIMITS);
    assert!(
        matches!(ended, Err(RunError::InputMismatch { .. })),
        "{ended:?}"
    );

    let packet = run.machine.export(&root, limits).unwrap();
    let (machine, root) =
        CheckedMachine::import(packet, offers(&["tcp"]), None, limits)
            .unwrap_or_else(|failure| panic!("{:?}", failure.into_parts().1));
    let mut machine: Machine = machine.at_call();
    machine.replace_offers(offers(&["udp"]), LIMITS).unwrap();
    assert!(missing(&machine.run_root(&root, input(), LIMITS)));
    machine.replace_offers(offers(&["tcp"]), LIMITS).unwrap();
    let outcome = machine.run_root(&root, input(), LIMITS).unwrap();
    let mut host = Host::default();
    assert_eq!(
        finish(&mut machine, &mut host, outcome),
        Ok(Value::text("1001"))
    );
}
