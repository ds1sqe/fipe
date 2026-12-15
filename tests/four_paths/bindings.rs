//! Script bindings, destructuring and lines with documentation alone.

use super::*;

// A binding pattern is total and never a runtime panic (08-evaluation
// §Bindings): its parts are read from whatever value it is given.

#[test]
fn a_composite_pattern_binds_the_parts_of_a_global() {
    assert_value(&["p = (1, 2)", "(a, _) = p", "a"], &int(1));
    // The reference's own lines (05-containers).
    assert_value(
        &[
            "pair: Integer * String = (1, \"one\")",
            "(n, name) = pair",
            "name",
        ],
        &Value::text("one"),
    );
    assert_value(
        &[
            "type R { x: Integer, y: Integer }",
            "p = R 1 2",
            "R { x, .. } = p",
            "x",
        ],
        &int(1),
    );
    assert_value(&["p: [Integer; 2] = [1, 2]", "[_, b] = p", "b"], &int(2));
    assert_value(&["p = ((1, 2), 3)", "((_, b), c) = p", "b + c"], &int(5));
    assert_value(
        &[
            "type Pos: Integer where self > 0",
            "k: Pos * Pos = (1, 2)",
            "(a, _) = k",
            "a",
        ],
        &int(1),
    );
}

#[test]
fn a_composite_pattern_binds_a_global_inside_code() {
    let p = "p = (1, 2)";
    for (body, value) in [
        ("f = n => {\n  (a, _) = p\n  a + n\n}\nf 1", 2),
        ("r = {\n  (a, _) = p\n  a\n}\nr", 1),
        ("f = { 0 => 0, n => {\n  (a, _) = p\n  a + n\n} }\nf 1", 2),
        ("f = n => (m => {\n  (a, b) = p\n  a + b + n + m\n})\n(f 1) 2", 6),
        (
            "type T { v: Integer }\nimpl T { get = self => {\n  (a, _) = p\n  a + self.v\n} }\n(T 1).get",
            2,
        ),
    ] {
        assert_value(&[p, body], &int(value));
    }
    assert_value(
        &[
            "type R { x: Integer, y: Integer }",
            "p = R 1 2",
            "f = n => {\n  R { x, .. } = p\n  x + n\n}",
            "f 1",
        ],
        &int(2),
    );
    assert_value(
        &[
            "p: [Integer; 2] = [1, 2]",
            "f = n => {\n  [a, _] = p\n  a + n\n}",
            "f 1",
        ],
        &int(2),
    );
}

#[test]
fn a_composite_pattern_binds_the_parts_of_a_captured_variable() {
    assert_value(
        &[
            "f = p => (n => {\n  (a, _) = p\n  a + n\n})",
            "(f (1, 2)) 1",
        ],
        &int(2),
    );
    assert_value(
        &[
            "type R { x: Integer, y: Integer }",
            "f = p => (n => {\n  R { x, .. } = p\n  x + n\n})",
            "(f (R 1 2)) 1",
        ],
        &int(2),
    );
}

#[test]
fn a_unit_pattern_binds_nothing() {
    assert_value(&["() = ()", "1"], &int(1));
    assert_value(&["u = ()", "() = u", "1"], &int(1));
    assert_value(&["(a, ()) = (1, ())", "a"], &int(1));
    assert_value(&["p = ((), 2)", "((), b) = p", "b"], &int(2));
    assert_value(&["f = n => {\n  (a, ()) = (n, ())\n  a\n}", "f 1"], &int(1));
}

// A source of only a doc comment has nothing to document; a session
// takes it as a script does (W3), and a doc before code still attaches.
#[test]
fn a_comment_only_source_runs_as_a_script_does() {
    assert_value(&["## only a comment"], &Value::Unit);
    assert_value(&["## only a comment", "x = 1", "x + 1"], &int(2));
    assert_value(&["## a note\nx = 1", "x + 1"], &int(2));
}
