//! Walks over packed values: `show`, `==` and `len` pick a written row by the
//! tag of the value inside, which no static type names. Admission lists every
//! declared member that such a row may call: an admitted run reaches no
//! other, and a program whose rows call none needs none.

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, Executable, HostCall,
    Limits, Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits,
    TransferLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
    vm::Fault,
};
use std::rc::Rc;

const NET: &str = "\
pub tcp: Integer -> Integer
pub udp: Integer -> Integer
pub echo: a -> a
pub pair: Integer -> (Integer * Integer)
pub one: () -> Show
pub many: () -> Vec<Show>
pub load: () -> ((Integer -> String) * ())
pub type Stamp: Show
pub stamp: () -> Stamp
impl Stamp: Show { show: (self: Self) -> String }";

/// `T` packs as each limit; every written row of it asks the host.
const T: &str = "\
size: Integer -> Natural = n => len (show (net.tcp n))
type T: Show & Eq & Len { n: Integer }
impl T: Show { show = self => show (net.tcp self.n) }
impl T: Eq { eq = other self => (net.tcp self.n) == (net.tcp other.n) }
impl T: Len { len = self => size self.n }
";

/// `F` holds a function, and its row calls it.
const F: &str = "\
type F: Show { f: Integer -> String }
impl F: Show { show = self => self.f 1 }
";

/// A function that asks the host.
const H: &str = "h: Integer -> String = n => show (net.tcp n)\n";

type Machine = CheckedMachine<'static, Host, Reply>;

#[derive(Default)]
struct Host {
    calls: Vec<String>,
    /// What `load` gives back.
    kept: Option<Value>,
}

/// A host member whose type takes far more work to compare than `tcp`.
fn wide() -> String {
    let fields = (0..60)
        .map(|n| format!("f{n}: Integer, "))
        .collect::<Vec<_>>()
        .concat();
    format!("pub type Wide {{ {fields}last: Integer }}\npub wide: Integer -> Wide\n")
}

fn header() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module("net", &format!("{}{NET}", wide()))
        .unwrap();
    declarations
}

fn offers(
    names: &[&str],
    transport: Transport,
) -> Rc<Offers<'static, Host, Reply>> {
    let checked =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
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
                        ("load", _) => host.kept.clone().unwrap(),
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

/// A session, its machine and the host both use.
struct Run {
    source: CheckedSession,
    machine: Machine,
    host: Host,
}

impl Run {
    fn new(names: &[&str], transport: Transport) -> Self {
        Self {
            source: CheckedSession::new(
                header(),
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap(),
            machine: CheckedMachine::new(offers(names, transport), None),
            host: Host::default(),
        }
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

    fn line(
        &mut self,
        text: &str,
        input: Option<Value>,
    ) -> Result<Value, RunError> {
        let code = self.code(text);
        let limits = RunLimits::default();
        let outcome = match input {
            Some(input) => self.machine.run_with_input(&code, input, limits),
            None => self.machine.run(&code, limits),
        }?;
        finish(&mut self.machine, &mut self.host, outcome)
    }

    /// The earlier lines, each on its own, then the last.
    fn lines(&mut self, lines: &[&str]) -> Result<Value, RunError> {
        let (last, earlier) = lines.split_last().unwrap();
        for text in earlier {
            self.line(text, None).expect(text);
        }
        self.line(last, None)
    }
}

/// Drive a started run to its value.
fn finish(
    machine: &mut Machine,
    host: &mut Host,
    mut outcome: Outcome<Result<Value, Fault>>,
) -> Result<Value, RunError> {
    let limits = RunLimits::default();
    loop {
        match outcome {
            Outcome::Done(result) => return Ok(result.unwrap()),
            Outcome::Request(_) => {
                let (call, reply) =
                    machine.dispatch(host, limits)?.into_parts();
                outcome = machine.reply(&call, reply, limits)?;
            }
        }
    }
}

/// One script: with `names` offered it gives `value` after `calls`; with
/// none offered it is refused before any call.
fn assert_listed(names: &[&str], text: &str, value: &Value, calls: &[&str]) {
    let text = format!("use net\n{text}");
    let mut run = Run::new(names, Transport::Value);
    assert_eq!(run.line(&text, None).as_ref(), Ok(value), "{text}");
    assert_eq!(run.host.calls, calls, "{text}");
    let mut run = Run::new(&[], Transport::Value);
    let refused = run.line(&text, None);
    assert!(
        matches!(refused, Err(RunError::MissingMember { .. })),
        "{text}: {refused:?}"
    );
    assert!(run.host.calls.is_empty(), "{text}");
}

fn assert_tcp(text: &str, value: &str) {
    assert_listed(&["tcp"], text, &Value::text(value), &["tcp"]);
}

// Where a walk meets a packed value.

#[test]
fn a_walk_over_a_packed_value_lists_the_members_of_its_rows() {
    for (tail, value) in [
        ("x: Show = T 1\nshow x", "1001"),
        (
            "name: Show a => a -> String = x => show x\nx: Show = T 1\nname x",
            "1001",
        ),
        ("xs: Vec<Show> = [T 1]\nxs.show", "[1001]"),
        ("x: Show = T 1\nshow (x, 1)", "(1001, 1)"),
        ("type U: Show { s: Show }\nshow (U (T 1))", "U 1001"),
        ("xs: Vec<Show> = [T 1]\nxs | map show | join \"\"", "1001"),
        ("x: Len = T 1\nshow (len x)", "4"),
    ] {
        assert_tcp(&format!("{T}{tail}"), value);
    }
    assert_listed(
        &["tcp"],
        &format!("{T}xs: Vec<Eq> = [T 1]\nshow (xs == xs)"),
        &Value::text("True"),
        &["tcp", "tcp"],
    );
}

#[test]
fn a_row_below_the_value_inside_is_listed() {
    assert_tcp(
        &format!("{T}type U: Show {{ t: T }}\nx: Show = U (T 1)\nshow x"),
        "U 1001",
    );
    assert_tcp(
        &format!("{T}type U: Show {{ n: Integer }}\nimpl U: Show {{ show = self => {{ x: Show = T self.n\nshow x }} }}\nx: Show = U 1\nshow x"),
        "1001",
    );
}

#[test]
fn a_row_of_a_generic_type_is_listed() {
    let g = "type G<A>: Show { v: A }\nimpl G<a>: Show { show = self => show (net.tcp 1) }\n";
    assert_listed(
        &["tcp"],
        &format!(
            "{g}xs: Vec<Show> = [G 1, G \"x\"]\nxs | map show | join \" \""
        ),
        &Value::text("1001 1001"),
        &["tcp", "tcp"],
    );
    // The rule does not know which types are packed: a row that is never
    // picked is listed too.
    let text = format!("use net\n{g}x: Show = 5\nshow x");
    let mut run = Run::new(&["tcp"], Transport::Value);
    assert_eq!(run.line(&text, None), Ok(Value::text("5")));
    assert!(run.host.calls.is_empty());
    let mut run = Run::new(&[], Transport::Value);
    assert!(matches!(
        run.line(&text, None),
        Err(RunError::MissingMember { .. })
    ));
}

// What the code of a row runs.

/// A packed `S` whose row gives `body`, and its `show`.
fn row(before: &str, body: &str) -> String {
    format!("{before}type S: Show {{ n: Integer }}\nimpl S: Show {{ show = self => {body} }}\ns: Show = S 1\nshow s")
}

#[test]
fn members_and_walks_in_a_row_are_followed() {
    let k = "type Ask where self.ask: Integer\ntype K: Ask & Eq { n: Integer }\nimpl K: Ask { ask = self => net.tcp self.n }\nimpl K: Eq { eq = other self => (net.tcp 1) == 0 }\n";
    let d = "type D: Eq { k: K }\n";
    for (before, body, value) in [
        // A dispatched member, by type and by tag.
        (
            "get: Ask a => a -> Integer = x => x.ask\n",
            "show (get (K 1))",
            "1001",
        ),
        (
            "get: Ask -> Integer = x => x.ask\n",
            "show (get (K 1))",
            "1001",
        ),
        // A native and a derived walk of another member.
        ("", "show ([K 1] == [K 1])", "False"),
        (d, "show ((D (K 1)) == (D (K 1)))", "False"),
        // A member taken as a function.
        ("", "{ f = (K 1).ask\nshow f }", "1001"),
    ] {
        assert_tcp(&row(&format!("{k}{before}"), body), value);
    }
}

/// Two members of one type, each called by a row of its own: the offer of one
/// does not stand for the other.
#[test]
fn rows_that_call_two_members_need_both() {
    let v = Transport::Value;
    for (other, picked) in [("tcp", "udp"), ("udp", "tcp")] {
        let text = format!(
            "use net
type S: Show {{ n: Integer }}
impl S: Show {{ show = self => show (net.{other} self.n) }}
type R: Show {{ n: Integer }}
impl R: Show {{ show = self => show (net.{picked} self.n) }}
x: Show = R 1
show x"
        );
        let mut run = Run::new(&["tcp", "udp"], v);
        assert_eq!(run.line(&text, None), Ok(Value::text("1001")));
        assert_eq!(run.host.calls, [picked]);
        for offered in [other, picked] {
            let mut run = Run::new(&[offered], v);
            let refused = run.line(&text, None);
            assert!(
                matches!(refused, Err(RunError::MissingMember { .. })),
                "{offered}: {refused:?}"
            );
            assert!(run.host.calls.is_empty());
        }
    }
}

/// Main calls `ask` too, and the trace leaves out the branch never taken. The
/// row's code holds it, so its member is needed.
#[test]
fn a_branch_the_trace_leaves_out_is_read_in_a_row() {
    let ask = "use net\nask: Integer -> Integer = n => if True { net.tcp n } else { net.udp n }\na = ask 1\n";
    let text = row(ask, "show (ask self.n)");
    let mut run = Run::new(&["tcp", "udp"], Transport::Value);
    assert_eq!(run.line(&text, None), Ok(Value::text("1001")));
    assert_eq!(run.host.calls, ["tcp", "tcp"]);
    let mut run = Run::new(&["tcp"], Transport::Value);
    let refused = run.line(&text, None);
    assert!(matches!(refused, Err(RunError::MissingMember { .. })));
    assert!(run.host.calls.is_empty());
}

#[test]
fn a_where_test_in_a_row_is_followed() {
    let p = "size: () -> Natural = () => len (show (net.tcp 1))\ntype L: Len { n: Integer }\nimpl L: Len { len = self => size () }\npack: Integer -> Len = n => L n\ntype P: Integer where (len (pack self)) > 0\n";
    for (before, body) in [
        // At a typed name, a parameter, a conversion and a pattern.
        ("", "{ p: P = self.n\nshow p }"),
        ("take: P -> Integer = p => 1\n", "show (take self.n)"),
        ("", "show (to<P> self.n)"),
        ("", "self.n | try<P> | { Ok p => show p, Err e => \"no\" }"),
        ("", "self.n | { P p => show p, _ => \"no\" }"),
    ] {
        assert_tcp(&row(&format!("{p}{before}"), body), "1");
    }
}

#[test]
fn a_host_row_is_listed() {
    let calls = ["stamp", "show"];
    let stamp = Value::text("stamp");
    assert_listed(&calls, "x: Show = net.stamp ()\nshow x", &stamp, &calls);
    let mut run = Run::new(&["stamp"], Transport::Value);
    assert!(matches!(
        run.line("use net\nx: Show = net.stamp ()\nshow x", None),
        Err(RunError::MissingMember { .. })
    ));
    assert!(run.host.calls.is_empty());
}

// Functions a row calls and its own code did not make.

/// A function whose Host call is reached only through a written `read` row,
/// which the trace does not list for a function it sees no call of.
const READS: &str = "\
type D: Read { n: Integer }
impl D: Read { read = t => Ok (D (net.tcp 1)) }
reads: Integer -> String = n => { r: Result<D, ParseError> = read \"1\"
r | { Ok d => show d.n, Err e => \"e\" } }
";

#[test]
fn a_function_a_row_takes_out_of_its_value_is_covered() {
    let r = "type R { f: Integer -> String }\n";
    for (before, fields, held, body) in [
        ("", "f: Integer -> String", "reads", "self.f 1"),
        (
            "run = r => r.f 1\n",
            "f: Integer -> String",
            "reads",
            "run self",
        ),
        (
            "",
            "p: (Integer * (Integer -> String))",
            "(1, reads)",
            "{ (a, g) = self.p\ng a }",
        ),
        (
            "",
            "fs: Vec<Integer -> String>",
            "[reads]",
            "self.fs | map (g => g 1) | join \"\"",
        ),
        (
            "",
            "fs: [Integer -> String; 1]",
            "[reads]",
            "self.fs.fold \"\" (a g => a ++ (g 1))",
        ),
        (
            "",
            "m: Maybe<Integer -> String>",
            "(Just reads)",
            "self.m | { Just g => g 1, Nothing => \"\" }",
        ),
        (r, "r: R", "(R reads)", "self.r | { R f => f 1 }"),
        (
            r,
            "r: Vec<R>",
            "[R reads]",
            "self.r | map .f | map (g => g 1) | join \"\"",
        ),
    ] {
        assert_tcp(
            &format!("{READS}{before}type S: Show {{ {fields} }}\nimpl S: Show {{ show = self => {body} }}\ns: Show = S {held}\nshow s"),
            "1001",
        );
    }
}

#[test]
fn a_function_a_row_reads_from_a_global_is_covered() {
    let make = "make: Integer -> Integer -> String = a n => show (net.tcp n)\n";
    for (before, body) in [
        (format!("{make}k = make 1\n"), "k 1"),
        (format!("{H}k = (1, h)\n"), "{ (a, g) = k\ng a }"),
        (format!("{H}k = [h]\n"), "k | map (g => g 1) | join \"\""),
        // Made by the row itself.
        (H.into(), "[h] | map (g => g 1) | join \"\""),
    ] {
        assert_tcp(&row(&before, body), "1001");
    }
}

const MEMBERS: &[&str] = &["tcp", "udp", "echo"];

/// The last line after the earlier ones, which run with every member. A line
/// `go` is a function: it is kept and called with 1.
fn last(lines: &[&str], names: &[&str]) -> (Result<Value, RunError>, Host) {
    let (last, earlier) = lines.split_last().unwrap();
    let mut run = Run::new(MEMBERS, Transport::Value);
    run.line("use net", None).unwrap();
    for text in earlier {
        run.line(text, None).expect(text);
    }
    let limits = RunLimits::default();
    let root = (*last == "go").then(|| {
        run.line(last, None).unwrap();
        run.machine.retain_result().unwrap()
    });
    run.host.calls.clear();
    run.machine
        .replace_offers(offers(names, Transport::Value), limits)
        .unwrap();
    let value = match root {
        Some(root) => run
            .machine
            .run_root(&root, Some(Value::Int(1)), limits)
            .and_then(|run_root| {
                finish(&mut run.machine, &mut run.host, run_root)
            }),
        None => run.line(last, None),
    };
    (value, run.host)
}

/// With every member the last line gives `value` after `calls`. Without one
/// of `needed` it is refused before any call; without another it still runs.
fn assert_needed(
    name: &str,
    lines: &[&str],
    value: &str,
    calls: &[&str],
    needed: &[&str],
) {
    let full = last(lines, MEMBERS);
    assert_eq!(full.0, Ok(Value::text(value)), "{name}");
    assert_eq!(full.1.calls, calls, "{name}");
    for skipped in MEMBERS {
        let names: Vec<_> =
            MEMBERS.iter().copied().filter(|at| at != skipped).collect();
        let (ran, host) = last(lines, &names);
        if needed.contains(skipped) {
            assert!(
                matches!(ran, Err(RunError::MissingMember { .. })),
                "{name} without {skipped}: {ran:?}"
            );
            assert!(host.calls.is_empty(), "{name} without {skipped}");
        } else {
            assert_eq!(ran, full.0, "{name} without {skipped}");
        }
    }
}

const G: &str = "type G<A> { x: A }\nunwrap: G<a> -> a = g => g.x\n";

/// `S` whose fields are `fields` and whose row gives `body`; `held` packed.
fn holder(before: &str, fields: &str, body: &str, held: &str) -> String {
    format!("{READS}{before}type S: Show {{ {fields} }}\nimpl S: Show {{ show = self => {body} }}\nx: Show = S {held}\nshow x")
}

#[test]
fn a_function_moved_to_the_call_of_a_row_is_covered() {
    let own = "f: Integer -> String";
    let get = "type Get<A> where self.get: A\ntype G<A>: Get<A> { x: A }\nimpl G<a>: Get<a> { get = self => self.x }\n";
    let second = "second: (a * b) -> b = p => { (v, w) = p\nw }\n";
    let same = "same: a -> a = v => v\n";
    let call = "type Call where self.call: Integer -> String\ntype C: Call { g: Integer -> String }\nimpl C: Call { call = self => self.g }\n";
    let run = "type Run where Self.run: Integer -> String\ntype M: Run { n: Integer }\nimpl M: Run { run = same reads }\n";
    let g = "g: G<Integer -> String>";
    let cases = [
        ("generic function", G, g, "(unwrap self.g) 1", "(G reads)"),
        ("pattern", "type G<A> { x: A }\nunwrap: G<a> -> a = G v => v\n", g, "(unwrap self.g) 1", "(G reads)"),
        ("generic member", get, g, "self.g.get 1", "(G reads)"),
        ("tuple part", second, "p: Integer * (Integer -> String)", "(second self.p) 1", "(1, reads)"),
        ("global", &format!("{G}k = G reads\n"), "n: Integer", "(unwrap k) self.n", "1"),
        // A function takes more arguments than its own body does.
        ("result of a function", same, own, "same self.f 1", "reads"),
        ("result of a made function", "", own, "{ g: Integer -> Integer -> String = n => self.f\ng 1 1 }", "reads"),
        ("result of a member", call, "c: Call", "self.c.call 1", "(C reads)"),
        ("value member", &format!("{same}{run}"), "n: Integer", "M.run 1", "1"),
        // A local written on two paths, a parameter and a capture.
        ("two paths", "", own, "{ g = (self.f 0) == \"\" | { True => self.f, False => (n => \"\") }\ng 1 }", "(n => n > 0 | { True => reads n, False => \"\" })"),
        ("parameter", "", "c: ((Integer -> String) -> String) -> String", "self.c (g => g 1)", "(k => k reads)"),
        ("capture", "wrap: (Integer -> String) -> Integer -> String = f n => f n\n", own, "self.f 1", "(wrap reads)"),
        // Given to a native.
        ("map", "", own, "[1] | map self.f | join \"\"", "reads"),
        ("fold", "", "f: String -> Integer -> String", "[1].fold \"\" self.f", "(a n => reads n)"),
        ("fold with one argument", "", "f: String -> Integer -> String", "[1].fold \"\" (a => self.f a)", "(a n => reads n)"),
    ];
    // One thread for each case: together they take a minute.
    std::thread::scope(|scope| {
        for (name, before, fields, body, held) in cases {
            let text = holder(before, fields, body, held);
            let tcp = &["tcp"];
            scope.spawn(move || {
                assert_needed(name, &[&text], "1001", tcp, tcp);
            });
        }
    });
}

#[test]
fn a_function_moved_by_the_instance_of_a_row_is_covered() {
    let g = |limit: &str| {
        format!("{READS}type G<A>: {limit} {{ x: A }}\nunwrap: G<a> -> a = g => g.x\n")
    };
    let show = format!("{}impl G<Integer -> String>: Show {{ show = self => (unwrap self) 1 }}\nx: Show = G reads\nshow x", g("Show"));
    assert_needed("show", &[&show], "1001", &["tcp"], &["tcp"]);
    let eq = format!("{}impl G<Integer -> String>: Eq {{ eq = o self => ((unwrap o) 1) == ((unwrap self) 1) }}\nx: Vec<Eq> = [G reads]\nshow (x == x)", g("Eq"));
    assert_needed("eq", &[&eq], "True", &["tcp", "tcp"], &["tcp"]);
}

#[test]
fn a_function_of_an_earlier_line_moved_to_the_call_of_a_row_is_covered() {
    let k = format!("{H}{G}k = [G h]");
    let s = "type S: Show { n: Integer }\nimpl S: Show { show = self => k | map unwrap | map (f => f self.n) | join \"\" }\n";
    let tcp = &["tcp"][..];
    let line = format!("{s}x: Show = S 1\nshow x");
    assert_needed("map", &[&k, &line], "1001", tcp, tcp);
    // Refused before the call that comes first.
    let line = format!("{s}x: Show = S (net.udp 1)\nshow x");
    let both = &["udp", "tcp"];
    assert_needed("after a call", &[&k, &line], "2001", both, both);
    let line = "type S: Eq { n: Integer }\nimpl S: Eq { eq = o self => (k | map unwrap | map (f => f self.n) | join \"\") == \"\" }\nx: Vec<Eq> = [S 1]\nshow (x == x)";
    assert_needed("eq", &[&k, line], "False", tcp, tcp);
    let x = format!("{s}x: Show = S 1");
    let go = "go: Integer -> String = n => show x";
    assert_needed("kept", &[&k, &x, go, "go"], "1001", tcp, tcp);
}

#[test]
fn the_tests_attached_to_a_kept_function_are_covered() {
    let q = "size: () -> Natural = () => len (show (net.tcp 1))\ntype L: Len { n: Integer }\nimpl L: Len { len = self => size () }\npack: Integer -> Len = n => L n\nokq: Show a => Vec<a> -> Bool = xs => (len (pack 1)) > 0\ntype Q<T: Show>: Vec<T> where okq self\nkeep: Show a => Integer -> Q<a> -> String = n xs => \"k\"\nguarded: Show a => [a; 2] -> (Integer -> Q<a> -> String) = sample => net.echo keep<a>\nmkq: Vec<Integer> -> Q<Integer> = xs => xs";
    let r = "type R: Show { n: Integer }\nimpl R: Show { show = self => f 1 q }\nx: Show = R 1";
    let lines = [
        q,
        "[f] = [guarded [1, 2]]",
        "q: Q<Integer> = mkq [1]",
        r,
        "show x",
    ];
    assert_needed("guard", &lines, "k", &["tcp", "tcp"], &["tcp"]);
}

#[test]
fn a_read_at_a_type_parameter_in_a_row_counts_every_row() {
    let rd = "rd: Read a => String -> Result<a, ParseError> = s => read s\n";
    let read = |before: &str, ty: &str, show: &str| {
        format!("{before}{rd}type S: Show {{ n: Integer }}\nimpl S: Show {{ show = self => {{ r: Result<{ty}, ParseError> = rd \"7\"\nr | {{ Ok d => show {show}, Err e => \"e\" }} }} }}\nx: Show = S 1\nshow x")
    };
    let text = read(READS, "D", "d.n");
    assert_needed("written", &[&text], "1001", &["tcp"], &["tcp"]);
    // Also the row of a member that nothing here calls, and a function.
    let ask = "type Ask where self.ask: Integer\ntype Z: Ask { n: Integer }\nimpl Z: Ask { ask = self => net.udp self.n }\nget: Ask a => a -> Integer = v => v.ask\n";
    let text = read(ask, "Integer", "d");
    assert_needed("other member", &[&text], "7", &[], &["udp"]);
    let later = "later: Integer -> Integer = n => net.udp n\nkept = [later]\n";
    let text = read(later, "Integer", "d");
    assert_needed("function", &[&text], "7", &[], &["udp"]);
}

#[test]
fn a_sequence_is_no_packed_value() {
    let text = format!(
        "{T}xs: Vec<Integer> = [1, 2]\nd: Deque<Integer> = [3]\nshow (xs, d)"
    );
    assert_needed("vec", &[&text], "([1, 2], [3])", &[], &[]);
}

#[test]
fn every_packed_member_of_a_run_is_covered() {
    let text = "size: Integer -> Natural = n => len (show n)\ntype S: Show & Len { n: Integer }\nimpl S: Show { show = self => \"s\" }\nimpl S: Len { len = self => size (net.tcp self.n) }\nx: Show = S 1\ny: Len = S 1\na = show x\nshow (a, len y)";
    assert_needed("two", &[text], "(\"s\", 4)", &["tcp"], &["tcp"]);
}

#[test]
fn a_type_with_constructors_is_no_packed_value() {
    let text = "type S: Show { n: Integer }\nimpl S: Show { show = self => show (net.tcp self.n) }\nr: Result<Integer, String> = Ok 1\nshow r";
    assert_needed("result", &[text], "Ok 1", &[], &[]);
}

/// The row of each member calls the next one, so each round of reading finds
/// one more. The run fits the limits only when each body is read once.
#[test]
fn a_long_chain_of_rows_stays_within_the_limits() {
    let last = 185;
    let each = |line: &dyn Fn(usize) -> String| {
        (0..=last).map(line).collect::<Vec<_>>()
    };
    let limits = each(&|n| format!("type L{n} where self.m{n}: String"));
    let names = each(&|n| format!("L{n}")).join(" & ");
    let calls = each(&|n| format!("g{n}: L{n} a => a -> String = x => x.m{n}"));
    let rows = each(&|n| {
        let next = if n == last {
            "\"end\"".into()
        } else {
            format!("g{} self", n + 1)
        };
        format!("impl K: L{n} {{ m{n} = self => {next} }}")
    });
    let kept = format!("type K: {names} & Show {{ n: Integer }}");
    let text = [
        limits.join("\n"),
        kept,
        calls.join("\n"),
        rows.join("\n"),
        "impl K: Show { show = self => g0 self }\nx: Show = K 1\nshow x".into(),
    ]
    .join("\n");
    let mut run = Run::new(&[], Transport::Value);
    assert_eq!(run.line(&text, None), Ok(Value::text("end")));
}

#[test]
fn rows_without_a_host_call_need_no_member() {
    let g =
        "type G<A>: Show { v: A }\nimpl G<a>: Show { show = self => \"G\" }\n";
    let c = "type C: Show { f: Integer -> String }\nimpl C: Show { show = self => \"C\" }\n";
    let read = "type K: Read { n: Integer }\nimpl K: Read { read = t => Ok (K (len t)) }\ntype R: Show { n: Integer }\nimpl R: Show { show = self => { r: Result<K, ParseError> = read \"1\"\nr | { Ok k => show k.n, Err e => \"e\" } } }\n";
    let own = "type O: Show { n: Integer }\nimpl O: Show { show = self => [(n => show n)] | map (g => g 1) | join \"\" }\n";
    for (before, items, value) in [
        (g, "G 1, G \"x\"", "G G"),
        (g, "5", "5"),
        (c, "C (n => show n)", "C"),
        (c, "5", "5"),
        // Its row takes a function out; the run refers to no host call.
        (F, "F (n => show n)", "1"),
        (read, "R 1", "1"),
        (own, "O 1", "1"),
    ] {
        let text = format!("use net\nunused = n => net.udp n\n{before}xs: Vec<Show> = [{items}]\nxs | map show | join \" \"");
        let mut run = Run::new(&[], Transport::Value);
        assert_eq!(run.line(&text, None), Ok(Value::text(value)), "{text}");
    }
    // One the run refers to but does not call is needed when a row calls a
    // function its own body did not make, such as the parameter of `g => g 1`.
    let later = |before: &str, item: &str| {
        format!("{before}later = n => net.udp n\nx: Show = {item}\n(1, later)\nshow x")
    };
    assert_needed("made", &[&later(read, "R 1")], "1", &[], &[]);
    assert_needed("parameter", &[&later(own, "O 1")], "1", &[], &["udp"]);
    // Without a type `f` is generic, and its `+` calls a function it is given.
    let adds = |ty: &str| {
        let row = format!("type A: Show {{ n: Integer }}\nimpl A: Show {{ show = self => {{ f{ty} = n => n + self.n\nshow (f 1) }} }}\n");
        later(&row, "A 1")
    };
    assert_needed("operator", &[&adds("")], "2", &[], &["udp"]);
    let typed = adds(": Integer -> Integer");
    assert_needed("typed operator", &[&typed], "2", &[], &[]);
}

// Values the run did not make.

#[test]
fn values_of_earlier_lines_are_covered() {
    let t = format!("use net\n{T}");
    let h = format!("use net\n{H}");
    let wrap = "wrap: (Integer -> String) -> Integer -> String = f n => f n";
    let stored =
        "type S: Show { n: Integer }\nimpl S: Show { show = self => k | map (g => g 1) | join \"\" }";
    for lines in [
        &[&*t, "x: Show = T 1", "show x"][..],
        &[&*h, F, "x: Show = F h", "show x"],
        // `h` is held as a capture of the kept function.
        &[&*h, wrap, "k = [wrap h]", stored, "x: Show = S 1", "show x"],
    ] {
        let mut run = Run::new(&["tcp"], Transport::Value);
        assert_eq!(run.lines(lines), Ok(Value::text("1001")), "{lines:?}");
        assert_eq!(run.host.calls, ["tcp"], "{lines:?}");
        run.machine
            .replace_offers(offers(&[], Transport::Value), RunLimits::default())
            .unwrap();
        let refused = run.line(lines.last().unwrap(), None);
        assert!(
            matches!(refused, Err(RunError::MissingMember { .. })),
            "{lines:?}: {refused:?}"
        );
        assert_eq!(run.host.calls, ["tcp"], "{lines:?}");
    }
}

#[test]
fn a_function_of_an_earlier_line_the_run_does_not_read_needs_no_member() {
    let mut run = Run::new(&[], Transport::Value);
    let value = run.lines(&[
        "use net\nunused: Integer -> Integer = n => net.udp n",
        F,
        "x: Show = F (n => show n)",
        "show x",
    ]);
    assert_eq!(value, Ok(Value::text("1")));
}

#[test]
fn the_rows_of_a_withdrawn_line_are_not_listed() {
    let mut run = Run::new(&[], Transport::Value);
    run.line("use net\nx: Show = 5", None).unwrap();
    let text = "type W: Show { n: Integer }\nimpl W: Show { show = self => show (net.tcp 1) }\ny: Show = W 1\nshow y";
    let Outcome::Done(Ok(report)) = run.source.line(text) else {
        panic!("no file modules are used")
    };
    let accepted = report.accepted().unwrap().clone();
    let code = report.into_executable().unwrap();
    assert!(matches!(
        run.machine.run(&code, RunLimits::default()),
        Err(RunError::MissingMember { .. })
    ));
    run.source.withdraw(&accepted).unwrap().unwrap();
    assert_eq!(run.line("show x", None), Ok(Value::text("5")));
}

#[test]
fn inputs_are_covered() {
    let t = format!("use net\n{T}");
    let f = format!("use net\n{F}{H}");
    for (setup, value, last) in [
        (&t, "T 1", "go: T -> String = t => { x: Show = t\nshow x }\ngo"),
        (&t, "x: Show = T 1\nx", "go: Show -> String = x => show x\ngo"),
        (&f, "h", "go: (Integer -> String) -> String = f => { x: Show = F f\nshow x }\ngo"),
        (&t, "\"a\"", "go: String -> String = s => { x: Show = T (len s)\nshow x }\ngo"),
    ] {
        let mut run = Run::new(&["tcp"], Transport::Value);
        let input = run.lines(&[setup.as_str(), value]).unwrap();
        run.host.calls.clear();
        assert_eq!(
            run.line(last, Some(input.clone())),
            Ok(Value::text("1001")),
            "{last}"
        );
        assert_eq!(run.host.calls, ["tcp"], "{last}");
        run.machine
            .replace_offers(offers(&[], Transport::Value), RunLimits::default())
            .unwrap();
        let refused = run.line(last, Some(input));
        assert!(
            matches!(refused, Err(RunError::MissingMember { .. })),
            "{last}: {refused:?}"
        );
        assert_eq!(run.host.calls, ["tcp"], "{last}");
    }
}

#[test]
fn a_reply_that_holds_a_function_is_covered() {
    let mut run = Run::new(&["tcp", "load"], Transport::Value);
    let kept = run.lines(&[&format!("use net\n{F}{H}"), "(h, ())"]);
    run.host.kept = Some(kept.unwrap());
    let last = "(f, u) = net.load ()\nx: Show = F f\nshow x";
    assert_eq!(run.line(last, None), Ok(Value::text("1001")));
    assert_eq!(run.host.calls, ["load", "tcp"]);
}

#[test]
fn packed_replies_and_receivers_stay_refused() {
    for tail in [
        "show (net.one ())",
        "net.many () | map show | join \"\"",
        "x: Eq = T 1\nshow (x == x)",
    ] {
        let mut run = Run::new(&["tcp", "one", "many"], Transport::Value);
        let refused = run.line(&format!("use net\n{T}{tail}"), None);
        assert!(
            matches!(refused, Err(RunError::Incomplete { .. })),
            "{tail}: {refused:?}"
        );
        assert!(run.host.calls.is_empty(), "{tail}");
    }
}

#[test]
fn offers_replaced_in_a_waiting_run_must_hold_the_members_of_the_rows() {
    let limits = RunLimits::default();
    let mut run = Run::new(&["tcp", "udp"], Transport::Value);
    let code =
        run.code(&format!("use net\n{T}x: Show = T (net.udp 1)\nshow x"));
    let outcome = run.machine.run(&code, limits).unwrap();
    assert!(matches!(outcome, Outcome::Request(_)));
    assert!(matches!(
        run.machine
            .replace_offers(offers(&["udp"], Transport::Value), limits),
        Err(RunError::MissingMember { .. })
    ));
    run.machine
        .replace_offers(offers(&["tcp", "udp"], Transport::Value), limits)
        .unwrap();
    assert_eq!(
        finish(&mut run.machine, &mut run.host, outcome),
        Ok(Value::text("2001"))
    );
    assert_eq!(run.host.calls, ["udp", "tcp"]);
}

#[test]
fn a_kept_function_is_covered_here_and_after_an_import() {
    let run_limits = RunLimits::default();
    let limits = TransferLimits {
        allocations: 1 << 30,
        ..TransferLimits::default()
    };
    let t = format!("use net\n{T}");
    for lines in [
        &[
            &*t,
            "go: Integer -> String = n => { x: Show = T n\nshow x }\ngo",
        ][..],
        &[
            &*t,
            "x: Show = T 1",
            "go: Integer -> String = n => show x\ngo",
        ],
    ] {
        let mut run = Run::new(&["tcp"], Transport::Value);
        run.lines(lines).unwrap();
        let root = run.machine.retain_result().unwrap();
        let outcome = run
            .machine
            .run_root(&root, Some(Value::Int(1)), run_limits)
            .unwrap();
        assert_eq!(
            finish(&mut run.machine, &mut run.host, outcome),
            Ok(Value::text("1001"))
        );
        let export = || run.machine.export(&root, limits).unwrap();
        let (mut there, moved) = CheckedMachine::import(
            export(),
            offers(&["tcp"], Transport::Value),
            None,
            limits,
        )
        .unwrap_or_else(|failure| panic!("{:?}", failure.into_parts().1));
        let mut host = Host::default();
        let outcome = there
            .run_root(&moved, Some(Value::Int(1)), run_limits)
            .unwrap();
        assert_eq!(
            finish(&mut there, &mut host, outcome),
            Ok(Value::text("1001"))
        );
        assert_eq!(host.calls, ["tcp"]);
        let refused = CheckedMachine::<Host, Reply>::import(
            export(),
            offers(&[], Transport::Value),
            None,
            limits,
        );
        assert!(refused.is_err());
    }
}

// How a listed member is carried.

#[test]
fn a_scalar_member_is_checked_where_a_row_calls_it() {
    let s = Transport::Scalar;
    let text = row("use net\n", "show (net.tcp (net.echo 1))");
    let mut run = Run::new(&["tcp", "echo"], s);
    assert_eq!(run.line(&text, None), Ok(Value::text("1001")));
    assert_eq!(run.host.calls, ["echo", "tcp"]);
    // `pair` gives no scalar: refused before the start.
    let text = row("use net\n", "{ (a, b) = net.pair 1\nshow a }");
    let mut run = Run::new(&["pair"], s);
    assert!(matches!(
        run.line(&text, None),
        Err(RunError::UnsupportedTransport { .. })
    ));
    // Each call is checked, also after another call of the same member.
    for (a, b) in [("1", "(1, 2)"), ("(1, 2)", "1")] {
        let row = |ty: &str, value: &str| {
            format!("type {ty}: Show {{ n: Integer }}\nimpl {ty}: Show {{ show = self => show (net.echo {value}) }}\n")
        };
        let mut run = Run::new(&["echo"], s);
        let text = format!(
            "use net\n{}{}x: Show = A 1\nshow x",
            row("A", a),
            row("B", b)
        );
        assert!(matches!(
            run.line(&text, None),
            Err(RunError::UnsupportedTransport { .. })
        ));
        assert!(run.host.calls.is_empty());
    }
    // The type `echo` carries here is known only when it is called.
    let g = "use net\ntype G<A>: Show { v: A }\nimpl G<a>: Show { show = self => { x = net.echo self.v\n\"G\" } }\n";
    let mut run = Run::new(&["echo"], s);
    let text = format!("{g}x: Show = G 1\nshow x");
    assert_eq!(run.line(&text, None), Ok(Value::text("G")));
    assert_eq!(run.host.calls, ["echo"]);
    let mut run = Run::new(&["echo"], s);
    let refused = run.line(&format!("{g}x: Show = G (1, 2)\nshow x"), None);
    assert!(
        matches!(refused, Err(RunError::UnsupportedTransport { .. })),
        "{refused:?}"
    );
    assert!(run.host.calls.is_empty());
    // Main calls the same place with a scalar, which says nothing of the row.
    let own = "use net\nask: a -> a = v => net.echo v\ntype G<A>: Show { v: A }\nimpl G<a>: Show { show = self => { x = ask self.v\n\"G\" } }\n";
    for (value, runs) in [("1", true), ("(1, 2)", false)] {
        let mut run = Run::new(&["echo"], s);
        let text = format!("{own}y = ask 1\nx: Show = G {value}\nshow x");
        let end = run.line(&text, None);
        if runs {
            assert_eq!(end, Ok(Value::text("G")));
            assert_eq!(run.host.calls, ["echo", "echo"]);
        } else {
            assert!(
                matches!(end, Err(RunError::UnsupportedTransport { .. })),
                "{end:?}"
            );
            assert_eq!(run.host.calls, ["echo"]);
        }
    }
}

#[path = "admission_packed/cost.rs"]
mod cost;
