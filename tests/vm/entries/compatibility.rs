//! Member contracts for bodyless methods, aliases, defaults and withdrawal.
use super::*;

const BODYLESS_LABELED_METHODS: &str =
    "pub type M { pub n: Integer }\nimpl M { op: U8 -> (self: Self) -> U8 }\n";
const PROVIDER_ALIAS_METHODS: &str = "pub k: Integer -> U8 -> U8 = n => (x => x)\npub alias: Integer -> U8 -> U8 = k\n";
const PROVIDER_ALIAS_MAIN: &str = "use host\nuse methods\nget = n => methods.alias n\nf = get 7\nhost.after ()\nf (host.arg ())\n";
const RETURNED_DEFAULT_METHODS: &str = "pub type M { pub n: Integer }\nimpl M { op: (self: Self) -> (x: Integer = 3) -> Integer = self => ((x = 3) => self.n + x) }\n";
const RETURNED_DEFAULT_MAIN: &str = "use methods\nf = (methods.M 7).op\nf 4\n";

fn compatibility_call_reply(
    machine: &Machine,
    request: &fipe::embed::Request,
    argument: i64,
) -> (String, super::Value) {
    use fipe::{embed::Request, value::Value};
    let Request::Call {
        declaration,
        arguments,
        environment,
    } = request
    else {
        panic!("actual callback")
    };
    assert!(environment.is_empty());
    let tables = machine.program().unwrap().tables.borrow();
    let declaration = &tables.declarations[*declaration];
    let namespace = &tables.namespaces[declaration.namespace];
    if namespace == "host" {
        assert_eq!(arguments, &[Value::Unit]);
        let value = match declaration.label.as_str() {
            "after" => 7,
            "arg" => argument,
            _ => panic!("unknown callback"),
        };
        return (declaration.label.clone(), Value::Int(value));
    }
    assert_eq!(namespace, "methods");
    assert_eq!(declaration.label, "op");
    let [Value::Int(operand), Value::Record(receiver)] = arguments.as_slice()
    else {
        panic!("two real declared spots")
    };
    assert_eq!(tables.meanings[receiver.meaning].label, "M");
    assert_eq!(
        tables.namespaces[tables.meanings[receiver.meaning].namespace],
        "methods"
    );
    assert_eq!(receiver.fields, [Value::Int(7)]);
    assert_eq!(*operand, 3);
    ("op".into(), Value::Int(*operand))
}

fn compatibility_run(
    program: &fipe::mir::Program,
    machine: &mut Machine,
    argument: i64,
    limit: &str,
    bodyless: bool,
) {
    use fipe::{embed::Reply, value::Value};
    let mut outcome = machine.run(program);
    let mut calls = Vec::new();
    for _ in 0..8 {
        match outcome {
            Outcome::Request(ref request) => {
                let (label, value) =
                    compatibility_call_reply(machine, request, argument);
                calls.push(label);
                outcome = machine.reply(program, Reply::Value(Ok(value)));
            }
            Outcome::Done(result) => {
                let expected = if bodyless && argument == 3 {
                    vec!["after", "arg", "op"]
                } else {
                    vec!["after", "arg"]
                };
                assert_eq!(calls, expected);
                if argument == 3 {
                    assert_eq!(result.unwrap(), Value::Int(3));
                } else {
                    let fault = result.expect_err("declared limit must reject");
                    let Reason::Failed { entry, value } = fault.reason else {
                        panic!("semantic limit refusal")
                    };
                    assert_eq!(value, argument.to_string());
                    assert_eq!(
                        machine.program().unwrap().tables.borrow().entries
                            [entry]
                            .label,
                        limit
                    );
                }
                return;
            }
        }
    }
    panic!("bounded callback sequence must finish");
}

fn assert_bodyless_dispatch_identity(
    typed: &fipe::typed::Typed,
    program: &fipe::mir::Program,
) {
    use fipe::{resolve::Origin, typed::Selected};
    let read = PROVIDER_MAIN[0].find("m.op").unwrap();
    assert!(matches!(typed.selected.get(&(read, read + 4)),
        Some(Selected::Member { name, .. }) if name == "op"));
    let start = BODYLESS_LABELED_METHODS.find("op:").unwrap();
    let rows: Vec<_> = typed.dispatch.iter().filter(|dispatch| dispatch.name == "op")
        .flat_map(|dispatch| &dispatch.rows)
        .filter(|row| matches!(&row.selected, Selected::Declared { origin: Origin::Host(name), site }
            if name == "methods" && site.start == start && site.end == start + 2)).collect();
    assert_eq!(rows.len(), 1, "exact selected bodyless method dispatch row");
    assert_eq!(rows[0].receiver_spot, Some(1));
    assert!(
        matches!(&rows[0].receiver, fipe::types::Type::Named { name, arguments }
        if name.origin == Origin::Host("methods".into()) && name.name == "M" && arguments.is_empty())
    );
    let tables = program.tables.borrow();
    let rows: Vec<_> = tables
        .dispatch
        .iter()
        .flat_map(|dispatch| &dispatch.rows)
        .filter_map(|row| {
            let fipe::hir::Implementation::Declared(index) = &row.target else {
                return None;
            };
            let declaration = &tables.declarations[*index];
            (tables.namespaces[declaration.namespace] == "methods"
                && declaration.label == "op")
                .then_some((row, declaration))
        })
        .collect();
    assert_eq!(rows.len(), 1, "corresponding compiled declared operation");
    let (row, declaration) = rows[0];
    assert_eq!(row.receiver_spot, Some(1));
    let mut ty = &declaration.ty;
    let mut parameters = 0;
    while let fipe::hir::Type::Function { result, .. } = ty {
        parameters += 1;
        ty = result;
    }
    assert_eq!(
        parameters, 2,
        "bodyless callback has two declared parameters"
    );
    assert!(!matches!(ty, fipe::hir::Type::Function { .. }));
}

#[test]
fn labeled_bodyless_member_keeps_two_supplied_spots_without_written_provider() {
    for argument in [3, 300] {
        let mut declarations = Declarations::new();
        declarations
            .module("methods", BODYLESS_LABELED_METHODS)
            .unwrap();
        declarations.module("host", PROVIDER_CALLBACKS).unwrap();
        let module = parse(lex(PROVIDER_MAIN[0])).unwrap();
        let resolved =
            fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
        let typed =
            fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
        assert!(typed.member_contracts.is_empty());
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let program = check::program(&unit);
        assert_bodyless_dispatch_identity(&typed, &program);
        compatibility_run(
            &program,
            &mut Machine::new(Some(1 << 20)),
            argument,
            "U8",
            true,
        );
    }
}

#[test]
fn annotated_external_alias_keeps_full_declared_signature() {
    for argument in [3, 300] {
        let mut declarations = Declarations::new();
        declarations
            .module("methods", PROVIDER_ALIAS_METHODS)
            .unwrap();
        declarations.module("host", PROVIDER_CALLBACKS).unwrap();
        let module = parse(lex(PROVIDER_ALIAS_MAIN)).unwrap();
        let resolved =
            fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
        let typed =
            fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
        assert!(typed.member_contracts.is_empty());
        let start = PROVIDER_ALIAS_METHODS.find("alias:").unwrap();
        assert!(typed.selected.iter().any(|(stage, selected)| matches!(selected,
            fipe::typed::Selected::Value { origin: fipe::resolve::Origin::Host(name), site }
            if name == "methods" && site.start == start && site.end == start + 5)
            && typed.bound.get(stage).is_some_and(|bound| bound.spots.len() == 2)));
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        compatibility_run(
            &check::program(&unit),
            &mut Machine::new(Some(1 << 20)),
            argument,
            "U8",
            false,
        );
    }
}

#[test]
fn returned_labeled_default_stays_outside_the_written_outer_boundary() {
    let mut declarations = Declarations::new();
    declarations
        .module("methods", RETURNED_DEFAULT_METHODS)
        .unwrap();
    let module = parse(lex(RETURNED_DEFAULT_MAIN)).unwrap();
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let start = RETURNED_DEFAULT_METHODS.find("op:").unwrap();
    let bounds: Vec<_> = typed.selected.iter().filter_map(|(stage, selected)| {
        matches!(selected, fipe::typed::Selected::Value { origin: fipe::resolve::Origin::Host(name), site }
            if name == "methods" && site.start == start && site.end == start + 2)
            .then(|| typed.bound.get(stage)).flatten()
    }).collect();
    assert!(!bounds.is_empty());
    for bound in bounds {
        assert_eq!(bound.spots.len(), 1);
        assert!(bound.defaults.is_empty());
        assert!(bound.supplies.iter().any(|(spot, supply)| *spot == 0
            && matches!(supply, fipe::typed::Supply::Head(_))));
    }
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let tables = program.tables.borrow();
    let definitions: Vec<_> = tables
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
    assert_eq!(definitions.len(), 1);
    assert_eq!(
        program.bodies[program.definitions[definitions[0]].unwrap()].arity,
        1
    );
    drop(tables);
    let mut machine = Machine::new(Some(1 << 20));
    assert!(matches!(
        machine.run(&program),
        Outcome::Done(Ok(super::Value::Int(11)))
    ));
    let tables = machine.program().unwrap().tables.borrow();
    let saved: Vec<_> = machine
        .globals()
        .filter_map(|(index, value)| {
            (tables.definitions[index].label == "f").then_some(value)
        })
        .collect();
    assert_eq!(saved.len(), 1);
    let super::Value::Function(function) = saved[0] else {
        panic!("actual returned function")
    };
    assert_eq!(machine.program().unwrap().bodies[function.body].arity, 1);
}

#[test]
fn withdrawn_line_provider_does_not_reuse_old_same_site_contract() {
    let mut declarations = Declarations::new();
    declarations.module("host", PROVIDER_CALLBACKS).unwrap();
    let mut session = fipe::session::Session::new(declarations);
    let mut machine = Machine::new(Some(1 << 20));
    let Outcome::Done(setup) = session.line(PROVIDER_METHODS) else {
        panic!("provider admission")
    };
    assert!(setup.diagnostics.is_empty());
    let token = setup.accepted.unwrap();
    let program = check::program(setup.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&program), Outcome::Done(Ok(_))));
    let before: Vec<_> = session.lines().map(str::to_owned).collect();
    let Outcome::Done(query) = session.query(PROVIDER_LINE_MAIN[0]) else {
        panic!("query admission")
    };
    assert!(query.diagnostics.is_empty());
    assert!(query.accepted.is_none());
    assert_external_provider(
        query.typed.as_ref().unwrap(),
        &fipe::resolve::Origin::Line(0),
        PROVIDER_METHODS,
    );
    assert_eq!(
        session.lines().map(str::to_owned).collect::<Vec<_>>(),
        before
    );
    machine.withdraw(
        &session
            .withdraw(token)
            .expect("latest provider is coherently withdrawn"),
    );
    let replacement = PROVIDER_METHODS.replace("U8", "I8");
    assert_eq!(replacement.len(), PROVIDER_METHODS.len());
    let Outcome::Done(setup) = session.line(&replacement) else {
        panic!("replacement admission")
    };
    assert!(setup.diagnostics.is_empty());
    let program = check::program(setup.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&program), Outcome::Done(Ok(_))));
    let Outcome::Done(report) = session.line(PROVIDER_LINE_MAIN[0]) else {
        panic!("replacement caller admission")
    };
    assert!(report.diagnostics.is_empty());
    let typed = report.typed.as_ref().unwrap();
    let contracts: Vec<_> = typed.member_contracts.values().collect();
    assert!(!contracts.is_empty());
    let start = replacement.find("op:").unwrap();
    for contract in contracts {
        assert!(
            matches!(&contract.selected, fipe::typed::Selected::Value { origin: fipe::resolve::Origin::Line(0), site }
            if site.start == start && site.end == start + 2)
        );
        let fipe::types::Type::Function { parameter, result } =
            &contract.callable
        else {
            panic!("replacement callable")
        };
        for ty in [parameter.as_ref(), result.as_ref()] {
            assert!(matches!(ty, fipe::types::Type::Limited { name, .. }
                if matches!(name.as_ref(), fipe::types::Type::Named { name, .. }
                    if name.origin == fipe::resolve::Origin::Prelude && name.name == "I8")));
        }
    }
    compatibility_run(
        &check::program(report.unit.as_ref().unwrap()),
        &mut machine,
        200,
        "I8",
        false,
    );
}
