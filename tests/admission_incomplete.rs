//! A run whose trace is incomplete is refused before any effect.
//!
//! Each refused program walks into code the admission graph does not model
//! (a host row, a written `cmp` row under a
//! sequence of sort keys, ...), so the graph cannot prove every call the run
//! reaches. A written row a modelled walk enters is traced instead: its Host
//! call is checked like any other, so an unbound one is `MissingMember`.
//! Each control is the same family without the gap: it is admitted and ends
//! as the ordinary Machine.

use fipe::admission::{
    CheckedMachine, CheckedSession, Entry, Executable, Interface, Invocation,
    Limits, ProducerLimits, Profile, ProfileLimits, RunError, RunLimits,
    Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    value::Value,
    vm::{Fault, Machine, Stop},
};
use std::rc::Rc;

const ECHO: &str = "pub echo: Integer -> Integer\npub good: Integer -> Integer";
const HOST_ORD: &str = "pub type H: Ord { pub n: Integer }\nimpl H: Ord { cmp: Self -> (self: Self) -> Ordering }\npub good: Integer -> Integer";
const K_EQ: &str = "type K: Eq { n: Integer }\nimpl K: Eq { eq = self other => (methods.echo self.n) == other.n }\n";
const K_ORD: &str = "type K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if (methods.echo self.n) < other.n { Less } else { Greater } }\n";
const K_LT: &str = "type K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if self.n < other.n { Less } else { Greater } }\n";

/// Handler invocations, by member name.
#[derive(Default)]
struct Host {
    calls: Vec<&'static str>,
}

fn header(module: &str) -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("methods", module).unwrap();
    declarations
}

fn profile(module: &str) -> Rc<Profile<'static, Host, Reply>> {
    profile_of(module, &["good"])
}

/// A profile binding each named member to a handler replying its argument.
fn profile_of(
    module: &str,
    names: &[&'static str],
) -> Rc<Profile<'static, Host, Reply>> {
    let interface =
        Interface::check(&header(module), &[], Limits::default()).unwrap();
    let entries = names
        .iter()
        .map(|&name| {
            let selector = interface
                .members()
                .iter()
                .position(|source| source.member.name == name)
                .unwrap();
            Entry::new(
                interface.provider(selector).unwrap(),
                Transport::Value,
                move |host: &mut Host, call: Invocation<'_>| {
                    host.calls.push(name);
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}

fn compile(module: &str, text: &str) -> Executable {
    let mut session = CheckedSession::new(
        header(module),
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
    report.into_executable().expect("the line checks")
}

/// The ordinary Machine, replying each request's first argument as the
/// handlers do (`good 1` is 1).
fn ordinary(module: &str, text: &str) -> Result<Value, Fault> {
    let ast = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
    let unit =
        check::check(&ast, &header(module), &[], check::Options::default())
            .unwrap();
    let program = fipe::compile::compile(&unit);
    let mut machine = Machine::new(Some(10_000_000));
    let mut outcome = machine.run(&program);
    while let Outcome::Request(request) = outcome {
        let reply = match request {
            Request::Call { arguments, .. } => arguments[0].clone(),
            Request::File { .. } => Value::Int(1),
        };
        outcome = machine.reply(&program, Reply::Value(Ok(reply)));
    }
    let Outcome::Done(result) = outcome else {
        unreachable!()
    };
    result
}

/// `begin` and `run` both refuse as incomplete; no handler ran.
fn assert_refused(module: &str, text: &str) {
    assert_refused_with(module, &["good"], text);
}

fn assert_refused_with(module: &str, names: &[&'static str], text: &str) {
    let text = format!("use methods\n{text}");
    let code = compile(module, &text);
    let limits = RunLimits::default();
    let mut machine =
        CheckedMachine::new(profile_of(module, names), Some(10_000_000));
    let begun = machine.begin(&code, limits);
    assert!(
        matches!(begun, Err(RunError::Incomplete { at }) if at.body.is_some()),
        "{text}: {begun:?}"
    );
    let ran = machine.run(&code, limits);
    assert!(
        matches!(ran, Err(RunError::Incomplete { .. })),
        "{text}: {ran:?}"
    );
    // Nothing was installed: no step, so no handler, can follow the refusal.
    assert!(matches!(
        machine.next_stop(limits),
        Err(RunError::InvalidCall)
    ));
    let mut host = Host::default();
    assert!(machine.dispatch(&mut host, limits).is_err());
    assert!(host.calls.is_empty(), "{text}");
}

/// `begin` and `run` both refuse at the unbound `echo` a traced written
/// row calls; no handler ran.
fn assert_reaches_echo(module: &str, text: &str) {
    let text = format!("use methods\n{text}");
    let code = compile(module, &text);
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(profile(module), Some(10_000_000));
    let begun = machine.begin(&code, limits);
    assert!(
        matches!(begun, Err(RunError::MissingMember { .. })),
        "{text}: {begun:?}"
    );
    let ran = machine.run(&code, limits);
    assert_eq!(ran.err(), begun.err(), "{text}");
    let mut host = Host::default();
    assert!(machine.dispatch(&mut host, limits).is_err());
    assert!(host.calls.is_empty(), "{text}");
}

/// Admitted, driven to its end, and equal to the ordinary Machine.
fn assert_admitted(module: &str, text: &str, calls: usize) {
    assert_admitted_with(module, &["good"], text, calls);
}

fn assert_admitted_with(
    module: &str,
    names: &[&'static str],
    text: &str,
    calls: usize,
) {
    let text = format!("use methods\n{text}");
    let code = compile(module, &text);
    let limits = RunLimits::default();
    let mut machine =
        CheckedMachine::new(profile_of(module, names), Some(10_000_000));
    let mut host = Host::default();
    let mut outcome = machine.run(&code, limits).expect(&text);
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut host, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    assert_eq!(host.calls.len(), calls, "{text}");
    assert_eq!(outcome, Outcome::Done(ordinary(module, &text)), "{text}");
}

// The F1 shapes: an unregistered `echo` sits behind an unmodeled walk, after
// an effect (`good`) the run would have taken first.

#[test]
fn derived_walks_into_written_rows_reach_their_members() {
    assert_reaches_echo(ECHO, &format!("{K_EQ}type W: Eq {{ inner: K }}\ng = methods.good 1\n(W (K 5)) == (W (K 1))"));
    assert_reaches_echo(ECHO, &format!("{K_ORD}type W: Ord {{ inner: K }}\ng = methods.good 1\n(W (K 5)) < (W (K 1))"));
    assert_reaches_echo(ECHO, "type K: Show { n: Integer }\nimpl K: Show { show = self => { x = methods.echo 1\n\"k\" } }\ntype W: Show { inner: K }\ng = methods.good 1\ns = show (W (K 5))\n1");
}

#[test]
fn derived_walks_without_written_rows_are_admitted() {
    assert_admitted(
        ECHO,
        "type W: Eq { n: Integer }\ng = methods.good 1\n(W 5) == (W 1)",
        1,
    );
    assert_admitted(
        ECHO,
        "type W: Ord { n: Integer }\ng = methods.good 1\n(W 5) < (W 1)",
        1,
    );
    assert_admitted(
        ECHO,
        "type P: Show { n: Integer }\ng = methods.good 1\nshow (P 5)",
        1,
    );
}

#[test]
fn native_walks_into_written_rows_refuse_or_reach_their_members() {
    // `sum` follows both written rows before any effect.
    assert_reaches_echo(ECHO, "type V: Add & Zero { n: Integer }\nimpl V: Add { add = self other => V ((methods.echo self.n) + other.n) }\nimpl V: Zero { zero = V 0 }\ng = methods.good 1\nxs: Vec<V> = [V 5, V 1]\n(xs | sum).n");
    // `count` enters the written `eq` row it meets.
    assert_reaches_echo(
        ECHO,
        &format!(
            "{K_EQ}g = methods.good 1\nxs: Vec<K> = [K 5, K 1]\nxs | count"
        ),
    );
}

#[test]
fn native_walks_over_scalars_are_admitted() {
    assert_admitted(
        ECHO,
        "g = methods.good 1\nxs: Vec<Integer> = [5, 1]\nxs | sum",
        1,
    );
    assert_admitted(
        ECHO,
        "g = methods.good 1\nxs: Vec<Integer> = [5, 1]\nxs | count",
        1,
    );
}

#[test]
fn sorts_meeting_unmodeled_rows_refuse() {
    let sorted = |extra: &str, key: &str| {
        format!("{extra}g = methods.good 1\nkey = {key}\nxs: Vec<Integer> = [5, 1, 3]\nxs | sort --by key | sum")
    };
    assert_refused(
        ECHO,
        &sorted(
            &format!("{K_ORD}type W: Ord {{ items: Vec<K> }}\n"),
            "x => { items: Vec<K> = [K x]\nW items }",
        ),
    );
    assert_refused(
        ECHO,
        &sorted(
            &format!("{K_ORD}type W: Ord {{ A(k: K), B(k: K) }}\n"),
            "x => A (K x)",
        ),
    );
    // A host-declared `cmp` row, never registered: the VM would ask the host.
    assert_refused(HOST_ORD, &sorted("", "x => methods.H x"));
}

fn run_sort_line(
    machine: &mut CheckedMachine<'_, Host, Reply>,
    code: &Executable,
    host: &mut Host,
) -> Result<Value, RunError> {
    let limits = RunLimits::default();
    let mut outcome = machine.run(code, limits)?;
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(host, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    let Outcome::Done(value) = outcome else {
        unreachable!()
    };
    Ok(value.expect("sort program runs"))
}

fn sort_script(text: &str) -> Executable {
    let report = Executable::check_script(
        text,
        "sort",
        Vec::new(),
        &header(ECHO),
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

#[test]
fn implicit_sort_key_projection_is_incomplete_before_effects() {
    use RunError::{Incomplete, InvalidReference};
    const RECORD: &str = "type P: Eq & Ord & Show { a: Integer, b: F64 }\n[P 2 1.0, P 1 2.0] | sort";
    const PRIOR: &str = "use methods\nprior = methods.good 3\nprior";
    let written = format!(
        "{K_ORD}g = methods.good 1\nxs: Vec<K> = [K 5, K 1]\nxs | sort | len"
    );
    let explicit = format!("{RECORD} --by (x => x)");
    let profile = profile_of(ECHO, &["echo", "good"]);
    for script in [false, true] {
        let generic =
            "type B<T: Eq & Ord & Show>: Eq & Ord & Show { v: T }\n[B 2, B 1] | sort";
        let cases = [
            RECORD,
            generic,
            "type K: Eq & Ord & Show { A(n: F64), Z }\n[Z, A 1.5] | sort",
            "type T: Eq & Ord & Show { A(n: Integer), B }\n[B, A 2, A 1] | sort | show",
            &written,
            &explicit,
        ];
        for text in cases {
            for prior in [false, true] {
                let prefix = if prior {
                    PRIOR
                } else if text == written {
                    "use methods"
                } else {
                    ""
                };
                let joined = if prefix.is_empty() {
                    text.to_owned()
                } else {
                    format!("{prefix}\n{text}")
                };
                let mut machine =
                    CheckedMachine::new(Rc::clone(&profile), None);
                let mut host = Host::default();
                let mut source = (!script).then(session);
                let code = if let Some(source) = &mut source {
                    if prior {
                        let previous = line(source, PRIOR);
                        assert_eq!(
                            run_sort_line(&mut machine, &previous, &mut host),
                            Ok(Value::Int(3))
                        );
                        assert_eq!(host.calls, ["good"]);
                        line(source, text)
                    } else {
                        line(source, &joined)
                    }
                } else {
                    sort_script(&joined)
                };
                let calls = host.calls.len();
                let result = run_sort_line(&mut machine, &code, &mut host);
                if text == explicit {
                    let expected = if script {
                        Outcome::Done(ordinary(ECHO, &joined))
                    } else {
                        let lines =
                            if prior { vec![PRIOR, text] } else { vec![text] };
                        ordinary_lines(&lines).pop().unwrap()
                    };
                    assert_eq!(Outcome::Done(Ok(result.unwrap())), expected);
                    assert_eq!(host.calls.len(), usize::from(prior));
                    continue;
                }
                // The compiler emits a local with the wrong meaning arity for
                // B<T>. Reference validation catches it before key projection.
                let at = match result {
                    Err(InvalidReference { at }) if text == generic => at,
                    Err(Incomplete { at }) if text != generic => at,
                    other => panic!(
                        "{text} (script={script}, prior={prior}): {other:?}"
                    ),
                };
                assert!(at.body.is_some() && at.block.is_some());
                assert_eq!(host.calls.len(), calls);
                if let Some(source) = source.as_mut().filter(|_| prior) {
                    let retained = line(source, "prior");
                    assert_eq!(
                        run_sort_line(&mut machine, &retained, &mut host),
                        Ok(Value::Int(3))
                    );
                    assert_eq!(host.calls, ["good"]);
                }
            }
        }
    }
}

#[test]
fn sort_through_a_modeled_written_row_is_admitted() {
    assert_admitted(ECHO, &format!("{K_LT}type W: Ord {{ inner: K }}\ng = methods.good 1\nkey = x => W (K x)\nxs: Vec<Integer> = [5, 1, 3]\nxs | sort --by key | sum"), 1);
}

// The free `read` enters the written `read` row of its target `T`.

const P_READ: &str = "type P: Read { n: Integer }\nimpl P: Read { read = s => Ok (P (methods.echo 1)) }\n";

#[test]
fn free_reads_into_written_rows_reach_their_members() {
    for text in [
        format!("{P_READ}g = methods.good 1\nr: Result<P, ParseError> = read \"x\"\nr | {{ Ok p => p.n, Err e => 0 }}"),
        format!("{P_READ}r: Result<P, ParseError> = read \"x\"\nr | {{ Ok p => p.n, Err e => 0 }}"),
        format!("{P_READ}rd: String -> Integer = s => {{ r: Result<P, ParseError> = read s\nr | {{ Ok p => p.n, Err e => 0 }} }}\ng = methods.good 1\nrd \"x\""),
        format!("{P_READ}rd: Read a => String -> Maybe<a> = s => (read s) | {{ Ok v => Just v, Err e => Nothing }}\ng = methods.good 1\nm: Maybe<P> = rd \"x\"\nm | {{ Just p => p.n, Nothing => 0 }}"),
        format!("{P_READ}type W {{ p: P }}\ng = methods.good 1\nr: Result<P, ParseError> = read \"x\"\nr | {{ Ok q => (W q).p.n, Err e => 0 }}"),
    ] {
        assert_reaches_echo(ECHO, &text);
    }
}

#[test]
fn free_reads_the_prelude_reads_are_admitted() {
    let integer = "g = methods.good 1\nr: Result<Integer, ParseError> = read \"4\"\nr | { Ok p => p, Err e => 0 }";
    assert_admitted(ECHO, integer, 1);
    // A written `read` row of another meaning is not entered.
    assert_admitted(ECHO, &format!("{P_READ}{integer}"), 1);
}

// The F2 shapes: no Host member at all, but an intrinsic reached only
// through an unmodeled walk would be missing from the installed natives.

#[test]
fn intrinsics_behind_unmodeled_walks_refuse_rather_than_fault() {
    assert_refused(ECHO, &format!("{K_LT}type W: Ord {{ items: Vec<K> }}\nkey = x => {{ items: Vec<K> = [K x]\nW items }}\nxs: Vec<Integer> = [5, 1, 3]\nxs | sort --by key | sum"));
}

#[test]
fn intrinsics_behind_modeled_walks_run_as_the_machine() {
    for text in [
        "type V: Add & Zero { n: Integer }\nimpl V: Add { add = self other => V ((show self.n) | len) }\nimpl V: Zero { zero = V 0 }\nxs: Vec<V> = [V 5, V 1]\n(xs | sum).n",
        "type K: Eq { n: Integer }\nimpl K: Eq { eq = self other => (show self.n) == (show other.n) }\ntype W: Eq { inner: K }\n(W (K 5)) == (W (K 5))",
        "type K: Eq { n: Integer }\nimpl K: Eq { eq = self other => (len [self.n, 2]) == 2 }\ntype W: Eq { inner: K }\n(W (K 5)) == (W (K 5))",
        "type K: Show { n: Integer }\nimpl K: Show { show = self => (show (self.n * 3)) }\ntype W: Show { inner: K }\nshow (W (K 5))",
        "type Q: Read { n: Integer }\nimpl Q: Read { read = s => Ok (Q (len s)) }\nr: Result<Q, ParseError> = read \"xyz\"\nr | { Ok p => p.n, Err e => 0 }",
        "type Q: Read { n: Integer }\nimpl Q: Read { read = s => Ok (Q (len (show 12345))) }\nr: Result<Q, ParseError> = read \"xyz\"\nr | { Ok p => p.n, Err e => 0 }",
    ] {
        assert_admitted(ECHO, text, 0);
    }
}

#[test]
fn intrinsics_on_modeled_paths_are_installed() {
    assert_admitted(ECHO, "(show (5 * 3)) == (show 15)", 0);
    assert_admitted(ECHO, "len [5, 2]", 0);
}

// The function main's last line makes is applied to the input by the VM:
// admission traces that application, so a walk inside it is refused too.

fn session() -> CheckedSession {
    CheckedSession::new(
        header(ECHO),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

fn line(session: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(report) = session.line(text) else {
        panic!("no file modules are used")
    };
    report.unwrap().into_executable().expect("the line checks")
}

#[test]
fn input_application_is_traced() {
    let mut session = session();
    let increment =
        line(&mut session, "inc: Integer -> Integer = x => x + 1\ninc");
    let walks = line(
        &mut session,
        &format!("use methods\n{K_EQ}type W: Eq {{ inner: K }}\ng = methods.good 1\napply: (Integer -> Integer) -> Bool = f => (W (K (f 1))) == (W (K 1))\napply"),
    );
    let calls = line(
        &mut session,
        "use methods\napply: (Integer -> Integer) -> Integer = f => methods.good (f 1)\napply",
    );
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(profile(ECHO), Some(10_000_000));
    let Outcome::Done(Ok(callback)) = machine.run(&increment, limits).unwrap()
    else {
        panic!("a genuine callback")
    };
    let refused = machine.begin_with_input(&walks, callback.clone(), limits);
    assert!(
        matches!(refused, Err(RunError::MissingMember { .. })),
        "{refused:?}"
    );
    let mut host = Host::default();
    let mut outcome = machine.run_with_input(&calls, callback, limits).unwrap();
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut host, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    assert_eq!(host.calls, ["good"]);
    assert_eq!(outcome, Outcome::Done(Ok(Value::Int(2))));
}

// A refinement's `where` test runs at run time: at an argument passed into a
// refinement parameter (an entry), at a gate pattern, and at a free `read`
// into a refinement (an entry on its result). The graph enters those tests.

const WALK_TEST: &str = "type K: Eq { n: Integer }\nimpl K: Eq { eq = self other => self.n == other.n }\ntype W: Eq { inner: K }\nchk: Integer -> Bool = x => (W (K 1)) == (W (K 1))\ntype Pos: Integer where chk self\n";
const WALK_TEST_OF: &str = "type K: Eq { n: Integer }\nimpl K: Eq { eq = self other => self.n == other.n }\ntype W: Eq { inner: K }\nchk: Integer -> Bool = x => (W (K x)) == (W (K x))\ntype Pos: Integer where chk self\n";
const SHOW_TEST: &str = "chk: Integer -> Bool = x => 0 < (len (show x))\ntype Pos: Integer where chk self\n";
const POS: &str = "type Pos: Integer where 0 < self\n";
const GOOD: &str = "g = methods.good 1\n";
const UNPACK: &str = "r | { Ok p => p, Err e => 0 }";

#[test]
fn refinement_tests_walking_into_pure_written_rows_are_admitted() {
    let read =
        format!("{GOOD}r: Result<Pos, ParseError> = read \"4\"\n{UNPACK}");
    for text in [
        format!(
            "{WALK_TEST}f: Integer -> Pos -> Integer = a y => y\n{GOOD}f 1 g"
        ),
        format!("{WALK_TEST}f: Pos -> Integer = y => y\n{GOOD}f g"),
        format!("{WALK_TEST}{read}"),
        format!("{WALK_TEST_OF}{read}"),
        format!("{WALK_TEST}{GOOD}g | {{ Pos v => v, _ => 0 }}"),
    ] {
        assert_admitted(ECHO, &text, 1);
    }
}

#[test]
fn refinement_tests_over_intrinsics_are_admitted() {
    let read = |ty: &str| {
        format!("r: Result<{ty}, ParseError> = read \"4\"\n{UNPACK}")
    };
    for (text, calls) in [
        // A refinement parameter, a gate and a `read`, each with a pure test.
        (format!("{POS}f: Pos -> Integer = y => y\n{GOOD}f g"), 1),
        (format!("{POS}{GOOD}g | {{ Pos v => v, _ => 0 }}"), 1),
        (format!("{POS}{GOOD}{}", read("Pos")), 1),
        // Prelude refinements.
        (format!("f: Natural -> Integer = y => y\n{GOOD}f g"), 1),
        (format!("{GOOD}g | {{ Natural v => v, _ => 0 }}"), 1),
        (format!("{GOOD}{}", read("Natural")), 1),
        (read("Natural"), 0),
        (format!("{GOOD}{}", read("U8")), 1),
        (format!("{GOOD}{}", read("I32")), 1),
        // A test calling a program function over intrinsics.
        (format!("{SHOW_TEST}f: Integer -> Pos -> Integer = a y => y\n{GOOD}f 1 g"), 1),
        (format!("{SHOW_TEST}f: Pos -> Integer = y => y\n{GOOD}f g"), 1),
        (format!("{SHOW_TEST}{GOOD}{}", read("Pos")), 1),
        (format!("{SHOW_TEST}f: Pos -> Integer = y => y\n{GOOD}f 4"), 1),
    ] {
        assert_admitted(ECHO, &text, calls);
    }
}

// The generic `value.default`: `v.default` on a receiver of generic type
// `a: Default`. A bound's `Self.default` is not reached through a value of
// a type parameter (04-members), so each shape is a check error at the dot
// and never reaches admission.

const MK: &str = "mk: Default a => a -> a = v => v.default\n";
const T_WRITTEN: &str =
    "type T: Default { n: Integer }\nimpl T: Default { default = T 7 }\n";

#[test]
fn generic_value_default_receiver_refuses() {
    for text in [
        // A written default row.
        format!("{T_WRITTEN}{MK}g = methods.good 1\n(mk (T 1)).n"),
        // Native default rows: the prelude's `Vec` and `Bool`.
        format!("{MK}g = methods.good 1\nxs: Vec<Integer> = [1, 2]\nlen (mk xs)"),
        format!("{MK}g = methods.good 1\nmk True"),
        // A default made from field defaults.
        format!("type D: Default {{ n: Integer = 3 }}\n{MK}g = methods.good 1\n(mk (D 1)).n"),
        // Nested: a derived default over a written row, and a generic caller.
        format!("{T_WRITTEN}type H: Default {{ inner: T }}\n{MK}g = methods.good 1\n(mk (H (T 1))).inner.n"),
        format!("{T_WRITTEN}{MK}outer: Default a => a -> a = v => mk v\ng = methods.good 1\n(outer (T 1)).n"),
    ] {
        let text = format!("use methods\n{text}");
        let mut session = session();
        let Outcome::Done(report) = session.line(&text) else {
            panic!("no file modules are used")
        };
        let diagnostics = format!("{:?}", report.unwrap().diagnostics());
        assert!(
            diagnostics.contains("MissingMember")
                && diagnostics.contains("Rigid")
                && diagnostics.contains("\"default\""),
            "{text}: {diagnostics}"
        );
    }
}

#[test]
fn concrete_value_default_receiver_is_admitted() {
    assert_admitted(
        ECHO,
        &format!("{T_WRITTEN}g = methods.good 1\nv: T = T 1\nv.default.n"),
        1,
    );
}

#[test]
fn an_incomplete_refusal_keeps_the_owed_call() {
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(profile(ECHO), Some(10_000_000));
    let owed = compile(ECHO, "use methods\nmethods.good 5");
    let Outcome::Request(request) = machine.run(&owed, limits).unwrap() else {
        panic!("the run asks for good")
    };
    let generic = compile(ECHO, &format!("use methods\n{WITNESS_WRITTEN}"));
    let refused = machine.begin(&generic, limits);
    assert!(
        matches!(refused, Err(RunError::Incomplete { .. })),
        "{refused:?}"
    );
    // The refused begin left the owed call and its request untouched.
    assert!(matches!(
        machine.next_stop(limits),
        Ok(Stop::Request(again)) if again == request
    ));
    let mut host = Host::default();
    let (call, reply) =
        machine.dispatch(&mut host, limits).unwrap().into_parts();
    assert_eq!(host.calls, ["good"]);
    assert_eq!(
        machine.reply(&call, reply, limits).unwrap(),
        Outcome::Done(Ok(Value::Int(5)))
    );
}

// An inferred generic body lowers a literal to `from_integer` (or
// `from_float`) on the operand's meaning: a row the VM selects by that
// witness alone. Its native is installed with the run, so each shape runs,
// with or without an earlier `good`, and ends as the ordinary Machine.

const GENERIC: [&str; 9] = [
    "f = x => x + 1\nf 2",
    "f = x => x * 2\nf 3",
    "f = x => x < 4\nf 3",
    "f = x => x - 1\nf 3",
    "f = x => x + 1\nf 2.5",
    "f = x => x + 1.5\nf 2.5",
    "f = x => show (x + 1)\nf 1",
    "add1 = x => x + 1\nxs: Vec<Integer> = [1, 2]\nxs | map add1 | sum",
    "f = x => x + 1\ng = y => f y\ng 2",
];

#[test]
fn witness_selected_intrinsics_are_installed() {
    for text in GENERIC {
        assert_admitted(ECHO, text, 0);
        assert_admitted(ECHO, &format!("g0 = methods.good 1\n{text}"), 1);
    }
    // The argument is a Host reply.
    assert_admitted(ECHO, "f = x => x + 1\na = methods.good 1\nf a", 1);
}

/// A written `literal` row selected by its witness meaning runs a body the
/// graph does not trace from that site: refused, and `good` never runs.
#[test]
fn witness_selected_written_rows_refuse() {
    assert_refused(ECHO, WITNESS_WRITTEN);
}

const WITNESS_WRITTEN: &str = "type V: Add & Literal { n: Integer }\nimpl V: Add { add = self other => V (self.n + other.n) }\nimpl V: Literal { literal = f => V 5 }\nf = x => x + 1\ng = methods.good 1\n(f (V 2)).n";

/// The ordinary Session and Machine over `lines`, replying 1 to requests.
fn ordinary_lines(lines: &[&str]) -> Vec<Outcome<Result<Value, Fault>>> {
    let mut session = fipe::session::Session::new(header(ECHO));
    let mut machine = Machine::new(Some(10_000_000));
    lines
        .iter()
        .map(|text| {
            let Outcome::Done(report) = session.line(text) else {
                panic!("no file modules are used")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            let program = fipe::compile::compile(report.unit.as_ref().unwrap());
            let mut outcome = machine.run(&program);
            while let Outcome::Request(_) = outcome {
                outcome =
                    machine.reply(&program, Reply::Value(Ok(Value::Int(1))));
            }
            outcome
        })
        .collect()
}

#[test]
fn generic_definitions_from_earlier_lines_install_their_intrinsics() {
    for lines in [
        &["f = x => x + 1", "use methods\na = methods.good 1\nf a"][..],
        &["f = x => x * 2", "use methods\na = methods.good 1\nf a"],
        &["f = x => x < 4", "use methods\na = methods.good 1\nf a"],
        &["f = x => x + 1", "1", "f 2.5"],
        &[
            "f = x => x + 1",
            "g = y => f y",
            "use methods\na = methods.good 1\ng a",
        ],
    ] {
        let mut session = session();
        let mut machine = CheckedMachine::new(profile(ECHO), Some(10_000_000));
        let limits = RunLimits::default();
        let mut host = Host::default();
        let checked = lines
            .iter()
            .map(|text| {
                let code = line(&mut session, text);
                let mut outcome = machine.run(&code, limits).expect(text);
                while let Outcome::Request(_) = outcome {
                    let (call, reply) = machine
                        .dispatch(&mut host, limits)
                        .unwrap()
                        .into_parts();
                    outcome = machine.reply(&call, reply, limits).unwrap();
                }
                outcome
            })
            .collect::<Vec<_>>();
        assert_eq!(checked, ordinary_lines(lines), "{lines:?}");
        let goods = lines.iter().filter(|text| text.contains("good")).count();
        assert_eq!(host.calls.len(), goods, "{lines:?}");
    }
}

/// The `CheckedSession` and `CheckedMachine` over `lines`, each line driven to
/// its end; `Err` for a refusal before the run's first effect.
fn checked_lines(
    lines: &[&str],
) -> Vec<Result<Outcome<Result<Value, Fault>>, RunError>> {
    let mut session = session();
    let mut machine = CheckedMachine::new(profile(ECHO), Some(10_000_000));
    let limits = RunLimits::default();
    lines
        .iter()
        .map(|text| {
            let code = line(&mut session, text);
            let mut host = Host::default();
            let mut outcome = match machine.run(&code, limits) {
                Ok(outcome) => outcome,
                Err(error) => return Err(error),
            };
            while let Outcome::Request(_) = outcome {
                let (call, reply) =
                    machine.dispatch(&mut host, limits).unwrap().into_parts();
                outcome = machine.reply(&call, reply, limits).unwrap();
            }
            Ok(outcome)
        })
        .collect()
}

/// Every line is admitted and ends as the ordinary Session's.
fn assert_lines_equal(lines: &[&str]) {
    let checked = checked_lines(lines);
    let ordinary = ordinary_lines(lines)
        .into_iter()
        .map(Ok)
        .collect::<Vec<_>>();
    assert_eq!(checked, ordinary, "{lines:?}");
}

/// A packed payload's primitive row is chosen by the VM's walk at run time,
/// by whether its native is installed: every valid Prelude native is, so
/// these end as the Machine, also after an earlier effect.
#[test]
fn packed_primitive_payloads_run_their_prelude_natives() {
    let show = "a: Show = \"s\"\nshow a";
    assert_lines_equal(&[show]);
    assert_lines_equal(&[&format!("use methods\ne0 = methods.good 1\n{show}")]);
    assert_lines_equal(&["use methods\nmethods.good 1", show]);
    for text in [
        "xs: Vec<Show> = [1, 2.5, \"a\"]\nxs | map show",
        "s = x => show x\na: Show = 3\ns a",
        "xs: Vec<Eq> = [1, 2]\nxs == xs",
    ] {
        assert_lines_equal(&[&format!(
            "use methods\ne0 = methods.good 1\n{text}"
        )]);
    }
}

/// Unit-parameter lambdas prepare and run as in the ordinary Session.
#[test]
fn unit_parameter_lambdas_prepare_and_run() {
    for lines in [
        &["t = () => 5"][..],
        &["t = () => 5\nt ()"],
        &["t: () -> Integer = () => 5\nt ()"],
        &["mk = () => (x => x + 1)\n(mk ()) 2"],
        &["f = () => 1\n[1] | map (x => f ())"],
        &["t = () => 5", "t ()"],
        &["use methods\nt = () => methods.good 1\nt ()"],
    ] {
        assert_lines_equal(lines);
    }
}

/// Every valid Prelude native is installed, but a declaration that does not
/// correspond to its intrinsic is not: a traced use refuses typed before any
/// effect, and a run that never selects it is unaffected.
#[test]
fn mismatched_prelude_declarations_stay_uninstalled_and_refuse_when_used() {
    let canonical = fipe::decl::prelude_source();
    let mismatched = canonical.replacen(
        "pub sqrt: F64 -> F64",
        "pub sqrt: F64 -> String",
        1,
    );
    assert_ne!(mismatched, canonical);
    let header = || {
        let mut declarations = header(ECHO);
        declarations.prelude =
            fipe::decl::Namespace::parse("prelude", &mismatched).unwrap();
        declarations
    };
    let run = |text: &str| {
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
        let limits = RunLimits::default();
        let mut machine = CheckedMachine::new(profile(ECHO), Some(10_000_000));
        let mut host = Host::default();
        let ran = machine.run(&code, limits);
        let ran = ran.map(|mut outcome| {
            while let Outcome::Request(_) = outcome {
                let (call, reply) =
                    machine.dispatch(&mut host, limits).unwrap().into_parts();
                outcome = machine.reply(&call, reply, limits).unwrap();
            }
            outcome
        });
        (ran, host.calls)
    };
    let (ran, calls) = run("use methods\ng = methods.good 1\nsqrt 4.0");
    assert!(
        matches!(ran, Err(RunError::IncompatibleIntrinsic { .. })),
        "{ran:?}"
    );
    assert!(calls.is_empty());
    let (ran, calls) =
        run("use methods\ng = methods.good 1\na: Show = 5\nshow a");
    assert_eq!(
        ran,
        Ok(Outcome::Done(Ok(Value::Text(Rc::new("5".to_string())))))
    );
    assert_eq!(calls, ["good"]);
}

/// The bundled Prelude plus a `Tag` whose written `show` (and, with `eq`,
/// `eq`) row is a Prelude declaration that corresponds to no intrinsic.
fn tag_prelude(eq: bool) -> Declarations {
    let extra = if eq {
        "\npub type Tag: Show & Eq { pub n: Integer }\nimpl Tag: Show { show: (self: Self) -> String }\nimpl Tag: Eq { eq: Self -> (self: Self) -> Bool }\n"
    } else {
        "\npub type Tag: Show { pub n: Integer }\nimpl Tag: Show { show: (self: Self) -> String }\n"
    };
    let mut declarations = header(ECHO);
    declarations.prelude = fipe::decl::Namespace::parse(
        "prelude",
        &format!("{}{extra}", fipe::decl::prelude_source()),
    )
    .unwrap();
    declarations
}

/// Each line's outcome, host call count and charged fuel.
type TagLine = (Result<Outcome<Result<Value, Fault>>, RunError>, usize, u64);

fn tag_checked_lines(eq: bool, lines: &[&str]) -> Vec<TagLine> {
    let mut session = CheckedSession::new(
        tag_prelude(eq),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(profile(ECHO), Some(10_000_000));
    let limits = RunLimits::default();
    lines
        .iter()
        .map(|text| {
            let code = line(&mut session, text);
            let mut host = Host::default();
            let ran = machine.run(&code, limits).map(|mut outcome| {
                while let Outcome::Request(_) = outcome {
                    let (call, reply) = machine
                        .dispatch(&mut host, limits)
                        .unwrap()
                        .into_parts();
                    outcome = machine.reply(&call, reply, limits).unwrap();
                }
                outcome
            });
            (ran, host.calls.len(), machine.charged())
        })
        .collect()
}

fn tag_ordinary_lines(eq: bool, lines: &[&str]) -> Vec<TagLine> {
    let mut session = fipe::session::Session::new(tag_prelude(eq));
    let mut machine = Machine::new(Some(10_000_000));
    lines
        .iter()
        .map(|text| {
            let Outcome::Done(report) = session.line(text) else {
                panic!("no file modules are used")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            let program = fipe::compile::compile(report.unit.as_ref().unwrap());
            let mut outcome = machine.run(&program);
            let mut calls = 0;
            while let Outcome::Request(Request::Call { arguments, .. }) =
                outcome
            {
                calls += 1;
                outcome = machine
                    .reply(&program, Reply::Value(Ok(arguments[0].clone())));
            }
            (Ok(outcome), calls, machine.charged())
        })
        .collect()
}

/// A walk by tag routes an uninstalled Prelude row of its member to a
/// fault, so a run whose trace walks that member is refused typed at
/// admission, before any effect, also after an earlier line's effect.
#[test]
fn a_walk_that_can_reach_an_uninstalled_prelude_row_is_refused() {
    let shapes = [
        (false, "show (Tag 1)"),
        (false, "show [Tag 1]"),
        (false, "a: Show = Tag 1\nshow a"),
        (false, "xs: Vec<Show> = [Tag 1, 2]\nxs | map show"),
        (false, "xs: Vec<Show> = [Tag 1]\nshow xs"),
        (true, "show (Tag 1)"),
        (true, "show [Tag 1]"),
        (true, "a: Show = Tag 1\nshow a"),
        (true, "xs: Vec<Show> = [Tag 1, 2]\nxs | map show"),
        (true, "xs: Vec<Show> = [Tag 1]\nshow xs"),
        (true, "xs: Vec<Eq> = [Tag 1]\nxs == xs"),
    ];
    let refused = |line: &TagLine| {
        matches!(
            line,
            (
                Err(
                    RunError::MissingIntrinsic { at, .. }
                        | RunError::IncompatibleIntrinsic { at, .. }
                ),
                0, _
            ) if at.body.is_some()
        )
    };
    for (eq, text) in shapes {
        for lines in [
            vec![text.to_string()],
            vec![format!("use methods\ne0 = methods.good 7\n{text}")],
            vec!["use methods\nmethods.good 7".to_string(), text.to_string()],
        ] {
            let lines = lines.iter().map(String::as_str).collect::<Vec<_>>();
            let checked = tag_checked_lines(eq, &lines);
            let (last, earlier) = checked.split_last().unwrap();
            assert!(refused(last), "{lines:?}: {checked:?}");
            for (ran, calls, _) in earlier {
                assert!(matches!(ran, Ok(Outcome::Done(Ok(_)))), "{ran:?}");
                assert_eq!(*calls, 1);
            }
        }
    }
}

/// With the same Prelude, a run that walks no member with an uninstalled
/// row, or whose program has no such row, ends as the Machine; the dot call
/// refuses as a traced use.
#[test]
fn an_uninstalled_prelude_row_leaves_other_runs_alone() {
    for (eq, lines) in [
        (true, &["1 + 2"][..]),
        (true, &["use methods\nmethods.good 1"]),
        (true, &["use methods\nmethods.good 1", "sqrt 4.0"]),
        (true, &["(Tag 1).n"]),
        (true, &["[3, 1, 2] | sort"]),
        (false, &["5 == 5"]),
        // Its rows are in a program only when `Tag` is: these walk `show`
        // and `eq` over values that cannot hold one.
        (false, &["show 5"]),
        (
            true,
            &["use methods\ne0 = methods.good 1\na: Show = 1\nshow a"],
        ),
        (true, &["xs: Vec<Eq> = [1, 2]\nxs == xs"]),
        (
            false,
            &["use methods\ne0 = methods.good 1\nt = Tag 1\n[3, 1, 2] | sort"],
        ),
        // The closure puts Tag.show in the tables, but the run never calls it.
        (false, &["t = Tag 1\nf = x => show x\nlen \"ab\""]),
        (false, &["f = u => show (Tag 1)\nlen \"ab\""]),
        (
            false,
            &["use methods\ne0 = methods.good 1\nt = Tag 1\nf = x => show x\nlen \"ab\""],
        ),
    ] {
        let checked = tag_checked_lines(eq, lines);
        let ordinary = tag_ordinary_lines(eq, lines);
        assert_eq!(checked, ordinary, "{lines:?}");
    }
    for text in ["show (Tag 1)", "(Tag 1).show"] {
        let checked = tag_checked_lines(false, &[text]);
        assert!(
            matches!(
                checked[..],
                [(Err(RunError::MissingIntrinsic { .. }), 0, _)]
            ),
            "{text}: {checked:?}"
        );
    }
}

/// A generic field read (`e.size` in a global function) selects a field row,
/// whose prototype is the field value: the checked Machine calls it with the
/// receiver, as the ordinary Machine does.
#[test]
fn generic_field_reads_run_on_the_checked_machine() {
    assert_admitted(
        ECHO,
        "type E { name: String, size: Integer }\nolder = n e => e.size > n * 10\nxs = [E \"a\" 30, E \"b\" 1]\nxs | filter (older 2) | map .name",
        0,
    );
    assert_admitted(
        ECHO,
        "type E { size: Integer }\nsize = e => e.size\ng = methods.good 1\nsize (E 4)",
        1,
    );
}

#[test]
fn sum_over_a_host_declared_add_row_is_refused_before_any_effect() {
    let module = "pub good: Integer -> Integer\npub echo: Integer -> Integer\npub type M: Add & Zero { pub n: Integer }\nimpl M: Add { add: (other: Self) -> (self: Self) -> Self }\nimpl M: Zero { zero: Self }";
    assert_refused(module, "g = methods.good 1\nm: methods.M = [methods.M 1, methods.M 2] | sum\nm.n");
}

#[test]
fn ordinary_retained_input_walk_proves_its_written_row() {
    let mut session = session();
    let first = line(&mut session, "use methods\ntype P: Show { x: Integer }\nimpl P: Show { show = self => show (methods.good self.x) }\nf: Integer -> String = n => show (P n)\nf");
    let second = line(
        &mut session,
        "ignore: (Integer -> String) -> Integer = _ => 0\nignore",
    );
    let mut machine = CheckedMachine::new(profile(ECHO), None);
    let Outcome::Done(Ok(callback)) =
        machine.run(&first, RunLimits::default()).unwrap()
    else {
        panic!("genuine callback")
    };
    // Even an unused input root is required complete by an ordinary proof.
    // Its written row is proved; main itself ignores the callable.
    assert!(matches!(
        machine.run_with_input(&second, callback, RunLimits::default()),
        Ok(Outcome::Done(Ok(Value::Int(0))))
    ));
    let mut host = Host::default();
    assert!(machine.dispatch(&mut host, RunLimits::default()).is_err());
    assert!(host.calls.is_empty());
}

#[test]
fn ordinary_primitive_walks_preserve_a_global() {
    // A complete walk over scalars enters no row, so it writes no global:
    // `h` read after it still holds the closure `mk 1` gave it.
    for walk in ["show 2", "2 == 3"] {
        assert_admitted_with(
            ECHO,
            &["echo", "good"],
            &format!("mk: Integer -> (Integer -> Integer) = k => (n => methods.echo (n + k))\nh = mk 1\nx = {walk}\nh 3"),
            1,
        );
    }
}

#[test]
fn ordinary_unused_higher_order_input_is_still_a_live_root() {
    let mut session = session();
    let first = line(
        &mut session,
        "bad: (Integer -> Integer) -> Integer = f => f 1\nbad",
    );
    let second = line(&mut session, "use methods\nignore: ((Integer -> Integer) -> Integer) -> Integer = _ => methods.good 2\nignore");
    let mut machine = CheckedMachine::new(profile(ECHO), None);
    let Outcome::Done(Ok(callback)) =
        machine.run(&first, RunLimits::default()).unwrap()
    else {
        panic!("genuine callback")
    };
    let fuel = machine.charged();
    assert!(matches!(
        machine.begin_with_input(&second, callback, RunLimits::default()),
        Err(RunError::Incomplete { .. })
    ));
    assert_eq!(machine.charged(), fuel);
    let mut host = Host::default();
    assert!(machine.dispatch(&mut host, RunLimits::default()).is_err());
    assert!(host.calls.is_empty());
}
