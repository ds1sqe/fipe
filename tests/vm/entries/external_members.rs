//! Written member boundaries and contracts from external providers.
use super::*;

const WRITTEN_BOUNDARY_METHODS: &str = "pub type M { pub n: Integer }\nimpl M { op: Self -> Integer -> Integer = self => (x => self.n + x), flat: Self -> Integer -> Integer = self x => self.n + x, last: Integer -> Self -> Integer = x self => self.n + x, labeled: (self: Self) -> Integer -> Integer = self => (x => self.n + x), defaulted: Self -> (x: Integer = 3) -> Integer = self (x = 3) => self.n + x }\npub k: Integer -> Integer -> Integer = n => (x => n + x)\npub identity: a -> a -> a = ignored => (x => x)\n";

fn written_boundary_result(expression: &str) {
    let mut declarations = Declarations::new();
    declarations
        .module("methods", WRITTEN_BOUNDARY_METHODS)
        .unwrap();
    let source = format!("use methods\n{expression}\n");
    let module = parse(lex(&source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(1 << 20));
    let Outcome::Done(result) = machine.run(&program) else {
        panic!("written methods execute without a Host callback: {expression}");
    };
    assert_eq!(result.unwrap(), super::Value::Int(10), "{expression}");
}

#[test]
fn external_written_members_preserve_receiver_and_raw_spots() {
    for expression in [
        "(methods.M 7).op 3",
        "get = m => m.op\nf = get (methods.M 7)\nf 3",
        "(methods.M 7).flat 3",
        "(methods.M 7).last 3",
        "(methods.M 7).labeled 3",
        "(methods.M 7).defaulted",
        "f = (methods.M 7).op\nf 3",
    ] {
        written_boundary_result(expression);
    }
}

#[test]
fn external_written_function_keeps_returned_function_boundary() {
    for expression in [
        "methods.k 7 3",
        "f = methods.k 7\nf 3",
        "get = n => methods.k n\nf = get 7\nf 3",
        "methods.identity 0 10",
    ] {
        written_boundary_result(expression);
    }
}

#[test]
fn external_written_receiver_metadata_matches_selected_body() {
    for (member, arity, receiver) in
        [("op", 1, 0), ("flat", 2, 0), ("last", 2, 1)]
    {
        let mut declarations = Declarations::new();
        declarations
            .module("methods", WRITTEN_BOUNDARY_METHODS)
            .unwrap();
        let source = format!("use methods\n(methods.M 7).{member} 3\n");
        let module = parse(lex(&source)).unwrap();
        let resolved =
            fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
        let typed =
            fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
        let start = WRITTEN_BOUNDARY_METHODS
            .find(&format!("{member}:"))
            .unwrap();
        let site = fipe::token::Span {
            start,
            end: start + member.len(),
        };
        let mut matches = 0;
        for (stage, selected) in &typed.selected {
            let fipe::typed::Selected::Value {
                origin,
                site: actual,
            } = selected
            else {
                continue;
            };
            if *origin != fipe::resolve::Origin::Host("methods".into())
                || *actual != site
            {
                continue;
            }
            let Some(bound) = typed.bound.get(stage) else {
                continue;
            };
            assert_eq!(bound.spots.len(), arity, "{member} raw checked spots");
            assert!(
                bound.supplies.iter().any(|(spot, supply)| *spot == receiver
                    && matches!(supply, fipe::typed::Supply::Head(_))),
                "{member} actual receiver supply"
            );
            if member == "op" {
                assert_eq!(
                    bound.applied.len(),
                    1,
                    "argument applies returned function"
                );
            } else {
                assert!(
                    bound.applied.is_empty(),
                    "two-head body binds argument directly"
                );
            }
            matches += 1;
        }
        assert!(
            matches > 0,
            "source-linked selected member has actual Bound metadata"
        );
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let program = check::program(&unit);
        let tables = program.tables.borrow();
        let definitions: Vec<_> = tables
            .definitions
            .iter()
            .enumerate()
            .filter_map(|(index, definition)| {
                (tables.namespaces[definition.namespace] == "methods"
                    && definition.span == site)
                    .then_some(index)
            })
            .collect();
        assert_eq!(definitions.len(), 1, "exact selected source definition");
        let body =
            program.definitions[definitions[0]].expect("written callable body");
        assert_eq!(
            program.bodies[body].arity, arity,
            "selected raw body arity"
        );
    }
}
const PROVIDER_FILE_METHODS: &str = "pub type M { pub n: Integer }\nimpl M { pub op: Self -> U8 -> U8 = self => (x => x) }\npub k: Integer -> U8 -> U8 = self => (x => x)\n";

fn run_external_provider_case(
    program: &fipe::mir::Program,
    machine: &mut Machine,
    argument: i64,
) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
    };
    let mut outcome = machine.run(program);
    let mut calls = Vec::new();
    loop {
        match outcome {
            Outcome::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                let label = {
                    let tables = machine.program().unwrap().tables.borrow();
                    let declaration = &tables.declarations[declaration];
                    assert_eq!(
                        tables.namespaces[declaration.namespace],
                        "host"
                    );
                    declaration.label.clone()
                };
                assert_eq!(arguments, [Value::Unit]);
                assert!(environment.is_empty());
                let reply = match label.as_str() {
                    "after" => 7,
                    "arg" => argument,
                    _ => panic!("unexpected callback"),
                };
                calls.push(label);
                assert!(calls.len() <= 2);
                outcome =
                    machine.reply(program, Reply::Value(Ok(Value::Int(reply))));
            }
            Outcome::Done(result) => {
                assert_eq!(calls, ["after", "arg"]);
                if argument == 3 {
                    assert_eq!(result.unwrap(), Value::Int(3));
                } else {
                    let fault = result
                        .expect_err("300 must not escape returned U8 contract");
                    let Reason::Failed { entry, value } = fault.reason else {
                        panic!("semantic U8 refusal")
                    };
                    assert_eq!(value, "300");
                    let tables = machine.program().unwrap().tables.borrow();
                    let entry = &tables.entries[entry];
                    assert_eq!(entry.label, "U8");
                    let mut pending = vec![&entry.predicate];
                    let mut prelude_test = false;
                    while let Some(predicate) = pending.pop() {
                        match predicate {
                            fipe::hir::Predicate::All(parts)
                            | fipe::hir::Predicate::Any(parts) => {
                                pending.extend(parts);
                            }
                            fipe::hir::Predicate::Not(inner) => {
                                pending.push(inner);
                            }
                            fipe::hir::Predicate::Test { index, .. } => {
                                prelude_test |= tables.namespaces
                                    [tables.tests[*index].namespace]
                                    == "prelude";
                            }
                            _ => {}
                        }
                    }
                    assert!(
                        prelude_test,
                        "actual prelude Test in located U8 entry"
                    );
                }
                return;
            }
            Outcome::Request(_) => panic!("unexpected noncall request"),
        }
    }
}

fn external_provider_module_case(file: bool) {
    for (route, source) in PROVIDER_MAIN.iter().enumerate() {
        for argument in [3, 300] {
            let mut declarations = Declarations::new();
            declarations.module("host", PROVIDER_CALLBACKS).unwrap();
            let mut files = Vec::new();
            let (origin, methods) = if file {
                files.push((
                    "methods".into(),
                    parse(lex(PROVIDER_FILE_METHODS)).unwrap(),
                ));
                (
                    fipe::resolve::Origin::File("methods".into()),
                    PROVIDER_FILE_METHODS,
                )
            } else {
                declarations.module("methods", PROVIDER_METHODS).unwrap();
                (
                    fipe::resolve::Origin::Host("methods".into()),
                    PROVIDER_METHODS,
                )
            };
            let module = parse(lex(source)).unwrap();
            let resolved =
                fipe::resolve::resolve(&module, &declarations, &files).unwrap();
            let typed =
                fipe::infer::infer(&module, &resolved, &declarations, &files)
                    .unwrap();
            if route == 0 {
                assert_external_provider(&typed, &origin, methods);
            }
            let unit = check::check(
                &module,
                &declarations,
                &files,
                check::Options::default(),
            )
            .unwrap();
            let program = check::program(&unit);
            run_external_provider_case(
                &program,
                &mut Machine::new(Some(1 << 20)),
                argument,
            );
            println!(
                "PROVIDER_END file={file} route={route} argument={argument}"
            );
        }
    }
}

#[test]
fn checked_host_member_providers_enforce_returned_u8() {
    external_provider_module_case(false);
}

#[test]
fn checked_file_member_providers_enforce_returned_u8() {
    external_provider_module_case(true);
}

#[test]
fn accepted_line_member_providers_enforce_returned_u8() {
    for (route, source) in PROVIDER_LINE_MAIN.iter().enumerate() {
        for argument in [3, 300] {
            let mut declarations = Declarations::new();
            declarations.module("host", PROVIDER_CALLBACKS).unwrap();
            let mut session = fipe::session::Session::new(declarations);
            let mut machine = Machine::new(Some(1 << 20));
            let Outcome::Done(setup) = session.line(PROVIDER_METHODS) else {
                panic!("setup admission")
            };
            assert!(setup.diagnostics.is_empty());
            assert!(setup.accepted.is_some());
            let program = check::program(&setup.unit.unwrap());
            assert!(matches!(machine.run(&program), Outcome::Done(Ok(_))));
            let Outcome::Done(report) = session.line(source) else {
                panic!("caller admission")
            };
            assert!(report.diagnostics.is_empty());
            assert!(report.accepted.is_some());
            if route == 0 {
                assert_external_provider(
                    report.typed.as_ref().unwrap(),
                    &fipe::resolve::Origin::Line(0),
                    PROVIDER_METHODS,
                );
            }
            let program = check::program(&report.unit.unwrap());
            run_external_provider_case(&program, &mut machine, argument);
            println!("PROVIDER_LINE_END route={route} argument={argument}");
        }
    }
}
