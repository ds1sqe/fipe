//! The std host's `environment` rows on the checked route, driven by
//! hand over the prepared `std.env` facade.

use fipe_value::value::Value;

mod e2a {
    use super::Value;
    use fipe_admit::admit::{
        CheckedMachine, Executable, Limits as DeclarationLimits,
        ProducerLimits, RunLimits,
    };
    use fipe_check::check;
    use fipe_embed::embed::{Outcome, Reply, Request};
    use fipe_host::{
        ArgsError, EnvGrants, EnvScope, Environment, Host, Policy, MAX_ARGS,
        MAX_ARGS_BYTES, MAX_ARG_BYTES, MAX_CWD_SCALARS,
    };
    use fipe_host_contract::{declarations, CheckedDeclarations};
    use fipe_lex::lex::lex;
    use fipe_library::library::{self, env, Limits, Prepared};
    use fipe_parse::parse::parse;
    use fipe_semantic::decl::Declarations;
    use fipe_vm::vm::Machine;
    use std::{path::Path, rc::Rc};

    const FUEL: Option<u64> = Some(100_000_000);
    const ALL: EnvGrants = EnvGrants {
        args: true,
        cwd: true,
        get: EnvScope::Everything,
        vars: EnvScope::Everything,
    };

    fn declarations() -> Declarations {
        let mut declarations = Declarations::new();
        for &(name, text) in declarations::env::DECLARATIONS {
            declarations.module(name, text).unwrap();
        }
        declarations
    }

    fn prepared() -> Prepared {
        library::prepare_bound(
            env::SOURCES,
            &["std"],
            &declarations(),
            Limits {
                modules: 3,
                source_bytes: 65536,
            },
            env::BINDINGS,
        )
        .unwrap()
    }

    pub fn host(environment: Environment) -> Host {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
        Host::new(Policy::new(dir, &[]).unwrap()).with_environment(environment)
    }

    /// Run `text` on the checked path with the std host's offers,
    /// calling `between` with the host and the call's number before
    /// each dispatch.
    pub fn run_with(
        host: &mut Host,
        text: &str,
        mut between: impl FnMut(&mut Host, usize),
    ) -> Value {
        let report = Executable::check_prepared_script(
            text,
            "main",
            vec![],
            &prepared(),
            check::Options::default(),
            DeclarationLimits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let checked_declarations = CheckedDeclarations::check(
            &declarations(),
            &[],
            DeclarationLimits::default(),
        )
        .unwrap();
        let offers = Rc::new(Host::offers(checked_declarations).unwrap());
        let mut machine = CheckedMachine::new(offers, FUEL);
        let limits = RunLimits::default();
        let mut outcome = machine
            .run(&report.into_executable().unwrap(), limits)
            .unwrap();
        let mut calls = 0;
        loop {
            match outcome {
                Outcome::Done(result) => break result.unwrap(),
                Outcome::Request(_) => {
                    between(host, calls);
                    calls += 1;
                    let (id, reply) =
                        machine.dispatch(host, limits).unwrap().into_parts();
                    outcome = machine.reply(&id, reply, limits).unwrap();
                }
            }
        }
    }

    pub fn run(environment: Environment, text: &str) -> Value {
        run_with(&mut host(environment), text, |_, _| {})
    }

    pub fn shown(environment: Environment, expression: &str) -> Value {
        run(
            environment,
            &format!("use std.env\nuse environment\nshow ({expression})"),
        )
    }

    pub fn text(value: &str) -> Value {
        Value::text(value)
    }

    pub fn granted() -> Environment {
        let mut environment = Environment::new();
        environment.grants = ALL;
        environment
    }

    fn args(args: Vec<String>) -> Environment {
        granted().with_args(args).unwrap()
    }

    #[test]
    fn args_answer_the_supplied_vector_unavailable_or_denied() {
        let supplied = || args(vec!["input.csv".into()]);
        assert_eq!(
            shown(supplied(), "env.args ()"),
            text(r#"Ok ["input.csv"]"#)
        );
        assert_eq!(shown(args(vec![]), "env.args ()"), text("Ok []"));
        assert_eq!(shown(granted(), "env.args ()"), text("Err Unavailable"));
        // Availability is checked before the grant.
        assert_eq!(
            shown(Environment::new(), "env.args ()"),
            text("Err Unavailable")
        );
        let mut ungranted = supplied();
        ungranted.grants = EnvGrants::default();
        assert_eq!(shown(ungranted, "env.args ()"), text("Err Denied"));

        // A grant revoked between two dispatches holds for the second.
        let mut host = host(supplied());
        let value = run_with(
            &mut host,
            "use std.env\n[show (env.args ()), show (env.args ())]",
            |host, call| {
                if call == 1 {
                    host.environment_mut().grants.args = false;
                }
            },
        );
        assert_eq!(
            value,
            Value::seq(vec![text(r#"Ok ["input.csv"]"#), text("Err Denied")])
        );
    }

    #[test]
    fn cwd_answers_its_text_as_a_path_within_its_bounds() {
        let cwd = |cwd: &str| granted().with_cwd(cwd.into());
        let result = run(
            cwd("a/./b"),
            "use std.env\nuse std.path\nenv.cwd () | { Ok p => path.text p, Err e => show e }",
        );
        assert_eq!(result, text("a/./b"));
        assert_eq!(shown(granted(), "env.cwd ()"), text("Err Unavailable"));
        let mut ungranted = cwd("a");
        ungranted.grants = EnvGrants::default();
        assert_eq!(shown(ungranted, "env.cwd ()"), text("Err Denied"));
        // The size, then the content, checked by the host itself.
        let over = "\0".repeat(MAX_CWD_SCALARS + 1);
        for member in ["env.cwd ()", "environment.cwd ()"] {
            assert_eq!(
                shown(cwd(&over), member),
                text("Err LimitExceeded"),
                "{member}"
            );
            assert_eq!(
                shown(cwd("a\0b"), member),
                text("Err InvalidPath"),
                "{member}"
            );
        }
        // Scalars, not bytes: two-byte scalars at -1, exact and +1.
        let length =
            "env.cwd () | { Ok p => len (path.text p), Err e => 0 - 1 }";
        let measure = |scalars| {
            run(
                cwd(&"\u{e9}".repeat(scalars)),
                &format!("use std.env\nuse std.path\n{length}"),
            )
        };
        assert_eq!(measure(MAX_CWD_SCALARS - 1), Value::Int(4095));
        assert_eq!(measure(MAX_CWD_SCALARS), Value::Int(4096));
        assert_eq!(measure(MAX_CWD_SCALARS + 1), Value::Int(-1));
    }

    #[test]
    fn get_and_vars_answer_unavailable() {
        for expression in [r#"env.get "HOME""#, "env.vars ()"] {
            assert_eq!(
                shown(args(vec!["x".into()]), expression),
                text("Err Unavailable"),
                "{expression}"
            );
        }
    }

    #[test]
    fn argument_errors_label_the_first_bound_and_keep_the_index() {
        use fipe_base::error::hst;
        for (args, entry, detail) in [
            (
                vec!["\0".into(); MAX_ARGS + 1],
                &hst::ARGUMENT_COUNT,
                "more than 4096 arguments",
            ),
            (
                vec!["x".into(), "\0".repeat(MAX_ARG_BYTES + 1)],
                &hst::ARGUMENT_LENGTH,
                "argument 1 exceeds 65536 bytes",
            ),
            (
                vec!["é".repeat(MAX_ARG_BYTES / 2); 17],
                &hst::ARGUMENT_TOTAL,
                "the arguments exceed 1048576 bytes",
            ),
            (
                vec!["x".into(), "y\0".into()],
                &hst::ARGUMENT_NUL,
                "argument 1 contains NUL",
            ),
        ] {
            let error = Environment::new().with_args(args).unwrap_err();
            assert_eq!(error.entry(), entry);
            assert_eq!(error.kind(), entry.kind);
            assert_eq!(error.to_string(), detail);
            assert_eq!(
                error.diagnostic().to_string(),
                format!("{}: {detail}", entry.label())
            );
        }
    }

    #[test]
    fn args_are_refused_past_each_bound() {
        let refused = |args: Vec<String>| {
            Environment::new().with_args(args).map(|_| ()).unwrap_err()
        };
        let accepted = |args: Vec<String>| {
            Environment::new().with_args(args).map(|_| ()).unwrap();
        };
        let many = |count| vec![String::new(); count];
        accepted(many(MAX_ARGS - 1));
        accepted(many(MAX_ARGS));
        assert_eq!(refused(many(MAX_ARGS + 1)), ArgsError::Count);

        let long = |bytes| vec![String::new(), "x".repeat(bytes)];
        accepted(long(MAX_ARG_BYTES - 1));
        accepted(long(MAX_ARG_BYTES));
        assert_eq!(refused(long(MAX_ARG_BYTES + 1)), ArgsError::Length(1));

        let parts = MAX_ARGS_BYTES / MAX_ARG_BYTES;
        let total = |last| {
            let mut args = vec!["x".repeat(MAX_ARG_BYTES); parts - 1];
            args.push("x".repeat(last));
            args
        };
        accepted(total(MAX_ARG_BYTES - 1));
        accepted(total(MAX_ARG_BYTES));
        let mut over = total(MAX_ARG_BYTES);
        over.push(String::from("x"));
        assert_eq!(refused(over), ArgsError::Total);

        assert_eq!(refused(vec!["a".into(), "b\0".into()]), ArgsError::Nul(1));

        // The largest accepted vector reaches the script whole.
        let value = run(
            args(total(MAX_ARG_BYTES)),
            "use std.env\nenv.args () | { Ok a => len a, Err e => 0 }",
        );
        assert_eq!(value, Value::Int(i64::try_from(parts).unwrap()));
    }

    /// Only the checked path offers `environment` members. The legacy
    /// and native routes have none.
    #[test]
    fn the_legacy_answer_has_no_environment_member() {
        let text = "use std.env\nenv.args ()";
        let unit = check::check_prepared_at(
            &parse(lex(text)).unwrap(),
            &prepared(),
            check::Options::default(),
            None,
        )
        .unwrap();
        let program = check::program(&unit);
        let Outcome::Request(request @ Request::Call { .. }) =
            Machine::new(FUEL).run(&program)
        else {
            panic!("no call");
        };
        let mut host = host(args(vec!["x".into()]));
        assert_eq!(
            host.answer(&request, &program.tables.borrow()),
            Reply::Value(Err(String::from(
                "the std host has no environment.args"
            )))
        );
        assert!(!Host::data_members()
            .iter()
            .any(|key| key.starts_with("environment.")));
    }
}

mod e2b {
    use super::e2a::{granted, host, run, run_with, shown, text};
    use super::Value;
    use fipe_host::{
        EnvScope, Environment, MAX_NAME_BYTES, MAX_VALUE_BYTES, MAX_VARS,
        MAX_VARS_BYTES,
    };
    use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

    type Provider = Rc<RefCell<BTreeMap<String, String>>>;

    fn provider(rows: &[(&str, &str)]) -> Provider {
        Rc::new(RefCell::new(
            rows.iter()
                .map(|&(name, value)| (name.into(), value.into()))
                .collect(),
        ))
    }

    /// Every member granted, reading `provider`.
    fn supplied(provider: &Provider) -> Environment {
        granted().with_variables(Rc::clone(provider))
    }

    fn names(names: &[&str]) -> EnvScope {
        EnvScope::Names(names.iter().map(|&name| name.into()).collect())
    }

    fn get(environment: Environment, name: &str) -> Value {
        shown(environment, &format!("env.get \"{name}\""))
    }

    fn vars(environment: Environment) -> Value {
        shown(environment, "env.vars ()")
    }

    #[test]
    fn get_answers_present_empty_and_missing() {
        let rows = provider(&[("HOME", "/home/u"), ("EMPTY", "")]);
        assert_eq!(
            get(supplied(&rows), "HOME"),
            text(r#"Ok (Just "/home/u")"#)
        );
        assert_eq!(get(supplied(&rows), "EMPTY"), text(r#"Ok (Just "")"#));
        assert_eq!(get(supplied(&rows), "PATH"), text("Ok Nothing"));
        // Availability, then the scope.
        assert_eq!(get(granted(), "HOME"), text("Err Unavailable"));
        let mut ungranted = supplied(&rows);
        ungranted.grants.get = EnvScope::Nothing;
        assert_eq!(get(ungranted, "HOME"), text("Err Denied"));
    }

    #[test]
    fn get_refuses_out_of_scope_names_before_checking_them() {
        let rows = provider(&[("HOME", "h"), ("PATH", "p")]);
        let scoped = || {
            let mut environment = supplied(&rows);
            environment.grants.get = names(&["HOME"]);
            environment
        };
        assert_eq!(get(scoped(), "HOME"), text(r#"Ok (Just "h")"#));
        let long = "x".repeat(MAX_NAME_BYTES + 1);
        for name in ["PATH", "", "A=B", long.as_str()] {
            assert_eq!(get(scoped(), name), text("Err Denied"), "{name}");
        }
        // In scope, the name is checked: size, then content.
        assert_eq!(get(supplied(&rows), ""), text("Err InvalidName"));
        assert_eq!(get(supplied(&rows), "A=B"), text("Err InvalidName"));
        assert_eq!(get(supplied(&rows), &long), text("Err LimitExceeded"));
        let exact = "x".repeat(MAX_NAME_BYTES);
        assert_eq!(get(supplied(&rows), &exact), text("Ok Nothing"));
    }

    #[test]
    fn get_validates_the_provider_at_each_read() {
        let value = |bytes| "v".repeat(bytes);
        let at = |bytes| {
            let rows = provider(&[("V", &value(bytes))]);
            run(
                supplied(&rows),
                r#"use std.env
env.get "V" | { Ok (Just v) => show (len v), Ok Nothing => "none", Err e => show e }"#,
            )
        };
        assert_eq!(at(MAX_VALUE_BYTES - 1), text("65535"));
        assert_eq!(at(MAX_VALUE_BYTES), text("65536"));
        assert_eq!(at(MAX_VALUE_BYTES + 1), text("LimitExceeded"));
        let rows = provider(&[("V", "a\0b")]);
        assert_eq!(get(supplied(&rows), "V"), text("Err InvalidText"));

        let filled = |count| {
            Rc::new(RefCell::new(
                (0..count)
                    .map(|n| (format!("K{n}"), String::new()))
                    .collect::<BTreeMap<_, _>>(),
            ))
        };
        let rows = filled(MAX_VARS);
        assert_eq!(get(supplied(&rows), "K0"), text(r#"Ok (Just "")"#));
        let rows = filled(MAX_VARS + 1);
        assert_eq!(get(supplied(&rows), "K0"), text("Err LimitExceeded"));
        assert_eq!(vars(supplied(&rows)), text("Err LimitExceeded"));
    }

    #[test]
    fn vars_lists_the_readable_variables_by_name() {
        let rows = provider(&[]);
        rows.borrow_mut().insert("B".into(), "2".into());
        rows.borrow_mut().insert("A".into(), "1".into());
        assert_eq!(
            vars(supplied(&rows)),
            text(r#"Ok [("A", "1"), ("B", "2")]"#)
        );
        let mut scoped = supplied(&rows);
        scoped.grants.vars = names(&["B", "C"]);
        assert_eq!(vars(scoped), text(r#"Ok [("B", "2")]"#));
        let mut ungranted = supplied(&rows);
        ungranted.grants.vars = EnvScope::Nothing;
        assert_eq!(vars(ungranted), text("Err Denied"));
        assert_eq!(vars(granted()), text("Err Unavailable"));
        // The get and vars scopes are independent.
        let mut listed = supplied(&rows);
        listed.grants.get = EnvScope::Nothing;
        assert_eq!(get(listed.clone(), "A"), text("Err Denied"));
        assert_eq!(vars(listed), text(r#"Ok [("A", "1"), ("B", "2")]"#));
    }

    #[test]
    fn vars_discards_the_vector_at_a_late_failure() {
        // Sixteen one-byte names: values of 65,535 bytes fill 1 MiB.
        let fill = |last: usize| {
            let rows = (b'a'..=b'p')
                .map(|name| {
                    let bytes = if name == b'p' {
                        last
                    } else {
                        MAX_VALUE_BYTES - 1
                    };
                    (char::from(name).to_string(), "v".repeat(bytes))
                })
                .collect::<BTreeMap<_, _>>();
            assert_eq!(rows.len(), MAX_VARS_BYTES / MAX_VALUE_BYTES);
            Rc::new(RefCell::new(rows))
        };
        let count =
            "use std.env\nenv.vars () | { Ok rows => show (len rows), Err e => show e }";
        let listed = |rows: &Provider| run(supplied(rows), count);
        assert_eq!(listed(&fill(MAX_VALUE_BYTES - 2)), text("16"));
        assert_eq!(listed(&fill(MAX_VALUE_BYTES - 1)), text("16"));
        assert_eq!(listed(&fill(MAX_VALUE_BYTES)), text("LimitExceeded"));

        // Checked as read: the last row's fault refuses every row.
        for (name, value, error) in [
            ("z", "a\0b", "InvalidText"),
            ("z=", "v", "InvalidName"),
            ("z\0", "v", "InvalidName"),
            ("z", &"v".repeat(MAX_VALUE_BYTES + 1), "LimitExceeded"),
        ] {
            let rows = provider(&[("a", "1"), (name, value)]);
            assert_eq!(listed(&rows), text(error), "{name:?}");
        }
        let rows = provider(&[("a", "1"), ("", "v")]);
        assert_eq!(listed(&rows), text("InvalidName"));
    }

    /// A refusal before the read leaves the variable map untouched. A
    /// read under the held `borrow_mut` would answer `ProviderFailure`.
    #[test]
    fn a_held_provider_fails_only_a_permitted_read() {
        let rows = provider(&[("HOME", "h")]);
        let mut scoped = supplied(&rows);
        scoped.grants.get = names(&["HOME"]);
        scoped.grants.vars = EnvScope::Nothing;
        let held = rows.borrow_mut();
        assert_eq!(get(scoped.clone(), "PATH"), text("Err Denied"));
        assert_eq!(get(scoped.clone(), ""), text("Err Denied"));
        assert_eq!(vars(scoped.clone()), text("Err Denied"));
        assert_eq!(get(scoped, "HOME"), text("Err ProviderFailure"));
        assert_eq!(get(supplied(&rows), "A=B"), text("Err InvalidName"));
        assert_eq!(vars(supplied(&rows)), text("Err ProviderFailure"));
        drop(held);
        assert_eq!(get(supplied(&rows), "HOME"), text(r#"Ok (Just "h")"#));
    }

    /// Each call reads the current variable map and releases its borrow
    /// before returning.
    #[test]
    fn the_provider_is_live_between_dispatches() {
        let rows = provider(&[]);
        let mut host = host(supplied(&rows));
        let value = run_with(
            &mut host,
            "use std.env\n[show (env.get \"K\"), show (env.get \"K\"), show (env.vars ())]",
            |_, call| {
                if call == 1 {
                    rows.borrow_mut().insert("K".into(), "v".into());
                }
                if call == 2 {
                    rows.borrow_mut().clear();
                }
            },
        );
        assert_eq!(
            value,
            Value::seq(vec![
                text("Ok Nothing"),
                text(r#"Ok (Just "v")"#),
                text("Ok []"),
            ])
        );
        // An environment whose embedder dropped its clone is a snapshot.
        let snapshot = supplied(&provider(&[("K", "v")]));
        assert_eq!(
            run(
                snapshot,
                "use std.env\nenv.get \"K\" | { Ok (Just v) => v, _ => \"\" }"
            ),
            text("v")
        );
    }
}
