//! Accepted values, bindings, shadowing, runtime faults and budgets.

use super::*;

#[test]
fn a_redefinition_in_a_later_entry_shadows() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"f = x => x\n\nf = x => x + 1\n:t f\n",
    ));
    assert_eq!(
        text,
        "f: Add a, Literal a => a -> a\nknown at compile\nfipe> "
    );
}

#[test]
fn a_rejected_entry_defines_nothing() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b"y = 1\n")), "....> ");
    assert_eq!(written(test_feed(&mut repl, b"  + \"a\"\n")), "....> ");
    let text = written(test_feed(&mut repl, b"\n"));
    assert!(
        text.starts_with(
            "1:5: error[TYP013] type.no-common-meaning: no meaning reads all literal forms: Whole, Text\n"
        ),
        "{text}"
    );
    assert!(written(test_feed(&mut repl, b":t y\n")).contains("unknown name"));
}

#[test]
fn an_accepted_line_prints_its_value() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b"1 + 2\n\n")), "3\nfipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b"[1, 2] | map (n => n + 1)\n\n")),
        "[2, 3]\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"\"a\" ++ \"b\"\n\n")),
        "\"ab\"\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"Just 1 |: (n => Just (n + 1))\n\n")),
        "Just 2\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"x => x\n\n")),
        "<function>\nfipe> "
    );
}

#[test]
fn a_binding_prints_nothing_and_its_value_serves_later_lines() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b"x = 1\n\n")), "fipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b"add2 = n => n + 2\n\n")),
        "fipe> "
    );
    assert_eq!(written(test_feed(&mut repl, b"add2 x\n\n")), "3\nfipe> ");
}

#[test]
fn a_fault_names_its_line_and_column() {
    let mut repl = Repl::new();
    assert_eq!(
        written(test_feed(&mut repl, b"1 / ([0] | head)\n\n")),
        "fault at 1:5: error[RUN005] run.refuted: division by zero: divisor is 0\n\
         1 / ([0] | head)\n    ^^^^^^^^^^^^\nfipe> "
    );
    let text = written(test_feed(&mut repl, b"f = n => 10 / n\n\nf 0\n\n"));
    assert!(
        // The faulted first line was withdrawn, so `f` stands on line 1.
        text.contains("fault at line 1, 1:15: error[RUN005] run.refuted: division by zero: divisor is 0"),
        "{text}"
    );
}

#[test]
fn the_budget_reaches_the_machine() {
    let mut repl = Repl::new();
    repl.budget(5);
    assert_eq!(written(test_feed(&mut repl, b"1 + 2\n\n")), "3\nfipe> ");
    // `1 + 2` costs five: its operator, two literals, the call, one limb.
    repl.budget(4);
    let text = written(test_feed(&mut repl, b"1 + 2\n\n"));
    assert!(
        text.starts_with(
            "fault at 1:1: error[RUN001] run.budget: the budget is exhausted"
        ),
        "{text}"
    );
}

#[test]
fn an_empty_sum_is_its_meaning_s_zero() {
    let mut repl = Repl::new();
    let vec2 = b"type Vec2: Add & Zero { x: F64, y: F64 }\n\n\
impl Vec2: Add { add = o self => Self (self.x + o.x) (self.y + o.y) }\n\n\
impl Vec2: Zero { zero = Self 0.0 0.0 }\n\n";
    assert_eq!(written(test_feed(&mut repl, vec2)), "fipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b"t: Vec2 = [] | sum\n\nt\n\n")),
        "Vec2 0.0 0.0\nfipe> "
    );
}
