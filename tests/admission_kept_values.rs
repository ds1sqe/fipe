//! What a host keeps from a run and hands back at an opaque type such as
//! `Show`, as an input or as a reply: plain data that another script made is
//! taken, and so is what generic code made.

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, Executable, HostCall,
    Limits, Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits,
    Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::{resource::ResourceDomain, Closure, Packed, Record, Value},
};
use std::rc::Rc;

const NET: &str = "\
pub one: () -> Show
pub type Op
pub type Link { pub next: Op }
pub mk: Integer -> Op";
/// With a type of resources declared, a session compares at another price.
const RESOURCE: &str = "
pub type resource Rd<T>
pub open: () -> Rd<()>
impl Rd<a>: Show { show: (self: Self) -> String }";

const TYPES: &str =
    "use net\ntype T: Show { n: Integer }\ntype N: Show { next: Show }";

const LIMITS: RunLimits = RunLimits {
    nodes: 10_000_000,
    edges: 40_000_000,
    members: 65_536,
    work: 1_000_000_000,
};

#[derive(Default)]
struct Host {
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
                        if let Ok(ty) = call.pending_resource_type() {
                            let key = Rc::from(&b"entry"[..]);
                            let value = host.domain.issue(&ty, key);
                            return Reply::Value(Ok(value));
                        }
                        Reply::Value(Ok(match (&*name, call.arguments()) {
                            ("one" | "text", _) => host.kept.clone().unwrap(),
                            ("mk", _) => Value::Int(1),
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
        let code = self.code(text);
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

const fn refused(ended: &Result<Value, RunError>) -> bool {
    matches!(
        ended,
        Err(RunError::InputMismatch { .. }
            | RunError::InvalidInputReference { .. })
    )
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

/// The lines before `LONG`, which makes a list of 100,000 cells in a script.
const BEFORE_LONG: [&str; 4] = [
    "type L { Nil, Cons(h: Integer, t: L) }",
    "ten: Vec<Integer> = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]",
    "none: Vec<Integer> = []\nr = ten | fold none (l n => l ++ ten)",
    "more: L -> L = x => r | fold x (a m => r | fold a (l n => Cons n l))",
];
const LONG: &str = "ten | fold Nil (l n => more l)";

/// Records and packed values by turns, 100,000 layers of them.
fn deep(run: &mut Run) -> Value {
    let t = run.show("T 1");
    let nest = run.show("{ x: Show = T 1\nN x }");
    (0..50_000).fold(t, |value, _| fields(&nest, vec![value]))
}

/// Runs `lines` on a stack where one frame for each layer would not fit.
fn on_a_small_stack(lines: fn()) {
    let small = std::thread::Builder::new().stack_size(512 * 1024);
    small.spawn(lines).unwrap().join().unwrap();
}

/// A host may let go of deep records and packed values on a small stack: a
/// result, a value it keeps, an input and a reply.
#[test]
fn a_deep_value_is_let_go_on_a_small_stack() {
    on_a_small_stack(|| {
        let mut run = Run::new();
        for line in BEFORE_LONG {
            run.line(line).unwrap();
        }
        let result = run.line(LONG).unwrap();
        let input = deep(&mut run);
        let input =
            run.with_input("q: Show -> Integer = x => 1\nq", Some(input));
        assert_eq!(input, Ok(Value::Int(1)));
        run.host.kept = Some(deep(&mut run));
        let reply = run.line("{ x = net.one ()\n1 }");
        assert_eq!(reply, Ok(Value::Int(1)));
        let kept = run.host.kept.take();
        // What the machine still holds of them goes with it.
        drop(run);
        drop(kept);
        let Value::Record(first) = &result else {
            panic!("a record")
        };
        assert_eq!(first.fields[0], Value::Int(10));
        drop(result);
    });
}

/// So may a machine that is dropped before its run ends: while a call with
/// such an argument waits, and entered with such an input.
#[test]
fn a_machine_that_holds_a_deep_value_is_dropped_on_a_small_stack() {
    on_a_small_stack(|| {
        let mut run = Run::with(&format!("{NET}\npub give: a -> Integer"));
        for line in BEFORE_LONG {
            run.line(line).unwrap();
        }
        let code = run.code(&format!("net.give ({LONG})"));
        let waits = run.machine.run(&code, LIMITS).unwrap();
        assert!(matches!(waits, Outcome::Request(_)));
        drop(waits);
        drop(run);
    });
    on_a_small_stack(|| {
        let mut run = Run::new();
        let input = deep(&mut run);
        let code = run.code("q: Show -> Integer = x => 1\nq");
        run.machine.begin_with_input(&code, input, LIMITS).unwrap();
        drop(run);
    });
}

/// The lines after `BEFORE_LONG` and before `NESTED`, which makes 100,000
/// lists, each directly in the next: no record is between them.
const BEFORE_NESTED: [&str; 2] = [
    "type Nest: Vec<Nest> where (len self) < 5\nzero: Nest = []",
    "wrap: Nest -> Nest = l => [l]\n\
     more_nest: Nest -> Nest = x => r | fold x (a m => r | fold a (l n => wrap l))",
];
const NESTED: &str = "ten | fold zero (l n => more_nest l)";
const TAKES_NESTED: &str = "q: Nest -> Integer = x => 1\nq";

/// A session with the lines before `NESTED`.
fn nesting() -> Run {
    let net = "\npub give: a -> Integer\npub text: () -> String";
    let mut run = Run::with(&format!("{NET}{net}"));
    for line in BEFORE_LONG.into_iter().chain(BEFORE_NESTED) {
        run.line(line).unwrap();
    }
    run
}

/// What `NESTED` makes, held by the caller alone: another line ran since.
fn nested(run: &mut Run) -> Value {
    let value = run.line(NESTED).unwrap();
    run.line("1").unwrap();
    value
}

/// Lists directly in lists go with `Value::release`, and a machine does the
/// same with those it was given: an input that the next line replaces, and an
/// input or a reply that it refuses.
#[test]
fn a_list_of_itself_is_let_go_on_a_small_stack() {
    on_a_small_stack(|| {
        let mut run = nesting();
        nested(&mut run).release();

        let input = nested(&mut run);
        let taken = run.with_input(TAKES_NESTED, Some(input));
        assert_eq!(taken, Ok(Value::Int(1)));
        run.line("1").unwrap();

        let input = nested(&mut run);
        let text = "t: String -> Integer = x => 1\nt";
        assert!(refused(&run.with_input(text, Some(input))));

        let reply = nested(&mut run);
        run.host.kept = Some(Value::text("kept"));
        let code = run.code("net.text ()");
        let waits = run.machine.run(&code, LIMITS).unwrap();
        assert!(matches!(waits, Outcome::Request(_)));
        let call = run.machine.dispatch(&mut run.host, LIMITS).unwrap();
        let (call, _) = call.into_parts();
        let reply = Reply::Value(Ok(reply));
        let ended = run.machine.reply(&call, reply, LIMITS);
        assert!(matches!(ended, Err(RunError::InvalidReply)));
    });
}

/// So does a machine that is dropped with such an input, or while a call
/// waits with such an argument or in a `with` block with such a value. So
/// does its checkpoint.
#[test]
fn a_machine_that_holds_a_list_of_itself_is_dropped_on_a_small_stack() {
    on_a_small_stack(|| {
        let mut run = nesting();
        let input = nested(&mut run);
        let code = run.code(TAKES_NESTED);
        run.machine.begin_with_input(&code, input, LIMITS).unwrap();
        drop(run);
    });
    on_a_small_stack(|| {
        let argument = format!("net.give ({NESTED})");
        let within = format!("with nest ({NESTED}) {{ net.give 1 }}");
        for (call, copied) in
            [(&argument, false), (&within, false), (&within, true)]
        {
            let mut run = nesting();
            let code = run.code(call);
            let waits = run.machine.run(&code, LIMITS).unwrap();
            let Outcome::Request(request) = waits else {
                panic!("a call")
            };
            request.release();
            let copy = copied.then(|| run.machine.checkpoint().unwrap());
            drop(run);
            drop(copy);
        }
    });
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

/// A line may fix the type of a value that an earlier one packed beside a
/// resource.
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

/// What a script makes at `Show`, and how it is shown.
const PLAIN: [(&str, &str); 5] = [
    ("5", "5"),
    ("\"text\"", "\"text\""),
    ("1.5", "1.5"),
    ("[1, 2]", "[1, 2]"),
    ("(1, \"a\")", "(1, \"a\")"),
];

/// The number by which a packed value states its type belongs to the script
/// that made it. Each of these has another type at that number, or none.
const RECEIVERS: [&str; 6] = [
    "",
    "s = \"a\"\nm = Just s\nk = [1.5]\n",
    "n = 1\n",
    "z: Show = 7\n",
    "type U: Show { m: Integer }\nimpl U: Show { show = self => show (self.m + 100) }\n",
    "type U: Show { m: String }\nimpl U: Show { show = self => self.m }\nu: Show = U \"w\"\n",
];

/// Scripts over one module; every `get` replies what the last `put` gave.
struct Scripts {
    declarations: Declarations,
    offers: Rc<Offers<'static, Option<Value>, Reply>>,
    kept: Option<Value>,
}

impl Scripts {
    fn new() -> Self {
        let mut declarations = Declarations::new();
        declarations
            .module("app", "pub put: Show -> ()\npub get: () -> Show")
            .unwrap();
        let checked =
            CheckedDeclarations::check(&declarations, &[], Limits::default())
                .unwrap();
        let rows = (0..checked.members().len())
            .filter_map(|index| {
                Some(Offer::new(
                    checked.declaration(index)?,
                    Transport::Value,
                    |kept: &mut Option<Value>, call: HostCall<'_>| {
                        Reply::Value(Ok(match call.arguments() {
                            [value @ Value::Packed(_)] => {
                                *kept = Some(value.clone());
                                Value::Unit
                            }
                            _ => kept.clone().unwrap(),
                        }))
                    },
                ))
            })
            .collect();
        let offers =
            Offers::new(checked, rows, OfferLimits::default()).unwrap();
        Self {
            declarations,
            offers: Rc::new(offers),
            kept: None,
        }
    }

    fn check(&self, lines: &str) -> Executable {
        let text = format!("use app\n{lines}");
        let code = Executable::check_script(
            &text,
            "main",
            vec![],
            &self.declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let wrong = code.diagnostics();
        assert!(wrong.is_empty(), "{text}: {wrong:?}");
        code.into_executable().unwrap()
    }

    fn run(
        &mut self,
        code: &Executable,
        input: Option<Value>,
        at_call: bool,
    ) -> Result<Value, RunError> {
        let mut machine = CheckedMachine::new(Rc::clone(&self.offers), None);
        if at_call {
            machine = machine.at_call();
        }
        let mut outcome = match input {
            Some(input) => machine.run_with_input(code, input, LIMITS)?,
            None => machine.run(code, LIMITS)?,
        };
        loop {
            match outcome {
                Outcome::Done(result) => return Ok(result.unwrap()),
                Outcome::Request(_) => {
                    let (call, reply) =
                        machine.dispatch(&mut self.kept, LIMITS)?.into_parts();
                    outcome = machine.reply(&call, reply, LIMITS)?;
                }
            }
        }
    }
}

#[test]
fn plain_data_of_one_script_is_taken_by_another() {
    let mut scripts = Scripts::new();
    let values = PLAIN.map(|(made, shown)| {
        let giver = scripts.check(&format!("app.put ({made})"));
        scripts.run(&giver, None, false).unwrap();
        (scripts.kept.take().unwrap(), Value::text(shown))
    });
    for lines in RECEIVERS {
        let [given, input, used] = [
            "app.get ()",
            "f: Show -> String = x => show x\nf",
            "show (app.get ())",
        ]
        .map(|last| scripts.check(&format!("{lines}{last}")));
        for (value, shown) in &values {
            scripts.kept = Some(value.clone());
            for at_call in [false, true] {
                let ended = scripts.run(&given, None, at_call);
                assert_eq!(ended.as_ref(), Ok(value), "{lines}");
                let ended = scripts.run(&input, Some(value.clone()), at_call);
                assert_eq!(ended.as_ref(), Ok(shown), "{lines}");
            }
            // A proof does not follow the content of such a reply.
            let ended = scripts.run(&used, None, false);
            assert!(
                matches!(ended, Err(RunError::Incomplete { .. })),
                "{lines}: {ended:?}"
            );
            let ended = scripts.run(&used, None, true);
            assert_eq!(ended.as_ref(), Ok(shown), "{lines}");
        }
    }
}
