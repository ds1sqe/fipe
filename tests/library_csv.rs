use fipe::{
    compile,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    library::csv::SOURCES,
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
        let mut outcome = session.line("use std.codec.csv");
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
        let source = format!("type Counter: Eq {{ label: String, count: Integer }}\ntype Note: Eq {{ label: String, count: Integer, note: String, empty: String }}\ntype OperationError: Eq {{ Decoding(error: csv.DecodeError), Encoding(error: csv.EncodeError) }}\ncase: {input_type} -> Bool = input => {{\nmust: Result<a, b> -> a = result => result | {{ Ok value => value, Err _ => fault \"bad CSV fixture\" }}\no = csv.Options 44 csv.NoHeader csv.LF\np = csv.ParseLimits 65536 4096 16384 65536 10000000\ne = csv.EncodeLimits 65536 4096 16384 65536 10000000\ni = csv.IntegerLimits 512 10000000\n{body}\n}}\ncase");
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
                "csv.parse o p input | {{ Err error => error.reason == csv.{reason}, _ => False }}"
            ),
        );
    }
    fn text_cases(&mut self, body: &str, cases: &[(&str, &str)]) {
        if let std::collections::btree_map::Entry::Vacant(entry) =
            self.text_programs.entry(body.into())
        {
            let source = format!("case: String -> String = input => {{\nmust: Result<a, b> -> a = result => result | {{ Ok value => value, Err _ => fault \"text fixture refused\" }}\no = csv.Options 44 csv.NoHeader csv.LF\np = csv.ParseLimits 65536 4096 16384 65536 10000000\ne = csv.EncodeLimits 65536 4096 16384 65536 10000000\n{body}\n}}\ncase");
            let Outcome::Done(report) = self.session.query(&source) else {
                panic!("query requested effects");
            };
            assert!(
                report.diagnostics.is_empty(),
                "{body}: {:?}",
                report.diagnostics
            );
            let program = compile::compile(&report.unit.unwrap());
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
            "doc = must (csv.parse o p input)\nmust (csv.stringify o e doc)",
            &[(input, expected)],
        );
    }
}

#[test]
fn csv_complete_records_and_numeric_cells() {
    let mut h = Harness::new();
    h.encoded("\"a\"\"b\",,\n", "\"a\"\"b\",\"\",\"\"");
    h.encoded("a,2\r\n", "a,2");

    h.parse_reason("a\r", "Syntax");

    h.checks(&[
        ("\"a,b\",\"x\ny\"", "(csv.parse o p input) == (Ok (csv.Table Nothing [csv.Row [\"a,b\", \"x\\ny\"]]))"),
        ("9007199254740993", "(csv.integer i input) == (Ok 9007199254740993)"),
        ("0e99999999999999999999999999", "(csv.integer i input) == (Ok 0)"),
        ("a,b\n1,2,3", "csv.parse o p input | { Err e => e.reason == csv.RaggedRow && e.offset == 8 && e.line == 2 && e.column == 5 && e.row == 2 && e.field == 3, _ => False }"),
    ]);
}

const COUNTER: &str = r#"
type Counter: Eq { label: String, count: Integer }
options = csv.Options 44 csv.FirstRow csv.LF
p = csv.ParseLimits 4096 128 512 4096 1000000
e = csv.EncodeLimits 4096 128 512 4096 1000000
ie = csv.IntegerLimits 128 1000000
convert: csv.Table -> Result<Vec<Counter>, csv.ConversionError> = table => {
    Ok header = table.header | {
        Just header => Ok header,
        Nothing => Err (csv.ConversionError csv.MissingField [csv.Field "header"]),
    }
    unknown = header.fields | fold Nothing (found key => if key == "label" { found } else if key == "count" { found } else { Just key })
    Ok _ = unknown | { Just key => Err (csv.ConversionError csv.UnknownField [csv.Field key]), Nothing => Ok True }
    column: String -> Result<Natural, csv.ConversionError> = key => {
        found = header.fields | enumerate | fold Nothing (found (index, name) => if name == key { Just index } else { found })
        found | { Just index => Ok index, Nothing => Err (csv.ConversionError csv.MissingField [csv.Field key]) }
    }
    Ok label_column = column "label"
    Ok count_column = column "count"
    table.rows | enumerate | map ((index, row) => {
        label = nth label_column row.fields
        count = nth count_column row.fields
        (label, count) | {
            (Just label, Just count) => {
                Ok n = csv.integer ie count | {
                    Ok n => Ok n,
                    Err error => Err (csv.ConversionError error.reason (([csv.DataRow index, csv.Column count_column, csv.Field "count"] | to<Vec<csv.Step>>) ++ error.path)),
                }
                Ok (Counter label (n + 1))
            },
            _ => Err (csv.ConversionError csv.MissingField [csv.DataRow index]),
        }
    }) | collect
}
emit: Vec<Counter> -> Result<csv.Table, csv.ConversionError> = counters =>
    Ok (csv.Table (Just (csv.Row ["label", "count"])) (counters | map (c => csv.Row [c.label, show c.count])))
"#;

#[test]
fn typed_counter_reordered_header_and_checked_cells() {
    let mut h = Harness::new();
    h.yes("count,label\n2,a\n", &[COUNTER, "result = {\n    Ok counters = csv.decode convert options p input | { Ok value => Ok value, Err error => Err (Decoding error) }\n    csv.encode emit options e counters | { Ok value => Ok value, Err error => Err (Encoding error) }\n}\n\nresult == (Ok \"label,count\\na,3\")"].join("\n"));
    h.yes("label,count\na,two\n", &[COUNTER, "csv.decode convert options p input | { Err (csv.DecodeFailed error) => error == (csv.ConversionError csv.InvalidNumber [csv.DataRow 0, csv.Column 1, csv.Field \"count\"]), _ => False }"].join("\n"));
    h.yes("label,count,extra\na,2,x", &[COUNTER, "csv.decode convert options p input | { Err (csv.DecodeFailed error) => error == (csv.ConversionError csv.UnknownField [csv.Field \"extra\"]), _ => False }"].join("\n"));
    h.yes("label\na", &[COUNTER, "csv.decode convert options p input | { Err (csv.DecodeFailed error) => error == (csv.ConversionError csv.MissingField [csv.Field \"count\"]), _ => False }"].join("\n"));
}

#[test]
fn csv_preserves_empty_control_unicode_and_header_cells() {
    let mut h = Harness::new();
    h.encoded("", "");
    h.encoded("\n", "\"\"");
    h.encoded("\n\n", "\"\"\n\"\"");
    h.encoded("a,", "a,\"\"");
    h.encoded("\"a\rb\",é", "\"a\rb\",\"é\"");
    h.encoded("a\tb,x", "a\tb,x");

    h.checks(&[
        ("\0,x", "doc = must (csv.parse o p input)\n(csv.stringify o e doc) == (Ok input)"),
        ("\u{feff}x", "table = csv.Table Nothing [csv.Row [input]]\nout = must (csv.stringify o e table)\n(csv.parse o p out) == (Ok table)"),
        ("label,count,note,empty\r\n\"a,b\",2,\"line1\nline2\",\r\n", "o = csv.Options 44 csv.FirstRow csv.CRLF\ndoc = must (csv.parse o p input)\ndoc == (csv.Table (Just (csv.Row [\"label\", \"count\", \"note\", \"empty\"])) [csv.Row [\"a,b\", \"2\", \"line1\\nline2\", \"\"]])"),
    ]);
}
#[test]
fn csv_located_refusals_and_manual_boundaries() {
    let mut h = Harness::new();

    h.parse_reason("\u{feff}x", "Syntax");
    h.parse_reason("\"a\" ", "Syntax");
    h.parse_reason("a\"b", "Syntax");

    h.checks(&[
        ("a,a\n1,2", "o = csv.Options 44 csv.FirstRow csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.DuplicateHeader 2 1 3 1 2), _ => False }"),
        ("a,\nx,y", "o = csv.Options 44 csv.FirstRow csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.EmptyHeader 2 1 3 1 2), _ => False }"),
        ("count\n\"two", "o = csv.Options 44 csv.FirstRow csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.Syntax 10 2 5 2 1), _ => False }"),
        ("é,\"x\"z", "o = csv.Options 44 csv.NoHeader csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.Syntax 6 1 6 1 2), _ => False }"),
        ("\"é\r\nx\"z", "o = csv.Options 44 csv.NoHeader csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.Syntax 7 2 3 1 1), _ => False }"),
        ("a,b\n1", "o = csv.Options 44 csv.NoHeader csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.RaggedRow 5 2 2 2 2), _ => False }"),
        ("", "(csv.stringify o e (csv.Table Nothing [csv.Row []])) == (Err (csv.EncodeError csv.RaggedRow [csv.DataRow 0, csv.Column 0] Nothing))"),
        ("", "o = csv.Options 44 csv.FirstRow csv.LF\n(csv.stringify o e (csv.Table (Just (csv.Row [])) [])) == (Err (csv.EncodeError csv.EmptyHeader [csv.Field \"header\", csv.Column 0] Nothing))"),
    ]);
}

#[test]
fn independent_inclusive_limits_and_callback_envelopes() {
    let mut h = Harness::new();

    h.checks(&[
        ("x", "good = csv.ParseLimits 1 1 1 1 13\nbad = csv.ParseLimits 0 100 100 100 10000\n(csv.parse o good input | { Ok _ => True, _ => False }) && (csv.parse o bad input | { Err e => e.reason == csv.InputLimit, _ => False })"),
        ("x", "good = csv.ParseLimits 1 1 1 1 13\nbad = csv.ParseLimits 100 0 100 100 10000\n(csv.parse o good input | { Ok _ => True, _ => False }) && (csv.parse o bad input | { Err e => e.reason == csv.RowLimit, _ => False })"),
        ("x", "good = csv.ParseLimits 1 1 1 1 13\nbad = csv.ParseLimits 100 100 0 100 10000\n(csv.parse o good input | { Ok _ => True, _ => False }) && (csv.parse o bad input | { Err e => e.reason == csv.FieldLimit, _ => False })"),
        ("é", "good = csv.ParseLimits 2 1 1 2 10000\nbad = csv.ParseLimits 100 100 100 1 10000\n(csv.parse o good input | { Ok _ => True, _ => False }) && (csv.parse o bad input | { Err e => e.reason == csv.FieldBytesLimit, _ => False })"),
        ("x", "good = csv.ParseLimits 1 1 1 1 13\nbad = csv.ParseLimits 100 100 100 100 12\n(csv.parse o good input | { Ok _ => True, _ => False }) && (csv.parse o bad input | { Err e => e.reason == csv.WorkLimit, _ => False })"),
        ("x", "table = csv.Table Nothing [csv.Row [input]]\ngood = csv.EncodeLimits 1 1 1 1 14\nbad = csv.EncodeLimits 0 100 100 100 10000\n(csv.stringify o good table) == (Ok input) && (csv.stringify o bad table | { Err e => e.reason == csv.OutputLimit, _ => False })"),
        ("x", "table = csv.Table Nothing [csv.Row [input]]\ngood = csv.EncodeLimits 1 1 1 1 14\nbad = csv.EncodeLimits 100 0 100 100 10000\n(csv.stringify o good table) == (Ok input) && (csv.stringify o bad table | { Err e => e.reason == csv.RowLimit, _ => False })"),
        ("x", "table = csv.Table Nothing [csv.Row [input]]\ngood = csv.EncodeLimits 1 1 1 1 14\nbad = csv.EncodeLimits 100 100 0 100 10000\n(csv.stringify o good table) == (Ok input) && (csv.stringify o bad table | { Err e => e.reason == csv.FieldLimit, _ => False })"),
        ("x", "table = csv.Table Nothing [csv.Row [input]]\ngood = csv.EncodeLimits 1 1 1 1 14\nbad = csv.EncodeLimits 100 100 100 0 10000\n(csv.stringify o good table) == (Ok input) && (csv.stringify o bad table | { Err e => e.reason == csv.FieldBytesLimit, _ => False })"),
        ("x", "table = csv.Table Nothing [csv.Row [input]]\ngood = csv.EncodeLimits 1 1 1 1 14\nbad = csv.EncodeLimits 100 100 100 100 13\n(csv.stringify o good table) == (Ok input) && (csv.stringify o bad table | { Err e => e.reason == csv.WorkLimit, _ => False })"),
        ("x", "original = csv.ConversionError csv.UnknownField [csv.DataRow 0, csv.Column 1, csv.Field \"x\"]\nconvert: String -> Result<csv.Table, csv.ConversionError> = _ => Err original\n(csv.encode convert o e input) == (Err (csv.EncodeError csv.UnknownField original.path (Just original)))"),
        ("", "(csv.parse o (csv.ParseLimits 0 0 0 0 0) input) == (Ok (csv.Table Nothing [])) && (csv.stringify o (csv.EncodeLimits 0 0 0 0 0) (csv.Table Nothing [])) == (Ok input)"),
    ]);
}

#[test]
fn typed_four_column_note_record_preserves_all_data() {
    let mut h = Harness::new();
    h.yes("label,count,note,empty\r\n\"a,b\",2,\"line1\nline2\",\r\n", "o = csv.Options 44 csv.FirstRow csv.CRLF\nconvert: csv.Table -> Result<Note, csv.ConversionError> = table => {\n if table.header != (Just (csv.Row [\"label\", \"count\", \"note\", \"empty\"])) { Err (csv.ConversionError csv.UnknownField [csv.Field \"header\"]) }\n else { table.rows | { [row] => row.fields | {\n  [label, count, note, empty] => { Ok n = csv.integer i count\n   Ok (Note label (n + 1) note empty) },\n  _ => Err (csv.ConversionError csv.MissingField [csv.DataRow 0]),\n }, _ => Err (csv.ConversionError csv.InvalidValue []) } }\n}\nemit: Note -> Result<csv.Table, csv.ConversionError> = n => Ok (csv.Table (Just (csv.Row [\"label\", \"count\", \"note\", \"empty\"])) [csv.Row [n.label, show n.count, n.note, n.empty]])\nresult = { Ok n = csv.decode convert o p input | { Ok value => Ok value, Err error => Err (Decoding error) }\n csv.encode emit o e n | { Ok value => Ok value, Err error => Err (Encoding error) } }\nresult == (Ok \"label,count,note,empty\\r\\n\\\"a,b\\\",3,\\\"line1\\nline2\\\",\\\"\\\"\")");
}

#[test]
fn exact_integer_growth_and_work_guards() {
    let mut h = Harness::new();

    h.checks(&[
        ("2", "value = input\n(csv.integer (csv.IntegerLimits 1 23) value) == (Ok 2) &&\n(csv.integer (csv.IntegerLimits 100 22) value) == (Err (csv.ConversionError csv.WorkLimit [])) &&\n(csv.integer (csv.IntegerLimits 0 1000000) value) == (Err (csv.ConversionError csv.DigitLimit []))"),
        ("1e999999999999999999999999999", "(csv.integer i (input)) == (Err (csv.ConversionError csv.DigitLimit []))"),
        ("1e-999999999999999999999999999", "(csv.integer i (input)) == (Err (csv.ConversionError csv.NonIntegral []))"),
        ("0e-999999999999999999999999999", "(csv.integer i (input)) == (Ok 0)"),
        ("0e999999999999999999999999999", "(csv.integer i (input)) == (Ok 0)"),
        ("900719925474099312345678901234567890", "(csv.integer i (input)) == (Ok 900719925474099312345678901234567890)"),
        ("+1", "(csv.integer i input) == (Err (csv.ConversionError csv.InvalidNumber []))"),
        ("01", "(csv.integer i input) == (Err (csv.ConversionError csv.InvalidNumber []))"),
        (".5", "(csv.integer i input) == (Err (csv.ConversionError csv.InvalidNumber []))"),
        ("1.", "(csv.integer i input) == (Err (csv.ConversionError csv.InvalidNumber []))"),
        ("", "(csv.integer i input) == (Err (csv.ConversionError csv.InvalidNumber []))"),
        (" 1", "(csv.integer i input) == (Err (csv.ConversionError csv.InvalidNumber []))"),
        ("1_0", "(csv.integer i input) == (Err (csv.ConversionError csv.InvalidNumber []))"),
        ("NaN", "(csv.integer i input) == (Err (csv.ConversionError csv.InvalidNumber []))"),
    ]);
}

#[test]
fn dialect_header_and_empty_table_policies() {
    let mut h = Harness::new();

    h.checks(&[
        ("", "o = csv.Options 44 csv.FirstRow csv.LF\n(csv.parse o p input) == (Err (csv.ParseError csv.MissingHeader 0 1 1 1 1))"),
        ("x", "o = csv.Options 0 csv.NoHeader csv.LF\n(csv.parse o p input) == (Err (csv.ParseError csv.InvalidDialect 0 1 1 1 1)) && (csv.stringify o e (csv.Table Nothing [])) == (Err (csv.EncodeError csv.InvalidDialect [] Nothing))"),
        ("", "o = csv.Options 44 csv.FirstRow csv.LF\n(csv.stringify o e (csv.Table (Just (csv.Row [\"x\", \"x\"])) [])) == (Err (csv.EncodeError csv.DuplicateHeader [csv.Field \"header\", csv.Column 1] Nothing))"),
    ]);
}

#[test]
fn headers_consume_row_and_field_budgets() {
    let mut h = Harness::new();
    h.yes("a,b\n1,2", "o = csv.Options 44 csv.FirstRow csv.LF\ndoc = csv.Table (Just (csv.Row [\"a\", \"b\"])) [csv.Row [\"1\", \"2\"]]\n(csv.parse o (csv.ParseLimits 7 2 4 1 1000000) input) == (Ok doc) &&\n(csv.parse o (csv.ParseLimits 100 1 100 100 1000000) input | { Err e => e.reason == csv.RowLimit && e.row == 2, _ => False }) &&\n(csv.parse o (csv.ParseLimits 100 100 3 100 1000000) input | { Err e => e.reason == csv.FieldLimit && e.row == 2 && e.field == 2, _ => False }) &&\n(csv.stringify o (csv.EncodeLimits 7 2 4 1 1000000) doc) == (Ok input) &&\n(csv.stringify o (csv.EncodeLimits 100 100 3 100 1000000) doc) == (Err (csv.EncodeError csv.FieldLimit [csv.DataRow 0, csv.Column 1] Nothing))");
}
