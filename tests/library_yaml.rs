use fipe::{
    compile,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    library::yaml::SOURCES,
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
        let mut outcome = session.line("use std.codec.yaml");
        loop {
            match outcome {
                Outcome::Request(Request::File { stem }) => {
                    let source = SOURCES
                        .iter()
                        .find(|source| source.name == stem)
                        .unwrap_or_else(|| panic!("unbundled source {stem}"));
                    outcome = session.reply(Reply::File(Some(source.text.into())));
                }
                Outcome::Done(report) => {
                    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
                    break;
                }
                other => panic!("checking must not call a Host: {other:?}"),
            }
        }
        Self { session }
    }
    fn run(&mut self, input: &str, body: &str) -> (Value, u64) {
        let body = body.replace("type Counter: Eq { label: String, count: Integer }", "");
        let source = format!("type Counter: Eq {{ label: String, count: Integer }}\ntype OperationError: Eq {{ Decoding(error: yaml.DecodeError), Encoding(error: yaml.EncodeError) }}\ncase: String -> Bool = input => {{\nmust: Result<a, b> -> a = result => result | {{ Ok value => value, Err _ => fault \"bad YAML fixture\" }}\np = yaml.ParseLimits 65536 64 4096 65536 10000000\ne = yaml.EncodeLimits 65536 64 4096 65536 10000000\ni = yaml.IntegerLimits 512 10000000\n{body}\n}}\ncase");
        let Outcome::Done(report) = self.session.query(&source) else {
            panic!("query requested effects");
        };
        assert!(
            report.diagnostics.is_empty(),
            "{body}: {:?}",
            report.diagnostics
        );
        let program = compile::compile(&report.unit.unwrap());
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
                    meaning.label == "Bool" && Some(meaning.namespace) == tables.prelude_namespace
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
    fn encoded(&mut self, input: &str, expected: &str) {
        self.yes(
            input,
            &format!(
                "doc = must (yaml.parse p input)\n(yaml.stringify e doc) == (Ok {})",
                fipe::value::text::quoted(expected)
            ),
        );
    }
}

#[test]
fn yaml_block_flow_and_core_numbers() {
    let mut h = Harness::new();
    h.encoded("label: a,b\ncount: 2\n", "\"label\": \"a,b\"\n\"count\": 2");
    h.yes("items:\n  - label: a,b\n    count: 2\n  - label: 'x'\n    count: 4\n", "(yaml.parse p input) == (Ok (yaml.Mapping [(\"items\", yaml.Sequence [yaml.Mapping [(\"label\", yaml.Text \"a,b\"), (\"count\", yaml.Number \"2\")], yaml.Mapping [(\"label\", yaml.Text \"x\"), (\"count\", yaml.Number \"4\")]])]))");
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
            &format!("v = must (yaml.parse p input)\n(yaml.integer i v) == (Ok {n})"),
        );
    }
    h.parse_reason("a: &x [*x]", "UnsupportedAnchor");
    h.parse_reason("a: 1\n---\nb: 2", "MultipleDocuments");
    h.parse_reason("{a:1}", "UnsupportedFlowEntry");
    h.yes(
        "{\"a\":1}",
        "(yaml.parse p input) == (Ok (yaml.Mapping [(\"a\", yaml.Number \"1\")]))",
    );
}

const COUNTER: &str = r##"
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
"##;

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
    h.yes("|", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes("|\n", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes("|\n\n", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes("|\n  a", "(yaml.parse p input) == (Ok (yaml.Text \"a\"))");
    h.yes(
        "|\n  a\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\n\"))",
    );
    h.yes(
        "|\n  a\n\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\n\"))",
    );
    h.yes("|-", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes("|-\n", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes("|-\n\n", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes("|-\n  a", "(yaml.parse p input) == (Ok (yaml.Text \"a\"))");
    h.yes(
        "|-\n  a\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\"))",
    );
    h.yes(
        "|-\n  a\n\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\"))",
    );
    h.yes("|+", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes("|+\n", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes("|+\n\n", "(yaml.parse p input) == (Ok (yaml.Text \"\\n\"))");
    h.yes("|+\n  a", "(yaml.parse p input) == (Ok (yaml.Text \"a\"))");
    h.yes(
        "|+\n  a\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\n\"))",
    );
    h.yes(
        "|+\n  a\n\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\n\\n\"))",
    );
    h.yes(">", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes(">\n", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes(">\n\n", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes(">\n  a", "(yaml.parse p input) == (Ok (yaml.Text \"a\"))");
    h.yes(
        ">\n  a\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\n\"))",
    );
    h.yes(
        ">\n  a\n\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\n\"))",
    );
    h.yes(">-", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes(">-\n", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes(">-\n\n", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes(">-\n  a", "(yaml.parse p input) == (Ok (yaml.Text \"a\"))");
    h.yes(
        ">-\n  a\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\"))",
    );
    h.yes(
        ">-\n  a\n\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\"))",
    );
    h.yes(">+", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes(">+\n", "(yaml.parse p input) == (Ok (yaml.Text \"\"))");
    h.yes(">+\n\n", "(yaml.parse p input) == (Ok (yaml.Text \"\\n\"))");
    h.yes(">+\n  a", "(yaml.parse p input) == (Ok (yaml.Text \"a\"))");
    h.yes(
        ">+\n  a\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\n\"))",
    );
    h.yes(
        ">+\n  a\n\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\n\\n\"))",
    );
    h.yes(
        "|\n  a\n  b",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\nb\"))",
    );
    h.yes(
        ">\n  a\n  b",
        "(yaml.parse p input) == (Ok (yaml.Text \"a b\"))",
    );
    h.yes(
        ">\n  a\n\n  b",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\nb\"))",
    );
    h.yes(
        ">-\n  a\n    b\n  c\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\n  b\\nc\"))",
    );
    h.yes(
        "|+\r\n  a\r\n\r\n",
        "(yaml.parse p input) == (Ok (yaml.Text \"a\\n\\n\"))",
    );
}

#[test]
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
    h.yes("<<: {a: 1}", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedMerge 0 1 1), _ => False }");
    h.yes("{<<: {a: 1}}", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedMerge 1 1 2), _ => False }");
    h.yes("\"<<\": 1\n'<<': 2", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.DuplicateKey 8 2 1), _ => False }");
    h.yes("{a:[1,2]}", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.Syntax 3 1 4), _ => False }");
    h.yes("{a:1}", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedFlowEntry 1 1 2), _ => False }");
    h.yes("{a}", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedFlowEntry 1 1 2), _ => False }");
    h.yes("[a: 1]", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedFlowEntry 1 1 2), _ => False }");
    h.yes("true: value", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.NonStringKey 0 1 1), _ => False }");
    h.yes("a: 1\na: 2", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.DuplicateKey 5 2 1), _ => False }");
    h.yes("a: *x", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedAlias 3 1 4), _ => False }");
    h.yes("a: !x v", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedTag 3 1 4), _ => False }");
    h.yes("%YAML 1.2\na: 1", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedDirective 0 1 1), _ => False }");
    h.yes("a: [2", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.Syntax 5 1 6), _ => False }");
    h.yes("a\rb", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.Syntax 1 1 2), _ => False }");
    h.yes("a:\n\tbad", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.Indentation 3 2 1), _ => False }");
    h.yes("|2\n  a", "yaml.parse p input | { Err error => error == (yaml.ParseError yaml.UnsupportedBlockIndent 1 1 2), _ => False }");
    h.yes("", "doc = yaml.Mapping [(\"<<\", yaml.Number \"2\")]\n(yaml.stringify e doc) == (Ok \"\\\"<<\\\": 2\")");
    h.parse_reason(".nan", "NonFinite");
    h.parse_reason("a:\n- x", "UnsupportedIndentlessSequence");
    h.parse_reason("|\n    \n  a", "Indentation");
    h.parse_reason("a: \"x\ny\"", "UnsupportedMultilineScalar");
}

#[test]
fn independent_inclusive_limits_and_callback_envelopes() {
    let mut h = Harness::new();
    h.yes("2", "good = yaml.ParseLimits 1 1 1 1 27\nbad = yaml.ParseLimits 0 100 100 100 10000\n(yaml.parse good input | { Ok _ => True, _ => False }) && (yaml.parse bad input | { Err e => e.reason == yaml.InputLimit, _ => False })");
    h.yes("2", "good = yaml.ParseLimits 1 1 1 1 27\nbad = yaml.ParseLimits 100 0 100 100 10000\n(yaml.parse good input | { Ok _ => True, _ => False }) && (yaml.parse bad input | { Err e => e.reason == yaml.DepthLimit, _ => False })");
    h.yes("2", "good = yaml.ParseLimits 1 1 1 1 27\nbad = yaml.ParseLimits 100 100 0 100 10000\n(yaml.parse good input | { Ok _ => True, _ => False }) && (yaml.parse bad input | { Err e => e.reason == yaml.NodeLimit, _ => False })");
    h.yes("é", "good = yaml.ParseLimits 2 1 1 2 10000\nbad = yaml.ParseLimits 100 100 100 1 10000\n(yaml.parse good input | { Ok _ => True, _ => False }) && (yaml.parse bad input | { Err e => e.reason == yaml.ScalarLimit, _ => False })");
    h.yes("2", "good = yaml.ParseLimits 1 1 1 1 27\nbad = yaml.ParseLimits 100 100 100 100 26\n(yaml.parse good input | { Ok _ => True, _ => False }) && (yaml.parse bad input | { Err e => e.reason == yaml.WorkLimit, _ => False })");
    h.yes("2", "doc = yaml.Number input\ngood = yaml.EncodeLimits 1 1 1 1 100000\nbad = yaml.EncodeLimits 0 100 100 100 100000\n(yaml.stringify good doc) == (Ok input) && (yaml.stringify bad doc | { Err e => e.reason == yaml.OutputLimit, _ => False })");
    h.yes("2", "doc = yaml.Number input\ngood = yaml.EncodeLimits 1 1 1 1 100000\nbad = yaml.EncodeLimits 100 0 100 100 100000\n(yaml.stringify good doc) == (Ok input) && (yaml.stringify bad doc | { Err e => e.reason == yaml.DepthLimit, _ => False })");
    h.yes("2", "doc = yaml.Number input\ngood = yaml.EncodeLimits 1 1 1 1 100000\nbad = yaml.EncodeLimits 100 100 0 100 100000\n(yaml.stringify good doc) == (Ok input) && (yaml.stringify bad doc | { Err e => e.reason == yaml.NodeLimit, _ => False })");
    h.yes("2", "doc = yaml.Number input\ngood = yaml.EncodeLimits 1 1 1 1 100000\nbad = yaml.EncodeLimits 100 100 100 0 100000\n(yaml.stringify good doc) == (Ok input) && (yaml.stringify bad doc | { Err e => e.reason == yaml.ScalarLimit, _ => False })");
    h.yes("x", "original = yaml.ConversionError yaml.UnknownField [yaml.Field \"x\"]\nconvert: String -> Result<yaml.Document, yaml.ConversionError> = _ => Err original\n(yaml.encode convert e input) == (Err (yaml.EncodeError yaml.UnknownField original.path (Just original)))");
    h.yes("", "(yaml.stringify e (yaml.Mapping [(\"x\", yaml.Number \"bad\")])) == (Err (yaml.EncodeError yaml.InvalidNumber [yaml.Field \"x\"] Nothing))");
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
 h.yes("\u{7f}\u{80}\u{85}\u{9f}\r\0", "doc = yaml.Text input\nout = must (yaml.stringify e doc)\n(yaml.parse p out) == (Ok doc)");
 h.parse_reason("\u{80}", "Syntax");
}
