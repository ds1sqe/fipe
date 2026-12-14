use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, CheckedReport, CheckedSession,
        Entry, Executable, Invocation, Limits as InterfaceLimits, PrepareError,
        ProducerLimits, Profile, ProfileLimits, RunError, RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    hir::Tables,
    lex::lex,
    library::{self, env, BindingError, Error, Limits, Prepared, Source},
    mir::Program,
    parse::parse,
    session::Session,
    value::{Prelude, Record, Value},
    vm::Machine,
};
use std::rc::Rc;

const LIMITS: Limits = Limits {
    modules: 3,
    source_bytes: 65536,
};
const FUEL: Option<u64> = Some(10_000_000);
const MEMBERS: [&str; 4] = ["args", "get", "vars", "cwd"];

fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    for &(name, text) in env::DECLARATIONS {
        declarations.module(name, text).unwrap();
    }
    declarations
}

fn prepared() -> Prepared {
    library::prepare_bound(
        env::SOURCES,
        &["std"],
        &declarations(),
        LIMITS,
        env::BINDINGS,
    )
    .unwrap()
}

fn path_free() -> Prepared {
    library::prepare_bound(
        env::SOURCES_NO_CWD,
        &["std"],
        &declarations(),
        LIMITS,
        &[],
    )
    .unwrap()
}

fn script(text: &str, input: &Prepared) -> CheckedReport {
    Executable::check_prepared_script(
        text,
        "main",
        vec![],
        input,
        check::Options::default(),
        InterfaceLimits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

#[test]
fn preparation_requires_environment_then_selects_the_exact_bound_closure() {
    assert_eq!(env::DECLARATIONS.len(), 1);
    assert_eq!(env::DECLARATIONS[0].0, "environment");
    let prepare = |decls: &Declarations| {
        library::prepare_bound(
            env::SOURCES,
            &["std"],
            decls,
            LIMITS,
            env::BINDINGS,
        )
    };
    assert_eq!(
        prepare(&Declarations::new()).unwrap_err(),
        Error::Missing("environment".into())
    );
    let input = prepared();
    assert_eq!(
        input.sources().map(|(name, _)| name).collect::<Vec<_>>(),
        ["std.path", "std.env", "std"]
    );
    for (name, deps) in [
        ("std", &["std.path", "std.env"][..]),
        ("std.env", &["std.path"]),
        ("std.path", &[]),
    ] {
        assert_eq!(input.dependencies(name).unwrap().collect::<Vec<_>>(), deps);
    }
    assert_eq!(
        input
            .bindings()
            .map(|b| (b.owner, b.local, b.target))
            .collect::<Vec<_>>(),
        [("std.env", "path", "std.path")]
    );

    let mut decls = declarations();
    decls.module("path", "pub x: Integer").unwrap();
    assert_eq!(
        prepare(&decls).unwrap_err(),
        Error::Binding {
            owner: "std.env".into(),
            local: "path".into(),
            target: "std.path".into(),
            reason: BindingError::Collision,
        }
    );
    assert!(matches!(
        Executable::check_prepared_script(
            "use std.env",
            "main",
            vec![("std.env".into(), "pub x = 1".into())],
            &input,
            check::Options::default(),
            InterfaceLimits::default(),
            ProducerLimits::default(),
        ),
        Err(PrepareError::InvalidSource { .. })
    ));
}

#[test]
fn preparation_and_checking_leave_module_initializers_for_execution() {
    let mut sources = env::SOURCES.to_vec();
    let root = sources.iter_mut().find(|s| s.name == "std").unwrap();
    let text = format!("{}\npub initial = env.args ()", root.text);
    root.text = &text;
    let input = library::prepare_bound(
        &sources,
        &["std"],
        &declarations(),
        LIMITS,
        env::BINDINGS,
    )
    .unwrap();
    let main = "use std\nstd.initial";
    let module = parse(lex(main)).unwrap();
    let unit = check::check_prepared_at(
        &module,
        &input,
        check::Options::default(),
        None,
    )
    .unwrap();
    let report = script(main, &input);
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );

    // Both checkers returned without servicing the initializer. Running it
    // still owes the original args call on each machine.
    let program = check::program(&unit);
    let mut host = Host::default();
    legacy_run(&mut Machine::new(FUEL), &mut host, &program);
    assert_eq!(host.calls, ["args"]);
    let mut host = Host::default();
    checked_run(
        &mut CheckedMachine::new(profile(&["args"]), FUEL),
        &mut host,
        report,
        main,
    );
    assert_eq!(host.calls, ["args"]);
}

#[test]
fn sibling_import_needs_its_owner_local_binding() {
    let decls = declarations();
    let prepare = |sources: &[Source<'_>]| {
        library::prepare_bound(sources, &["std"], &decls, LIMITS, &[])
    };
    assert_eq!(
        prepare(env::SOURCES).unwrap_err(),
        Error::Missing("path".into())
    );

    let raw = env::ENV.text.replacen("use path\n", "use std.path\n", 1);
    let mut sources = env::SOURCES.to_vec();
    let index = sources.iter().position(|s| s.name == "std.env").unwrap();
    sources[index].text = &raw;
    assert_eq!(
        prepare(&sources).unwrap_err(),
        Error::Dependencies {
            name: "std.env".into(),
            declared: vec!["std.path".into()],
            actual: vec!["std".into()],
        }
    );
    sources[index].dependencies = &["std"];
    assert_eq!(prepare(&sources).unwrap_err(), Error::Cycle("std".into()));
}

#[derive(Default)]
struct Host {
    calls: Vec<String>,
    cwd_calls: usize,
}

impl Host {
    fn reply(
        &mut self,
        tables: &Tables,
        declaration: usize,
        args: &[Value],
    ) -> Reply {
        let member = &tables.declarations[declaration];
        assert_eq!(tables.namespaces[member.namespace], "environment");
        self.calls.push(member.label.clone());
        let p = Prelude::new(tables);
        let value = match member.label.as_str() {
            "args" => p.ok(Value::seq(vec![Value::text("input.csv")])),
            "get" => {
                assert_eq!(args, &[Value::text("KEY")]);
                p.ok(p.just(Value::text("")))
            }
            "vars" => p.ok(Value::seq(vec![Value::Tuple(Rc::new(vec![
                Value::text("KEY"),
                Value::text(""),
            ]))])),
            "cwd" => {
                self.cwd_calls += 1;
                match self.cwd_calls {
                    1 => p.ok(Value::text("a/./b")),
                    2 => p.ok(Value::text("a\0b")),
                    3 => p.ok(Value::text(&"x".repeat(4097))),
                    4 => {
                        let (meaning, error) = tables
                            .meanings
                            .iter()
                            .enumerate()
                            .find(|(_, m)| {
                                m.namespace == member.namespace
                                    && m.label == "Error"
                            })
                            .unwrap();
                        let constructor = error
                            .constructors
                            .iter()
                            .position(|c| c.label == "Denied")
                            .unwrap();
                        p.err(Value::Record(Rc::new(Record {
                            meaning,
                            constructor,
                            fields: vec![],
                        })))
                    }
                    _ => panic!("unexpected extra cwd call"),
                }
            }
            other => panic!("unexpected environment member {other}"),
        };
        Reply::Value(Ok(value))
    }
}

fn profile(installed: &[&str]) -> Rc<Profile<'static, Host, Reply>> {
    let checked_declarations = CheckedDeclarations::check(
        &declarations(),
        &[],
        InterfaceLimits::default(),
    )
    .unwrap();
    let entries = installed
        .iter()
        .map(|name| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|m| m.member.name == *name)
                .unwrap();
            Entry::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Value,
                |host: &mut Host, call: Invocation<'_>| {
                    host.reply(
                        call.tables(),
                        call.declaration(),
                        call.arguments(),
                    )
                },
            )
        })
        .collect();
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    )
}

fn done<T>(outcome: Outcome<T>) -> T {
    match outcome {
        Outcome::Done(result) => result,
        Outcome::Request(request) => panic!("unexpected {request:?}"),
    }
}

fn legacy_run(
    machine: &mut Machine,
    host: &mut Host,
    program: &Program,
) -> Value {
    assert!(!program.tables.borrow().has_resources);
    let mut outcome = machine.run(program);
    while let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    {
        let reply =
            host.reply(&program.tables.borrow(), declaration, &arguments);
        outcome = machine.reply(program, reply);
    }
    done(outcome).unwrap()
}

fn checked_run(
    machine: &mut CheckedMachine<'static, Host, Reply>,
    host: &mut Host,
    report: CheckedReport,
    text: &str,
) -> Value {
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let limits = RunLimits::default();
    let mut outcome = machine
        .run(&report.into_executable().unwrap(), limits)
        .unwrap_or_else(|e| panic!("{text}: {e:?}"));
    while let Outcome::Request(Request::Call { .. }) = outcome {
        let (id, reply) = machine.dispatch(host, limits).unwrap().into_parts();
        outcome = machine.reply(&id, reply, limits).unwrap();
    }
    done(outcome).unwrap()
}

// Compare both the final value and the exact provider trace on each route.
fn four_paths(
    input: &Prepared,
    entries: &[&str],
    installed: &[&str],
    calls: &[&str],
    expected: &Value,
) {
    let text = entries.join("\n");
    let module = parse(lex(&text)).unwrap();
    let unit = check::check_prepared_at(
        &module,
        input,
        check::Options::default(),
        None,
    )
    .unwrap();
    let profile = profile(installed);
    let assert_result = |host: &Host, value| {
        assert_eq!(&value, expected);
        assert_eq!(host.calls, calls);
    };
    let mut host = Host::default();
    let value =
        legacy_run(&mut Machine::new(FUEL), &mut host, &check::program(&unit));
    assert_result(&host, value);
    let mut host = Host::default();
    let value = checked_run(
        &mut CheckedMachine::new(Rc::clone(&profile), FUEL),
        &mut host,
        script(&text, input),
        &text,
    );
    assert_result(&host, value);

    let mut session = Session::with_prepared(input.clone());
    let mut checked = CheckedSession::with_prepared(
        input.clone(),
        check::Options::default(),
        InterfaceLimits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = Machine::new(FUEL);
    let mut guarded = CheckedMachine::new(profile, FUEL);
    let mut legacy_host = Host::default();
    let mut checked_host = Host::default();
    for (i, entry) in entries.iter().enumerate() {
        let report = done(session.line(entry));
        assert!(
            report.diagnostics.is_empty(),
            "{entry}: {:?}",
            report.diagnostics
        );
        let value = legacy_run(
            &mut machine,
            &mut legacy_host,
            &check::program(report.unit.as_ref().unwrap()),
        );
        let checked_value = checked_run(
            &mut guarded,
            &mut checked_host,
            done(checked.line(entry)).unwrap(),
            entry,
        );
        if i + 1 == entries.len() {
            assert_result(&legacy_host, value);
            assert_result(&checked_host, checked_value);
        }
    }
}

const READS: &str =
    r#"[show (env.args ()), show (env.get "KEY"), show (env.vars ())]"#;
const READ_RESULTS: [&str; 3] = [
    r#"Ok ["input.csv"]"#,
    r#"Ok (Just "")"#,
    r#"Ok [("KEY", "")]"#,
];

fn strings(items: &[&str]) -> Value {
    Value::seq(items.iter().map(|s| Value::text(s)).collect())
}

#[test]
fn all_members_and_cwd_results_reach_the_original_types_on_four_paths() {
    four_paths(
        &prepared(),
        &[
            "use std.env",
            "use std.path as p",
            "use std",
            "use environment",
            "working: () -> Result<p.Path, environment.Error> = _ => env.cwd ()",
            &format!("reads = {READS}"),
            r#"original = working () | { Ok path => (std.path.text path, p.components path), Err _ => fault "cwd failed" }"#,
            "errors = [show (working ()), show (working ()), show (working ())]",
            "(reads, original, errors)",
        ],
        &MEMBERS,
        &["args", "get", "vars", "cwd", "cwd", "cwd", "cwd"],
        &Value::Tuple(Rc::new(vec![
            strings(&READ_RESULTS),
            Value::Tuple(Rc::new(vec![Value::text("a/./b"), strings(&["a", ".", "b"])])),
            strings(&["Err InvalidPath", "Err LimitExceeded", "Err Denied"]),
        ])),
    );
}

#[test]
fn path_free_facade_exposes_only_the_three_reads_and_original_errors() {
    let input = path_free();
    assert_eq!(
        input.sources().map(|(name, _)| name).collect::<Vec<_>>(),
        ["std.env", "std"]
    );
    assert_eq!(input.dependencies("std.env").unwrap().count(), 0);
    assert_eq!(input.bindings().count(), 0);
    for text in ["use std.env\nenv.cwd ()", "use std.path"] {
        assert!(!script(text, &input).diagnostics().is_empty(), "{text}");
    }
    four_paths(
        &input,
        &[&format!("use std.env\n{READS}")],
        &MEMBERS[..3],
        &MEMBERS[..3],
        &strings(&READ_RESULTS),
    );
}

#[test]
fn fresh_checked_session_runs_a_standalone_path_free_import() {
    // An import-only first entry over pure re-exports has an empty module
    // initializer at the placeholder node 0, which admission exempts.
    let mut session = CheckedSession::with_prepared(
        path_free(),
        check::Options::default(),
        InterfaceLimits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let report = done(session.line("use std.env")).unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let mut machine = CheckedMachine::new(profile(&[]), FUEL);
    assert!(matches!(
        machine.run(report.executable().unwrap(), RunLimits::default()),
        Ok(Outcome::Done(Ok(Value::Unit)))
    ));
}

#[test]
fn checked_script_runs_a_lone_path_free_import() {
    let report = script("use std.env", &path_free());
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let mut machine = CheckedMachine::new(profile(&[]), FUEL);
    assert!(matches!(
        machine.run(report.executable().unwrap(), RunLimits::default()),
        Ok(Outcome::Done(Ok(Value::Unit)))
    ));
}

#[test]
fn constructors_keep_host_identity_without_handlers() {
    let cases = [
        "Unavailable",
        "Denied",
        "InvalidName",
        "InvalidText",
        "InvalidPath",
        "LimitExceeded",
        "ProviderFailure",
    ];
    let arms = cases
        .iter()
        .enumerate()
        .map(|(i, c)| format!("env.{c} => {i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let values = ["env", "environment"]
        .into_iter()
        .flat_map(|module| cases.map(|c| format!("code {module}.{c}")))
        .collect::<Vec<_>>()
        .join(", ");
    let entries = [
        "use std.env",
        "use environment",
        &format!("code: env.Error -> Integer = {{ {arms} }}"),
        &format!("[{values}]"),
    ];
    let expected = Value::seq((0..7).chain(0..7).map(Value::Int).collect());
    four_paths(&prepared(), &entries, &[], &[], &expected);
    let input = path_free();
    four_paths(&input, &[&entries.join("\n")], &[], &[], &expected);
}

#[test]
fn absent_member_refuses_before_any_handler_runs() {
    let input = prepared();
    for (member, argument) in
        MEMBERS.into_iter().zip(["()", r#""KEY""#, "()", "()"])
    {
        let first = if member == "args" {
            r#"env.get "KEY""#
        } else {
            "env.args ()"
        };
        let text = format!("use std.env\n({first}, env.{member} {argument})");
        let code = script(&text, &input).into_executable().unwrap();
        let others = MEMBERS
            .into_iter()
            .filter(|m| *m != member)
            .collect::<Vec<_>>();
        let mut machine = CheckedMachine::new(profile(&others), FUEL);
        let limits = RunLimits::default();
        assert!(
            matches!(
                machine.run(&code, limits),
                Err(RunError::MissingMember { .. })
            ),
            "{member}"
        );
        let mut host = Host::default();
        assert!(matches!(
            machine.dispatch(&mut host, limits),
            Err(RunError::InvalidCall)
        ));
        assert!(host.calls.is_empty());
    }
}

#[test]
fn lookalike_error_cannot_replace_the_declared_error() {
    let input = prepared();
    let text = "use std.env\ntype Error: Eq & Show { Unavailable, Denied, InvalidName, InvalidText, InvalidPath, LimitExceeded, ProviderFailure }\nf: Error -> env.Error = e => e\nf Denied";
    let module = parse(lex(text)).unwrap();
    let Err(errors) = check::check_prepared_at(
        &module,
        &input,
        check::Options::default(),
        None,
    ) else {
        panic!("lookalike Error accepted");
    };
    assert!(
        errors.iter().any(|e| matches!(e, check::Error::Type(_))),
        "{errors:?}"
    );
    assert!(script(text, &input)
        .diagnostics()
        .iter()
        .any(|e| matches!(e, check::Error::Type(_))));
}
