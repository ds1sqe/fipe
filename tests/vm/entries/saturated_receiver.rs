//! Evaluation order for a saturated receiver returning a function.
use super::*;

fn assert_saturated_receiver_adapter(
    program: &fipe::mir::Program,
    start: usize,
) {
    use fipe::hir::Implementation;
    {
        let tables = program.tables.borrow();
        let found: Vec<_> = tables
            .definitions
            .iter()
            .enumerate()
            .filter_map(|(index, definition)| {
                (tables.namespaces[definition.namespace] == "methods"
                    && definition.span.start == start
                    && definition.span.end == start + 2)
                    .then_some(index)
            })
            .collect();
        assert_eq!(found.len(), 1, "exact source-owned written op");
        let definition = found[0];
        assert_eq!(
            program.bodies[program.definitions[definition].unwrap()].arity,
            1
        );
        let adapters: Vec<_> = program.receiver_adapters.iter().filter(|adapter| {
            matches!(tables.dispatch[adapter.member].rows[adapter.row].target,
                Implementation::Definition { index, .. } if index == definition)
        }).collect();
        assert!(!adapters.is_empty(), "actual generic member row");
        for adapter in adapters {
            assert_eq!(
                adapter.receiver_spot, 0,
                "written self is its only raw head"
            );
            assert_eq!(program.bodies[adapter.body].arity, 1);
        }
    }
}

#[test]
fn a_saturated_written_receiver_runs_before_its_result_argument() {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
    };
    const HOST: &str = "pub raw: () -> Integer\npub arg: () -> Integer\n";
    const METHODS: &str = "use host\npub type M { pub n: Integer }\nimpl M { op: Self -> Integer -> Integer = self => { ignored = host.raw ()\n delta => self.n + delta } }\n";
    const MAIN: &str = "use host\nuse methods\ncall = m => m.op (host.arg ())\ncall (methods.M 3)\n";
    let mut declarations = Declarations::new();
    declarations.module("host", HOST).unwrap();
    declarations.module("methods", METHODS).unwrap();
    let module = parse(lex(MAIN)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let start = METHODS.find("op:").unwrap();
    assert_saturated_receiver_adapter(&program, start);
    let mut machine = Machine::new(None);
    let mut outcome = machine.run(&program);
    let mut trace = Vec::new();
    for expected in ["raw", "arg"] {
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            environment,
        }) = outcome
        else {
            panic!("{expected} callback: {outcome:?}")
        };
        assert!(environment.is_empty());
        assert_eq!(arguments, [Value::Unit]);
        let label = {
            let tables = machine.program().unwrap().tables.borrow();
            let declaration = &tables.declarations[declaration];
            assert_eq!(tables.namespaces[declaration.namespace], "host");
            declaration.label.clone()
        };
        trace.push(label.clone());
        assert_eq!(
            label, expected,
            "actual receiver body precedes result operand: {trace:?}"
        );
        if label == "raw" {
            let joined = machine.program().unwrap();
            let tables = joined.tables.borrow();
            let found: Vec<_> = tables
                .definitions
                .iter()
                .enumerate()
                .filter_map(|(index, declaration)| {
                    (tables.namespaces[declaration.namespace] == "methods"
                        && declaration.span.start == start
                        && declaration.span.end == start + 2)
                        .then_some(index)
                })
                .collect();
            assert_eq!(found.len(), 1, "joined source-owned op");
            let body = joined.definitions[found[0]].unwrap();
            assert!(machine.frames().iter().any(|frame| matches!(frame,
                fipe::vm::Frame::Body(frame) if frame.body == body)));
        }
        outcome = machine.reply(
            &program,
            Reply::Value(Ok(Value::Int(if label == "raw" { 7 } else { 9 }))),
        );
    }
    assert!(
        matches!(outcome, Outcome::Done(Ok(Value::Int(12)))),
        "{outcome:?}"
    );
}
