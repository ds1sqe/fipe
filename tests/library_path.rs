use fipe::{
    check, compile,
    decl::Declarations,
    embed::Outcome,
    lex::lex,
    library::{self, path::SOURCES, Limits},
    parse::parse,
    value::{Reason, Value},
    vm::Machine,
};

fn files() -> Vec<(String, fipe::ast::Module)> {
    library::prepare(
        SOURCES,
        &["std"],
        &Declarations::new(),
        Limits {
            modules: 2,
            source_bytes: 16_384,
        },
    )
    .unwrap()
}

fn program(entry: &str) -> fipe::mir::Program {
    let text = format!("use std.path\n{entry}");
    let module = parse(lex(&text))
        .unwrap_or_else(|errors| panic!("{entry}: {errors:?}"));
    let unit = check::check(
        &module,
        &Declarations::new(),
        &files(),
        check::Options::default(),
    )
    .unwrap_or_else(|errors| panic!("{entry}: {errors:?}"));
    compile::compile(&unit)
}

fn assert_true(entry: &str) {
    let result = Machine::new(Some(10_000_000)).run(&program(entry));
    let Outcome::Done(Ok(Value::Record(value))) = result else {
        panic!("{entry}: expected Bool, no Host request: {result:?}");
    };
    assert_eq!(value.constructor, 0, "{entry}: expected True");
    assert!(value.fields.is_empty(), "{entry}: expected Bool");
}

#[test]
fn shipped_path_bundle_covers_lexical_rules_without_host_calls() {
    let cases = [
        r#"(path.text (p "assets/config.json")) == ("assets/config.json")"#,
        r#"(join "/" (path.components (p "//a///./../b/"))) == "a/./../b""#,
        r#"(path.name (p "assets/config.json/")) == (Just "config.json")"#,
        r#"(path.name (p "")) == (Nothing)"#,
        r#"(path.name (p "/")) == (Nothing)"#,
        r#"(path.name (p "a/.")) == (Nothing)"#,
        r#"(path.name (p "a/..")) == (Nothing)"#,
        r#"(path.text (path.normalize (p "../a/../../b/./"))) == ("../../b")"#,
        r#"(path.text (path.normalize (p "/../../a//b/../"))) == ("/a")"#,
        r#"(path.text (path.normalize (p "a/.."))) == ("")"#,
        r#"(path.text (path.normalize (p "//"))) == ("/")"#,
        r#"(path.text (path.normalize (p ""))) == ("")"#,
        r#"((path.join (p "assets") (p "config.json") |: path.text)) == (Ok "assets/config.json")"#,
        r#"((path.join (p "assets/") (p "config.json") |: path.text)) == (Ok "assets/config.json")"#,
        r#"((path.join (p "") (p "relative") |: path.text)) == (Ok "relative")"#,
        r#"((path.join (p "assets") (p "") |: path.text)) == (Ok "assets")"#,
        r#"(path.join (p "assets") (p "/etc")) == (Err path.AbsoluteRight)"#,
        r#"((path.parent (p "/a") | map path.text)) == (Just "/")"#,
        r#"((path.parent (p "a") | map path.text)) == (Just "")"#,
        r#"((path.parent (p "a/b/") | map path.text)) == (Just "a")"#,
        r#"(path.parent (p "/")) == (Nothing)"#,
        r#"(path.parent (p "")) == (Nothing)"#,
        r#"(path.stem (p "a.tar.gz")) == (Just "a.tar")"#,
        r#"(path.extension (p "a.tar.gz")) == (Just "gz")"#,
        r#"(path.stem (p ".profile")) == (Just ".profile")"#,
        r#"(path.extension (p ".profile")) == (Nothing)"#,
        r#"(path.extension (p "..profile")) == (Nothing)"#,
        r#"(path.extension (p ".config.json")) == (Just "json")"#,
        r#"(path.extension (p "a.")) == (Just "")"#,
        r#"(path.stem (p "a.")) == (Just "a")"#,
        r#"(path.extension (p "...")) == (Nothing)"#,
        r#"(path.text (path.normalize (p "δοκιμή/../é"))) == ("é")"#,
        r#"(path.parse "a\0b") == (Err path.InvalidPath)"#,
    ];
    for entry in cases {
        let entry = format!("p: String -> path.Path = s => path.parse s | {{ Ok value => value, Err _ => fault \"bad test path\" }}\n{entry}");
        assert_true(&entry);
    }
}

#[test]
fn only_the_path_facade_and_source_are_selected() {
    let modules = files();
    assert_eq!(
        modules
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["std.path", "std"]
    );
    assert_eq!(SOURCES.len(), 2);
    assert!(!SOURCES.iter().any(|source| source.text.contains("codec")));
    assert_true(
        r#"use std.path as original
use std.path.Path as Alias
p: Alias = original.Path "assets/config.json"
(path.text p) == "assets/config.json""#,
    );
}

fn input_result(
    body: &str,
    input: &str,
) -> Outcome<Result<Value, fipe::vm::Fault>> {
    let program = program(body);
    Machine::new(Some(20_000_000))
        .run_with_input(&program, Value::text(input))
        .unwrap()
}

fn assert_input_true(body: &str, input: &str) {
    let result = input_result(body, input);
    assert!(
        matches!(result, Outcome::Done(Ok(Value::Record(ref value)))
        if value.constructor == 0 && value.fields.is_empty()),
        "{body}: {result:?}"
    );
}

#[test]
fn parsing_uses_scalar_limits_and_typed_refusals() {
    for text in ["a".repeat(4096), "é".repeat(4096), "😀".repeat(4096)] {
        assert_input_true(
            r#"s => path.parse s | { Ok p => (len (path.text p)) == 4096, Err _ => False }"#,
            &text,
        );
    }
    for text in ["a".repeat(4097), "é".repeat(4097)] {
        assert_input_true(
            "s => (path.parse s) == (Err path.LimitExceeded)",
            &text,
        );
    }
    assert_input_true(
        "s => (path.parse s) == (Err path.InvalidPath)",
        "bad\0path",
    );
    let oversized_with_nul = format!("{}\0", "a".repeat(4096));
    assert_input_true(
        "s => (path.parse s) == (Err path.LimitExceeded)",
        &oversized_with_nul,
    );
}

#[test]
fn raw_literal_and_runtime_constructors_enforce_both_predicates() {
    for input in ["bad\0path".into(), "a".repeat(4097), "😀".repeat(4097)] {
        let result = input_result("s => path.Path s", &input);
        assert!(
            matches!(result, Outcome::Done(Err(ref fault)) if matches!(fault.reason, Reason::Failed { .. } | Reason::Cast)),
            "runtime constructor: {result:?}"
        );
    }
    for literal in [
        r#""bad\0path""#.to_owned(),
        format!("\"{}\"", "a".repeat(4097)),
    ] {
        let text = format!("use std.path\npath.Path {literal}");
        let module = parse(lex(&text)).unwrap();
        if let Ok(unit) = check::check(
            &module,
            &Declarations::new(),
            &files(),
            check::Options::default(),
        ) {
            let result =
                Machine::new(Some(20_000_000)).run(&compile::compile(&unit));
            assert!(
                matches!(result, Outcome::Done(Err(ref fault)) if matches!(fault.reason, Reason::Failed { .. } | Reason::Cast)),
                "literal constructor: {result:?}"
            );
        }
    }
    assert_input_true(
        r#"s => (path.text (path.Path s)) == s"#,
        &"😀".repeat(4096),
    );
}

#[test]
fn join_checks_output_size_before_concatenation() {
    assert_input_true(
        r#"s => (path.join (path.Path s) (path.Path "b")) == (Err path.LimitExceeded)"#,
        &"a".repeat(4095),
    );
    assert_input_true(
        r#"s => path.join (path.Path s) (path.Path "b") | { Ok p => (len (path.text p)) == 4096, Err _ => False }"#,
        &"é".repeat(4094),
    );
    assert_input_true(
        r#"s => path.join (path.Path s) (path.Path "b") | { Ok p => (len (path.text p)) == 4096, Err _ => False }"#,
        &format!("{}/", "a".repeat(4094)),
    );
    assert_input_true(
        r#"s => path.join (path.Path s) (path.Path "") | { Ok p => (path.text p) == s, Err _ => False }"#,
        &"a".repeat(4096),
    );
}
