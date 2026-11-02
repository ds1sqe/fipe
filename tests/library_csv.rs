use fipe::{
    compile,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    library::{self, csv::SOURCES, Limits},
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
        let source = format!("case: String -> Bool = input => {{\nmust: Result<a, b> -> a = result => result | {{ Ok value => value, Err _ => fault \"bad CSV fixture\" }}\no = csv.Options 44 csv.NoHeader csv.LF\np = csv.ParseLimits 65536 4096 16384 65536 10000000\ne = csv.EncodeLimits 65536 4096 16384 65536 10000000\ni = csv.IntegerLimits 512 10000000\n{body}\n}}\ncase");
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
