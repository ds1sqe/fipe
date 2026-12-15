//! Access to bound members with and without receivers.

use super::*;

// A bound's `Self` member (`Self.default`, `Self.read`) is not reached
// through a value of a type parameter (04-members §Prelude): a check error
// at the dot on all four paths, where it once Faulted or was refused as
// incomplete. A bound's `self` member and the bare `read` word still run.
const GET: &str = "get: Default a => a -> a = v => v.default";

#[test]
fn a_self_member_of_a_bound_is_no_member_of_a_value() {
    for (entries, name) in [
        (
            vec![
                "type Leaf: Default & Show { n: Integer = 5 }",
                "type Box<T: Default>: Default { leaf: T }",
                GET,
                "(get (Box (Leaf 1))).leaf.show",
            ],
            "default",
        ),
        (
            vec![
                "type T: Default { n: Integer }",
                "impl T: Default { default = T 7 }",
                GET,
                "(get (T 1)).n",
            ],
            "default",
        ),
        (vec![GET, "get True"], "default"),
        (
            vec![
                "type Leaf: Default { n: Integer = 5 }",
                GET,
                "(get (Leaf 1)).n",
            ],
            "default",
        ),
        (
            vec![
                "type Leaf: Default { n: Integer = 5 }",
                "f: Default a => Vec<a> -> Vec<a> = xs => xs | map .default",
                "(f [Leaf 1]).len",
            ],
            "default",
        ),
        // Never called: the body alone is refused.
        (vec![GET, "3"], "default"),
        (
            vec![
                "mk: Read a => a -> String -> Result<a, ParseError> = \
                     v s => v.read s",
                "mk 1 \"4\"",
            ],
            "read",
        ),
    ] {
        let name = format!("{name:?}");
        assert_diagnostic(&entries, &["MissingMember", "Rigid", &name]);
    }
}

#[test]
fn self_members_and_the_read_word_still_run() {
    let leaf = "type Leaf: Default { n: Integer = 5 }";
    assert_value(&[leaf, "v: Leaf = Leaf 1", "v.default.n"], &int(5));
    assert_value(
        &[
            "type P: Read { n: Integer }",
            "g: Read a => String -> Result<a, ParseError> = s => read s",
            "impl P: Read { read = s => Ok (P 7) }",
            "result: Result<P, ParseError> = g \"p\"\n\
                 result | { Ok p => p.n, Err e => 0 }",
        ],
        &int(7),
    );
    assert_value(
        &[
            "type P: Add & Zero { n: Integer }\n\
                 impl P: Add { add = self other => P (self.n + other.n) }",
            "g: Add a, Zero a => Vec<a> -> a = xs => sum xs",
            "impl P: Zero { zero = P 7 }",
            "xs: Vec<P> = []\n(g xs).n",
        ],
        &int(7),
    );
    assert_value(&["f: Number a => a -> a = x => x + 1", "f 2"], &int(3));
    assert_value(
        &[
            "type L: Show { n: Integer }",
            "f: Show a => a -> String = v => v.show",
            "f (L 1)",
        ],
        &Value::text("L 1"),
    );
}
