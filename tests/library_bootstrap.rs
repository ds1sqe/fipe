use fipe::{
    check,
    decl::Declarations,
    embed::Outcome,
    lex::lex,
    library::{self, Limits, Source, SOURCES},
    parse::parse,
    value::Value,
    vm::Machine,
};

const CONVERTER: &str = r#"

use std.path
use std.codec.json
p = json.ParseLimits 4096 32 1024 1000000
e = json.EncodeLimits 4096 32 1024 1000000
i = json.IntegerLimits 128 1000000
required:
    String ->                json.Value ->                Result<json.Value, json.ConversionError> =
    key                      doc => {
    Ok found = json.get key doc
    found
        | {
        Just value =>
            Ok value,
        Nothing =>
            Err (json.ConversionError json.MissingField [json.Field key]),
    }
}
count:
    json.Value ->                                            Result<Integer, json.ConversionError> =
    doc => {
    Ok entry = required "entry" doc
    result: Result<Integer, json.ConversionError> = {
        Ok value = required "count" entry
        field: Vec<json.Step> = [json.Field "count"]
        json.integer i value
            | {
            Ok n =>
                Ok n,
            Err error =>
                Err (json.ConversionError error.reason (field ++ error.path)),
        }
    }
    field: Vec<json.Step> = [json.Field "entry"]
    result
        | {
        Ok n =>
            Ok n,
        Err error =>
            Err (json.ConversionError error.reason (field ++ error.path)),
    }
}
"#;

const TRANSFORM: &str = r#"

input => {
    must:
        Result<a, b> ->                                                                          a =
        result =>
        result
            | { Ok value =>
                value, Err _ =>
                fault "bad fixture" }
    text:
        json.Value ->                                                                       String =
        value =>
        value
            | { json.Text s =>
                s, _ =>
                fault "expected text" }
    doc = must (json.parse p input)
    base = must (path.parse (text (must (required "base" doc))))
    entry = must (required "entry" doc)
    name = must (path.parse (text (must (required "name" entry))))
    target = must (path.join (path.normalize base) name)
    n = must (count doc)
    must (json.stringify e (json.Object [("path", json.Text (path.text target)), ("count", json.Number (show (n + 1)))]))
}
"#;

fn limits(sources: &[Source<'_>]) -> Limits {
    Limits {
        modules: sources.len(),
        source_bytes: sources.iter().map(|source| source.text.len()).sum(),
    }
}

fn files(sources: &[Source<'_>]) -> Vec<(String, fipe::ast::Module)> {
    library::prepare(sources, &["std"], &Declarations::new(), limits(sources))
        .unwrap()
}

fn run(
    source: &str,
    input: &str,
    modules: &[(String, fipe::ast::Module)],
) -> Value {
    let module = parse(lex(source)).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        modules,
        check::Options::default(),
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    let result = Machine::new(Some(100_000_000))
        .run_with_input(&check::program(&unit), Value::text(input))
        .unwrap();
    let Outcome::Done(Ok(value)) = result else {
        panic!("expected a value without Request or Fault: {result:?}");
    };
    value
}

fn yes(body: &str, input: &str) {
    let value = run(
        &format!("{CONVERTER}\ninput => {{\n{body}\n}}"),
        input,
        &files(SOURCES),
    );
    assert!(
        matches!(value, Value::Record(ref record) if record.constructor == 0 && record.fields.is_empty()),
        "{value:?}"
    );
}

#[test]
fn nested_unicode_and_exact_integer_transform_without_host() {
    let input = r#"{"base":"logs/../reports","entry":{"name":"r\u00e9sum\u00e9.json","count":9007199254740993}}"#;
    let value =
        run(&format!("{CONVERTER}\n{TRANSFORM}"), input, &files(SOURCES));
    assert_eq!(
        value,
        Value::text(
            r#"{"path":"reports/résumé.json","count":9007199254740994}"#
        )
    );
}

#[test]
fn explicit_nested_conversion_policy_and_absolute_join_refuse() {
    for (input, reason) in [
        (r#"{"entry":{}}"#, "MissingField"),
        (r#"{"entry":{"count":"two"}}"#, "WrongType"),
    ] {
        yes(
            &format!(
                r#"expected: Vec<json.Step> = [json.Field "entry", json.Field "count"]
json.decode count p input | {{ Err (json.DecodeFailed error) => (error.reason, error.path) == (json.{reason}, expected), _ => False }}"#
            ),
            input,
        );
    }
    yes(
        r#"expected: Vec<json.Step> = [json.Field "entry"]
json.decode count p input | { Err (json.DecodeFailed error) => (error.reason, error.path) == (json.MissingField, expected), _ => False }"#,
        "{}",
    );
    yes(
        r#"(path.join (path.Path "reports") (path.Path "/private")) == (Err path.AbsoluteRight)"#,
        "",
    );
}

#[test]
fn canonical_closures_and_independent_profiles() {
    assert_eq!(
        SOURCES
            .iter()
            .map(|source| (source.name, source.dependencies))
            .collect::<Vec<_>>(),
        [
            ("std", &["std.path", "std.codec"][..]),
            ("std.path", &[][..]),
            ("std.codec", &["std.codec.json"][..]),
            (
                "std.codec.json",
                &[
                    "std_codec_json_types",
                    "std.codec.json.parser",
                    "std.codec.json.encoder",
                    "std.codec.json.numbers"
                ][..]
            ),
            ("std_codec_json_types", &[][..]),
            ("std_codec_json_scan", &["std_codec_json_types"][..]),
            (
                "std.codec.json.parser",
                &["std_codec_json_types", "std_codec_json_scan"][..]
            ),
            (
                "std.codec.json.encoder",
                &["std_codec_json_types", "std_codec_json_scan"][..]
            ),
            (
                "std.codec.json.numbers",
                &["std_codec_json_types", "std_codec_json_scan"][..]
            ),
        ]
    );
    for (sources, expected, absent) in [
        (
            SOURCES,
            vec![
                "std.path",
                "std_codec_json_types",
                "std_codec_json_scan",
                "std.codec.json.parser",
                "std.codec.json.encoder",
                "std.codec.json.numbers",
                "std.codec.json",
                "std.codec",
                "std",
            ],
            None,
        ),
        (
            library::path::SOURCES,
            vec!["std.path", "std"],
            Some("use std.codec"),
        ),
        (
            library::json::SOURCES,
            vec![
                "std_codec_json_types",
                "std_codec_json_scan",
                "std.codec.json.parser",
                "std.codec.json.encoder",
                "std.codec.json.numbers",
                "std.codec.json",
                "std.codec",
                "std",
            ],
            Some("use std.path"),
        ),
    ] {
        let modules = files(sources);
        assert_eq!(
            modules
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        if let Some(source) = absent {
            assert!(check::check(
                &parse(lex(source)).unwrap(),
                &Declarations::new(),
                &modules,
                check::Options::default()
            )
            .is_err());
        }
    }
}

#[test]
fn reexports_retain_original_nominal_and_callable_identity() {
    let mut sources = SOURCES.to_vec();
    sources.push(Source {
        name: "bridge",
        text: "pub use std.path.Path\npub use std.path.text\npub use std.codec.json.Value\npub use std.codec.json.integer",
        dependencies: &["std"],
    });
    let modules = library::prepare(
        &sources,
        &["std", "bridge"],
        &Declarations::new(),
        limits(&sources),
    )
    .unwrap();
    let source = r#"
use std.path
use std.codec.json
use bridge
input => {
    p: bridge.Path = path.Path input
    q: path.Path = p
    v: bridge.Value = json.Number "9007199254740993"
    w: json.Value = v
    read: json.IntegerLimits -> json.Value -> Result<Integer, json.ConversionError> = bridge.integer
    (bridge.text q, read (json.IntegerLimits 128 1000000) w) == (path.text p, Ok 9007199254740993)
}
"#;
    let value = run(source, "reports/résumé.json", &modules);
    assert!(
        matches!(value, Value::Record(ref record) if record.constructor == 0 && record.fields.is_empty()),
        "{value:?}"
    );
}

#[test]
fn registration_refusals_happen_before_initialization() {
    let prepare = |sources: &[Source<'_>], limits| {
        library::prepare(sources, &["std"], &Declarations::new(), limits)
            .unwrap_err()
    };
    assert_eq!(
        prepare(&SOURCES[..3], limits(SOURCES)),
        library::Error::Missing("std.codec.json".into())
    );
    let naive = [library::path::SOURCES, library::json::SOURCES].concat();
    assert_eq!(
        prepare(&naive, limits(&naive)),
        library::Error::Duplicate("std".into())
    );
    let exact = limits(SOURCES);
    assert_eq!(
        prepare(
            SOURCES,
            Limits {
                modules: exact.modules - 1,
                ..exact
            }
        ),
        library::Error::ModuleLimit
    );
    assert_eq!(
        prepare(
            SOURCES,
            Limits {
                source_bytes: exact.source_bytes - 1,
                ..exact
            }
        ),
        library::Error::SourceByteLimit
    );
    assert_eq!(files(SOURCES).len(), 9);
}
