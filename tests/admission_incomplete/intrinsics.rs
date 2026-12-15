//! Intrinsic selection and pure refinement tests.

use super::*;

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
