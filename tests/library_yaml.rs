use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    library::yaml::SOURCES,
    session::Session,
    value::Value,
    vm::Machine,
};
use std::collections::BTreeMap;
use std::fmt::Write as _;

struct Harness {
    session: Session,
    text_programs: BTreeMap<String, fipe::mir::Program>,
}
impl Harness {
    fn new() -> Self {
        let mut session = Session::new(Declarations::new());
        session.compile_budget(0);
        let mut outcome = session.line("use std.codec.yaml");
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
        Self {
            session,
            text_programs: BTreeMap::new(),
        }
    }
    fn run(&mut self, input: &str, body: &str) -> (Value, u64) {
        self.run_input(&Value::text(input), "String", body)
    }
    fn checks(&mut self, cases: &[(&str, &str)]) {
        let mut body = String::from("inputs = input\nchecks: Vec<Bool> = [\n");
        for (index, (_, check)) in cases.iter().enumerate() {
            writeln!(body, "{{ input = nth {index} inputs | {{ Just text => text, _ => fault \"missing fixture input\" }}\n{check}\n}},").unwrap();
        }
        body.push_str("]\nchecks | fold True (passed check => if check { passed } else { False })");
        let inputs = Value::seq(
            cases.iter().map(|(input, _)| Value::text(input)).collect(),
        );
        let (value, _) = self.run_input(&inputs, "Vec<String>", &body);
        assert!(
            matches!(value, Value::Record(record) if record.constructor == 0),
            "batched codec oracle mismatch: {cases:?}"
        );
    }
    fn run_input(
        &mut self,
        input: &Value,
        input_type: &str,
        body: &str,
    ) -> (Value, u64) {
        let body = body
            .replace("type Counter: Eq { label: String, count: Integer }", "");
        let source = format!("type Counter: Eq {{ label: String, count: Integer }}\ntype OperationError: Eq {{ Decoding(error: yaml.DecodeError), Encoding(error: yaml.EncodeError) }}\ncase: {input_type} -> Bool = input => {{\nmust: Result<a, b> -> a = result => result | {{ Ok value => value, Err _ => fault \"bad YAML fixture\" }}\np = yaml.ParseLimits 65536 64 4096 65536 10000000\ne = yaml.EncodeLimits 65536 64 4096 65536 10000000\ni = yaml.IntegerLimits 512 10000000\n{body}\n}}\ncase");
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
        let result = machine.run_with_input(&program, input.clone()).unwrap();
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
                "yaml.parse p input | {{ Err error => error.reason == yaml.{reason}, _ => False }}"
            ),
        );
    }
    fn text_cases(&mut self, body: &str, cases: &[(&str, &str)]) {
        if let std::collections::btree_map::Entry::Vacant(entry) =
            self.text_programs.entry(body.into())
        {
            let source = format!("case: String -> String = input => {{\nmust: Result<a, b> -> a = result => result | {{ Ok value => value, Err _ => fault \"text fixture refused\" }}\np = yaml.ParseLimits 65536 64 4096 65536 10000000\ne = yaml.EncodeLimits 65536 64 4096 65536 10000000\n{body}\n}}\ncase");
            let Outcome::Done(report) = self.session.query(&source) else {
                panic!("query requested effects");
            };
            assert!(
                report.diagnostics.is_empty(),
                "{body}: {:?}",
                report.diagnostics
            );
            let program = check::program(&report.unit.unwrap());
            entry.insert(program);
        }
        let program = &self.text_programs[body];
        for (input, expected) in cases {
            let mut machine = Machine::new(Some(100_000_000));
            match machine.run_with_input(program, Value::text(input)).unwrap() {
                Outcome::Done(Ok(Value::Text(text))) => {
                    assert_eq!(text.as_str(), *expected, "input {input:?}");
                }
                other => panic!(
                    "input {input:?}: expected pure text result, got {other:?}"
                ),
            }
        }
    }
    fn encoded(&mut self, input: &str, expected: &str) {
        self.text_cases(
            "doc = must (yaml.parse p input)\nmust (yaml.stringify e doc)",
            &[(input, expected)],
        );
    }
}

#[test]
#[allow(
    clippy::literal_string_with_formatting_args,
    reason = "YAML flow inputs such as `{a}` are data, not format strings"
)]
fn yaml_block_flow_and_core_numbers() {
    let mut h = Harness::new();
    h.encoded("label: a,b\ncount: 2\n", "\"label\": \"a,b\"\n\"count\": 2");

    for (text, n) in [
        ("+12", 12),
        ("01", 1),
        ("0o10", 8),
        ("0x10", 16),
        ("1.", 1),
        ("100e-2", 1),
    ] {
        h.yes(
            text,
            &format!(
                "v = must (yaml.parse p input)\n(yaml.integer i v) == (Ok {n})"
            ),
        );
    }
    h.parse_reason("a: &x [*x]", "UnsupportedAnchor");
    h.parse_reason("a: 1\n---\nb: 2", "MultipleDocuments");
    h.parse_reason("{a:1}", "UnsupportedFlowEntry");

    h.checks(&[
        ("items:\n  - label: a,b\n    count: 2\n  - label: 'x'\n    count: 4\n", "(yaml.parse p input) == (Ok (yaml.Mapping [(\"items\", yaml.Sequence [yaml.Mapping [(\"label\", yaml.Text \"a,b\"), (\"count\", yaml.Number \"2\")], yaml.Mapping [(\"label\", yaml.Text \"x\"), (\"count\", yaml.Number \"4\")]])]))"),
        ("{\"a\":1}", "(yaml.parse p input) == (Ok (yaml.Mapping [(\"a\", yaml.Number \"1\")]))"),
    ]);
}

const COUNTER: &str = r#"
type Counter: Eq { label: String, count: Integer }
p = yaml.ParseLimits 4096 32 1024 4096 1000000
ie = yaml.IntegerLimits 128 1000000
e = yaml.EncodeLimits 4096 32 1024 4096 1000000
field: String -> yaml.Document -> Result<yaml.Document, yaml.ConversionError> = key doc => {
    Ok found = yaml.get key doc
    found | { Just value => Ok value, Nothing => Err (yaml.ConversionError yaml.MissingField [yaml.Field key]) }
}
convert: yaml.Document -> Result<Counter, yaml.ConversionError> = doc => {
    Ok label = field "label" doc
    Ok count = field "count" doc
    Ok label = label | { yaml.Text text => Ok text, _ => Err (yaml.ConversionError yaml.WrongType [yaml.Field "label"]) }
    Ok n = yaml.integer ie count | { Ok n => Ok n, Err error => Err (yaml.ConversionError error.reason (([yaml.Field "count"] | to<Vec<yaml.Step>>) ++ error.path)) }
    doc | {
        yaml.Mapping entries => {
            unknown = entries | fold Nothing (found (key, _) => if key == "label" { found } else if key == "count" { found } else { Just key })
            unknown | { Just key => Err (yaml.ConversionError yaml.UnknownField [yaml.Field key]), Nothing => Ok (Counter label n) }
        },
        _ => Err (yaml.ConversionError yaml.WrongType []),
    }
}
emit: Counter -> Result<yaml.Document, yaml.ConversionError> = c => Ok (yaml.Mapping [("label", yaml.Text c.label), ("count", yaml.Number (show c.count))])
"#;

#[test]
fn typed_counter_uses_real_callbacks_and_error_paths() {
    let mut h = Harness::new();
    h.yes("label: a,b\ncount: 2\n", &[COUNTER, "result = {\n    Ok c = yaml.decode convert p input | { Ok value => Ok value, Err error => Err (Decoding error) }\n    yaml.encode emit e (Counter c.label (c.count + 1)) | { Ok value => Ok value, Err error => Err (Encoding error) }\n}\n\nresult == (Ok \"\\\"label\\\": \\\"a,b\\\"\\n\\\"count\\\": 3\")"].join("\n"));
    h.yes("label: a\ncount: \"two\"", &[COUNTER, "yaml.decode convert p input | { Err (yaml.DecodeFailed error) => error == (yaml.ConversionError yaml.WrongType [yaml.Field \"count\"]), _ => False }"].join("\n"));
    h.yes("label: a\ncount: null", &[COUNTER, "yaml.decode convert p input | { Err (yaml.DecodeFailed error) => error == (yaml.ConversionError yaml.WrongType [yaml.Field \"count\"]), _ => False }"].join("\n"));
    h.yes("label: a", &[COUNTER, "yaml.decode convert p input | { Err (yaml.DecodeFailed error) => error == (yaml.ConversionError yaml.MissingField [yaml.Field \"count\"]), _ => False }"].join("\n"));
    h.yes("label: a\ncount: 2\nextra: 3", &[COUNTER, "yaml.decode convert p input | { Err (yaml.DecodeFailed error) => error == (yaml.ConversionError yaml.UnknownField [yaml.Field \"extra\"]), _ => False }"].join("\n"));
}

#[test]
fn exact_block_chomping_at_eof_and_folding() {
    let mut h = Harness::new();
    h.text_cases(
        "yaml.parse p input | { Ok (yaml.Text text) => text, _ => fault \"expected block text\" }",
        &[
            ("|", ""),
            ("|\n", ""),
            ("|\n\n", ""),
            ("|\n  a", "a"),
            ("|\n  a\n", "a\n"),
            ("|\n  a\n\n", "a\n"),
            ("|-", ""),
            ("|-\n", ""),
            ("|-\n\n", ""),
            ("|-\n  a", "a"),
            ("|-\n  a\n", "a"),
            ("|-\n  a\n\n", "a"),
            ("|+", ""),
            ("|+\n", ""),
            ("|+\n\n", "\n"),
            ("|+\n  a", "a"),
            ("|+\n  a\n", "a\n"),
            ("|+\n  a\n\n", "a\n\n"),
            (">", ""),
            (">\n", ""),
            (">\n\n", ""),
            (">\n  a", "a"),
            (">\n  a\n", "a\n"),
            (">\n  a\n\n", "a\n"),
            (">-", ""),
            (">-\n", ""),
            (">-\n\n", ""),
            (">-\n  a", "a"),
            (">-\n  a\n", "a"),
            (">-\n  a\n\n", "a"),
            (">+", ""),
            (">+\n", ""),
            (">+\n\n", "\n"),
            (">+\n  a", "a"),
            (">+\n  a\n", "a\n"),
            (">+\n  a\n\n", "a\n\n"),
            ("|\n  a\n  b", "a\nb"),
            (">\n  a\n  b", "a b"),
            (">\n  a\n\n  b", "a\nb"),
            (">-\n  a\n    b\n  c\n", "a\n  b\nc"),
            ("|+\r\n  a\r\n\r\n", "a\n\n"),
            ("|\n  a\n  b\n", "a\nb\n"),
            ("|\n  a\n\n  b", "a\n\nb"),
            ("|\n  a\n    \n  b", "a\n\nb"),
            ("|-\n  a\n  b", "a\nb"),
            ("|-\n  a\n  b\n", "a\nb"),
            ("|-\n  a\n\n  b", "a\n\nb"),
            ("|-\n  a\n    \n  b", "a\n\nb"),
            ("|+\n  a\n  b", "a\nb"),
            ("|+\n  a\n  b\n", "a\nb\n"),
            ("|+\n  a\n\n  b", "a\n\nb"),
            ("|+\n  a\n    \n  b", "a\n\nb"),
            (">\n  a\n  b\n", "a b\n"),
            (">\n  a\n    \n  b", "a\nb"),
            (">-\n  a\n  b", "a b"),
            (">-\n  a\n  b\n", "a b"),
            (">-\n  a\n\n  b", "a\nb"),
            (">-\n  a\n    \n  b", "a\nb"),
            (">+\n  a\n  b", "a b"),
            (">+\n  a\n  b\n", "a b\n"),
            (">+\n  a\n\n  b", "a\nb"),
            (">+\n  a\n    \n  b", "a\nb"),
            (">\n  a\n    b\n  c", "a\n  b\nc"),
            (">\n  a\n    b\n  c\n", "a\n  b\nc\n"),
            (">-\n  a\n    b\n  c", "a\n  b\nc"),
            (">+\n  a\n    b\n  c", "a\n  b\nc"),
            (">+\n  a\n    b\n  c\n", "a\n  b\nc\n"),
        ],
    );
    h.text_cases(
        "yaml.parse p input | { Ok (yaml.Text text) => text, _ => fault \"expected block text\" }",
        &[("|\n  \tx", "\tx"), (">-\n  a\n  \tb\n  c", "a\n\tb\nc")],
    );
    h.text_cases("yaml.parse p input | { Ok (yaml.Text text) => text, _ => fault \"expected block text\" }", &[(">-\n\n\n  a", "\n\na"), (">+\n\n\n  a\n", "\n\na\n")]);
}

#[test]
fn plain_block_keys_keep_embedded_punctuation_as_text() {
    let mut h = Harness::new();
    h.text_cases(
        "doc = must (yaml.parse p input)\nmust (yaml.stringify e doc)",
        &[
            ("[a]", "- \"a\""),
            ("key: [a]", "\"key\":\n  - \"a\""),
            ("{key: [a]}", "\"key\":\n  - \"a\""),
            ("it's: ok", "\"it's\": \"ok\""),
            ("a\"b: ok", "\"a\\\"b\": \"ok\""),
            ("- it's: ok", "-\n  \"it's\": \"ok\""),
            ("- a\"b: ok", "-\n  \"a\\\"b\": \"ok\""),
            ("a[b: ok", "\"a[b\": \"ok\""),
            ("a{b: ok", "\"a{b\": \"ok\""),
            ("a]b: ok", "\"a]b\": \"ok\""),
            ("a}b: ok", "\"a}b\": \"ok\""),
            ("{it's: ok}", "\"it's\": \"ok\""),
            ("'it''s': ok", "\"it's\": \"ok\""),
            ("\"a\\\"b\": ok", "\"a\\\"b\": \"ok\""),
            ("\"a: [#]\": ok # tail", "\"a: [#]\": \"ok\""),
            ("- 'a: [#]': ok # tail", "-\n  \"a: [#]\": \"ok\""),
            ("a#b: ok # tail", "\"a#b\": \"ok\""),
            (
                "[\"a: [#]\", {k: \"v: # []\"}]",
                "- \"a: [#]\"\n-\n  \"k\": \"v: # []\"",
            ),
        ],
    );
    h.checks(&[
        ("[a]: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 0 1 1))"),
        ("{a: b}: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 0 1 1))"),
        ("- [a]: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 2 1 3))"),
        ("{[a]: value}", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 1 1 2))"),
        ("x: ok\n[a]: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 6 2 1))"),
        ("x:\n  [a]: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 5 2 3))"),
        ("it's: ok", "(yaml.parse p input) == (Ok (yaml.Mapping [(\"it's\", yaml.Text \"ok\")]))"),
        ("- a\"b: ok", "(yaml.parse p input) == (Ok (yaml.Sequence [yaml.Mapping [(\"a\\\"b\", yaml.Text \"ok\")]]))"),
    ]);
}

#[test]
fn collection_keys_use_parsed_flow_boundaries() {
    let mut h = Harness::new();
    h.checks(&[
        ("[it's]: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 0 1 1))"),
        ("[a\"b]: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 0 1 1))"),
        ("- [it's]: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 2 1 3))"),
        ("{it's: x}: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 0 1 1))"),
        ("[it's] : value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 0 1 1))"),
        ("x:\n  [it's]: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 5 2 3))"),
        ("[it's,\n x]: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 0 1 1))"),
        ("[it's, # comment\n x]: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 0 1 1))"),
        ("[]:value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 0 1 1))"),
        ("{}: value", "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonStringKey 0 1 1))"),
        ("[]", "(yaml.parse (yaml.ParseLimits 2 1 1 0 10000) input) == (Ok (yaml.Sequence []))"),
        ("[x]", "(yaml.parse (yaml.ParseLimits 3 2 2 1 10000) input) == (Ok (yaml.Sequence [yaml.Text \"x\"])) && (yaml.parse (yaml.ParseLimits 3 2 1 1 10000) input | { Err error => error.reason == yaml.NodeLimit, _ => False })"),
    ]);
    h.text_cases(
        "doc = must (yaml.parse p input)\nmust (yaml.stringify e doc)",
        &[
            ("[it's]", "- \"it's\""),
            ("[a\"b]", "- \"a\\\"b\""),
            ("[it's, \"don't ]: x\"]", "- \"it's\"\n- \"don't ]: x\""),
            ("{it's: x}", "\"it's\": \"x\""),
            ("key: [it's]", "\"key\":\n  - \"it's\""),
            ("- [it's]", "-\n  - \"it's\""),
            ("\"[it's]\": value", "\"[it's]\": \"value\""),
            ("[it's,\n x]", "- \"it's\"\n- \"x\""),
            ("[] # value", "[]"),
            ("{} # value", "{}"),
        ],
    );
}

#[test]
fn nonfinite_resolution_matches_only_selected_core_spellings() {
    let mut h = Harness::new();
    let refusal =
        "(yaml.parse p input) == (Err (yaml.ParseError yaml.NonFinite 0 1 1))";
    let text = "(yaml.parse p input) == (Ok (yaml.Text input))";
    let mut cases = Vec::new();
    for input in [
        ".inf", ".Inf", ".INF", "+.inf", "+.Inf", "+.INF", "-.inf", "-.Inf",
        "-.INF", ".nan", ".NaN", ".NAN",
    ] {
        cases.push((input, refusal));
    }
    for input in [
        ".nAn", ".iNf", "+.iNf", "-.iNf", "+.nan", "-.nan", "+.NaN", "-.NAN",
        ".naN", ".inF", ".NAn", ".Nan", "tRuE", "nUlL",
    ] {
        cases.push((input, text));
    }
    h.checks(&cases);
    h.checks(&[
        ("[.nAn, -.NaN]", "(yaml.parse p input) == (Ok (yaml.Sequence [yaml.Text \".nAn\", yaml.Text \"-.NaN\"]))"),
        (".nAn: value", "(yaml.parse p input) == (Ok (yaml.Mapping [(\".nAn\", yaml.Text \"value\")]))"),
        ("x: .iNf", "(yaml.parse p input) == (Ok (yaml.Mapping [(\"x\", yaml.Text \".iNf\")]))"),
        (".nAn", "(yaml.stringify e (yaml.Number input)) == (Err (yaml.EncodeError yaml.InvalidNumber [] Nothing)) && (yaml.integer i (yaml.Number input)) == (Err (yaml.ConversionError yaml.InvalidNumber []))"),
    ]);
    h.text_cases(
        "doc = must (yaml.parse p input)\nmust (yaml.stringify e doc)",
        &[
            (".nAn", "\".nAn\""),
            (".iNf", "\".iNf\""),
            ("\".NaN\"", "\".NaN\""),
        ],
    );
}

#[test]
#[allow(
    clippy::literal_string_with_formatting_args,
    reason = "YAML flow inputs such as `{a}` are data, not format strings"
)]
fn yaml_flow_keys_scalars_and_located_unsupported_features() {
    let mut h = Harness::new();
    h.encoded("\"<<\": 2", "\"<<\": 2");
    h.encoded("'<<': 2", "\"<<\": 2");
    h.encoded("{a: [1,2]}", "\"a\":\n  - 1\n  - 2");
    h.encoded("{'a':1}", "\"a\": 1");
    h.encoded("[http://x]", "- \"http://x\"");
    h.encoded("a#b", "\"a#b\"");
    h.encoded("yes", "\"yes\"");
    h.encoded("on", "\"on\"");
    h.encoded("\"null\"", "\"null\"");
    h.encoded("null", "null");
    h.encoded("TRUE", "true");
    h.encoded("---\na: 1\n...\n", "\"a\": 1");
    h.encoded("\"\\r\"", "\"\\u000d\"");

    h.parse_reason(".nan", "NonFinite");
    h.parse_reason("a:\n- x", "UnsupportedIndentlessSequence");
    h.parse_reason("|\n    \n  a", "Indentation");
    h.parse_reason("a: \"x\ny\"", "UnsupportedMultilineScalar");

    h.checks(&[
        ("<<: {a: 1}", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedMerge 0 1 1), _ => False }"),
        ("{<<: {a: 1}}", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedMerge 1 1 2), _ => False }"),
        ("\"<<\": 1\n'<<': 2", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.DuplicateKey 8 2 1), _ => False }"),
        ("{a:[1,2]}", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.Syntax 3 1 4), _ => False }"),
        ("{a:1}", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedFlowEntry 1 1 2), _ => False }"),
        ("{a}", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedFlowEntry 1 1 2), _ => False }"),
        ("[a: 1]", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedFlowEntry 1 1 2), _ => False }"),
        ("true: value", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.NonStringKey 0 1 1), _ => False }"),
        ("a: 1\na: 2", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.DuplicateKey 5 2 1), _ => False }"),
        ("a: *x", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedAlias 3 1 4), _ => False }"),
        ("a: !x v", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedTag 3 1 4), _ => False }"),
        ("%YAML 1.2\na: 1", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedDirective 0 1 1), _ => False }"),
        ("a: [2", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.Syntax 5 1 6), _ => False }"),
        ("a\rb", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.Syntax 1 1 2), _ => False }"),
        ("a:\n\tbad", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.Indentation 3 2 1), _ => False }"),
        ("|2\n  a", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedBlockIndent 1 1 2), _ => False }"),
        ("", "doc = yaml.Mapping [(\"<<\", yaml.Number \"2\")]\n(yaml.stringify e doc) == (Ok \"\\\"<<\\\": 2\")"),
    ]);
}

#[test]
fn input_limit_precedes_work_limit() {
    Harness::new().yes(
        "x",
        "(yaml.parse (yaml.ParseLimits 0 1 1 1 0) input) == (Err (yaml.ParseError yaml.InputLimit 0 1 1))",
    );
}

#[test]
fn independent_inclusive_limits_and_callback_envelopes() {
    let mut h = Harness::new();

    h.checks(&[
        ("2", "good = yaml.ParseLimits 1 1 1 1 27\nbad = yaml.ParseLimits 0 100 100 100 10000\n(yaml.parse good input | { Ok _ => True, _ => False }) && (yaml.parse bad input | { Err e => e.reason == yaml.InputLimit, _ => False })"),
        ("2", "good = yaml.ParseLimits 1 1 1 1 27\nbad = yaml.ParseLimits 100 0 100 100 10000\n(yaml.parse good input | { Ok _ => True, _ => False }) && (yaml.parse bad input | { Err e => e.reason == yaml.DepthLimit, _ => False })"),
        ("2", "good = yaml.ParseLimits 1 1 1 1 27\nbad = yaml.ParseLimits 100 100 0 100 10000\n(yaml.parse good input | { Ok _ => True, _ => False }) && (yaml.parse bad input | { Err e => e.reason == yaml.NodeLimit, _ => False })"),
        ("é", "good = yaml.ParseLimits 2 1 1 2 10000\nbad = yaml.ParseLimits 100 100 100 1 10000\n(yaml.parse good input | { Ok _ => True, _ => False }) && (yaml.parse bad input | { Err e => e.reason == yaml.ScalarLimit, _ => False })"),
        ("2", "good = yaml.ParseLimits 1 1 1 1 27\nbad = yaml.ParseLimits 100 100 100 100 26\n(yaml.parse good input | { Ok _ => True, _ => False }) && (yaml.parse bad input | { Err e => e.reason == yaml.WorkLimit, _ => False })"),
        ("2", "doc = yaml.Number input\ngood = yaml.EncodeLimits 1 1 1 1 100000\nbad = yaml.EncodeLimits 0 100 100 100 100000\n(yaml.stringify good doc) == (Ok input) && (yaml.stringify bad doc | { Err e => e.reason == yaml.OutputLimit, _ => False })"),
        ("2", "doc = yaml.Number input\ngood = yaml.EncodeLimits 1 1 1 1 100000\nbad = yaml.EncodeLimits 100 0 100 100 100000\n(yaml.stringify good doc) == (Ok input) && (yaml.stringify bad doc | { Err e => e.reason == yaml.DepthLimit, _ => False })"),
        ("2", "doc = yaml.Number input\ngood = yaml.EncodeLimits 1 1 1 1 100000\nbad = yaml.EncodeLimits 100 100 0 100 100000\n(yaml.stringify good doc) == (Ok input) && (yaml.stringify bad doc | { Err e => e.reason == yaml.NodeLimit, _ => False })"),
        ("2", "doc = yaml.Number input\ngood = yaml.EncodeLimits 1 1 1 1 100000\nbad = yaml.EncodeLimits 100 100 100 0 100000\n(yaml.stringify good doc) == (Ok input) && (yaml.stringify bad doc | { Err e => e.reason == yaml.ScalarLimit, _ => False })"),
        ("x", "original = yaml.ConversionError yaml.UnknownField [yaml.Field \"x\"]\nconvert: String -> Result<yaml.Document, yaml.ConversionError> = _ => Err original\n(yaml.encode convert e input) == (Err (yaml.EncodeError yaml.UnknownField original.path (Just original)))"),
        ("", "(yaml.stringify e (yaml.Mapping [(\"x\", yaml.Number \"bad\")])) == (Err (yaml.EncodeError yaml.InvalidNumber [yaml.Field \"x\"] Nothing))"),
    ]);
}

#[test]
fn nested_typed_records_transform_and_prefix_conversion_paths() {
    let mut h = Harness::new();
    h.yes("items:\n  - label: a,b\n    count: 2\n  - label: 'x'\n    count: 4\n", &[COUNTER, "convert_items: yaml.Document -> Result<Vec<Counter>, yaml.ConversionError> = doc => {\n Ok found = yaml.get \"items\" doc\n Ok items = found | { Just (yaml.Sequence items) => Ok items, Nothing => Err (yaml.ConversionError yaml.MissingField [yaml.Field \"items\"]), _ => Err (yaml.ConversionError yaml.WrongType [yaml.Field \"items\"]) }\n items | enumerate | map ((index, item) => convert item | {\n  Ok counter => Ok (Counter counter.label (counter.count + 1)),\n  Err error => Err (yaml.ConversionError error.reason (([yaml.Field \"items\", yaml.Index index] | to<Vec<yaml.Step>>) ++ error.path)),\n }) | collect\n}\nemit_items: Vec<Counter> -> Result<yaml.Document, yaml.ConversionError> = counters => {\n Ok items = counters | map emit | collect\n Ok (yaml.Mapping [(\"items\", yaml.Sequence items)])\n}\nresult = { Ok counters = yaml.decode convert_items p input | { Ok value => Ok value, Err error => Err (Decoding error) }\n yaml.encode emit_items e counters | { Ok value => Ok value, Err error => Err (Encoding error) } }\nresult == (Ok \"\\\"items\\\":\\n  -\\n    \\\"label\\\": \\\"a,b\\\"\\n    \\\"count\\\": 3\\n  -\\n    \\\"label\\\": \\\"x\\\"\\n    \\\"count\\\": 5\")"].join("\n"));
    h.yes("items:\n  - label: x\n    count: \"two\"", &[COUNTER, "convert_items: yaml.Document -> Result<Vec<Counter>, yaml.ConversionError> = doc => {\n Ok found = yaml.get \"items\" doc\n Ok items = found | { Just (yaml.Sequence items) => Ok items, Nothing => Err (yaml.ConversionError yaml.MissingField [yaml.Field \"items\"]), _ => Err (yaml.ConversionError yaml.WrongType [yaml.Field \"items\"]) }\n items | enumerate | map ((index, item) => convert item | {\n  Ok counter => Ok (Counter counter.label (counter.count + 1)),\n  Err error => Err (yaml.ConversionError error.reason (([yaml.Field \"items\", yaml.Index index] | to<Vec<yaml.Step>>) ++ error.path)),\n }) | collect\n}\nemit_items: Vec<Counter> -> Result<yaml.Document, yaml.ConversionError> = counters => {\n Ok items = counters | map emit | collect\n Ok (yaml.Mapping [(\"items\", yaml.Sequence items)])\n}\nresult = { Ok counters = yaml.decode convert_items p input | { Ok value => Ok value, Err error => Err (Decoding error) }\n yaml.encode emit_items e counters | { Ok value => Ok value, Err error => Err (Encoding error) } }\nresult == (Err (Decoding (yaml.DecodeFailed (yaml.ConversionError yaml.WrongType [yaml.Field \"items\", yaml.Index 0, yaml.Field \"count\"]))))"].join("\n"));
}

#[test]
fn manual_control_text_roundtrips_through_quoted_escapes() {
    let mut h = Harness::new();
    h.yes(
        "\u{7f}\u{80}\u{85}\u{9f}\r\0",
        "doc = yaml.Text input\nout = must (yaml.stringify e doc)\n(yaml.parse p out) == (Ok doc)",
    );
    h.parse_reason("\u{80}", "Syntax");
}

#[test]
fn exact_integer_growth_and_work_guards() {
    let mut h = Harness::new();

    h.checks(&[
        ("2", "value = yaml.Number input\n(yaml.integer (yaml.IntegerLimits 1 70) value) == (Ok 2) &&\n(yaml.integer (yaml.IntegerLimits 100 69) value) == (Err (yaml.ConversionError yaml.WorkLimit [])) &&\n(yaml.integer (yaml.IntegerLimits 0 1000000) value) == (Err (yaml.ConversionError yaml.DigitLimit []))"),
        ("1e999999999999999999999999999", "(yaml.integer i (yaml.Number input)) == (Err (yaml.ConversionError yaml.DigitLimit []))"),
        ("1e-999999999999999999999999999", "(yaml.integer i (yaml.Number input)) == (Err (yaml.ConversionError yaml.NonIntegral []))"),
        ("0e-999999999999999999999999999", "(yaml.integer i (yaml.Number input)) == (Ok 0)"),
        ("0e999999999999999999999999999", "(yaml.integer i (yaml.Number input)) == (Ok 0)"),
        ("900719925474099312345678901234567890", "(yaml.integer i (yaml.Number input)) == (Ok 900719925474099312345678901234567890)"),
        ("2", "doc = yaml.Number input\n(yaml.stringify (yaml.EncodeLimits 1 1 1 1 29) doc) == (Ok input) && (yaml.stringify (yaml.EncodeLimits 100 100 100 100 28) doc) == (Err (yaml.EncodeError yaml.WorkLimit [] Nothing))"),
    ]);
}

#[test]
fn scalar_resolution_manual_validation_and_unicode_coordinates() {
    let mut h = Harness::new();

    h.checks(&[
        ("[9007199254740993, +12, 01, 0o10, 0x10, .5, 1., 100e-2]", "(yaml.parse p input) == (Ok (yaml.Sequence [yaml.Number \"9007199254740993\", yaml.Number \"+12\", yaml.Number \"01\", yaml.Number \"0o10\", yaml.Number \"0x10\", yaml.Number \".5\", yaml.Number \"1.\", yaml.Number \"100e-2\"]))"),
        (".5", "doc = must (yaml.parse p input)\n(yaml.integer i doc) == (Err (yaml.ConversionError yaml.NonIntegral []))"),
        ("é: 1\r\nx: *a", "(yaml.parse p input) == (Err (yaml.ParseError yaml.UnsupportedAlias 10 2 4))"),
        ("a: 1\n\"\\u0061\": 2", "(yaml.parse p input) == (Err (yaml.ParseError yaml.DuplicateKey 5 2 1))"),
        ("", "doc = yaml.Mapping [(\"x\", yaml.Null), (\"x\", yaml.Number \"2\")]\n(yaml.get \"x\" doc) == (Err (yaml.ConversionError yaml.DuplicateKey [yaml.Field \"x\"])) && (yaml.stringify e doc) == (Err (yaml.EncodeError yaml.DuplicateKey [yaml.Field \"x\"] Nothing))"),
        ("é", "doc = yaml.Text input\n(yaml.stringify (yaml.EncodeLimits 4 1 1 2 1000000) doc) == (Ok \"\\\"é\\\"\") && (yaml.stringify (yaml.EncodeLimits 100 100 100 1 1000000) doc) == (Err (yaml.EncodeError yaml.ScalarLimit [] Nothing))"),
        ("", "(yaml.parse (yaml.ParseLimits 0 1 1 0 100000) input) == (Ok yaml.Null)"),
    ]);
}

#[test]
fn mapping_keys_count_as_nodes_and_child_depth() {
    let mut h = Harness::new();
    h.yes("a: 1", "(yaml.parse (yaml.ParseLimits 4 2 3 1 1000000) input) == (Ok (yaml.Mapping [(\"a\", yaml.Number \"1\")])) &&\n(yaml.parse (yaml.ParseLimits 100 2 2 100 1000000) input | { Err e => e.reason == yaml.NodeLimit, _ => False }) &&\n(yaml.parse (yaml.ParseLimits 100 1 100 100 1000000) input | { Err e => e.reason == yaml.DepthLimit, _ => False }) &&\n(yaml.stringify (yaml.EncodeLimits 6 2 3 1 1000000) (yaml.Mapping [(\"a\", yaml.Number \"1\")])) == (Ok \"\\\"a\\\": 1\") &&\n(yaml.stringify (yaml.EncodeLimits 100 100 2 100 1000000) (yaml.Mapping [(\"a\", yaml.Number \"1\")]) | { Err e => e.reason == yaml.NodeLimit, _ => False })");
}

#[test]
fn empty_explicit_document_and_plain_continuation_policies() {
    let mut h = Harness::new();

    h.parse_reason("a: one\n  continued", "UnsupportedMultilineScalar");

    h.checks(&[
        ("---\n...\n", "(yaml.parse p input) == (Ok yaml.Null)"),
        ("...\n", "(yaml.parse p input) == (Ok yaml.Null)"),
    ]);
}

#[test]
fn block_scalar_caps_apply_after_chomping_without_raw_output_growth() {
    let mut h = Harness::new();
    h.checks(&[
  ("|-\n  a\n\n", "(yaml.parse (yaml.ParseLimits 100 10 10 1 1000000) input) == (Ok (yaml.Text \"a\")) && (yaml.parse (yaml.ParseLimits 100 10 10 0 1000000) input | { Err e => e.reason == yaml.ScalarLimit, _ => False })"),
  ("|\n  a\n\n", "(yaml.parse (yaml.ParseLimits 100 10 10 2 1000000) input) == (Ok (yaml.Text \"a\\n\")) && (yaml.parse (yaml.ParseLimits 100 10 10 1 1000000) input | { Err e => e.reason == yaml.ScalarLimit, _ => False })"),
  ("|+\n  a\n\n", "(yaml.parse (yaml.ParseLimits 100 10 10 3 1000000) input) == (Ok (yaml.Text \"a\\n\\n\")) && (yaml.parse (yaml.ParseLimits 100 10 10 2 1000000) input | { Err e => e.reason == yaml.ScalarLimit, _ => False })"),
  ("|\n\n", "(yaml.parse (yaml.ParseLimits 100 10 10 0 1000000) input) == (Ok (yaml.Text \"\"))"),
  ("|+\n\n", "(yaml.parse (yaml.ParseLimits 100 10 10 1 1000000) input) == (Ok (yaml.Text \"\\n\")) && (yaml.parse (yaml.ParseLimits 100 10 10 0 1000000) input | { Err e => e.reason == yaml.ScalarLimit, _ => False })"),
 ]);
}

#[test]
fn based_integers_refuse_before_crossing_the_decimal_digit_cap() {
    let mut h = Harness::new();
    h.checks(&[
  ("0xF", "(yaml.integer (yaml.IntegerLimits 2 1000000) (yaml.Number input)) == (Ok 15) && (yaml.integer (yaml.IntegerLimits 1 1000000) (yaml.Number input)) == (Err (yaml.ConversionError yaml.DigitLimit []))"),
  ("0xFF", "(yaml.integer (yaml.IntegerLimits 3 1000000) (yaml.Number input)) == (Ok 255) && (yaml.integer (yaml.IntegerLimits 2 1000000) (yaml.Number input)) == (Err (yaml.ConversionError yaml.DigitLimit []))"),
  ("0o10", "(yaml.integer (yaml.IntegerLimits 1 1000000) (yaml.Number input)) == (Ok 8) && (yaml.integer (yaml.IntegerLimits 0 1000000) (yaml.Number input)) == (Err (yaml.ConversionError yaml.DigitLimit []))"),
  ("0x0000", "(yaml.integer (yaml.IntegerLimits 1 1000000) (yaml.Number input)) == (Ok 0)"),
 ]);
}

#[test]
fn quote_escapes_comments_and_unsupported_indicators_are_contextual() {
    let mut h = Harness::new();
    h.encoded("'a''b'", "\"a'b\"");
    h.encoded("\"\\x41\\u00e9\\U0001f600\"", "\"Aé😀\"");
    h.encoded("yes # comment", "\"yes\"");
    h.encoded("1_0", "\"1_0\"");
    h.encoded("2026-11-02", "\"2026-11-02\"");
    h.encoded("1:20", "\"1:20\"");
    h.encoded("text: \"<<\"", "\"text\": \"<<\"");
    h.encoded("{a: [1,2,],}", "\"a\":\n  - 1\n  - 2");
    h.encoded(
        "items:\n  - [a, {b: true}]",
        "\"items\":\n  -\n    - \"a\"\n    -\n      \"b\": true",
    );
    h.text_cases("yaml.parse p input | { Ok (yaml.Text text) => text, _ => fault \"expected quoted indicator data\" }", &[("|-\n  &x *x !tag %YAML <<", "&x *x !tag %YAML <<")]);
    h.text_cases("yaml.parse p input | { Ok (yaml.Text text) => text, _ => fault \"expected escaped scalar\" }", &[(r#""\0\a\b\t\n\v\f\r\e\ \"\/\\\N\_\L\P""#, "\0\x07\x08\t\n\x0b\x0c\r\x1b \"/\\\u{85}\u{a0}\u{2028}\u{2029}")]);
    h.checks(&[
  ("? [a]\n: b", "(yaml.parse p input) == (Err (yaml.ParseError yaml.UnsupportedKey 0 1 1))"),
  (".Inf", "yaml.parse p input | { Err e => e.reason == yaml.NonFinite, _ => False }"),
  ("-.INF", "yaml.parse p input | { Err e => e.reason == yaml.NonFinite, _ => False }"),
  ("+.inf", "yaml.parse p input | { Err e => e.reason == yaml.NonFinite, _ => False }"),
  ("\"\\q\"", "yaml.parse p input | { Err e => e.reason == yaml.InvalidEscape, _ => False }"),
  ("\"\\uD800\"", "yaml.parse p input | { Err e => e.reason == yaml.InvalidSurrogate, _ => False }"),
  ("\"\\U00110000\"", "yaml.parse p input | { Err e => e.reason == yaml.InvalidSurrogate, _ => False }"),
  ("\0", "(yaml.parse p input) == (Err (yaml.ParseError yaml.Syntax 0 1 1))"),
  ("\u{feff}a: 1", "(yaml.parse p input) == (Err (yaml.ParseError yaml.Syntax 0 1 1))"),
  ("[]", "(yaml.parse (yaml.ParseLimits 2 1 1 0 1000000) input) == (Ok (yaml.Sequence []))"),
 ]);
}
