//! Host values entering limited places and casts.

use super::*;

// A host value entering a limited field, local, argument or element is
// tested where it enters; the checked paths once refused these with
// `InvalidContract` because the entry moved the call's node away from
// its recorded host use.
const POS: &str = "type Pos: Integer where self > 0";

#[test]
fn a_host_value_entering_a_limited_place_runs_on_every_path() {
    for (entries, value, calls) in [
        (vec![POS, "p: Pos = host.good 7", "p"], int(7), 1),
        (
            vec![
                POS,
                "f: Pos -> Integer = y => host.good y",
                "f (host.good 11)",
            ],
            int(11),
            2,
        ),
        (
            vec![POS, "type R { n: Pos }", "b = R (host.good 5)", "b.n"],
            int(5),
            1,
        ),
        (
            vec![
                "type Small: Integer where self < 10",
                "v: Vec<Small> = [host.good 3, host.good 4]",
                "v",
            ],
            ints(&[3, 4]),
            2,
        ),
    ] {
        for (path, end) in
            ["script", "checked script", "session", "checked session"]
                .iter()
                .zip(ends_counted(&entries, None))
        {
            assert_eq!(
                end,
                (End::Value(value.clone()), calls),
                "{path}: {entries:?}"
            );
        }
    }
}

#[test]
fn a_refuted_host_value_fails_its_entry_on_every_path() {
    for (path, (end, calls)) in
        ["script", "checked script", "session", "checked session"]
            .iter()
            .zip(ends_counted(
                &[POS, "p: Pos = host.good (0 - 7)", "p"],
                None,
            ))
    {
        assert!(
            matches!(&end, End::Fault(fault)
                if fault.contains("Failed") && fault.contains("\"-7\"")),
            "{path}: {end:?}"
        );
        assert_eq!(calls, 1, "{path}");
    }
}

// A pipe's grouped or block left side enters the callee's
// parameter limit by its last value, as `8 | take` does.
#[test]
fn a_grouped_pipe_input_enters_the_parameter_limit_on_every_path() {
    const ODD: &str = "type Odd: Integer where self % 2 == 1";
    const TAKE: &str = "take: Odd -> Integer = n => n";
    for entries in [
        vec![ODD, TAKE, "(8) | take"],
        vec![ODD, TAKE, "{\n    y = 1\n    8\n} | take"],
        vec!["f: U8 -> Integer = n => n", "k = n => n", "(k 300) | f"],
    ] {
        assert_diagnostic(&entries, &["refuted entry"]);
    }
    for (entries, fault) in [
        (vec![ODD, TAKE, "(host.good 8) | take"], "\"8\""),
        (
            vec![
                ODD,
                TAKE,
                "{\n    y = host.good 1\n    host.good 8\n} | take",
            ],
            "\"8\"",
        ),
    ] {
        for (path, (end, _)) in
            ["script", "checked script", "session", "checked session"]
                .iter()
                .zip(ends_counted(&entries, None))
        {
            assert!(
                matches!(&end, End::Fault(text)
                    if text.contains("Failed") && text.contains(fault)),
                "{path}: {entries:?}: {end:?}"
            );
        }
    }
    for (path, end) in
        ["script", "checked script", "session", "checked session"]
            .iter()
            .zip(ends_counted(&[ODD, TAKE, "(host.good 7) | take"], None))
    {
        assert_eq!(end, (End::Value(int(7)), 1), "{path}");
    }
}

// A cast adapter moves the call node as an entry does.
#[test]
fn a_host_value_through_a_cast_runs_on_every_path() {
    let f64s = |values: &[f64]| {
        Value::seq(values.iter().copied().map(Value::F64).collect())
    };
    for (entries, value, calls) in [
        (vec!["x: F64 = host.good 3", "x"], Value::F64(3.0), 1),
        (
            vec!["f: F64 -> F64 = y => y", "f (host.good 3)"],
            Value::F64(3.0),
            1,
        ),
        (
            vec!["xs: Vec<F64> = [1.5, host.good 2]", "xs"],
            f64s(&[1.5, 2.0]),
            1,
        ),
        (
            vec!["type PF: F64 where 1.0 < self", "x: PF = host.good 3", "x"],
            Value::F64(3.0),
            1,
        ),
    ] {
        for (path, end) in
            ["script", "checked script", "session", "checked session"]
                .iter()
                .zip(ends_counted(&entries, None))
        {
            assert_eq!(
                end,
                (End::Value(value.clone()), calls),
                "{path}: {entries:?}"
            );
        }
    }
}

// A host type's `read` is the cast's own host use, kept beside the
// call uses on the same and on enclosing nodes.
#[test]
fn a_host_member_cast_runs_on_every_path() {
    let header = || {
        let mut declarations = Declarations::new();
        declarations
            .module(
                "host",
                "pub type P\n\
                     impl P: Read { read: String -> Result<Self, ParseError> }\n\
                     pub name: Integer -> String\n\
                     pub take: P -> String\npub len: P -> Integer",
            )
            .unwrap();
        declarations
    };
    for (entries, value, calls) in [
        (vec![r#"host.take "abc""#], Value::text("abc"), 2),
        (vec!["host.take (host.name 3)"], Value::text("n3"), 3),
        (
            vec!["x: F64 = host.len (host.name 3)", "x"],
            Value::F64(2.0),
            3,
        ),
    ] {
        for (path, end) in
            ["script", "checked script", "session", "checked session"]
                .iter()
                .zip(ends_counted_with_header(&entries, None, header))
        {
            assert_eq!(
                end,
                (End::Value(value.clone()), calls),
                "{path}: {entries:?}"
            );
        }
    }
}
