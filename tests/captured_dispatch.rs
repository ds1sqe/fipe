use fipe::{
    check, compile, decl::Declarations, embed::Outcome, lex::lex, parse::parse,
    value::Prelude, vm::Machine,
};

fn succeeds(source: &str) {
    let module = parse(lex(source)).expect("parse");
    let unit = check::check(&module, &Declarations::new(), &[], check::Options::default())
        .unwrap_or_else(|error| panic!("{source}\n{error:?}"));
    let program = compile::compile(&unit);
    let result = Machine::new(Some(1_000_000)).run(&program);
    let expected = Prelude::new(&program.tables.borrow()).bool(true);
    assert!(matches!(&result, Outcome::Done(Ok(value)) if value == &expected), "{source}\n{result:?}");
}

#[test]
fn direct_and_local_tuple_controls() {
    succeeds("key: Integer * String = (1, \"one\")\nkey == key");
    succeeds("same: Eq k => k -> k -> Bool = a b => a == b\nsame (1, \"one\") (1, \"one\")");
    succeeds("query: Eq k => Vec<k * v> -> k -> Bool = items key => items | fold True (found (stored, _) => stored == key)\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\")");
}

#[test]
fn captured_generic_tuple_in_fold() {
    succeeds("query: Eq k => Vec<k * v> -> k -> Bool = items key => items | fold True (found (stored, _) => key == key)\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\")");
}

#[test]
fn nested_result_branch_capture() {
    succeeds("query: Eq k => Vec<k * v> -> k -> Result<Bool, String> = items key => items | fold (Ok True) (state (stored, _) => state | { Ok _ => Ok (stored == key), Err e => Err e })\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\") == Ok True");
}

#[test]
fn captured_shapes_keep_their_inherited_meanings() {
    for value in [
        "7", "(1, \"one\")", "[(1, \"one\")]", "Just (1, \"one\")",
        "Box (1, \"one\")",
    ] {
        succeeds(&format!("type Box<T: Eq>: Eq {{ value: T }}\nquery: Eq k => k -> Bool = key => [1, 2] | fold True (found _ => found && key == key)\nquery ({value})"));
    }
}

#[test]
fn captured_order_and_custom_rows_preserve_receiver_order() {
    let custom = "type Rank: Eq & Ord { n: Integer }\nimpl Rank: Eq { eq = other self => self.n % 10 == other.n % 10 }\nimpl Rank: Ord { cmp = other self => (self.n % 10).cmp (other.n % 10) }\n";
    succeeds(&format!("{custom}query: Eq k => k -> k -> Bool = key other => [0] | fold True (found _ => key == other)\nquery (Rank 11, \"x\") (Rank 1, \"x\")"));
    succeeds(&format!("{custom}query: Ord k => k -> k -> Bool = key other => [0] | fold True (found _ => key.cmp other == Less)\nquery (Rank 21, \"x\") (Rank 12, \"x\")"));
}
