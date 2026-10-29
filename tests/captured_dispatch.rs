use fipe::{
    check, compile, decl::Declarations, embed::Outcome, lex::lex, parse::parse,
    value::Value, vm::Machine,
};

fn succeeds(source: &str) {
    let module = parse(lex(source)).expect("parse");
    let unit = check::check(&module, &Declarations::new(), &[], check::Options::default())
        .unwrap_or_else(|error| panic!("{source}\n{error:?}"));
    let program = compile::compile(&unit);
    assert!(matches!(Machine::new(Some(1_000_000)).run(&program), Outcome::Done(Ok(Value::Bool(true)))), "{source}");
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
