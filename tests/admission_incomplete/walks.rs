//! Derived and native walks into written and host rows.

use super::*;

/// `begin` and `run` both refuse at the unbound `echo` a traced written
/// row calls; no handler ran.
fn assert_reaches_echo(module: &str, text: &str) {
    let text = format!("use methods\n{text}");
    let code = compile(module, &text);
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(offers(module), Some(10_000_000));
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

#[test]
fn sum_over_a_host_declared_add_row_is_refused_before_any_effect() {
    let module = "pub good: Integer -> Integer\npub echo: Integer -> Integer\npub type M: Add & Zero { pub n: Integer }\nimpl M: Add { add: (other: Self) -> (self: Self) -> Self }\nimpl M: Zero { zero: Self }";
    assert_refused(module, "g = methods.good 1\nm: methods.M = [methods.M 1, methods.M 2] | sum\nm.n");
}
