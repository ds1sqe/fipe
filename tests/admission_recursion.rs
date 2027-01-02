//! A recursion is admitted when it uses its own result, for which a call in
//! it waits, and when it hands on values it makes anew each round. What any
//! round reaches is still checked before the run.

mod common;

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, HostCall, Limits,
    Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
};
use std::rc::Rc;

const HOST: &str = "\
pub first: Integer -> Integer
pub ask: Integer -> Integer
pub type Table
pub table: () -> Table
pub turn: Table -> Table
pub read: Table -> Integer
pub type Stamp: Show
pub stamp: () -> Stamp
impl Stamp: Show { show: (self: Self) -> String }
";

const MEMBERS: [&str; 7] =
    ["first", "ask", "table", "turn", "read", "stamp", "show"];

const TREE: &str = "\
type T { Leaf, Node(l: T, v: Integer, r: T) }
build: Integer -> T = n => if n == 0 { Leaf } else { Node (build (n - 1)) n (build (n - 1)) }
";

fn header() -> Declarations {
    common::host::header(HOST)
}

/// The host keeps the names of the calls it answers with their argument.
type Host = Vec<String>;

fn offers(names: &[&str]) -> Rc<Offers<'static, Host, Reply>> {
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
                Transport::Value,
                move |host: &mut Host, call: HostCall<'_>| {
                    host.push(name.clone());
                    Reply::Value(Ok(match name.as_str() {
                        "read" => Value::Int(5),
                        "show" => Value::text("stamp"),
                        _ => call.arguments()[0].clone(),
                    }))
                },
            )
        })
        .collect();
    Rc::new(Offers::new(checked, rows, OfferLimits::default()).unwrap())
}

/// The value of the last of `lines`, and the calls of the whole session. An
/// error is one the start of a line gave: a line that started must end. A
/// line that begins with `# input` gets the value of the line before it.
fn session(
    lines: &[&str],
    names: &[&str],
    at_call: bool,
) -> (Result<Value, RunError>, Host) {
    let limits = RunLimits::default();
    let mut source = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(offers(names), None);
    if at_call {
        machine = machine.at_call();
    }
    let mut host = Host::new();
    let mut last = Value::Unit;
    for line in lines {
        let Outcome::Done(Ok(report)) = source.line(line) else {
            panic!("{line}: no file modules are used")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{line}: {:?}",
            report.diagnostics()
        );
        let code = report.into_executable().unwrap();
        let began = if line.starts_with("# input") {
            machine.run_with_input(&code, last, limits)
        } else {
            machine.run(&code, limits)
        };
        let mut outcome = match began {
            Ok(outcome) => outcome,
            Err(error) => return (Err(error), host),
        };
        while let Outcome::Request(_) = outcome {
            let (call, reply) =
                machine.dispatch(&mut host, limits).unwrap().into_parts();
            outcome = machine.reply(&call, reply, limits).unwrap();
        }
        let Outcome::Done(Ok(value)) = outcome else {
            panic!("{line}: {outcome:?}")
        };
        last = value;
    }
    (Ok(last), host)
}

/// As one script and line by line, `definitions` and then `last` start, make
/// `calls` and show `value`. Without one of the members called, other than
/// `first`, neither starts.
#[track_caller]
fn assert_runs(definitions: &str, last: &str, value: &str, calls: &[&str]) {
    let last = &format!("show ({last})");
    let script = format!("use host\n{definitions}{last}");
    let ways: [&[&str]; 2] = [&[&script], &["use host", definitions, last]];
    for lines in ways {
        for at_call in [true, false] {
            let (ended, called) = session(lines, &MEMBERS, at_call);
            assert_eq!(ended, Ok(Value::text(value)), "{last} {at_call}");
            assert_eq!(called, calls, "{last} {at_call}");
        }
        for left_out in calls.iter().filter(|name| **name != "first") {
            let mut names = MEMBERS.to_vec();
            names.retain(|name| name != left_out);
            let (ended, called) = session(lines, &names, false);
            assert!(
                matches!(ended, Err(RunError::MissingMember { .. })),
                "{last} without {left_out}: {ended:?}"
            );
            assert!(called.is_empty(), "{last}: {called:?}");
        }
    }
}

#[test]
fn a_recursion_that_uses_its_result_runs() {
    let fact = "fact: Integer -> Integer = n => if n == 0 { 1 } else { n * (fact (n - 1)) }\n";
    assert_runs(fact, "fact 5", "120", &[]);
    let fib = "fib: Integer -> Integer = n => if n < 2 { n } else { (fib (n - 1)) + (fib (n - 2)) }\n";
    assert_runs(fib, "fib 10", "55", &[]);
    let text = "line: Integer -> String = n => if n == 0 { \"\" } else { (line (n - 1)) ++ \"x\" }\n";
    assert_runs(text, "line 3", "\"xxx\"", &[]);
    let record = "type P { v: Integer }\nb: Integer -> P = n => if n == 0 { P 0 } else { P ((b (n - 1)).v + 1) }\n";
    assert_runs(record, "(b 3).v", "3", &[]);
    let two = "type M {}\nimpl M {\n    even: Integer -> Integer = n => if n == 0 { 0 } else { (Self.odd (n - 1)) + 1 },\n    odd: Integer -> Integer = n => if n == 0 { 0 } else { (Self.even (n - 1)) + 2 },\n}\n";
    assert_runs(two, "M.even 3", "4", &[]);
}

#[test]
fn a_tree_is_built_and_walked() {
    let sum = format!("{TREE}total: T -> Integer = t => t | {{ Leaf => 0, Node {{ l, v, r }} => (total l) + v + (total r) }}\n");
    assert_runs(&sum, "total (build 3)", "11", &[]);
    // The walk gives data back and takes a type of the program.
    let list = format!("{TREE}none: Vec<Integer> = []\nlist: T -> Vec<Integer> = t => t | {{ Leaf => none, Node {{ l, v, r }} => (list l) ++ [v] ++ (list r) }}\n");
    assert_runs(&list, "list (build 2)", "[1, 2, 1]", &[]);
}

/// Each line calls `first` before the recursion, so a start that is refused
/// too late would show that call.
#[test]
fn a_host_call_in_a_recursion_is_checked_before_the_run() {
    let fact = "fact: Integer -> Integer = n => if n == 0 { host.ask 1 } else { n * (fact (n - 1)) }\n";
    assert_runs(fact, "(host.first 1) + (fact 3)", "7", &["first", "ask"]);
    let walk = format!("{TREE}total: T -> Integer = t => t | {{ Leaf => 0, Node {{ l, v, r }} => (total l) + (host.ask v) + (total r) }}\n");
    let calls = &["first", "ask", "ask", "ask"];
    assert_runs(&walk, "(host.first 0) + (total (build 2))", "4", calls);
    // The result holds a function beside the data that waits.
    let held = "type H { f: Integer -> Integer, v: Integer }\nb: Integer -> H = n => if n == 0 { H host.first 1 } else { H host.ask ((b (n - 1)).v + 1) }\n";
    let last = "(b (host.first 1)).f (b 1).v";
    assert_runs(held, last, "2", &["first", "ask"]);
}

/// The trace does not model the elements of a list of functions made by
/// `++`. A recursion around it does not hide that.
#[test]
fn a_call_the_trace_does_not_model_stays_refused_in_a_recursion() {
    let lines = [
        "use host",
        "b: Integer -> Integer = n => if n == 0 { 0 } else { ([host.ask] ++ [host.ask] | map (f => f n) | sum) + (b (n - 1)) }",
        "(host.first 1) + (b 2)",
    ];
    let (ended, called) = session(&lines, &MEMBERS, false);
    assert!(
        matches!(ended, Err(RunError::Incomplete { .. })),
        "{ended:?}"
    );
    assert!(called.is_empty(), "{called:?}");
    assert_eq!(session(&lines, &MEMBERS, true).0, Ok(Value::Int(7)));
}

const PLUS: &str = "plus: Integer -> Integer = n => n + 1\n";

#[test]
fn a_recursion_hands_on_new_data_each_round() {
    let point = "type P { v: Integer }\n";
    let record = format!("{point}b: Integer -> P -> Integer = n p => if n == 0 {{ p.v }} else {{ b (n - 1) (P (p.v + n)) }}\n");
    assert_runs(&record, "b 3 (P 0)", "6", &[]);
    let tuple = "b: Integer -> (Integer * Integer) -> Integer = n p => {\n(x, y) = p\nif n == 0 { x } else { b (n - 1) (y, x + y) } }\n";
    assert_runs(tuple, "b 10 (0, 1)", "55", &[]);
    let list = "b: Integer -> Vec<Integer> -> Integer = n l => if n == 0 { l | sum } else { b (n - 1) [n, n] }\n";
    assert_runs(list, "b 3 [0]", "2", &[]);
    let sum = "type S { Idle, Busy(k: Integer) }\nb: Integer -> S -> Integer = n s => if n == 0 { s | { Idle => 0, Busy k => k } } else { b (n - 1) (s | { Idle => Busy n, Busy k => Idle }) }\n";
    assert_runs(sum, "b 3 Idle", "1", &[]);
    let packed = "b: Integer -> Show -> String = n s => if n == 0 { show s } else { b (n - 1) n }\n";
    assert_runs(packed, "b 3 \"a\"", "\"1\"", &[]);
    let generic = "b: Integer -> (a * a) -> a = n p => { (x, y) = p\nif n == 0 { x } else { b (n - 1) (y, x) } }\n";
    assert_runs(generic, "b 3 (1, 2)", "2", &[]);
    let two = format!("{point}type M {{}}\nimpl M {{\n    even: Integer -> P -> Integer = n p => if n == 0 {{ p.v }} else {{ Self.odd (n - 1) (P (p.v + 1)) }},\n    odd: Integer -> P -> Integer = n p => if n == 0 {{ 0 - p.v }} else {{ Self.even (n - 1) (P (p.v + 2)) }},\n}}\n");
    assert_runs(&two, "M.even 4 (P 0)", "6", &[]);
}

#[test]
fn a_tree_is_changed_and_walked() {
    let text = "type T { Leaf, Node(l: T, v: Integer, r: T) }
insert: Integer -> T -> T = x t => t | { Leaf => Node Leaf x Leaf, Node { l, v, r } => if x < v { Node (insert x l) v r } else { Node l v (insert x r) } }
total: T -> Integer = t => t | { Leaf => 0, Node { l, v, r } => (total l) + v + (total r) }
fill: Integer -> T -> T = n t => if n == 0 { t } else { fill (n - 1) (insert n t) }
";
    assert_runs(text, "total (fill 5 Leaf)", "15", &[]);
    let list = "type T { v: Integer, kids: Vec<T> }\ntotal: T -> Integer = t => t.v + (t.kids | map total | sum)\n";
    assert_runs(list, "total (T 1 [T 2 [], T 3 [T 4 []]])", "10", &[]);
}

/// The inner function is a new value each time, and so is what it keeps.
#[test]
fn a_recursion_inside_a_function_runs() {
    let inner = "f: Integer -> Integer = limit => {\ngo: Integer -> Integer = n => if n >= limit { host.ask n } else { go (n + 1) }\ngo 0 }\n";
    let calls = &["first", "ask"];
    assert_runs(inner, "(host.first 0) + (f 5)", "5", calls);
    let both = "f: Integer -> (Integer -> Integer) -> Integer = m k => {\ngo: Integer -> Integer = n => if n == 0 { if m == 0 { k 0 } else { f (m - 1) (x => (k x) + 1) } } else { go (n - 1) }\ngo m }\n";
    assert_runs(both, "(host.first 0) + (f 2 host.ask)", "2", calls);
}

/// The function a round calls may come from the first round, from the second
/// or from a later one, with the arguments and captures of that round.
#[test]
fn a_function_of_any_round_is_checked_before_the_run() {
    let calls = &["first", "ask"];
    let hands_on = format!("{PLUS}b: Integer -> (Integer -> Integer) -> Integer = n f => if n == 0 {{ f 1 }} else {{ b (n - 1) plus }}\n");
    assert_runs(&hands_on, "(host.first 0) + (b 0 host.ask)", "1", calls);
    let second = format!("{PLUS}b: Integer -> (Integer -> Integer) -> Integer = n f => if n == 0 {{ f 1 }} else {{ b (n - 1) host.ask }}\n");
    assert_runs(&second, "(host.first 0) + (b 1 plus)", "1", calls);
    // The third argument is the first one two rounds later.
    let later = format!("{PLUS}b: Integer -> (Integer -> Integer) -> (Integer -> Integer) -> (Integer -> Integer) -> Integer = n f g h => if n == 0 {{ f 1 }} else {{ b (n - 1) g h plus }}\n");
    let last = "(host.first 0) + (b 2 plus plus host.ask)";
    assert_runs(&later, last, "1", calls);
    // Each round calls the function of the round before.
    let captured = "b: Integer -> (Integer -> Integer) -> Integer = n k => if n == 0 { k 0 } else { b (n - 1) (r => k (r + n)) }\n";
    let last = "(host.first 0) + (b 3 host.ask)";
    assert_runs(captured, last, "6", calls);
    let record = format!("{PLUS}type H {{ f: Integer -> Integer, v: Integer }}\nask: Integer -> Integer = n => host.ask n\nb: Integer -> H -> Integer = n h => if n == 0 {{ h.f h.v }} else {{ b (n - 1) (H ask (h.v + 1)) }}\n");
    let last = "(host.first 0) + (b 3 (H plus 0))";
    assert_runs(&record, last, "3", calls);
    let partial = "add: (Integer -> Integer) -> Integer -> Integer -> Integer = f a b => (f a) + b\nb: Integer -> (Integer -> Integer) -> Integer = n f => if n == 0 { f 0 } else { b (n - 1) (add f n) }\n";
    let last = "(host.first 0) + (b 1 host.ask)";
    assert_runs(partial, last, "1", calls);
    let tree = "type T { Tip(f: Integer -> Integer), Fork(l: T, r: T) }\nwalk: T -> Integer = t => t | { Tip f => f 1, Fork { l, r } => (walk l) + (walk r) }\n";
    let last = "(host.first 0) + (walk (Fork (Tip (x => x)) (Fork (Tip (x => x)) (Tip host.ask))))";
    assert_runs(tree, last, "3", calls);
}

/// Each round makes functions that make the next round, so the call that
/// runs is found through the calls that joined it.
#[test]
fn functions_that_call_the_recursion_again_run() {
    let calls = &["first", "ask"];
    let walk = "type P { v: Integer }\ntype T { Leaf, Node(l: T, v: Integer, r: T) }\nwalk: T -> (P -> Integer) -> Integer = t k => t | { Leaf => k (P 0), Node { l, v, r } => walk l (x => walk r (y => k (P (x.v + v + y.v)))) }\n";
    let last = "(host.first 0) + (walk (Node (Node Leaf 1 Leaf) 2 Leaf) (x => host.ask x.v))";
    assert_runs(walk, last, "3", calls);
    let steps = "type M {}\nimpl M {\n    go: Integer -> (Integer -> Integer) -> Integer = n k => if n < 1 { k 1 } else { Self.go (n - 1) (Self.step (n - 1) k) },\n    step: Integer -> (Integer -> Integer) -> Integer -> Integer = n f b => if n < 1 { f (b + 1) } else { Self.go (n - 1) (Self.step (n - 1) f) },\n}\n";
    let last = "(host.first 0) + (M.go 3 host.ask)";
    assert_runs(steps, last, "2", calls);
    // `map` keeps the function that walks the elements.
    let kids = "type T { v: Integer, kids: Vec<T> }\ntotal: T -> (Integer -> Integer) -> Integer = t f => (f t.v) + (t.kids | map (k => total k (x => (f x) + 1)) | sum)\n";
    let last = "(host.first 0) + (total (T 1 [T 2 []]) host.ask)";
    assert_runs(kids, last, "4", &["first", "ask", "ask"]);
}

/// A row that a walk picks by a value of a later round.
#[test]
fn a_row_of_any_round_is_checked_before_the_run() {
    let rows = "type A: Show { n: Integer }\nimpl A: Show { show = self => \"a\" }\ntype B: Show { n: Integer }\nimpl B: Show { show = self => show (host.ask self.n) }\nb: Integer -> Show -> String = n s => if n == 0 { show s } else { b (n - 1) (B n) }\n";
    let last = "x = host.first 0\nshow (b 2 (A x))";
    let script = format!("use host\n{rows}{last}");
    let calls = ["first", "ask"];
    for at_call in [true, false] {
        let (ended, called) = session(&[&script], &MEMBERS, at_call);
        assert_eq!(ended, Ok(Value::text("\"1\"")), "{at_call}");
        assert_eq!(called, calls, "{at_call}");
    }
    let (ended, called) = session(&[&script], &["first"], false);
    assert!(
        matches!(ended, Err(RunError::MissingMember { .. })),
        "{ended:?}"
    );
    assert!(called.is_empty(), "{called:?}");
}

/// The trace that joins the rounds of a recursion does not know that `call`
/// comes with `plus` and `skip` with `host.ask`, and asks for an offer that
/// this run does not use. The trace of each round apart does not.
#[test]
fn an_offer_that_no_round_uses_is_asked_for_only_if_rounds_go_on() {
    let lines = [
        "use host",
        "plus: Integer -> Integer = n => n + 1
call: (Integer -> Integer) -> Integer = g => g 1
skip: (Integer -> Integer) -> Integer = g => 0
b: Integer -> ((Integer -> Integer) -> Integer) -> (Integer -> Integer) -> ((Integer -> Integer) -> Integer) -> (Integer -> Integer) -> Integer = n f g h k => if n == 0 { f g } else { b (n - 1) h k f g }",
        "(host.first 1) + (b 1 call plus skip host.ask)",
    ];
    for at_call in [true, false] {
        let ended = session(&lines, &["first"], at_call);
        assert_eq!(ended, (Ok(Value::Int(1)), vec!["first".into()]));
    }
    // Each round makes a function here, so the trace of each round apart does
    // not end, and the offer is asked for.
    let wraps = lines[1].replace("h k f g }", "h (x => k x) f (x => g x) }");
    let lines = [lines[0], &wraps, lines[2]];
    let (ended, called) = session(&lines, &["first"], false);
    assert!(
        matches!(ended, Err(RunError::MissingMember { .. })),
        "{ended:?}"
    );
    assert!(called.is_empty(), "{called:?}");
    let ended = session(&lines, &["first", "ask"], false);
    assert_eq!(ended, (Ok(Value::Int(1)), vec!["first".into()]));
}

/// A type made only of limits has no constructors. Its value may hold a
/// function, so what each round hands on is followed.
#[test]
fn a_packed_value_of_any_round_is_checked_before_the_run() {
    let go = "type Op where self.run: Integer -> Integer\ntype H: Op { f: Integer -> Integer }\nimpl H: Op { run = x self => self.f x }\ngo: Integer -> Vec<Op> -> Integer = n all => if n < 1 { all | map (o => o.run 1) | sum } else { go (n - 1) [H host.ask, H host.ask] }\n";
    let last = "(host.first 0) + (go 2 [H (x => x)])";
    assert_runs(go, last, "2", &["first", "ask", "ask"]);
}

/// The values of a host's own types have no constructors either.
#[test]
fn a_host_value_of_any_round_runs() {
    let go = "go: Integer -> host.Table -> Integer = n t => if n < 1 { host.read t } else { go (n - 1) (host.turn t) }\n";
    let last = "(host.first 1) + (go 2 (host.table ()))";
    let calls = &["first", "table", "turn", "turn", "read"];
    assert_runs(go, last, "6", calls);
    let go = "go: Integer -> host.Stamp -> String = n s => if n < 1 { x: Show = s\nshow x } else { go (n - 1) (host.stamp ()) }\n";
    let calls = &["stamp", "stamp", "stamp", "show"];
    assert_runs(go, "go 2 (host.stamp ())", "\"stamp\"", calls);
    // A type of the program may claim the host's. The host still shows it.
    let own = "type C: host.Stamp { f: Integer -> Integer }\nimpl C: Show { show = self => show (self.f 1) }\ngo: Integer -> host.Stamp -> String = n s => if n < 1 { x: Show = s\nshow x } else { go (n - 1) (C host.ask) }\n";
    let calls = &["stamp", "show"];
    assert_runs(own, "go 2 (host.stamp ())", "\"stamp\"", calls);
}

/// A recursion that hands itself to `map`, called by its name and kept by an
/// earlier line as a value, in a record and in a list.
#[test]
fn a_kept_function_that_keeps_itself_runs() {
    let total = "type T { v: Integer, kids: Vec<T> }\ntotal: T -> Integer = t => (t.kids | map total | sum) + ([t.v] | map (x => host.ask x) | sum)\n";
    for (kept, call) in [
        ("", "total (T 1 [T 2 []])"),
        ("kept = total\n", "kept (T 1 [T 2 []])"),
        (
            "type R { f: T -> Integer }\nkept = R total\n",
            "kept.f (T 1 [T 2 []])",
        ),
        (
            "kept: Vec<T -> Integer> = [total]\n",
            "kept | map (f => f (T 1 [T 2 []])) | sum",
        ),
    ] {
        let line = format!("{total}{kept}");
        let last = format!("(host.first 0) + ({call})");
        assert_runs(&line, &last, "3", &["first", "ask", "ask"]);
    }
}

/// `took` gets the value of the last line of `given` as the input, calls `ask`
/// once and gives 2. Without `ask` it does not start.
#[track_caller]
fn assert_input_runs(given: &str, took: &str) {
    let input = format!(
        "# input\ntook: (Integer -> Integer) -> Integer = {took}\ntook"
    );
    let lines = ["use host", given, &input];
    for at_call in [true, false] {
        let ended = session(&lines, &MEMBERS, at_call);
        assert_eq!(ended, (Ok(Value::Int(2)), vec!["ask".into()]), "{took}");
    }
    let (ended, called) = session(&lines, &["first"], false);
    assert!(
        matches!(ended, Err(RunError::MissingMember { .. })),
        "{took}: {ended:?}"
    );
    assert!(called.is_empty(), "{took}: {called:?}");
}

/// A function given as the input is code that the run may enter. The functions
/// of the same code that it keeps join it, and then it is around itself.
#[test]
fn an_input_that_keeps_functions_of_its_own_code_runs() {
    let step = "step: (Integer -> Integer) -> Integer -> Integer = f => (n => if n < 1 { f 2 } else { [step f] | map (g => g (n - 1)) | sum })\nstep host.ask";
    assert_input_runs(step, "g => g 2");
}

/// `took` is kept as a function whose argument nobody knows, and called with
/// the input. What the kept one brings into a recursion stays out of the call.
#[test]
fn code_that_does_not_run_adds_nothing_to_a_call() {
    let given = "type Op where self.run: Integer -> Integer\ntype H: Op { f: Integer -> Integer }\nimpl H: Op { run = x self => self.f x }\ntype V: Op { v: Integer }\nimpl V: Op { run = x self => (host.ask x) + self.v }\nh: (Integer -> Integer) -> Op = f => H f\nv: Integer -> Op = n => V n\nr: Integer -> Op -> Integer = n p => if n < 1 { p.run 1 } else { r (n - 1) (v 1) }\nplus: Integer -> Integer = n => n + 1\nplus";
    assert_input_runs(given, "x => r 1 (h x)");
    assert_input_runs(&format!("{PAIR}plus"), "x => M.even 2 (h x)");
}

/// Two functions that call each other. Each hands on a new packed value, so
/// the last round has the one of `v`, and asks the host once and gives 2.
const PAIR: &str = "\
type Op where self.run: Integer -> Integer
type H: Op { f: Integer -> Integer }
impl H: Op { run = x self => self.f x }
type V: Op { v: Integer }
impl V: Op { run = x self => (host.ask x) + self.v }
h: (Integer -> Integer) -> Op = f => H f
v: Integer -> Op = n => V n
plus: Integer -> Integer = n => n + 1
type M {}
impl M {
    even: Integer -> Op -> Integer = n p => if n < 1 { p.run 1 } else { Self.odd (n - 1) (v 1) },
    odd: Integer -> Op -> Integer = n p => if n < 1 { p.run 1 } else { Self.even (n - 1) (v 1) },
}
start: (Integer -> Integer) -> Integer = x => M.even 2 (h x)
";

/// The function given to `map` is also traced as code that `map` keeps, with
/// an argument nobody knows. That one must not reach the calls of `map`.
#[test]
fn a_kept_function_keeps_its_unknown_argument_to_itself() {
    let last = "[plus, plus] | map (x => M.even 2 (h x)) | sum";
    assert_runs(PAIR, last, "4", &["ask", "ask"]);
    // Only the call of `map` brings the member that the last round calls.
    let pure = &PAIR.replace("(host.ask x)", "x");
    let last = "[host.ask] | map (x => M.even 0 (h x)) | sum";
    assert_runs(pure, last, "1", &["ask"]);
    let twice = "twice: ((Integer -> Integer) -> Integer) -> Integer = s => (s plus) + (s plus)\n";
    assert_runs(
        &format!("{PAIR}{twice}"),
        "twice start",
        "4",
        &["ask", "ask"],
    );
    let ap = "type R { go: (Integer -> Integer) -> Integer }\nap: ((Integer -> Integer) -> Integer) -> Integer = f => f plus\nap2: ((Integer -> Integer) -> Integer) -> Integer = f => ap f\nap3: ((Integer -> Integer) -> Integer) -> Integer = f => ap2 f\n";
    let ap = &format!("{PAIR}{ap}");
    let both = "([plus] | map start | sum) + (ap3 start)";
    assert_runs(ap, both, "4", &["ask", "ask"]);
    let field = "[R (x => M.even 2 (h x))] | map (r => ap3 r.go) | sum";
    assert_runs(ap, field, "2", &["ask"]);
    let given = "[(x => M.even 2 (h x))] | map (g => ap3 g) | sum";
    assert_runs(ap, given, "2", &["ask"]);
    let named = "[(x => M.even 2 (h x))] | map ap3 | sum";
    assert_runs(ap, named, "2", &["ask"]);
    let record = "r = R start\n";
    let last = "(start plus) + (r.go plus)";
    assert_runs(&format!("{ap}{record}"), last, "4", &["ask", "ask"]);
}

/// The test of a limited type runs beside the call that asks for it. The code
/// a value keeps may ask for the same test.
#[test]
fn a_test_is_not_taken_for_code_that_does_not_run() {
    // A test may not call the host.
    let pure = PAIR.replace("(host.ask x)", "x");
    let big = "type Big: Integer where (M.even 2 (h plus)) < self\nkind: Integer -> Integer = n => n | { Big p => 1, q => 2 }\n";
    let big = &format!("{pure}{big}");
    let kinds = "([1, 5] | map (x => kind x) | sum)";
    let pairs = "([plus, plus] | map (x => M.even 2 (h x)) | sum)";
    assert_runs(big, &format!("{kinds} + {pairs}"), "7", &[]);
    assert_runs(big, &format!("{pairs} + {kinds}"), "7", &[]);
    let row = "type K: Show { n: Integer }\nimpl K: Show { show = self => show (M.even 2 (h plus)) }\n";
    let row = &format!("{pure}{row}");
    let shown = "((show [K 1]) | len)";
    assert_runs(row, &format!("{pairs} + {shown}"), "7", &[]);
}

/// The same with functions in place of packed values.
#[test]
fn a_kept_function_that_hands_on_a_function_runs() {
    let one = "plus: Integer -> Integer = n => host.ask (n + 1)\nr: Integer -> (Integer -> Integer) -> Integer = n p => if n < 1 { p 1 } else { r (n - 1) plus }\n";
    assert_runs(one, "[plus] | map (x => r 2 x) | sum", "2", &["ask"]);
    let two = "plus: Integer -> Integer = n => host.ask (n + 1)\ntype M {}\nimpl M {\n    even: Integer -> (Integer -> Integer) -> Integer = n p => if n < 1 { p 1 } else { Self.odd (n - 1) plus },\n    odd: Integer -> (Integer -> Integer) -> Integer = n p => if n < 1 { p 1 } else { Self.even (n - 1) plus },\n}\n";
    assert_runs(two, "[plus] | map (x => M.even 2 x) | sum", "2", &["ask"]);
    let given = "[(x => M.even 2 x)] | map (g => g plus) | sum";
    assert_runs(two, given, "2", &["ask"]);
}

/// A helper that wraps a record, called inside the function handed to it: the
/// inner call is not a round of the outer one. All but the writer are traced
/// with their calls joined.
#[test]
fn helpers_nested_in_themselves_run() {
    let calls = &["first", "ask"];
    for (definitions, last, value) in [
        ("type Logger { log: String -> Integer }\nprefixed: String -> Logger -> Logger = p l => Logger (m => l.log (p ++ m))\nin_section: Logger -> String -> (Logger -> Integer) -> Integer = l name body => body (prefixed name l)\n",
         "in_section (Logger (m => host.ask (len m))) \"a:\" (l => in_section l \"b:\" (k => k.log \"xy\"))", "6"),
        ("type W { put: String -> String }\nindent: W -> W = w => W (s => w.put (\"  \" ++ s))\nblock: W -> (W -> String) -> String = w body => \"{\" ++ (body (indent w)) ++ \"}\"\n",
         "len (block (W (s => { n = host.ask 1\ns })) (a => block a (b => b.put \"y\")))", "9"),
        ("type Env { get: String -> Integer }\nset: String -> Integer -> Env -> Env = k v e => Env (n => if n == k { v } else { e.get n })\nwith_var: Env -> String -> Integer -> (Env -> Integer) -> Integer = e k v body => body (set k v e)\n",
         "with_var (Env (n => host.ask 0)) \"x\" 1 (e => with_var e \"y\" 2 (e => (e.get \"x\") + (e.get \"z\")))", "1"),
        ("type Value { Num(n: Integer), Fun(f: Value -> Value) }\napply: Value -> Value -> Value = f x => f | { Fun { f } => f x, Num { n } => x }\nnum: Value -> Integer = v => v | { Num { n } => n, Fun { f } => 0 }\ncompose: Value -> Value -> Value = f g => Fun (x => apply f (apply g x))\n",
         "num (apply (compose (Fun (v => Num ((num v) + 1))) (compose (Fun (v => Num ((num v) + 1))) (Fun (v => Num (host.ask (num v)))))) (Num 1))", "3"),
        ("type F { run: F -> Integer }\nc: F -> F = f => F (g => 0)\nb: F -> Integer = f => f.run (c f)\n",
         "b (F (g => (b g) + (host.ask 1)))", "1"),
        ("type S { head: Integer, tail: () -> S }\nfrom: Integer -> S = n => S n (u => from (n + 1))\nsmap: (Integer -> Integer) -> S -> S = f s => S (f s.head) (u => smap f (s.tail ()))\ntake: Integer -> S -> Integer = n s => if n < 1 { 0 } else { s.head + (take (n - 1) (s.tail ())) }\n",
         "(take 2 (smap (x => x * 2) (smap (x => x + 1) (from 1)))) + (host.ask 0)", "10"),
        // The trace of each call apart admits these two.
        ("type Box { f: Integer -> Integer, n: Integer }\nmore: Box -> Box = b => Box b.f ((Box (x => x) 3).f 2)\nkeep: (Box -> Integer) -> Box -> Integer = body b => body (more b)\n",
         "keep (a => keep (b => a.f b.n) a) (Box host.ask 2)", "2"),
        ("keep: (Vec<Integer -> Integer> -> Integer) -> Vec<Integer -> Integer> -> Integer = body l => (body l) + (l | len)\n",
         "keep (a => keep (b => b | map (f => f 1) | sum) (a | sort -by (f => f 1))) [host.ask]", "3"),
    ] {
        let mut calls = calls.to_vec();
        // A sort asks for the key once more.
        if last.contains("sort") {
            calls.push("ask");
        }
        assert_runs(definitions, &format!("(host.first 0) + ({last})"), value, &calls);
    }
}

/// Each round hands on a function with one of its two arguments given. What
/// the code kept with it gets for the other one is not known, and is no
/// argument of the round that runs.
#[test]
fn a_round_handed_on_with_one_argument_runs() {
    let same = "same: a -> a = x => x\nb: Integer -> (Integer -> Integer) -> Integer = n f => if n < 1 { f 1 } else { [(x => f x)] | map ((same b) (n - 1)) | sum }\n";
    let field = "type R { go: R -> Integer -> (Integer -> Integer) -> Integer }\nb: R -> Integer -> (Integer -> Integer) -> Integer = r n f => if n < 1 { f 1 } else { [(x => f x)] | map (r.go r (n - 1)) | sum }\n";
    for (definitions, last) in
        [(same, "b 2 host.ask"), (field, "b (R b) 2 host.ask")]
    {
        let last = format!("(host.first 0) + ({last})");
        assert_runs(definitions, &last, "1", &["first", "ask"]);
    }
}

/// `over` is called twice in one line of `h`. The second call gets what the
/// first gave, so the two are not taken for one.
#[test]
fn two_calls_of_a_function_in_a_recursion_stay_two() {
    let definitions = "type Op where self.run: Integer -> Integer
type Own: Op { f: Integer -> Integer }
impl Own: Op { run = x self => self.f x }
op: (Integer -> Integer) -> Op = f => Own f
over: Op -> Op = e => op (x => e.run x)
h: (Op -> Integer) -> Op -> Integer = body e => body (over (over e))
";
    let inner = "h (c => h (d => d.run 1) (op host.ask)) (op (x => x + 1))";
    let last = format!("(host.first 0) + ([1] | map (z => h (a => h (b => (b.run 1) + (a.run 1)) (op (y => {inner}))) (op (x => x))) | sum)");
    assert_runs(definitions, &last, "2", &["first", "ask"]);
}

/// A walk inside a function hands on what the function was given.
#[test]
fn a_walk_inside_a_function_runs() {
    let tree = "type T { v: Integer, kids: Vec<T> }\n";
    for (walk, call) in [
        ("total: T -> (Integer -> Integer) -> Integer = t f => {\ngo: Integer -> T -> Integer = d u => (f (u.v * d)) + (u.kids | map (c => go (d + 1) c) | sum)\ngo 1 t }\n",
         "total (T 1 [T 2 []]) (x => host.ask x)"),
        ("total: T -> (Integer -> Integer) -> Integer = t f0 => {\ngo: (Integer -> Integer) -> T -> Integer = f u => (f u.v) + (u.kids | map (go f) | sum)\ngo f0 t }\n",
         "(total (T 1 [T 2 []]) host.ask) + 2"),
        ("total: (Integer -> Integer) -> T -> Integer = f t => t.kids | fold (f t.v) (a c => a + (total f c))\n",
         "(total host.ask (T 1 [T 2 []])) + 2"),
    ] {
        let last = format!("(host.first 0) + ({call})");
        assert_runs(&format!("{tree}{walk}"), &last, "5", &["first", "ask", "ask"]);
    }
    // Two functions, one inside the other, that hand each other functions.
    let outer = "outer: Integer -> (Integer -> Integer) -> Integer = m k => {\ngo: Integer -> Integer -> Integer = n p => if n < 1 { k 2 } else { outer (n - 1) (go (n - 1)) }\ngo m 0 }\n";
    assert_runs(
        outer,
        "(host.first 0) + (outer 0 host.ask)",
        "2",
        &["first", "ask"],
    );
    let back = "outer: Integer -> (Integer -> Integer) = m => {\ngo: Integer -> (Integer -> Integer) = n => if n < 1 { x => host.ask x } else { x => (go (n - 1)) x }\ngo m }\n";
    assert_runs(back, "(host.first 0) + (outer 2 5)", "5", &["first", "ask"]);
}

/// The page on admission names these as refused, and says what runs instead.
#[test]
fn a_record_made_from_the_fields_of_the_last_one_is_refused() {
    let record = "type H { f: Integer -> Integer, v: Integer }\n";
    let last = "(host.first 0) + (b 3 (H host.ask 0))";
    let fields = format!("{record}b: Integer -> H -> Integer = n h => if n < 1 {{ h.f h.v }} else {{ b (n - 1) (H h.f (h.v + 1)) }}\n");
    let bind = "type S { run: Integer -> Integer }\nbind: S -> (Integer -> S) -> S = m f => S (s => (f (m.run s)).run s)\nget: S = S (s => host.ask s)\nput: Integer -> S = v => S (s => v)\n";
    for (definitions, last) in [
        (fields.as_str(), last),
        (bind, "(bind get (n => bind get (m => put (m + n)))).run 1"),
    ] {
        let script = format!("use host\n{definitions}{last}");
        let (ended, called) = session(&[&script], &MEMBERS, false);
        assert!(
            matches!(ended, Err(RunError::Incomplete { .. })),
            "{last}: {ended:?}"
        );
        assert!(called.is_empty(), "{last}: {called:?}");
    }
    let calls = &["first", "ask"];
    let pattern = format!("{record}b: Integer -> H -> Integer = n h => if n < 1 {{ h.f h.v }} else {{ h | {{ H {{ f, v }} => b (n - 1) (H f (v + 1)) }} }}\n");
    assert_runs(&pattern, last, "3", calls);
}
