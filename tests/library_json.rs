use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    library::{self, json::SOURCES, Limits},
    session::Session,
    value::Value,
    vm::Machine,
};

struct Harness {
    session: Session,
}
impl Harness {
    fn new() -> Self {
        let mut session = Session::new(Declarations::new());
        session.compile_budget(0);
        let mut outcome = session.line("use std.codec.json");
        loop {
            match outcome {
                Outcome::Request(Request::File { stem }) => {
                    let source = SOURCES
                        .iter()
                        .find(|source| source.name == stem)
                        .unwrap_or_else(|| panic!("unbundled source {stem}"));
                    outcome =
                        session.reply(Reply::File(Some(source.text.into())));
                }
                Outcome::Done(report) => {
                    assert!(
                        report.diagnostics.is_empty(),
                        "{:?}",
                        report.diagnostics
                    );
                    break;
                }
                other @ Outcome::Request(_) => {
                    panic!("checking must not call a Host: {other:?}")
                }
            }
        }
        Self { session }
    }
    fn run(&mut self, input: &str, body: &str) -> (Value, u64) {
        let source = format!("case: String -> Bool = input => {{\nmust: Result<a, b> -> a = result => result | {{ Ok value => value, Err _ => fault \"bad JSON fixture\" }}\np = json.ParseLimits 65536 64 4096 10000000\ne = json.EncodeLimits 65536 64 4096 10000000\ni = json.IntegerLimits 512 10000000\n{body}\n}}\ncase");
        let Outcome::Done(report) = self.session.query(&source) else {
            panic!("query requested effects");
        };
        assert!(
            report.diagnostics.is_empty(),
            "{body}: {:?}",
            report.diagnostics
        );
        let program = check::program(&report.unit.unwrap());
        let mut machine = Machine::new(Some(100_000_000));
        let result = machine
            .run_with_input(&program, Value::text(input))
            .unwrap();
        let Outcome::Done(Ok(value)) = result else {
            panic!("{body}, input {input:?}: no Host request/Fault expected: {result:?}");
        };
        let bool_meaning = {
            let tables = program.tables.borrow();
            tables
                .meanings
                .iter()
                .position(|meaning| {
                    meaning.label == "Bool"
                        && Some(meaning.namespace) == tables.prelude_namespace
                })
                .unwrap()
        };
        assert!(
            matches!(&value, Value::Record(record) if record.meaning == bool_meaning
            && record.fields.is_empty()),
            "not Bool: {value:?}"
        );
        (value, machine.charged())
    }
    fn passes(&mut self, input: &str, body: &str) -> bool {
        let (value, _) = self.run(input, body);
        matches!(value, Value::Record(record) if record.constructor == 0)
    }
    fn yes(&mut self, input: &str, body: &str) {
        assert!(self.passes(input, body), "{body}, input {input:?}");
    }
    fn parse_reason(&mut self, input: &str, reason: &str) {
        self.yes(
            input,
            &format!(
                "json.parse p input | {{ Err error => error.reason == json.{reason}, _ => False }}"
            ),
        );
    }
    fn encoded(&mut self, input: &str, expected: &str) {
        self.yes(
            input,
            &format!(
                "doc = must (json.parse p input)\n(json.stringify e doc) == (Ok {})",
                fipe::value::text::quoted(expected)
            ),
        );
    }
}

#[test]
fn bundled_sources_are_json_only_and_keep_public_identity() {
    let files = library::prepare(
        SOURCES,
        &["std"],
        &Declarations::new(),
        Limits {
            modules: 8,
            source_bytes: 131_072,
        },
    )
    .unwrap();
    assert_eq!(
        files
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        [
            "std_codec_json_types",
            "std_codec_json_scan",
            "std.codec.json.parser",
            "std.codec.json.encoder",
            "std.codec.json.numbers",
            "std.codec.json",
            "std.codec",
            "std"
        ]
    );
    assert_eq!(SOURCES.len(), 8);
    assert!(!SOURCES.iter().any(|source| source.name == "std.path"));
    assert!(!SOURCES[0].text.contains("self.path"));
    let mut h = Harness::new();
    let Outcome::Done(alias) =
        h.session.line("use std.codec.json.Value as Alias")
    else {
        panic!("unexpected source request");
    };
    assert!(alias.diagnostics.is_empty(), "{:?}", alias.diagnostics);
    h.yes(
        "7",
        "doc: Alias = json.Number input\n(json.stringify e doc) == (Ok input)",
    );
}

#[test]
fn scalar_values_and_json_escapes_roundtrip_without_effects() {
    let mut h = Harness::new();
    for input in [
        "null",
        "true",
        "false",
        "0",
        "-0",
        "9007199254740993",
        "-1.25e+002",
        "\"é😀\"",
    ] {
        h.encoded(input, input);
    }
    h.encoded(" \t\r\nnull\n", "null");
    h.encoded(
        "\"\\\"\\\\\\/\\b\\f\\n\\r\\t\\u0000\"",
        "\"\\\"\\\\/\\u0008\\u000c\\u000a\\u000d\\u0009\\u0000\"",
    );
    for code in 0..32 {
        let input = format!("\"\\u{code:04x}\"");
        h.encoded(&input, &input);
        h.parse_reason(
            &format!("\"{}\"", char::from_u32(code).unwrap()),
            "Syntax",
        );
    }
    h.encoded("\"\\uD800\\uDC00\"", "\"𐀀\"");
    h.encoded("\"\\ud83d\\ude00\"", "\"😀\"");
    h.encoded("\"\\uDBFF\\uDFFF\"", "\"\u{10ffff}\"");
}

#[test]
fn syntax_failures_are_located_and_own_limits_refuse() {
    let mut h = Harness::new();
    for input in [
        "",
        " ",
        "nul",
        "TRUE",
        "+1",
        "01",
        "-01",
        "NaN",
        "Infinity",
        "null null",
        "/*x*/null",
        "\u{feff}null",
        "\"unterminated",
        "[",
        "{",
        "[1,]",
        "{\"a\":1,}",
    ] {
        h.parse_reason(input, "Syntax");
    }
    for input in ["-", "1.", "1e", "1e+", "-.1"] {
        h.parse_reason(input, "InvalidNumber");
    }
    for input in ["\"\\q\"", "\"\\u12xx\"", "\"\\u123\""] {
        h.parse_reason(input, "InvalidEscape");
    }
    for input in [
        "\"\\uD800\"",
        "\"\\uDC00\"",
        "\"\\uD800x\"",
        "\"\\uD800\\u0041\"",
        "\"\\uDBFF\\uE000\"",
    ] {
        h.parse_reason(input, "InvalidSurrogate");
    }
    h.yes("\n  ?", "json.parse p input | { Err error => (error.offset, error.line, error.column) == (3, 2, 3), _ => False }");
    h.yes("\"é\\q\"", "json.parse p input | { Err error => (error.offset, error.line, error.column) == (4, 1, 4), _ => False }");
    for (text, cap) in [("\"é\"", 4), ("\"😀\"", 6)] {
        h.yes(text, &format!("json.parse (json.ParseLimits {cap} 1 1 1000) input | {{ Ok _ => True, _ => False }}"));
        h.yes(text, &format!("json.parse (json.ParseLimits {} 1 1 1000) input | {{ Err error => error.reason == json.InputLimit, _ => False }}",cap-1));
    }
    h.yes(
        "null",
        "(json.parse (json.ParseLimits 4 1 1 23) input) == (Ok json.Null)",
    );
    h.yes("null", "json.parse (json.ParseLimits 4 1 1 22) input | { Err error => error.reason == json.WorkLimit, _ => False }");
    h.yes("null", "json.parse (json.ParseLimits 4 1 1 0) input | { Err error => error.reason == json.WorkLimit, _ => False }");
    h.yes("null", "json.parse (json.ParseLimits 4 0 1 1000) input | { Err error => error.reason == json.DepthLimit, _ => False }");
    h.yes("null", "json.parse (json.ParseLimits 4 1 0 1000) input | { Err error => error.reason == json.NodeLimit, _ => False }");
    h.yes(
        "[[]]",
        "json.parse (json.ParseLimits 4 2 2 1000) input | { Ok _ => True, _ => False }",
    );
    h.yes("[[]]", "json.parse (json.ParseLimits 4 1 2 1000) input | { Err error => error.reason == json.DepthLimit, _ => False }");
    h.yes(
        "{\"a\":null}",
        "json.parse (json.ParseLimits 10 2 3 1000) input | { Ok _ => True, _ => False }",
    );
    h.yes("{\"a\":null}", "json.parse (json.ParseLimits 10 2 2 1000) input | { Err error => error.reason == json.NodeLimit, _ => False }");
}

#[test]
fn arrays_objects_access_and_explicit_converters_are_real() {
    let mut h = Harness::new();
    for (input, expected) in [
        ("[]", "[]"),
        ("{}", "{}"),
        (
            "[null,true,false,1,\"a\",[],{}]",
            "[null,true,false,1,\"a\",[],{}]",
        ),
        (
            "{ \"b\":2, \"a\":[null, {\"é\":\"x\"}] }",
            "{\"b\":2,\"a\":[null,{\"é\":\"x\"}]}",
        ),
    ] {
        h.encoded(input, expected);
    }
    h.parse_reason("{\"a\":1,\"a\":2}", "DuplicateKey");
    h.parse_reason("{\"a\":1,\"\\u0061\":2}", "DuplicateKey");
    h.yes(
        "{\"count\":2,\"empty\":null}",
        "doc = must (json.parse p input)\n(json.get \"missing\" doc) == (Ok Nothing)",
    );
    h.yes(
        "{\"count\":2,\"empty\":null}",
        "doc = must (json.parse p input)\n(json.get \"empty\" doc) == (Ok (Just json.Null))",
    );
    h.yes("[]", "doc = must (json.parse p input)\njson.get \"x\" doc | { Err error => error.reason == json.WrongType, _ => False }");
    h.yes("x", "doc = json.Object [(input, json.Null), (input, json.Number \"2\")]\njson.get \"other\" doc | { Err error => error.reason == json.DuplicateKey, _ => False }");
    h.yes("x", "doc = json.Object [(input, json.Null), (input, json.Number \"2\")]\njson.stringify e doc | { Err error => error.reason == json.DuplicateKey, _ => False }");
    h.yes("3", "(json.decode (json.integer i) p input) == (Ok 3)");
    h.yes("\"bad\"", "json.decode (json.integer i) p input | { Err (json.DecodeFailed error) => error.reason == json.WrongType, _ => False }");
    h.yes("!", "convert: json.Value -> Result<Integer, json.ConversionError> = _ => fault \"must not convert malformed JSON\"\njson.decode convert p input | { Err (json.ParseFailed error) => error.reason == json.Syntax, _ => False }");
    let count_decoder = "convert: json.Value -> Result<Integer, json.ConversionError> = doc => {\n field: Vec<json.Step> = [json.Field \"count\"]\n Ok found = json.get \"count\" doc\n found | { Just value => json.integer i value | { Ok n => Ok n, Err error => Err (json.ConversionError error.reason (field ++ error.path)) }, Nothing => Err (json.ConversionError json.MissingField field) }\n}\n";
    h.yes("{}", &format!("{count_decoder}expected: Vec<json.Step> = [json.Field \"count\"]\njson.decode convert p input | {{ Err (json.DecodeFailed error) => (error.reason, error.path) == (json.MissingField, expected), _ => False }}"));
    h.yes("{\"count\":\"two\"}", &format!("{count_decoder}expected: Vec<json.Step> = [json.Field \"count\"]\njson.decode convert p input | {{ Err (json.DecodeFailed error) => (error.reason, error.path) == (json.WrongType, expected), _ => False }}"));
    h.yes("{\"extra\":0}", "convert: json.Value -> Result<Integer, json.ConversionError> = _ => Err (json.ConversionError json.UnknownField [json.Field \"extra\"])\njson.decode convert p input | { Err (json.DecodeFailed error) => error.reason == json.UnknownField, _ => False }");
    h.yes("-1", "convert: json.Value -> Result<Integer, json.ConversionError> = doc => { Ok n = json.integer i doc\n if n < 0 { Err (json.ConversionError json.InvalidValue []) } else { Ok n } }\njson.decode convert p input | { Err (json.DecodeFailed error) => error.reason == json.InvalidValue, _ => False }");
    h.yes("3", "n = must (read<Integer> input)\n(json.encode (n => Ok (json.Number (show n))) e n) == (Ok \"3\")");
    h.yes("-3", "n = must (read<Integer> input)\nconvert: Integer -> Result<json.Value, json.ConversionError> = _ => Err (json.ConversionError json.WrongType [])\njson.encode convert e n | { Err error => error.conversion == (Just (json.ConversionError json.WrongType [])), _ => False }");
    h.yes("{\"count\":2}", "doc = must (json.parse p input)\nvalue = json.get \"count\" doc | { Ok (Just value) => value, _ => fault \"missing count\" }\nn = must (json.integer i value)\n(json.stringify e (json.Object [(\"count\", json.Number (show (n + 1)))])) == (Ok \"{\\\"count\\\":3}\")");
}

#[test]
fn integer_conversion_is_exact_and_expansion_is_bounded() {
    let mut h = Harness::new();
    for (input, expected) in [
        ("9007199254740993", "9007199254740993"),
        ("-9007199254740993", "-9007199254740993"),
        ("1.50e1", "15"),
        ("10e-1", "1"),
        ("120.00e-1", "12"),
        ("0.001e3", "1"),
        ("-0.00e99999999999999999999999", "0"),
    ] {
        h.yes(
            input,
            &format!("(json.integer i (json.Number input)) == (Ok {expected})"),
        );
    }
    let huge = "9".repeat(80);
    h.yes(
        &huge,
        &format!("(json.integer i (json.Number input)) == (Ok {huge})"),
    );
    for input in ["1.5", "1e-2", "1e-99999999999999999999"] {
        h.yes(input, "json.integer i (json.Number input) | { Err error => error.reason == json.NonIntegral, _ => False }");
    }
    for input in ["", "+1", "01", "1.", "1e", "NaN", "∞"] {
        h.yes(input, "json.integer i (json.Number input) | { Err error => error.reason == json.InvalidNumber, _ => False }");
        h.yes(input, "json.stringify e (json.Number input) | { Err error => error.reason == json.InvalidNumber, _ => False }");
    }
    h.yes("1e1000000000", "json.integer i (json.Number input) | { Err error => error.reason == json.DigitLimit, _ => False }");
    h.yes("1e1000000000", "json.integer (json.IntegerLimits 2000000000 1000) (json.Number input) | { Err error => error.reason == json.WorkLimit, _ => False }");
    h.yes(
        "999",
        "(json.integer (json.IntegerLimits 3 10000) (json.Number input)) == (Ok 999)",
    );
    h.yes("1000", "json.integer (json.IntegerLimits 3 10000) (json.Number input) | { Err error => error.reason == json.DigitLimit, _ => False }");
    h.yes("0", "json.integer (json.IntegerLimits 0 10000) (json.Number input) | { Err error => error.reason == json.DigitLimit, _ => False }");
    h.yes("1", "json.integer (json.IntegerLimits 3 0) (json.Number input) | { Err error => error.reason == json.WorkLimit, _ => False }");
}

#[test]
fn encoding_measures_bytes_depth_nodes_and_work_before_rendering() {
    let mut h = Harness::new();
    for (input, expected, cap) in [
        ("é", "\"é\"", 4),
        ("😀", "\"😀\"", 6),
        ("\n", "\"\\u000a\"", 8),
    ] {
        h.yes(
            input,
            &format!(
                "(json.stringify (json.EncodeLimits {cap} 1 1 10000) (json.Text input)) == (Ok {})",
                fipe::value::text::quoted(expected)
            ),
        );
        h.yes(input, &format!("json.stringify (json.EncodeLimits {} 1 1 10000) (json.Text input) | {{ Err error => error.reason == json.OutputLimit, _ => False }}", cap-1));
    }
    h.yes(
        "null",
        "(json.stringify (json.EncodeLimits 4 1 1 65) json.Null) == (Ok input)",
    );
    h.yes("null", "json.stringify (json.EncodeLimits 4 1 1 64) json.Null | { Err error => error.reason == json.WorkLimit, _ => False }");
    h.yes("null", "json.stringify (json.EncodeLimits 4 1 1 0) json.Null | { Err error => error.reason == json.WorkLimit, _ => False }");
    h.yes("null", "json.stringify (json.EncodeLimits 4 0 1 1000) json.Null | { Err error => error.reason == json.DepthLimit, _ => False }");
    h.yes("null", "json.stringify (json.EncodeLimits 4 1 0 1000) json.Null | { Err error => error.reason == json.NodeLimit, _ => False }");
    h.yes("[]", "doc = json.Array [json.Array []]\njson.stringify (json.EncodeLimits 4 2 2 1000) doc | { Ok _ => True, _ => False }");
    h.yes("[]", "doc = json.Array [json.Array []]\njson.stringify (json.EncodeLimits 4 1 2 1000) doc | { Err error => error.reason == json.DepthLimit, _ => False }");
    h.yes("x", "doc = json.Object [(input, json.Null)]\njson.stringify (json.EncodeLimits 10 2 3 1000) doc | { Ok _ => True, _ => False }");
    h.yes("x", "doc = json.Object [(input, json.Null)]\njson.stringify (json.EncodeLimits 10 2 2 1000) doc | { Err error => error.reason == json.NodeLimit, _ => False }");
}
