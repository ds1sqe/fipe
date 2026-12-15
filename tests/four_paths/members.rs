//! Member access on sized, refined and session-defined values.

use super::*;

// The dot fills `self` with the value before it (04-members §The dot):
// that value enters the member's `self`, the access itself enters nothing.

#[test]
fn a_member_of_a_sized_array_runs() {
    // The reference's own value (05-containers).
    assert_value(&["rgb: [U8; 3] = [255, 128, 0]", "rgb.len"], &int(3));
    let a = "a: [U16; 2] = [1, 2]";
    assert_value(&[a, "a.map (x => x * 3)"], &ints(&[3, 6]));
    assert_value(&[a, "a.fold 0 (n x => n + x)"], &int(3));
    assert_value(&[a, "a.concat a"], &ints(&[1, 2, 1, 2]));
    assert_value(&[a, "show (a.eq a)"], &Value::text("True"));
    assert_value(&[a, "a.show"], &Value::text("[1, 2]"));
    assert_value(&[a, "m = a.map", "m (x => x + 1)"], &ints(&[2, 3]));
    assert_value(&[a, "g = v => v.len", "g a"], &int(2));
    assert_value(
        &["a: [Natural; 2] = [1, 2]", "a.map (x => x)"],
        &ints(&[1, 2]),
    );
    assert_value(&["a: [[U16; 1]; 2] = [[1], [2]]", "a.len"], &int(2));
    assert_value(&["a: [U8 * U16; 1] = [(1, 2)]", "a.len"], &int(1));
    assert_value(
        &["xs: Vec<[U8; 2]> = [[1, 2]]", "xs | map .len"],
        &ints(&[2]),
    );
}

#[test]
fn a_member_of_a_field_holding_a_sized_array_runs() {
    let r = ["type R { xs: [U8; 2] }", "r = R [1, 2]"];
    assert_value(&[r[0], r[1], "r.xs.len"], &int(2));
    assert_value(&[r[0], r[1], "r.xs.map (x => x + 1)"], &ints(&[2, 3]));
}

#[test]
fn a_member_of_a_vector_of_a_refined_type_runs() {
    assert_value(
        &[
            "type Pos: Integer where self > 0",
            "xs: Vec<Pos> = [1, 2]",
            "xs.fold 0 (n x => n + x)",
        ],
        &int(3),
    );
}

#[test]
fn an_array_that_enters_a_sized_place_is_still_checked() {
    assert_diagnostic(
        &["f: [U8; 2] -> Natural = a => a.len", "f [1, 300]"],
        &["U8"],
    );
    for end in ends(&[
        "use host",
        "n = host.good 300",
        "a: [U8; 2] = [1, n]",
        "a.len",
    ]) {
        assert!(
            matches!(&end, End::Fault(fault) if fault.contains("Failed")),
            "{end:?}"
        );
    }
}

#[test]
fn the_access_of_a_member_enters_nothing() {
    let text = "a: [U16; 2] = [1, 2]\na.map (x => x * 3)";
    let ast = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
    let unit =
        check::check(&ast, &header(), &[], check::Options::default()).unwrap();
    let tables = unit.tables();
    let start = text.find("a.map").unwrap();
    let access = (start, start + "a.map".len());
    for node in &tables.nodes {
        if let fipe::hir::Kind::Enter { value, .. } = node.kind {
            let span = tables.nodes[value].span;
            assert_ne!((span.start, span.end), access, "{node:?}");
        }
    }
    for entry in &unit.plan {
        assert_ne!((entry.span.start, entry.span.end), access, "{entry:?}");
    }
}

// A session answers a member as the script does (04-members §The dot),
// whichever accepted line holds the type's impl.

#[test]
fn a_member_without_self_is_no_member_of_a_value_in_a_session() {
    let no_field = &["NoField"];
    assert_diagnostic(
        &[
            "type P { x: Integer }",
            "impl P { origin = P 0 }",
            "p = P 3",
            "p.origin",
        ],
        no_field,
    );
    // The impl in the entry of the use.
    assert_diagnostic(
        &[
            "type T { n: Integer }",
            "impl T { zero = T 0 }\n((T 1).zero).n",
        ],
        no_field,
    );
    // A function member, an annotated one, and a type whose fields have
    // defaults.
    assert_diagnostic(
        &[
            "type T { n: Integer }",
            "impl T { make = k => T k }",
            "((T 1).make 3).n",
        ],
        no_field,
    );
    assert_diagnostic(
        &[
            "type T { n: Integer }",
            "impl T { size: Integer = 3 }",
            "(T 1).size",
        ],
        no_field,
    );
    assert_diagnostic(
        &[
            "type T { a: Integer = 1, b: Integer = 2 }",
            "impl T { one = 1 }",
            "(T 5 6).one",
        ],
        no_field,
    );
}

#[test]
fn members_of_impls_on_separate_lines_are_reached_as_in_a_script() {
    let lines = [
        "type T { n: Integer }",
        "impl T { inc = self => T (self.n + 1) }",
        "impl T { zero = T 0 }",
    ];
    let with = |last| [lines[0], lines[1], lines[2], last];
    assert_value(&with("((T 1).inc).n"), &int(2));
    assert_value(&with("(T.zero).n"), &int(0));
    assert_diagnostic(&with("((T 1).zero).n"), &["NoField"]);
}
