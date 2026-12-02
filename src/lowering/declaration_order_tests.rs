use super::*;
#[test]
fn source_ordinals_interleave_supplied_impls_and_top_declarations() {
    let module = crate::parse::parse(crate::lex::lex("pub type X\npub before: () -> ()\nimpl X { one: () -> (), written: () -> () = x => x, two: () -> () }\npub after: () -> ()")).unwrap();
    let names: Vec<_> = declaration_names(&module)
        .map(|name| name.segments.join("."))
        .collect();
    assert_eq!(names, ["before", "one", "two", "after"]);
}
