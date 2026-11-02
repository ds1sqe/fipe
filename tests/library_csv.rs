use fipe::{
    compile,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    library::csv::SOURCES,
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
                other => panic!("checking must not call a Host: {other:?}"),
            }
        }
        Self { session }
    }
    fn run(&mut self, input: &str, body: &str) -> (Value, u64) {
        let body = body.replace("type Counter: Eq { label: String, count: Integer }", "");
        let source = format!("type Counter: Eq {{ label: String, count: Integer }}\ncase: String -> Bool = input => {{\nmust: Result<a, b> -> a = result => result | {{ Ok value => value, Err _ => fault \"bad CSV fixture\" }}\no = csv.Options 44 csv.NoHeader csv.LF\np = csv.ParseLimits 65536 4096 16384 65536 10000000\ne = csv.EncodeLimits 65536 4096 16384 65536 10000000\ni = csv.IntegerLimits 512 10000000\n{body}\n}}\ncase");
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
    fn encoded(&mut self, input: &str, expected: &str) {
        self.yes(
            input,
            &format!(
                "doc = must (csv.parse o p input)\n(csv.stringify o e doc) == (Ok {})",
                fipe::value::text::quoted(expected)
            ),
        );
    }
}

#[test]
fn csv_complete_records_and_numeric_cells() {
 let mut h = Harness::new();
 h.encoded("\"a\"\"b\",,\n", "\"a\"\"b\",\"\",\"\"");
 h.encoded("a,2\r\n", "a,2");
 h.yes("\"a,b\",\"x\ny\"", "(csv.parse o p input) == (Ok (csv.Table Nothing [csv.Row [\"a,b\", \"x\\ny\"]]))");
 h.yes("9007199254740993", "(csv.integer i input) == (Ok 9007199254740993)");
 h.yes("0e99999999999999999999999999", "(csv.integer i input) == (Ok 0)");
 h.parse_reason("a\r", "Syntax");
 h.yes("a,b\n1,2,3", "csv.parse o p input | { Err e => e.reason == csv.RaggedRow && e.offset == 8 && e.line == 2 && e.column == 5 && e.row == 2 && e.field == 3, _ => False }");
}

const COUNTER: &str = r##"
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
                    Err error => Err (csv.ConversionError error.reason ([csv.DataRow index, csv.Column count_column, csv.Field "count"] ++ error.path)),
                }
                Ok (Counter label (n + 1))
            },
            _ => Err (csv.ConversionError csv.MissingField [csv.DataRow index]),
        }
    }) | collect
}
emit: Vec<Counter> -> Result<csv.Table, csv.ConversionError> = counters =>
    Ok (csv.Table (Just (csv.Row ["label", "count"])) (counters | map (c => csv.Row [c.label, show c.count])))
"##;

#[test]
fn typed_counter_reordered_header_and_checked_cells() {
 let mut h = Harness::new();
 h.yes("count,label\n2,a\n", "\ntype Counter: Eq { label: String, count: Integer }\noptions = csv.Options 44 csv.FirstRow csv.LF\np = csv.ParseLimits 4096 128 512 4096 1000000\ne = csv.EncodeLimits 4096 128 512 4096 1000000\nie = csv.IntegerLimits 128 1000000\nconvert: csv.Table -> Result<Vec<Counter>, csv.ConversionError> = table => {\n    Ok header = table.header | {\n        Just header => Ok header,\n        Nothing => Err (csv.ConversionError csv.MissingField [csv.Field \"header\"]),\n    }\n    unknown = header.fields | fold Nothing (found key => if key == \"label\" { found } else if key == \"count\" { found } else { Just key })\n    Ok _ = unknown | { Just key => Err (csv.ConversionError csv.UnknownField [csv.Field key]), Nothing => Ok True }\n    column: String -> Result<Natural, csv.ConversionError> = key => {\n        found = header.fields | enumerate | fold Nothing (found (index, name) => if name == key { Just index } else { found })\n        found | { Just index => Ok index, Nothing => Err (csv.ConversionError csv.MissingField [csv.Field key]) }\n    }\n    Ok label_column = column \"label\"\n    Ok count_column = column \"count\"\n    table.rows | enumerate | map ((index, row) => {\n        label = nth label_column row.fields\n        count = nth count_column row.fields\n        (label, count) | {\n            (Just label, Just count) => {\n                Ok n = csv.integer ie count | {\n                    Ok n => Ok n,\n                    Err error => Err (csv.ConversionError error.reason ([csv.DataRow index, csv.Column count_column, csv.Field \"count\"] ++ error.path)),\n                }\n                Ok (Counter label (n + 1))\n            },\n            _ => Err (csv.ConversionError csv.MissingField [csv.DataRow index]),\n        }\n    }) | collect\n}\nemit: Vec<Counter> -> Result<csv.Table, csv.ConversionError> = counters =>\n    Ok (csv.Table (Just (csv.Row [\"label\", \"count\"])) (counters | map (c => csv.Row [c.label, show c.count])))\n\nresult = {\n    Ok counters = csv.decode convert options p input\n    csv.encode emit options e counters\n}\n\nresult == (Ok \"label,count\\na,3\")");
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
 h.yes("\0,x", "doc = must (csv.parse o p input)\n(csv.stringify o e doc) == (Ok input)");
 h.yes("\u{feff}x", "table = csv.Table Nothing [csv.Row [input]]\nout = must (csv.stringify o e table)\n(csv.parse o p out) == (Ok table)");
 h.yes("label,count,note,empty\r\n\"a,b\",2,\"line1\nline2\",\r\n", "o = csv.Options 44 csv.FirstRow csv.CRLF\ndoc = must (csv.parse o p input)\ndoc == (csv.Table (Just (csv.Row [\"label\", \"count\", \"note\", \"empty\"])) [csv.Row [\"a,b\", \"2\", \"line1\\nline2\", \"\"]])");
}
#[test]
fn csv_located_refusals_and_manual_boundaries() {
 let mut h = Harness::new();
 h.yes("a,a\n1,2", "o = csv.Options 44 csv.FirstRow csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.DuplicateHeader 2 1 3 1 2), _ => False }");
 h.yes("a,\nx,y", "o = csv.Options 44 csv.FirstRow csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.EmptyHeader 2 1 3 1 2), _ => False }");
 h.yes("count\n\"two", "o = csv.Options 44 csv.FirstRow csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.Syntax 10 2 5 2 1), _ => False }");
 h.yes("é,\"x\"z", "o = csv.Options 44 csv.NoHeader csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.Syntax 6 1 6 1 2), _ => False }");
 h.yes("\"é\r\nx\"z", "o = csv.Options 44 csv.NoHeader csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.Syntax 7 2 3 1 1), _ => False }");
 h.yes("a,b\n1", "o = csv.Options 44 csv.NoHeader csv.LF\ncsv.parse o p input | { Err error => error == (csv.ParseError csv.RaggedRow 5 2 2 2 2), _ => False }");
 h.parse_reason("\u{feff}x", "Syntax");
 h.parse_reason("\"a\" ", "Syntax");
 h.parse_reason("a\"b", "Syntax");
 h.yes("", "(csv.stringify o e (csv.Table Nothing [csv.Row []])) == (Err (csv.EncodeError csv.RaggedRow [csv.DataRow 0, csv.Column 0] Nothing))");
 h.yes("", "o = csv.Options 44 csv.FirstRow csv.LF\n(csv.stringify o e (csv.Table (Just (csv.Row [])) [])) == (Err (csv.EncodeError csv.EmptyHeader [csv.Field \"header\", csv.Column 0] Nothing))");
}

#[test]
fn independent_inclusive_limits_and_callback_envelopes() {
 let mut h = Harness::new();
 h.yes("x", "good = csv.ParseLimits 1 1 1 1 13\nbad = csv.ParseLimits 0 100 100 100 10000\n(csv.parse o good input | { Ok _ => True, _ => False }) && (csv.parse o bad input | { Err e => e.reason == csv.InputLimit, _ => False })");
 h.yes("x", "good = csv.ParseLimits 1 1 1 1 13\nbad = csv.ParseLimits 100 0 100 100 10000\n(csv.parse o good input | { Ok _ => True, _ => False }) && (csv.parse o bad input | { Err e => e.reason == csv.RowLimit, _ => False })");
 h.yes("x", "good = csv.ParseLimits 1 1 1 1 13\nbad = csv.ParseLimits 100 100 0 100 10000\n(csv.parse o good input | { Ok _ => True, _ => False }) && (csv.parse o bad input | { Err e => e.reason == csv.FieldLimit, _ => False })");
 h.yes("é", "good = csv.ParseLimits 2 1 1 2 10000\nbad = csv.ParseLimits 100 100 100 1 10000\n(csv.parse o good input | { Ok _ => True, _ => False }) && (csv.parse o bad input | { Err e => e.reason == csv.FieldBytesLimit, _ => False })");
 h.yes("x", "good = csv.ParseLimits 1 1 1 1 13\nbad = csv.ParseLimits 100 100 100 100 12\n(csv.parse o good input | { Ok _ => True, _ => False }) && (csv.parse o bad input | { Err e => e.reason == csv.WorkLimit, _ => False })");
 h.yes("x", "table = csv.Table Nothing [csv.Row [input]]\ngood = csv.EncodeLimits 1 1 1 1 14\nbad = csv.EncodeLimits 0 100 100 100 10000\n(csv.stringify o good table) == (Ok input) && (csv.stringify o bad table | { Err e => e.reason == csv.OutputLimit, _ => False })");
 h.yes("x", "table = csv.Table Nothing [csv.Row [input]]\ngood = csv.EncodeLimits 1 1 1 1 14\nbad = csv.EncodeLimits 100 0 100 100 10000\n(csv.stringify o good table) == (Ok input) && (csv.stringify o bad table | { Err e => e.reason == csv.RowLimit, _ => False })");
 h.yes("x", "table = csv.Table Nothing [csv.Row [input]]\ngood = csv.EncodeLimits 1 1 1 1 14\nbad = csv.EncodeLimits 100 100 0 100 10000\n(csv.stringify o good table) == (Ok input) && (csv.stringify o bad table | { Err e => e.reason == csv.FieldLimit, _ => False })");
 h.yes("x", "table = csv.Table Nothing [csv.Row [input]]\ngood = csv.EncodeLimits 1 1 1 1 14\nbad = csv.EncodeLimits 100 100 100 0 10000\n(csv.stringify o good table) == (Ok input) && (csv.stringify o bad table | { Err e => e.reason == csv.FieldBytesLimit, _ => False })");
 h.yes("x", "table = csv.Table Nothing [csv.Row [input]]\ngood = csv.EncodeLimits 1 1 1 1 14\nbad = csv.EncodeLimits 100 100 100 100 13\n(csv.stringify o good table) == (Ok input) && (csv.stringify o bad table | { Err e => e.reason == csv.WorkLimit, _ => False })");
 h.yes("x", "original = csv.ConversionError csv.UnknownField [csv.DataRow 0, csv.Column 1, csv.Field \"x\"]\nconvert: String -> Result<csv.Table, csv.ConversionError> = _ => Err original\n(csv.encode convert o e input) == (Err (csv.EncodeError csv.UnknownField original.path (Just original)))");
 h.yes("", "(csv.parse o (csv.ParseLimits 0 0 0 0 0) input) == (Ok (csv.Table Nothing [])) && (csv.stringify o (csv.EncodeLimits 0 0 0 0 0) (csv.Table Nothing [])) == (Ok input)");
}
