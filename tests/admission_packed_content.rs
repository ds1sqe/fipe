//! What a host hands a run at an opaque type such as `Show`: a packed value
//! whose content has the type it states, or data whose records have their
//! declared fields. Any other value is refused before the script's code
//! uses it, as an input and as a reply. A packed value that a function holds
//! is compared by its stated type only.

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, HostCall, Limits,
    Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    hir,
    value::{resource::ResourceDomain, Closure, Packed, Record, Value},
};
use std::rc::Rc;

const NET: &str = "\
pub tcp: Integer -> Integer
pub one: () -> Show
pub type Kept: Show { pub n: Integer }
pub type Box: Show { pub item: Show }
pub type Op
pub type Link { pub next: Op }
pub mk: Integer -> Op
pub opened: Op -> Integer";
const OTHER: &str = "pub type Op\npub mk: Integer -> Op";
/// With a type of resources declared, a session compares at another price.
const RESOURCE: &str = "
pub type resource Rd<T>
pub open: () -> Rd<()>
impl Rd<a>: Show { show: (self: Self) -> String }";

/// `T` holds data and `F` a function; the row of each uses what it holds.
const TYPES: &str = "\
use net
type T: Show { n: Integer }
impl T: Show { show = self => show (net.tcp self.n) }
type F: Show { f: Integer -> String }
impl F: Show { show = self => self.f 1 }
type P: Show { s: String }
type N: Show { next: Show }
type U<A>: Show { one: Integer | String, two: A }
impl U<a>: Show { show = self => \"u\" }
type C<A>: Show { one: A | String }
impl C<a>: Show { show = self => \"c\" }
h: Integer -> String = n => show (net.tcp n)
w: String -> String = s => s
";
const SHOWN: &str = "g: Show -> String = x => show x\ng";

const LIMITS: RunLimits = RunLimits {
    nodes: 10_000_000,
    edges: 40_000_000,
    members: 65_536,
    work: 1_000_000_000,
};

#[derive(Default)]
struct Host {
    calls: usize,
    kept: Option<Value>,
    domain: ResourceDomain,
}

struct Run {
    source: CheckedSession,
    machine: CheckedMachine<'static, Host, Reply>,
    host: Host,
}

impl Run {
    fn new() -> Self {
        Self::with(NET)
    }

    fn with(net: &str) -> Self {
        let mut declarations = Declarations::new();
        declarations.module("net", net).unwrap();
        declarations.module("other", OTHER).unwrap();
        let checked =
            CheckedDeclarations::check(&declarations, &[], Limits::default())
                .unwrap();
        let rows = checked
            .members()
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                let name = source.member.name.clone();
                Some(Offer::new(
                    checked.declaration(index)?,
                    Transport::Value,
                    move |host: &mut Host, mut call: HostCall<'_>| {
                        host.calls += 1;
                        if let Ok(ty) = call.pending_resource_type() {
                            let key = Rc::from(&b"entry"[..]);
                            let value = host.domain.issue(&ty, key);
                            return Reply::Value(Ok(value));
                        }
                        Reply::Value(Ok(match (&*name, call.arguments()) {
                            ("one", _) => host.kept.clone().unwrap(),
                            ("tcp", [Value::Int(n)]) => Value::Int(n + 1000),
                            ("opened" | "mk", _) => Value::Int(1),
                            other => panic!("no answer for {other:?}"),
                        }))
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
        let mut run = Self {
            source,
            machine: CheckedMachine::new(Rc::new(offers), None),
            host: Host::default(),
        };
        run.line(TYPES).unwrap();
        run
    }

    fn with_input(
        &mut self,
        text: &str,
        input: Option<Value>,
    ) -> Result<Value, RunError> {
        self.with_limits(text, input, LIMITS)
    }

    fn with_limits(
        &mut self,
        text: &str,
        input: Option<Value>,
        limits: RunLimits,
    ) -> Result<Value, RunError> {
        let Outcome::Done(Ok(report)) = self.source.line(text) else {
            panic!("{text}: no file modules are used")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{text}: {:?}",
            report.diagnostics()
        );
        let code = report.into_executable().unwrap();
        self.host.calls = 0;
        let mut outcome = match input {
            Some(input) => self.machine.run_with_input(&code, input, limits)?,
            None => self.machine.run(&code, limits)?,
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

    fn line(&mut self, text: &str) -> Result<Value, RunError> {
        self.with_input(text, None)
    }

    /// What `text` makes, at the type `Show`.
    fn show(&mut self, text: &str) -> Value {
        self.line(&format!("{{ x: Show = {text}\nx }}")).unwrap()
    }
}

fn packed(value: &Value) -> &Packed {
    let Value::Packed(packed) = value else {
        panic!("a packed value, not {value:?}")
    };
    packed
}

/// `like` with another content and the same stated types.
fn holding(like: &Value, content: &Value) -> Value {
    let like = packed(like);
    let (source, target) = (like.source_type(), like.target_type());
    Value::Packed(Rc::new(
        Packed::from_data(source.clone(), target.clone(), content).unwrap(),
    ))
}

/// `like` with other fields in its record.
fn fields(like: &Value, fields: Vec<Value>) -> Value {
    match like {
        Value::Packed(_) => {
            holding(like, &self::fields(packed(like).value(), fields))
        }
        Value::Record(record) => Value::Record(Rc::new(Record {
            meaning: record.meaning,
            constructor: record.constructor,
            fields,
        })),
        other => panic!("a record, not {other:?}"),
    }
}

/// Packed values that fit `Show`, and ones whose content is of another type
/// than they state.
fn contents(run: &mut Run) -> (Vec<Value>, Vec<Value>) {
    let [t, f, p, n] = ["T 1", "F h", "P \"a\"", "{ x: Show = T 1\nN x }"]
        .map(|text| run.show(text));
    let other = run.line("w").unwrap();
    let text = || Value::text("no");
    let wrong_t = fields(&t, vec![text()]);
    let mut wrong = vec![
        fields(&t, vec![]),
        fields(&t, vec![Value::Int(1), Value::Int(2)]),
        holding(&t, &Value::Int(4)),
        holding(&t, packed(&p).value()),
        fields(&f, vec![other.clone()]),
        fields(&f, vec![Value::Int(1)]),
        holding(&f, &other),
        // The content of an inner layer, and a layer of another type.
        fields(&n, vec![wrong_t.clone()]),
        fields(&n, vec![packed(&t).value().clone()]),
        holding(&t, &t),
        wrong_t.clone(),
    ];
    // A stated type with an open parameter does not tell what `two` is.
    let generic = run.show("U 1 (T 1)");
    let hir::Type::Meaning { index, .. } = *packed(&generic).source_type()
    else {
        panic!("a named type")
    };
    let Value::Record(record) = packed(&generic).value() else {
        panic!("a record")
    };
    let open = |two: Value| {
        let source = hir::Type::Meaning {
            index,
            arguments: vec![hir::Type::Parameter(0)],
        };
        let content = fields(
            packed(&generic).value(),
            vec![record.fields[0].clone(), two],
        );
        let target = packed(&generic).target_type().clone();
        let pack = Packed::from_data(source, target, &content).unwrap();
        Value::Packed(Rc::new(pack))
    };
    wrong.push(open(packed(&wrong_t).value().clone()));
    wrong.push(open(Value::seq(vec![wrong_t])));
    let opened = open(packed(&t).value().clone());
    // `one` holds a type that is none of its two.
    let choice = Packed::from_data(
        packed(&t).source_type().clone(),
        packed(&record.fields[0]).target_type().clone(),
        packed(&t).value(),
    );
    let other = Value::Packed(Rc::new(choice.unwrap()));
    wrong.push(fields(&generic, vec![other, record.fields[1].clone()]));
    let choice = run.show("{ c: C<Integer> = C 1\nc }");
    (vec![t, f, n, generic, opened, choice], wrong)
}

const fn refused(ended: &Result<Value, RunError>) -> bool {
    matches!(
        ended,
        Err(RunError::InputMismatch { .. }
            | RunError::InvalidInputReference { .. })
    )
}

#[test]
fn a_packed_input_holds_what_it_states() {
    let mut run = Run::new();
    let (right, wrong) = contents(&mut run);
    for value in &right[..2] {
        let ended = run.with_input(SHOWN, Some(value.clone()));
        assert_eq!(ended, Ok(Value::text("1001")));
    }
    for value in &right[2..] {
        let ended = run.with_input(SHOWN, Some(value.clone()));
        assert!(ended.is_ok(), "{value:?}: {ended:?}");
    }
    for value in wrong {
        let ended = run.with_input(SHOWN, Some(value.clone()));
        assert!(refused(&ended), "{value:?}: {ended:?}");
        assert_eq!(run.host.calls, 0);
    }
}

#[test]
fn a_packed_reply_holds_what_it_states() {
    let mut run = Run::new();
    let (right, wrong) = contents(&mut run);
    // A proof refuses a program that uses the content of such a reply.
    let unused = "{ x = net.one ()\n\"unused\" }";
    for value in right {
        run.host.kept = Some(value);
        assert_eq!(run.line(unused), Ok(Value::text("unused")));
    }
    for value in wrong {
        run.host.kept = Some(value.clone());
        assert_eq!(run.line(unused), Err(RunError::InvalidReply), "{value:?}");
        run.machine.abandon();
    }
}

/// What a function holds is compared by its stated type only: the content of
/// a packed value there is not compared.
#[test]
fn a_packed_value_in_a_function_is_not_opened() {
    let mut run = Run::new();
    let (right, wrong) = contents(&mut run);
    let made = run
        .line("{ x: Show = T 1\nk: Integer -> String = n => { y = x\n\"held\" }\nk }")
        .unwrap();
    let Value::Function(function) = made else {
        panic!("a function")
    };
    let mut with = |value: &Value| {
        let mut function = Closure::clone(&function);
        for part in &mut function.captures {
            if matches!(part, Value::Packed(_)) {
                *part = value.clone();
            }
        }
        run.with_input(
            "a: (Integer -> String) -> String = f => f 1\na",
            Some(Value::Function(Rc::new(function))),
        )
    };
    for value in &right {
        assert_eq!(with(value), Ok(Value::text("held")), "{value:?}");
    }
    for (index, value) in wrong.iter().enumerate() {
        let ended = with(value);
        // Another number of fields, and packed layers that do not agree, are
        // found without a look at the types of the content.
        if matches!(index, 0 | 1 | 9) {
            assert!(refused(&ended), "{value:?}: {ended:?}");
        } else {
            assert_eq!(ended, Ok(Value::text("held")), "{value:?}");
        }
    }
    // A bare record of the script does not state `Show`.
    let ended = with(packed(&right[0]).value());
    assert!(refused(&ended), "{ended:?}");
    // The same where the proof follows what the function hands on.
    run.line("same: a -> a = x => x").unwrap();
    let made = run
        .line("{ x: Show = T 1\nk: Integer -> String = n => { y = same (x, n)\n\"held\" }\nk }")
        .unwrap();
    let Value::Function(function) = made else {
        panic!("a function")
    };
    let mut function = Closure::clone(&function);
    function.captures = vec![wrong[2].clone()];
    let ended = run.with_input(
        "a: (Integer -> String) -> String = f => f 1\na",
        Some(Value::Function(Rc::new(function))),
    );
    assert_eq!(ended, Ok(Value::text("held")));
}

#[test]
fn an_argument_of_a_kept_function_holds_what_it_states() {
    let mut run = Run::new();
    let (right, wrong) = contents(&mut run);
    run.line(SHOWN).unwrap();
    let root = run.machine.retain_result().unwrap();
    for value in wrong {
        let ended = run
            .machine
            .run_root(&root, Some(value.clone()), LIMITS)
            .map(|_| Value::Unit);
        assert!(refused(&ended), "{value:?}: {ended:?}");
    }
    let outcome = run.machine.run_root(&root, Some(right[0].clone()), LIMITS);
    assert!(matches!(outcome, Ok(Outcome::Request(_))), "{outcome:?}");
}

/// A record of the host's module at the host's own opaque type.
#[test]
fn data_at_an_opaque_type_has_its_declared_fields() {
    let mut run = Run::new();
    let kept = packed(&run.show("net.Kept 1")).value().clone();
    let boxed = run.show("{ x: Show = net.Kept 1\nnet.Box x }");
    let boxed = packed(&boxed).value().clone();
    let just = run.line("Just (net.Kept 1)").unwrap();
    let inner = run.show("net.Kept 1");
    let text = || Value::text("no");
    let wrong = || fields(&kept, vec![text()]);
    let Value::Record(record) = &kept else {
        panic!("a record")
    };
    let mut ends = |value: &Value| {
        run.with_input(
            "o: net.Op -> Integer = x => net.opened x\no",
            Some(value.clone()),
        )
    };
    for value in [
        kept.clone(),
        boxed.clone(),
        just.clone(),
        Value::Int(1),
        text(),
        Value::seq(vec![Value::Int(1), kept.clone()]),
    ] {
        assert_eq!(ends(&value), Ok(Value::Int(1)), "{value:?}");
    }
    for value in [
        wrong(),
        fields(&kept, vec![]),
        Value::Record(Rc::new(Record {
            meaning: record.meaning,
            constructor: 7,
            fields: vec![],
        })),
        fields(&just, vec![wrong()]),
        fields(&boxed, vec![Value::seq(vec![wrong()])]),
        fields(&boxed, vec![fields(&inner, vec![text()])]),
        Value::seq(vec![Value::Int(1), wrong()]),
    ] {
        let ended = ends(&value);
        assert!(refused(&ended), "{value:?}: {ended:?}");
    }
}

/// What a type parameter takes keeps the types it states as well.
#[test]
fn data_at_a_type_parameter_has_its_declared_fields() {
    let mut run = Run::new();
    let (right, wrong) = contents(&mut run);
    for value in right {
        assert_eq!(run.with_input(ECHO, Some(value.clone())), Ok(value));
    }
    let bare = wrong
        .iter()
        .take(2)
        .map(|value| packed(value).value().clone());
    for value in bare.chain(wrong.clone()) {
        let ended = run.with_input(ECHO, Some(value.clone()));
        assert!(refused(&ended), "{value:?}: {ended:?}");
    }
}

/// The check looks at each part once: at every layer of a deep value, at the
/// elements of a wide one, and once at a part that is used many times.
#[test]
fn the_charge_grows_with_the_number_of_parts() {
    let mut run = Run::new();
    let t = run.show("T 1");
    let nest = run.show("{ x: Show = T 1\nN x }");
    let numbers = run.show("{ v: Vec<Integer> = [1]\nv }");
    let shows = run.show("{ x: Show = T 1\nv: Vec<Show> = [x]\nv }");
    let one = Value::Int(1);
    let deep = |count| {
        (0..count).fold(t.clone(), |value, _| fields(&nest, vec![value]))
    };
    let wide = |count| holding(&numbers, &Value::seq(vec![one.clone(); count]));
    let shared = |count| holding(&shows, &Value::seq(vec![t.clone(); count]));
    // The host's own records with no packing between them.
    let link = run.line("net.Link (net.mk 1)").unwrap();
    let bare =
        |count| (0..count).fold(one.clone(), |v, _| fields(&link, vec![v]));
    let show = "q: Show -> Integer = x => 1\nq";
    let opaque = "q: net.Op -> Integer = x => 1\nq";
    let made: [(&dyn Fn(usize) -> Value, &str); 4] = [
        (&deep, show),
        (&wide, show),
        (&shared, show),
        (&bare, opaque),
    ];
    // The whole proof fits this work; a look at all that is below each
    // layer would not.
    let limits = RunLimits {
        work: 2_000_000,
        ..LIMITS
    };
    for (index, (made, text)) in made.into_iter().enumerate() {
        let [few, many] = [100, 10_000].map(|count| {
            let ended = run.with_limits(text, Some(made(count)), limits);
            assert_eq!(ended, Ok(one.clone()), "{index}: {count}");
            run.machine.charged()
        });
        assert!(many <= 100 * few, "{index}: {few}, then {many}");
    }
}

const ECHO: &str = "e: a -> a = x => x\ne";

/// What becomes of `value` at `Show`, at a type parameter and as a reply.
fn entered(run: &mut Run, value: &Value) -> [Result<(), RunError>; 3] {
    let show = "took: Show -> Integer = x => 1\ntook";
    let input = run.with_input(show, Some(value.clone()));
    let echo = run.with_input(ECHO, Some(value.clone()));
    run.host.kept = Some(value.clone());
    let reply = run.line("{ x = net.one ()\n\"unused\" }");
    run.machine.abandon();
    [input, echo, reply].map(|ended| ended.map(|_| ()))
}

/// `value` with `new` for each part that is `old`.
fn changed(value: &Value, old: &Value, new: &Value) -> Value {
    match value {
        _ if value == old => new.clone(),
        Value::Packed(pack) => holding(value, &changed(pack.value(), old, new)),
        Value::Record(record) => {
            let parts = record.fields.iter();
            fields(value, parts.map(|part| changed(part, old, new)).collect())
        }
        other => other.clone(),
    }
}

/// A line may fix the type of a value that an earlier one packed. Both sides
/// of a comparison have it filled in, also when only the outer layer is newer.
#[test]
fn a_type_that_a_later_line_fixes_is_filled_in() {
    let slots = [
        ("Nothing", "Maybe<Integer>", "Just 1", Value::Unit),
        ("[]", "[Integer; 0]", "[]", Value::seq(vec![Value::Int(1)])),
    ];
    for net in [String::from(NET), format!("{NET}{RESOURCE}")] {
        for (open, fixed, right, wrong) in &slots {
            let mut run = Run::with(&net);
            for line in [
                "type Q<A>: Show { q: C<A> | Integer, r: A }",
                "impl Q<a>: Show { show = self => \"q\" }",
                "mkc: a -> C<a> = v => C v",
                "mkq: a -> Q<a> = v => { z: C<a> | Integer = mkc v\nQ z v }",
                &format!("[v] = [{open}]"),
                "k: Show = mkc v",
                "q: Show = mkq v",
            ] {
                run.line(line).unwrap();
            }
            let hole = run.line("v").unwrap();
            let right = run.line(&format!("{{ m: {fixed} = {right}\nm }}"));
            let right = right.unwrap();
            let before = ["k", "q", "N k"].map(|text| run.show(text));
            for value in &before {
                assert_eq!(entered(&mut run, value), [const { Ok(()) }; 3]);
            }
            run.line(&format!("fixed: {fixed} = v")).unwrap();
            let after =
                ["k", "q", "N k", "mkc v", "mkq v"].map(|text| run.show(text));
            for value in before.iter().chain(&after) {
                let value = &changed(value, &hole, &right);
                assert_eq!(entered(&mut run, value), [const { Ok(()) }; 3]);
                let value = &changed(value, &right, wrong);
                let ended = entered(&mut run, value);
                assert!(
                    matches!(
                        ended,
                        [
                            Err(RunError::InputMismatch { .. }),
                            Err(RunError::InputMismatch { .. }),
                            Err(RunError::InvalidReply)
                        ]
                    ),
                    "{value:?}: {ended:?}"
                );
            }
        }
    }
}

/// The same below a pack that holds a resource beside such a value.
#[test]
fn a_type_fixed_later_is_filled_in_beside_a_resource() {
    let mut run = Run::with(&format!("{NET}{RESOURCE}\npub type Key<T>: Show"));
    for line in [
        "type M<A>: Show { one: A, two: Show }",
        "impl M<a>: Show { show = self => \"m\" }",
        "type R<A>: net.Key<A> & Show { one: A, r: net.Rd<()> }",
        "impl R<a>: Show { show = self => \"r\" }",
        "type H<A>: Show { h: net.Key<A> }",
        "impl H<a>: Show { show = self => \"h\" }",
        "mk: a -> net.Rd<()> -> H<a> = v r => H (R v r)",
        "[v] = [Nothing]",
        "r: Show = net.open ()",
        "k: Show = M v r",
        "n: Show = N k",
        "w: Show = mk v (net.open ())",
    ] {
        run.line(line).unwrap();
    }
    let show = "took: Show -> Integer = x => 1\ntook";
    let before = ["k", "n", "w"].map(|text| run.line(text).unwrap());
    for value in &before {
        let ended = run.with_input(show, Some(value.clone()));
        assert_eq!(ended, Ok(Value::Int(1)));
    }
    run.line("fixed: Maybe<Integer> = v").unwrap();
    let after = run.show("M v r");
    for value in before.into_iter().chain([after]) {
        let ended = run.with_input(show, Some(value.clone()));
        assert_eq!(ended, Ok(Value::Int(1)), "{value:?}");
    }
}

/// A field's type may name a type parameter. Below one, a function there is
/// checked by the types it was made with.
#[test]
fn a_function_field_of_an_open_type_is_taken() {
    let mut run = Run::new();
    for line in [
        "type Hx<A> { g: A -> Integer, x: A }",
        "inc: Integer -> Integer = n => net.tcp n",
        "wide: Integer -> Integer -> Integer = m n => m",
    ] {
        run.line(line).unwrap();
    }
    let value = run.line("Hx inc 4").unwrap();
    let vec = run.line("[Hx inc 4]").unwrap();
    let pair = run.line("(Hx inc 4, 1)").unwrap();
    for (text, value) in [
        (ECHO, &value),
        (ECHO, &vec),
        (ECHO, &pair),
        ("q: Vec<a> -> Integer = v => 1\nq", &vec),
        ("q: (a * Integer) -> Integer = v => 1\nq", &pair),
        ("q: Hx<Integer> -> Integer = v => v.g v.x\nq", &value),
    ] {
        let ended = run.with_input(text, Some(value.clone()));
        assert!(ended.is_ok(), "{text}: {ended:?}");
    }
    // The proof does not follow a call of the field at its open type.
    let ended = run.with_input(
        "q: Hx<a> -> Integer = v => v.g v.x\nq",
        Some(value.clone()),
    );
    assert!(
        matches!(ended, Err(RunError::ValueProof { .. })),
        "{ended:?}"
    );
    let Value::Function(two) = run.line("wide 1").unwrap() else {
        panic!("a function")
    };
    let mut other = Closure::clone(&two);
    other.filled = vec![Value::text("no")];
    let made = vec![Value::Function(Rc::new(other)), Value::Int(4)];
    let ended = run.with_input(ECHO, Some(fields(&value, made)));
    assert!(refused(&ended), "{ended:?}");
}

/// A length that is a sum fits any other; the rest of its type is compared.
#[test]
fn a_type_beside_a_sum_is_compared() {
    let mut run = Run::with(&format!("{NET}\npub type Key<T>: Show"));
    for line in [
        "type R: net.Key<[Integer; 3]> & Show { r: Integer }",
        "impl R: Show { show = self => \"r\" }",
        "type H<n>: Show { h: net.Key<[Integer; n + 1]>, v: [Integer; n] }",
        "impl H<n>: Show { show = self => \"h\" }",
        "mk: net.Key<[Integer; n + 1]> -> [Integer; n] -> H<n> = k v => H k v",
        "k: net.Key<[Integer; 3]> = R 5",
        "type L<n> { l: [Integer; n + 1] | String }",
        "mkl: ([Integer; n + 1] | String) -> [Integer; n] -> L<n> = l v => L l",
        "three: [Integer; 3] | String = [1, 2, 3]",
    ] {
        run.line(line).unwrap();
    }
    let right = run.line("mk k [1, 2]").unwrap();
    let list = run.line("mkl three [1, 2]").unwrap();
    let (Value::Record(h), Value::Record(l)) = (&right, &list) else {
        panic!("records")
    };
    // `T` makes no claim to be a `Key`, and is no part of the union.
    let t = run.show("T 1");
    let wrong = fields(&right, vec![t.clone(), h.fields[1].clone()]);
    let choice = packed(&l.fields[0]).target_type().clone();
    let source = packed(&t).source_type().clone();
    let other = Packed::from_data(source, choice, packed(&t).value()).unwrap();
    let other = fields(&list, vec![Value::Packed(Rc::new(other))]);
    let shown = "q: H<2> -> Integer = v => 1\nq";
    for (text, value, taken) in [
        (ECHO, &right, true),
        (shown, &right, true),
        (ECHO, &wrong, false),
        (shown, &wrong, false),
        (ECHO, &list, true),
        (ECHO, &other, false),
    ] {
        let ended = run.with_input(text, Some(value.clone()));
        assert_eq!(
            (ended.is_ok(), refused(&ended)),
            (taken, !taken),
            "{ended:?}"
        );
        assert_eq!(run.host.calls, 0);
    }
    let shown = run.show("mk k [1, 2]");
    for (value, ends) in [
        (shown.clone(), Ok(Value::Int(1))),
        (holding(&shown, &wrong), Err(RunError::InvalidReply)),
    ] {
        run.host.kept = Some(value);
        assert_eq!(run.line("{ x = net.one ()\n1 }"), ends);
        run.machine.abandon();
    }
}

/// A bare record at a type parameter does not tell its own parameters. A
/// packed field still holds one of the types it may have there.
#[test]
fn a_part_of_an_open_union_is_an_instance_of_it() {
    let mut run = Run::new();
    for line in [
        "type D<A> { d: C<A> | Integer }",
        "type L<n> { l: [Integer; n + 1] | String }",
        "mkc: a -> C<a> = v => C v",
        "mkd: a -> D<a> = v => { z: C<a> | Integer = mkc v\nD z }",
        "once: a -> C<a> -> D<a> = v c => D c",
        "mkl: ([Integer; n + 1] | String) -> [Integer; n] -> L<n> = l v => L l",
        "three: [Integer; 3] | String = [1, 2, 3]",
    ] {
        run.line(line).unwrap();
    }
    let right = [
        "D 1",
        "once 1 (mkc 1)",
        "mkd 1",
        "mkd (T 1)",
        "mkl three [1, 2]",
    ]
    .map(|text| run.line(text).unwrap());
    let choice = |value: &Value| {
        let Value::Record(record) = value else {
            panic!("a record")
        };
        packed(&record.fields[0]).target_type().clone()
    };
    let t = run.show("T 1");
    let stated = packed(&t);
    let source = stated.source_type().clone();
    let other = Packed::from_data(source, choice(&right[0]), stated.value());
    let wrong = fields(&right[0], vec![Value::Packed(Rc::new(other.unwrap()))]);
    for value in right {
        let ended = run.with_input(ECHO, Some(value.clone()));
        assert_eq!(ended, Ok(value));
    }
    let ended = run.with_input(ECHO, Some(wrong));
    assert!(refused(&ended), "{ended:?}");
}

/// One part at the opaque types of two modules is looked at for each.
#[test]
fn a_shared_part_is_asked_for_each_module() {
    let mut run = Run::new();
    run.line("use other").unwrap();
    let kept = packed(&run.show("net.Kept 1")).value().clone();
    for (types, made) in [
        ("a: net.Op, b: other.Op", "(net.mk 1) (other.mk 1)"),
        ("a: other.Op, b: net.Op", "(other.mk 1) (net.mk 1)"),
    ] {
        run.line(&format!("type H {{ {types} }}")).unwrap();
        let both = run.line(&format!("H {made}")).unwrap();
        assert_eq!(run.with_input(ECHO, Some(both.clone())), Ok(both.clone()));
        let wrong = fields(&both, vec![kept.clone(), kept.clone()]);
        let ended = run.with_input(ECHO, Some(wrong));
        assert!(refused(&ended), "{types}: {ended:?}");
    }
}

/// A length that is a sum, in the claim of a record that holds a resource.
#[test]
fn a_sum_in_a_claim_beside_a_resource_is_taken_as_it_is() {
    let net = format!("{NET}{RESOURCE}\npub type Key<T>: Show");
    let mut run = Run::with(&net);
    for line in [
        "type R: net.Key<[Integer; 3]> & Show { r: net.Rd<()> }",
        "impl R: Show { show = self => \"r\" }",
        "type H<n>: Show { h: net.Key<[Integer; n + 1]>, v: [Integer; n] }",
        "impl H<n>: Show { show = self => \"h\" }",
        "mk: net.Key<[Integer; n + 1]> -> [Integer; n] -> H<n> = k v => H k v",
        "k: net.Key<[Integer; 3]> = R (net.open ())",
        "x: Show = mk k [1, 2]",
    ] {
        run.line(line).unwrap();
    }
    let value = run.line("x").unwrap();
    let show = "took: Show -> Integer = x => 1\ntook";
    assert_eq!(run.with_input(show, Some(value)), Ok(Value::Int(1)));
}

/// The host's own generic opaque type, claimed below a type that does not
/// tell its parameter.
#[test]
fn a_record_at_a_generic_opaque_type_is_taken() {
    let mut run = Run::with(&format!("{NET}\npub type Key<T>: Show"));
    run.line("type R<A>: net.Key<A> & Show { n: A }\nimpl R<a>: Show { show = self => \"r\" }").unwrap();
    run.line("type H<A>: Show { h: net.Key<A> }\nimpl H<a>: Show { show = self => \"h\" }").unwrap();
    run.line("mk: a -> H<a> = v => H (R v)").unwrap();
    run.line("[v] = [Nothing]").unwrap();
    run.line("k: Show = mk v").unwrap();
    for fixed in ["()", "fixed: Maybe<Integer> = v"] {
        run.line(fixed).unwrap();
        for text in ["H (R 1)", "mk 1", "k", "{ x: Show = mk v\nx }"] {
            let value = run.line(text).unwrap();
            assert_eq!(run.with_input(ECHO, Some(value.clone())), Ok(value));
        }
    }
}

/// A function may hold at `Show` what generic code made: a value of a union
/// packed once more, and a function with a length that is a sum in its type.
#[test]
fn a_function_holds_at_show_what_generic_code_made() {
    for net in [String::from(NET), format!("{NET}{RESOURCE}")] {
        let mut run = Run::with(&net);
        for line in [
            "type A<A>: Show { a: A | String }",
            "impl A<a>: Show { show = self => \"a\" }",
            "mka: a -> A<a> = v => { z: a | String = v\nA z }",
            "type L<A, n>: Show { l: [A; n + 1] | [A; n] | String, o: A }",
            "impl L<a, n>: Show { show = self => \"l\" }",
            "mkl: [a; n + 1] -> [a; n] -> a -> L<a, n> = u v w => { z: [a; n + 1] | [a; n] | String = u\nL z w }",
            "type S<n>: Show { g: [Integer; n + 1] -> Integer, x: [Integer; n] }",
            "impl S<n>: Show { show = self => \"s\" }",
            "mks: [Integer; n + 1] -> [Integer; n] -> S<n> = u v => S (y => 1) v",
            "keep: Show -> Integer -> Show = s n => s",
            "type K: Show { k: Integer -> Show }",
            "impl K: Show { show = self => show (self.k 1) }",
        ] {
            run.line(line).unwrap();
        }
        for (made, text) in [
            ("mka 6", "a"),
            ("mkl [1, 1, 1] [1, 1] 1", "l"),
            ("mks [1, 2, 3] [1, 2]", "s"),
        ] {
            run.line(&format!("s: Show = {made}")).unwrap();
            // Kept from an earlier line, bare and in a record.
            run.line("f = keep s\nk = K f").unwrap();
            for used in ["show (f 1)", "show (k.k 1)"] {
                assert_eq!(
                    run.line(used),
                    Ok(Value::text(text)),
                    "{made}: {used}"
                );
            }
            let kept = run.line("f").unwrap();
            for input in
                ["q: (Integer -> Show) -> String = f => show (f 1)\nq", ECHO]
            {
                let ended = run.with_input(input, Some(kept.clone()));
                assert!(ended.is_ok(), "{made}: {input}: {ended:?}");
            }
            let shown = run.show("k");
            assert_eq!(entered(&mut run, &shown), [const { Ok(()) }; 3]);
        }
    }
}

/// A value of a union packed once more is taken where the type does not tell
/// its parts, but not at the union itself. The same part at both places is
/// looked at for each, in either order.
#[test]
fn a_part_shared_with_an_opaque_type_is_checked_at_its_own() {
    let mut run = Run::new();
    for line in [
        "type I: Show { i: Integer | String }",
        "impl I: Show { show = self => \"i\" }",
        "type First: Show { i: Integer | String, s: Show }",
        "impl First: Show { show = self => \"f\" }",
        "type Last: Show { s: Show, i: Integer | String }",
        "impl Last: Show { show = self => \"l\" }",
        "keep: a -> Integer -> a = v n => v",
    ] {
        run.line(line).unwrap();
    }
    let held = run.show("I 1");
    let Value::Record(record) = packed(&held).value() else {
        panic!("a record")
    };
    let once = &record.fields[0];
    let union = packed(once).target_type().clone();
    let twice = Packed::from_data(union.clone(), union, once).unwrap();
    let twice = Value::Packed(Rc::new(twice));
    let shown = fields(&held, vec![twice.clone()]);
    assert_eq!(entered(&mut run, &shown), [const { Ok(()) }; 3]);
    for (name, made, first) in [
        ("First", "First 1 (I 1)", true),
        ("Last", "Last (I 1) 1", false),
    ] {
        let like = run.line(made).unwrap();
        let kept = run.line(&format!("keep ({made})")).unwrap();
        let Value::Function(kept) = kept else {
            panic!("a function")
        };
        for (part, taken) in [(once, true), (&twice, false)] {
            let held = fields(&held, vec![part.clone()]);
            let parts = if first {
                vec![part.clone(), held]
            } else {
                vec![held, part.clone()]
            };
            let value = fields(&like, parts);
            let mut function = Closure::clone(&kept);
            function.captures = vec![value.clone()];
            let function = Value::Function(Rc::new(function));
            for (text, value) in [
                (format!("q: {name} -> Integer = v => 1\nq"), value),
                (
                    format!("q: (Integer -> {name}) -> Integer = f => 1\nq"),
                    function,
                ),
            ] {
                let ended = run.with_input(&text, Some(value));
                assert_eq!(
                    (ended.is_ok(), refused(&ended)),
                    (taken, !taken),
                    "{text}: {ended:?}"
                );
            }
        }
    }
}
