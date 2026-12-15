//! Local and generic predicates in raw host helpers.
use super::*;

#[test]
fn raw_host_helper_local_predicate_refuses_before_after() {
    use fipe::{
        embed::{Reply, Request},
        hir,
        value::Value,
    };
    const HOST: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub helper: Vec<Integer> -> Integer = xs => {\n checked: Nonempty<Integer> = xs\n 0\n}\npub after: Integer -> Integer\n";
    for empty in [true, false] {
        let input = if empty { "[]" } else { "[1]" };
        let source = format!("use host\nhost.after (host.helper {input})\n");
        let mut declarations = Declarations::new();
        declarations.module("host", HOST).unwrap();
        let module = parse(lex(&source)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let program = check::program(&unit);
        let mut machine = Machine::new(Some(100_000));
        let outcome = machine.run(&program);
        if empty {
            let Outcome::Done(Err(fault)) = outcome else {
                panic!("invalid input must fail before after: {outcome:?}")
            };
            let Reason::Failed { entry, .. } = fault.reason else {
                panic!("actual Nonempty refusal: {fault:?}")
            };
            let joined = machine.program().unwrap();
            let tables = joined.tables.borrow();
            let tests: Vec<_> = tables
                .tests
                .iter()
                .enumerate()
                .filter_map(|(index, test)| {
                    (tables.namespaces[test.namespace] == "host"
                        && HOST.get(test.span.start..test.span.end)
                            == Some("self.len > 0"))
                    .then_some(index)
                })
                .collect();
            assert_eq!(tests.len(), 1);
            let mut predicates = vec![&tables.entries[entry].predicate];
            let mut same_test = false;
            while let Some(predicate) = predicates.pop() {
                match predicate {
                    hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                        predicates.extend(parts);
                    }
                    hir::Predicate::Not(inner) => predicates.push(inner),
                    hir::Predicate::Function { parameter, result } => {
                        predicates.push(result);
                        predicates.push(parameter);
                    }
                    hir::Predicate::Test { index, .. } => {
                        same_test |= *index == tests[0];
                    }
                    hir::Predicate::Nonzero { .. } => {}
                }
            }
            assert!(
                same_test,
                "failure names the actual supplied Nonempty test"
            );
        } else {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("healthy helper reaches after: {outcome:?}")
            };
            {
                let tables = machine.program().unwrap().tables.borrow();
                let declared = &tables.declarations[declaration];
                assert_eq!(tables.namespaces[declared.namespace], "host");
                assert_eq!(declared.label, "after");
            }
            assert_eq!(arguments, [Value::Int(0)]);
            assert_eq!(
                machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
                Outcome::Done(Ok(Value::Int(7)))
            );
        }
    }
}
#[test]
fn raw_host_generic_helper_predicate_stays_inside_its_body() {
    use fipe::{
        embed::{Reply, Request},
        hir,
        value::Value,
    };
    const HOST: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub helper: Vec<a> -> Integer = xs => {\n checked: Nonempty<a> = xs\n 0\n}\npub after: Integer -> Integer\n";
    for empty in [true, false] {
        let input = if empty { "[]" } else { "[1]" };
        let source = format!("use host\nhost.after (host.helper {input})\n");
        let mut declarations = Declarations::new();
        declarations.module("host", HOST).unwrap();
        let module = parse(lex(&source)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let program = check::program(&unit);
        let mut machine = Machine::new(Some(100_000));
        let outcome = machine.run(&program);
        if empty {
            let Outcome::Done(Err(fault)) = outcome else {
                panic!("invalid input must fail before after: {outcome:?}")
            };
            let Reason::Failed { entry, .. } = fault.reason else {
                panic!("actual Nonempty refusal: {fault:?}")
            };
            let joined = machine.program().unwrap();
            let tables = joined.tables.borrow();
            assert_eq!(
                tables.namespaces[fault.namespace], "host",
                "the helper body owns its refusal"
            );
            assert_eq!(
                HOST.get(fault.span.start..fault.span.end),
                Some("xs"),
                "the checked helper input is the failing expression"
            );
            let tests: Vec<_> = tables
                .tests
                .iter()
                .enumerate()
                .filter_map(|(index, test)| {
                    (tables.namespaces[test.namespace] == "host"
                        && HOST.get(test.span.start..test.span.end)
                            == Some("self.len > 0"))
                    .then_some(index)
                })
                .collect();
            assert_eq!(tests.len(), 1);
            let mut predicates = vec![&tables.entries[entry].predicate];
            let mut same_test = false;
            while let Some(predicate) = predicates.pop() {
                match predicate {
                    hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                        predicates.extend(parts);
                    }
                    hir::Predicate::Not(inner) => predicates.push(inner),
                    hir::Predicate::Function { parameter, result } => {
                        predicates.push(result);
                        predicates.push(parameter);
                    }
                    hir::Predicate::Test { index, .. } => {
                        same_test |= *index == tests[0];
                    }
                    hir::Predicate::Nonzero { .. } => {}
                }
            }
            assert!(
                same_test,
                "failure names the actual supplied Nonempty test"
            );
        } else {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("healthy helper reaches after: {outcome:?}")
            };
            {
                let tables = machine.program().unwrap().tables.borrow();
                let declared = &tables.declarations[declaration];
                assert_eq!(tables.namespaces[declared.namespace], "host");
                assert_eq!(declared.label, "after");
            }
            assert_eq!(arguments, [Value::Int(0)]);
            assert_eq!(
                machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
                Outcome::Done(Ok(Value::Int(7)))
            );
        }
    }
}
