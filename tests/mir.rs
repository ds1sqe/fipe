//! Shared straight-line examples and predicate checks for MIR tests.

mod common;

use common::pipeline::{checked, program};
use fipe::{check, hir, lex::lex, mir, parse::parse};
use fipe::{decl::Declarations, hir::Type, value::Value};

/// Sources every row and the walk share: the straight line.
const STRAIGHT_LINES: &[&str] = &[
    "16",
    "[1, 2]",
    "(1, \"a\")",
    "if 1 == 1 { 2 } else { 3 }",
    "with cwd /tmp { 1 }",
    "{\n    x = 1\n    x\n}",
    "Compile 1",
    "f = (w = 80) (c = (w / 8)) => c\nf 16",
    "add2 = x => x + 2\nadd2 4",
    "pair = a b => (a, b)\npair --b 2",
    "g: Vec<Integer> -> Integer = xs => len xs\ng 1 2 3",
    "id = len\nid [1]",
    "Just",
    "outer = x => (y => (x, y))\nouter 1",
    "p = Point 1 2\np.x\ntype Point { x: Integer, y: Integer }",
    "2.5",
    "x: F32 = 1.5\nx",
    "n = 9223372036854775808\nn",
    "\"text\"",
    "(x => x + 2) 2",
    "k = 1\n(k, k)",
    "Just 1 |: (_ => Just 2)",
    "Just [1, 2] |: map (n => n + 1)",
    "Ok 1 |! (e => 3)",
    "Nothing |! 1",
    "Nothing |! Just 2",
    "Just 1 || Nothing",
    "Just 1 || 2",
    "Just 1 && Just 2",
    "Just 1 && 2",
    "(1 == 1) || (2 == 2)",
    "(1 == 1) && (2 == 2)",
    "{\n    [:v] = Just 1\n    v\n}",
    "{\n    [:v] = Ok 1\n    Just v\n}",
    "{\n    Just x = Just 1\n    x + 1\n}",
    "Just x = Just 1",
    "1 | to<U8>",
    "1 | try<U8>",
    "\"3\" | read<I64>",
    "1 < 2",
    "Nothing",
    "g: Integer -> F64 = n => n\ng 1",
    "f = n => {\n    x: U8 = n\n    x\n}\nf 1",
    "p: Integer | String = 1",
    "type Box: From<Integer> { value: Integer }\nimpl Box: From<Integer> { from = n => Self n }\n1 | to<Box>",
    "type Box: From<Integer> { value: Integer }\nimpl Box: From<Integer> { from = n => Self n }\n1 | try<Box>",
    "type Box: TryFrom<Integer, String> { value: Integer }\nimpl Box: TryFrom<Integer, String> { try_from = n => Ok (Self n) }\n1 | to<Box>",
];

#[path = "mir/calls.rs"]
mod calls;
#[path = "mir/examples.rs"]
mod examples;
#[path = "mir/names.rs"]
mod names;
#[path = "mir/outcomes.rs"]
mod outcomes;
#[path = "mir/patterns.rs"]
mod patterns;
#[path = "mir/walk.rs"]
mod walk;

/// Read exactly the test leaves that an immediate Run can invoke.
fn predicate_conformance_run(
    predicate: &hir::Predicate,
    test: usize,
    arguments: &mut Vec<hir::Type>,
) {
    match predicate {
        hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
            for part in parts {
                predicate_conformance_run(part, test, arguments);
            }
        }
        hir::Predicate::Not(inner) => {
            predicate_conformance_run(inner, test, arguments);
        }
        hir::Predicate::Test { index, meanings } if *index == test => {
            arguments.extend(meanings.iter().cloned());
        }
        // Function is true in Run; it does not run its nested test leaves.
        _ => (),
    }
}

fn predicate_conformance_entry(
    predicate: &hir::Predicate,
    test: usize,
) -> Vec<hir::Type> {
    let mut arguments = Vec::new();
    let mut rest = predicate;
    if matches!(rest, hir::Predicate::Function { .. }) {
        while let hir::Predicate::Function { parameter, result } = rest {
            predicate_conformance_run(parameter, test, &mut arguments);
            rest = result;
        }
    } else {
        predicate_conformance_run(rest, test, &mut arguments);
    }
    arguments
}

#[path = "mir/contracts.rs"]
mod contracts;
#[path = "mir/generic.rs"]
mod generic;
#[path = "mir/host.rs"]
mod host;
#[path = "mir/inherited.rs"]
mod inherited;
#[path = "mir/lifts.rs"]
mod lifts;
#[path = "mir/predicates.rs"]
mod predicates;
#[path = "mir/receivers.rs"]
mod receivers;
#[path = "mir/representation.rs"]
mod representation;
#[path = "mir/selection.rs"]
mod selection;
