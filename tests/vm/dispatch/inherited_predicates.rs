//! Inherited predicates for nominal arguments and aliases.
use super::*;

#[test]
fn inherited_foreign_predicates_keep_actual_nominal_arguments_before_effects() {
    const SOURCE: &str = "use host\ntype Box { n: Integer }\nother = host.Box \"host\"\nxs: host.Derived<Box> = host.items (Box 7)\nhost.after xs\n";
    assert_inherited_nominal_runtime(SOURCE, false);
}

#[test]
fn local_alias_discovers_inherited_predicates_before_later_effects() {
    const SOURCE: &str = "use host\ntype Box { n: Integer }\nother = host.Box \"host\"\ntype Alias<T>: host.Derived<T> where self.len < 4\nxs: Alias<Box> = host.items (Box 7)\nhost.after xs\n";
    assert_inherited_nominal_runtime(SOURCE, true);
}

fn assert_inherited_nominal_runtime(source: &str, local_alias: bool) {
    use fipe::{check, decl::Declarations, lex::lex, parse::parse};
    const HOST: &str = "pub type Box { pub tag: String }\npub type Base<T>: Vec<T> where self.len > 0\npub type Derived<T>: Base<T> where self.len < 3\npub items: a -> Vec<a>\npub after: Vec<a> -> Integer\n";

    let mut declarations = Declarations::new();
    declarations
        .module("host", HOST)
        .expect("inherited Host limits");
    let module = parse(lex(source)).expect("caller nominal");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("checked inherited limits");
    let program = check::program(&unit);
    let (base, derived, local_box) = {
        let tables = program.tables.borrow();
        let host = tables
            .namespaces
            .iter()
            .position(|name| name == "host")
            .unwrap();
        let main = tables
            .namespaces
            .iter()
            .position(|name| name == "main")
            .unwrap();
        if local_alias {
            let own = tables
                .tests
                .iter()
                .filter(|test| {
                    test.namespace == main
                        && source.get(test.span.start..test.span.end)
                            == Some("self.len < 4")
                })
                .count();
            assert_eq!(own, 1, "local predicate is registered exactly once");
        }
        let test = |text: &str| {
            tables
                .tests
                .iter()
                .position(|test| {
                    test.namespace == host
                        && HOST.get(test.span.start..test.span.end)
                            == Some(text)
                })
                .expect("actual checked test")
        };
        (
            test("self.len > 0"),
            test("self.len < 3"),
            tables
                .meanings
                .iter()
                .position(|meaning| {
                    meaning.namespace == main && meaning.label == "Box"
                })
                .unwrap(),
        )
    };
    assert_inherited_program_runtime(
        &program,
        &[],
        base,
        derived,
        local_box,
        None,
    );
}

fn observe_inherited_witness_frames(
    machine: &fipe::vm::Machine,
    base: usize,
    derived: usize,
    local_box: usize,
    own: Option<usize>,
    visited: &mut Vec<usize>,
    own_seen: &mut bool,
) {
    use fipe::{hir, vm::Frame};
    let joined = machine.program().expect("joined runtime tests");
    for frame in machine.frames() {
        let Frame::Body(frame) = frame else { continue };
        if own.is_some_and(|test| joined.tests[test] == Some(frame.body)) {
            assert_eq!(
                frame.meanings,
                [hir::Type::Meaning {
                    index: local_box,
                    arguments: vec![]
                }],
                "canonical File/Line predicate uses actual caller Box"
            );
            *own_seen = true;
        }
        for test in [base, derived] {
            if joined.tests[test] == Some(frame.body) {
                assert_eq!(
                    frame.meanings,
                    [hir::Type::Meaning {
                        index: local_box,
                        arguments: vec![]
                    }]
                );
                if !visited.contains(&test) {
                    visited.push(test);
                }
            }
        }
    }
}

fn assert_inherited_verdict(
    result: &Result<fipe::value::Value, fipe::vm::Fault>,
    nonempty: bool,
    calls: &[String],
    visited: &[usize],
    base: usize,
    own_seen: bool,
) {
    use fipe::value::{Reason, Value};
    if nonempty {
        assert_eq!(calls, ["items", "after"]);
        assert_eq!(result, &Ok(Value::Int(7)));
    } else {
        assert!(!own_seen, "Base rejects before own predicate");
        assert_eq!(calls, ["items"]);
        assert_eq!(
            visited,
            [base],
            "only the inherited Base test executes before refusal"
        );
        assert!(
            matches!(
                result,
                Err(fipe::vm::Fault {
                    reason: Reason::Failed { .. },
                    ..
                })
            ),
            "inherited Base refusal: {result:?}"
        );
    }
}

fn assert_inherited_program_runtime(
    program: &fipe::mir::Program,
    prefix: &[fipe::mir::Program],
    base: usize,
    derived: usize,
    local_box: usize,
    own: Option<usize>,
) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
        vm::{Machine, Stop},
    };
    for nonempty in [true, false] {
        let mut machine = Machine::new(Some(100_000));
        for initial in prefix {
            assert!(
                matches!(
                    machine.run(initial),
                    fipe::embed::Outcome::Done(Ok(_))
                ),
                "accepted alias declaration has no runtime requests"
            );
        }
        machine.begin(program);
        let mut visited = Vec::new();
        let mut own_seen = false;
        let mut calls = Vec::new();
        let mut finished = false;
        for _ in 0..10_000 {
            match machine.next_stop() {
                Stop::Before(_) => {
                    observe_inherited_witness_frames(
                        &machine,
                        base,
                        derived,
                        local_box,
                        own,
                        &mut visited,
                        &mut own_seen,
                    );
                }
                Stop::After(_, _) => (),
                Stop::Request(Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    let label = program.tables.borrow().declarations
                        [declaration]
                        .label
                        .clone();
                    let reply = match label.as_str() {
                        "items" => {
                            assert!(calls.is_empty());
                            let [value @ Value::Record(item)] =
                                arguments.as_slice()
                            else {
                                panic!("genuine script-created Box")
                            };
                            assert_eq!(item.meaning, local_box);
                            assert_eq!(item.fields, [Value::Int(7)]);
                            Value::seq(if nonempty {
                                vec![value.clone()]
                            } else {
                                vec![]
                            })
                        }
                        "after" => {
                            assert!(
                                nonempty,
                                "empty Base must refuse before after"
                            );
                            assert_eq!(calls, ["items"]);
                            assert_eq!(visited, [base, derived]);
                            assert!(
                                own.is_none() || own_seen,
                                "own predicate executes before after"
                            );
                            let [Value::Seq(values)] = arguments.as_slice()
                            else {
                                panic!("checked sequence")
                            };
                            let [Value::Record(item)] = values.as_slice()
                            else {
                                panic!("returned Box")
                            };
                            assert_eq!(item.meaning, local_box);
                            assert_eq!(item.fields, [Value::Int(7)]);
                            Value::Int(7)
                        }
                        _ => panic!("unexpected Host call {label}"),
                    };
                    calls.push(label);
                    machine.answer(Reply::Value(Ok(reply)));
                }
                Stop::Done(result) => {
                    assert_inherited_verdict(
                        &result, nonempty, &calls, &visited, base, own_seen,
                    );
                    finished = true;
                    break;
                }
                stop @ Stop::Request(_) => panic!("unexpected stop {stop:?}"),
            }
        }
        assert!(finished, "finite stepped proof must finish");
    }
}

#[test]
fn inherited_entries_preserve_nongeneric_gates_and_known_refusals() {
    assert_eq!(shown("type Small: Integer where self < 8\n3 | Small"), "3");
    assert_eq!(shown("type Small: Integer where self < 8\nf: Integer -> Small = n => n | Small\nf 3"), "3");
    let source = "type Small: Integer where self < 8\nx: Small = 9\nx";
    let module = fipe::parse::parse(fipe::lex::lex(source))
        .expect("valid static limit source");
    assert!(
        fipe::check::check(
            &module,
            &fipe::decl::Declarations::new(),
            &[],
            fipe::check::Options::default()
        )
        .is_err(),
        "known false limit remains a checker refusal"
    );
}

#[test]
fn file_and_accepted_line_aliases_discover_inherited_predicates_once() {
    assert_file_and_line_aliases(&[true, false]);
}

#[test]
fn accepted_line_alias_discovers_inherited_predicates_independently() {
    assert_file_and_line_aliases(&[false]);
}

fn load_inherited_alias_use(
    session: &mut fipe::session::Session,
    source: &str,
    file: bool,
    library: &str,
) -> fipe::session::Report {
    use fipe::embed::{Outcome, Reply, Request};
    match session.line(source) {
        Outcome::Request(Request::File { stem }) => {
            assert!(file);
            assert_eq!(stem, "foreign");
            let Outcome::Done(report) =
                session.reply(Reply::File(Some(library.into())))
            else {
                panic!("one public file reply completes loading")
            };
            report
        }
        Outcome::Done(report) => {
            assert!(!file, "File control must actually request its source");
            report
        }
        other @ Outcome::Request(_) => {
            panic!("unexpected Session outcome: {other:?}")
        }
    }
}

fn assert_file_and_line_aliases(routes: &[bool]) {
    use fipe::{check, decl::Declarations, embed::Outcome, session::Session};
    const HOST: &str = "pub type Box { pub tag: String }\npub type Base<T>: Vec<T> where self.len > 0\npub type Derived<T>: Base<T> where self.len < 3\npub items: a -> Vec<a>\npub after: Vec<a> -> Integer\n";
    const LIBRARY: &str =
        "use host\npub type Alias<T>: host.Derived<T> where self.len < 4\n";
    for &file in routes {
        let mut declarations = Declarations::new();
        declarations
            .module("host", HOST)
            .expect("inherited Host predicates");
        let mut session = Session::new(declarations);
        let mut prefix = Vec::new();
        let alias = if file { "foreign.Alias" } else { "Alias" };
        if !file {
            let Outcome::Done(report) = session.line(LIBRARY) else {
                panic!("accepted alias line does not load a file")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            assert!(report.accepted.is_some());
            prefix.push(check::program(&report.unit.expect("alias line unit")));
        }
        let source = format!("use host{}\ntype Box {{ n: Integer }}\nother = host.Box \"host\"\nxs: {alias}<Box> = host.items (Box 7)\nhost.after xs\n", if file { " foreign" } else { "" });
        let report =
            load_inherited_alias_use(&mut session, &source, file, LIBRARY);
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert!(report.accepted.is_some());
        let program = check::program(
            &report.unit.expect("alias use emits executable unit"),
        );
        let (base, derived, local_box, own) = {
            let tables = program.tables.borrow();
            let host = tables
                .namespaces
                .iter()
                .position(|name| name == "host")
                .unwrap();
            let test = |text: &str| {
                tables
                    .tests
                    .iter()
                    .position(|test| {
                        test.namespace == host
                            && HOST.get(test.span.start..test.span.end)
                                == Some(text)
                    })
                    .expect("inherited supplied test is retained")
            };
            let own: Vec<_> = tables
                .tests
                .iter()
                .filter(|test| {
                    test.namespace != host
                        && LIBRARY.get(test.span.start..test.span.end)
                            == Some("self.len < 4")
                })
                .collect();
            assert_eq!(own.len(), 1, "File/Line predicate retains exactly one canonical registration");
            let namespace = &tables.namespaces[own[0].namespace];
            assert_eq!(namespace, if file { "foreign" } else { "line 1" });
            let local_box = tables
                .meanings
                .iter()
                .position(|meaning| {
                    meaning.label == "Box" && meaning.namespace != host
                })
                .expect("genuine caller Box");
            (
                test("self.len > 0"),
                test("self.len < 3"),
                local_box,
                tables
                    .tests
                    .iter()
                    .position(|test| std::ptr::eq(test, own[0]))
                    .unwrap(),
            )
        };
        assert_inherited_program_runtime(
            &program,
            &prefix,
            base,
            derived,
            local_box,
            Some(own),
        );
    }
}

fn local_inherited_test_identities(
    unit: &fipe::hir::Unit,
    program: &fipe::mir::Program,
    source: &str,
) -> (usize, usize, usize, Vec<fipe::hir::Type>) {
    use fipe::hir;
    let tables = program.tables.borrow();
    let host = tables
        .namespaces
        .iter()
        .position(|name| name == "host")
        .unwrap();
    let main = tables
        .namespaces
        .iter()
        .position(|name| name == "main")
        .unwrap();
    let host_box = tables
        .meanings
        .iter()
        .position(|meaning| meaning.namespace == host && meaning.label == "Box")
        .unwrap();
    let main_box = tables
        .meanings
        .iter()
        .position(|meaning| meaning.namespace == main && meaning.label == "Box")
        .unwrap();
    assert_ne!(host_box, main_box);
    let test = |text: &str| {
        tables
            .tests
            .iter()
            .position(|test| {
                test.namespace == main
                    && source.get(test.span.start..test.span.end) == Some(text)
            })
            .expect("actual local test")
    };
    let base = test("self.len > 0");
    let derived = test("self.len < 3");
    let expected = vec![hir::Type::Meaning {
        index: host_box,
        arguments: vec![],
    }];
    let mut leaves = Vec::new();
    for entry in &unit.plan {
        let mut pending = vec![&entry.predicate];
        while let Some(predicate) = pending.pop() {
            match predicate {
                hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                    pending.extend(parts);
                }
                hir::Predicate::Not(inner) => pending.push(inner),
                hir::Predicate::Test { index, meanings }
                    if [base, derived].contains(index) =>
                {
                    assert_eq!(meanings, &expected, "every local inherited/own leaf uses Host Box, never shadow main Box or prelude.T");
                    leaves.push(*index);
                }
                _ => (),
            }
        }
    }
    assert!(leaves.contains(&base) && leaves.contains(&derived));
    drop(tables);
    (base, derived, host_box, expected)
}

fn observe_host_nominal_tests(
    machine: &fipe::vm::Machine,
    tests: [usize; 2],
    expected: &[fipe::hir::Type],
    visited: &mut Vec<usize>,
) {
    use fipe::vm::Frame;
    let [base, derived] = tests;
    let joined = machine.program().expect("authoritative joined test bodies");
    for frame in machine.frames() {
        let Frame::Body(frame) = frame else { continue };
        for test in [base, derived] {
            if joined.tests[test] == Some(frame.body) {
                assert_eq!(
                    frame.meanings.as_slice(),
                    expected,
                    "actual local predicate receives Host nominal witness"
                );
                if !visited.contains(&test) {
                    visited.push(test);
                }
            }
        }
    }
}

fn assert_host_nominal_verdict(
    result: &Result<fipe::value::Value, fipe::vm::Fault>,
    nonempty: bool,
    calls: &[String],
    visited: &[usize],
    tests: [usize; 2],
) {
    use fipe::value::{Reason, Value};
    let [base, derived] = tests;
    if nonempty {
        assert_eq!(calls, ["items", "after"]);
        assert_eq!(visited, [base, derived]);
        assert_eq!(result, &Ok(Value::Int(7)));
    } else {
        assert_eq!(calls, ["items"]);
        assert_eq!(visited, [base]);
        assert!(
            matches!(
                result,
                Err(fipe::vm::Fault {
                    reason: Reason::Failed { .. },
                    ..
                })
            ),
            "Base refusal: {result:?}"
        );
    }
}

fn assert_returned_host_nominal_box(
    arguments: &[fipe::value::Value],
    host_box: usize,
) {
    use fipe::value::Value;
    let [Value::Seq(values)] = arguments else {
        panic!("checked sequence")
    };
    let [Value::Record(item)] = values.as_slice() else {
        panic!("returned Host Box")
    };
    assert_eq!(item.meaning, host_box);
    assert_eq!(item.fields, [Value::text("word")]);
}

#[test]
fn local_inherited_predicates_keep_host_nominal_arguments_before_effects() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Reply, Request},
        lex::lex,
        parse::parse,
        value::Value,
        vm::{Machine, Stop},
    };
    const HOST: &str = "pub type Box { pub tag: String }\npub items: a -> Vec<a>\npub after: Vec<a> -> Integer\n";
    const SOURCE: &str = "use host\ntype Box { n: Integer }\nshadow = Box 7\ntype Base<T>: Vec<T> where self.len > 0\ntype Derived<T>: Base<T> where self.len < 3\nxs: Derived<host.Box> = host.items (host.Box \"word\")\nhost.after xs\n";
    let mut declarations = Declarations::new();
    declarations
        .module("host", HOST)
        .expect("Host argument type");
    let module = parse(lex(SOURCE)).expect("local inherited declarations");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("local Base/Derived with actual Host Box");
    let program = check::program(&unit);
    let (base, derived, host_box, expected) =
        local_inherited_test_identities(&unit, &program, SOURCE);
    for nonempty in [true, false] {
        let mut machine = Machine::new(Some(100_000));
        machine.begin(&program);
        let mut visited = Vec::new();
        let mut calls = Vec::new();
        let mut finished = false;
        for _ in 0..10_000 {
            match machine.next_stop() {
                Stop::Before(_) => {
                    observe_host_nominal_tests(
                        &machine,
                        [base, derived],
                        &expected,
                        &mut visited,
                    );
                }
                Stop::After(_, _) => (),
                Stop::Request(Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    let label = program.tables.borrow().declarations
                        [declaration]
                        .label
                        .clone();
                    let reply = match label.as_str() {
                        "items" => {
                            assert!(calls.is_empty());
                            let [value @ Value::Record(item)] =
                                arguments.as_slice()
                            else {
                                panic!("actual checked Host Box argument")
                            };
                            assert_eq!(item.meaning, host_box);
                            assert_eq!(item.fields, [Value::text("word")]);
                            Value::seq(if nonempty {
                                vec![value.clone()]
                            } else {
                                vec![]
                            })
                        }
                        "after" => {
                            assert!(
                                nonempty,
                                "empty Base refuses before after"
                            );
                            assert_eq!(calls, ["items"]);
                            assert_eq!(visited, [base, derived]);
                            assert_returned_host_nominal_box(
                                &arguments, host_box,
                            );
                            Value::Int(7)
                        }
                        _ => panic!("unexpected Host effect {label}"),
                    };
                    calls.push(label);
                    machine.answer(Reply::Value(Ok(reply)));
                }
                Stop::Done(result) => {
                    assert_host_nominal_verdict(
                        &result,
                        nonempty,
                        &calls,
                        &visited,
                        [base, derived],
                    );
                    finished = true;
                    break;
                }
                stop @ Stop::Request(_) => panic!("unexpected stop {stop:?}"),
            }
        }
        assert!(finished, "bounded stepped proof terminates");
    }
}
