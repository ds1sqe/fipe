use fipe::{
    check, compile, decl::Declarations, embed::Outcome, lex::lex,
    library::{self, text::SOURCES, Limits}, parse::parse, value::Value,
    vm::Machine,
};

fn files() -> Vec<(String, fipe::ast::Module)> {
    library::prepare(SOURCES, &["std"], &Declarations::new(), Limits {
        modules: 2, source_bytes: SOURCES.iter().map(|s| s.text.len()).sum(),
    }).unwrap()
}

fn program(entry: &str) -> fipe::mir::Program {
    let source = format!("use std.text\n{entry}");
    let module = parse(lex(&source)).unwrap();
    let unit = check::check(&module, &Declarations::new(), &files(), check::Options::default())
        .unwrap_or_else(|e| panic!("{entry}: {e:?}"));
    compile::compile(&unit)
}

fn assert_true(entry: &str) {
    let result = Machine::new(Some(10_000_000)).run(&program(entry));
    assert!(matches!(result, Outcome::Done(Ok(Value::Record(ref v)))
        if v.constructor == 0 && v.fields.is_empty()), "{entry}: {result:?}");
}

#[test]
fn aliases_and_pure_trim_smoke() {
    assert_true(r#"(text.split "," "a,b,") == ["a", "b", ""]"#);
    assert_true(r#"(text.join "," ["a", "b"]) == "a,b""#);
    assert_true(r#"(text.trim "  hello  ") == "hello""#);
}
