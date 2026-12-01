#[test]
fn the_grammar_loads() {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&super::LANGUAGE.into())
        .expect("the Fipe grammar loads");
}
