use fipe::{
    check, compile,
    decl::Declarations,
    embed::Outcome,
    lex::lex,
    library::{self, text::SOURCES, Limits},
    parse::parse,
    value::Value,
    vm::Machine,
};

fn files() -> Vec<(String, fipe::ast::Module)> {
    library::prepare(
        SOURCES,
        &["std"],
        &Declarations::new(),
        Limits {
            modules: 2,
            source_bytes: SOURCES.iter().map(|s| s.text.len()).sum(),
        },
    )
    .unwrap()
}

fn program(entry: &str) -> fipe::mir::Program {
    let source = format!("use std.text\n{entry}");
    let module =
        parse(lex(&source)).unwrap_or_else(|e| panic!("{entry}: {e:?}"));
    let unit = check::check(
        &module,
        &Declarations::new(),
        &files(),
        check::Options::default(),
    )
    .unwrap_or_else(|e| panic!("{entry}: {e:?}"));
    compile::compile(&unit)
}

fn assert_true(entry: &str) {
    let result = Machine::new(Some(10_000_000)).run(&program(entry));
    assert!(
        matches!(result, Outcome::Done(Ok(Value::Record(ref v)))
        if v.constructor == 0 && v.fields.is_empty()),
        "{entry}: {result:?}"
    );
}

#[test]
fn facade_and_pure_trim_smoke() {
    assert_true(r#"(text.split "," "a,b,") == ["a", "b", ""]"#);
    assert_true(r#"(text.join "," ["a", "b"]) == "a,b""#);
    assert_true(r#"(text.trim "  hello  ") == "hello""#);
    assert_true(
        r#"canonical: Vec<String> -> String = parts => text.join --sep "|" parts
parts: Vec<String> = text.lines (text.trim " é\r\nλ\n ")
(canonical (map (text.replace --from "é" --to "E") parts)) == "E|λ""#,
    );
}

#[test]
fn established_boundaries_and_generic_facade() {
    for entry in [
        r#"(text.split "," "") == [""]"#,
        r#"empty: Vec<String> = []
(text.join --sep "," empty) == """#,
        r#"(text.split "éλ" "éλaéλéλ") == ["", "a", "", ""]"#,
        r#"(text.split "aa" "aaaaa") == ["", "", "a"]"#,
        r#"(text.split "" "é😀") == ["", "é", "😀", ""]"#,
        r#"(text.split "" "") == ["", ""]"#,
        r#"(len (text.lines "")) == 0"#,
        r#"(text.lines "a\r\nb\nc\rd\n") == ["a", "b", "c\rd"]"#,
        r#"(text.lines "a\n") == ["a"]"#,
        r#"(text.lines "a") == ["a"]"#,
        r#"(text.lines "\n\n") == ["", ""]"#,
        r#"(text.replace "aa" "x" "aaaaa") == "xxa""#,
        r#"(text.replace "" "-" "é😀") == "-é-😀-""#,
        r#"(text.replace "" "-" "") == "-""#,
        r#"text.starts_with "" "é""#,
        r#"text.ends_with "" "é""#,
        r#"(text.starts_with "λ" "é") == False"#,
        r#"(text.ends_with "λ" "é") == False"#,
        r#"xs: Deque<String> = ["é", "λ"]
(text.join ":" xs) == "é:λ""#,
        r#"xs: [String; 2] = ["é", "λ"]
(text.join ":" xs) == "é:λ""#,
        r#"(text.split --at "," "a,b") == ["a", "b"]"#,
        r#"(text.join --sep "," ["a", "b"]) == "a,b""#,
        r#"(text.replace --to "x" --from "a" "aa") == "xx""#,
        r#"text.starts_with --prefix "é" "éλ""#,
        r#"text.ends_with --suffix "λ" "éλ""#,
        r#"use std.text.split as partition
use std.text.join as glue
(glue --sep ":" (partition --at "," "a,b")) == "a:b""#,
        r"(utf8 [255]) | { Err _ => True, _ => False }",
    ] {
        assert_true(entry);
    }
}

#[test]
fn trim_unicode_policy_and_runtime_input() {
    let p = program("s => text.trim s");
    let whitespace: Vec<char> = [
        0x9..=0xd,
        0x20..=0x20,
        0x85..=0x85,
        0xa0..=0xa0,
        0x1680..=0x1680,
        0x2000..=0x200a,
        0x2028..=0x2029,
        0x202f..=0x202f,
        0x205f..=0x205f,
        0x3000..=0x3000,
    ]
    .into_iter()
    .flatten()
    .map(|n| char::from_u32(n).unwrap())
    .collect();
    assert_eq!(whitespace.len(), 25);
    let expected: Vec<char> = (0..=0x0010_ffff)
        .filter_map(char::from_u32)
        .filter(|c| c.is_whitespace())
        .collect();
    assert_eq!(whitespace, expected);
    let ws: String = whitespace.iter().collect();
    let mut inputs = vec![
        String::new(),
        ws.clone(),
        format!("{ws}é e\u{301}😀\u{a0}x{ws}"),
    ];
    inputs.extend(whitespace.iter().map(|c| format!("{c}é😀{c}")));
    inputs.extend(
        ['\u{180e}', '\u{200b}', '\u{feff}']
            .into_iter()
            .map(|c| format!(" {c}é{c} ")),
    );
    for input in inputs {
        let result = Machine::new(Some(10_000_000))
            .run_with_input(&p, Value::text(&input))
            .unwrap();
        assert!(
            matches!(result, Outcome::Done(Ok(Value::Text(ref s)))
            if s.as_str() == input.trim()),
            "{input:?}: {result:?}"
        );
    }
}

#[test]
fn exact_closure_and_prepare_refusals() {
    let modules = files();
    assert_eq!(
        modules.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        ["std.text", "std"]
    );
    assert_eq!(SOURCES.len(), 2);
    let bytes = SOURCES.iter().map(|s| s.text.len()).sum();
    for (limits, error) in [
        (
            Limits {
                modules: 1,
                source_bytes: bytes,
            },
            library::Error::ModuleLimit,
        ),
        (
            Limits {
                modules: 2,
                source_bytes: bytes - 1,
            },
            library::Error::SourceByteLimit,
        ),
    ] {
        assert_eq!(
            library::prepare(SOURCES, &["std"], &Declarations::new(), limits)
                .unwrap_err(),
            error
        );
    }
    let mut declarations = Declarations::new();
    declarations
        .module("std.text", "pub f: String -> String")
        .unwrap();
    assert_eq!(
        library::prepare(
            SOURCES,
            &["std"],
            &declarations,
            Limits {
                modules: 2,
                source_bytes: bytes
            }
        )
        .unwrap_err(),
        library::Error::Collision("std".into())
    );
    assert_eq!(
        library::prepare(
            &SOURCES[..1],
            &["std"],
            &Declarations::new(),
            Limits {
                modules: 2,
                source_bytes: bytes
            }
        )
        .unwrap_err(),
        library::Error::Missing("std.text".into())
    );
    for import in ["use std.path", "use codec.json"] {
        let module = parse(lex(import)).unwrap();
        assert!(check::check(
            &module,
            &Declarations::new(),
            &modules,
            check::Options::default()
        )
        .is_err());
    }
}
