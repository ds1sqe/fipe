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
        let source = format!("case: String -> Bool = input => {{\nmust: Result<a, b> -> a = result => result | {{ Ok value => value, Err _ => fault \"bad YAML fixture\" }}\np = yaml.ParseLimits 65536 64 4096 65536 10000000\ne = yaml.EncodeLimits 65536 64 4096 65536 10000000\ni = yaml.IntegerLimits 512 10000000\n{body}\n}}\ncase");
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
 for (text, n) in [("+12", 12), ("01", 1), ("0o10", 8), ("0x10", 16), ("1.", 1), ("100e-2", 1)] {
  h.yes(text, &format!("v = must (yaml.parse p input)\n(yaml.integer i v) == (Ok {n})"));
 }
 h.parse_reason("a: &x [*x]", "UnsupportedAnchor");
 h.parse_reason("a: 1\n---\nb: 2", "MultipleDocuments");
 h.parse_reason("{a:1}", "UnsupportedFlowEntry");
 h.yes("{\"a\":1}", "(yaml.parse p input) == (Ok (yaml.Mapping [(\"a\", yaml.Number \"1\")]))");
}
