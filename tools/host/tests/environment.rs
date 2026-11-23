//! The std host's `environment` rows on the checked route, driven by
//! hand over the prepared `std.env` facade.

mod e2a {
    use fipe::{
        admission::{
            CheckedMachine, Executable, Interface, Limits as InterfaceLimits,
            ProducerLimits, RunLimits,
        },
        check, compile,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        library::{self, env, Limits, Prepared},
        parse::parse,
        value::Value,
        vm::Machine,
    };
    use fipe_host::{
        ArgsError, EnvGrants, Environment, Host, Policy, MAX_ARGS,
        MAX_ARGS_BYTES, MAX_ARG_BYTES, MAX_CWD_SCALARS,
    };
    use std::{path::Path, rc::Rc};

    const FUEL: Option<u64> = Some(100_000_000);
    const ALL: EnvGrants = EnvGrants {
        args: true,
        cwd: true,
    };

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
            Limits {
                modules: 3,
                source_bytes: 65536,
            },
            env::BINDINGS,
        )
        .unwrap()
    }

    fn host(environment: Environment) -> Host {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
        Host::new(Policy::new(dir, &[]).unwrap()).with_environment(environment)
    }

    /// Run `text` on the checked route against the std host's profile,
    /// calling `between` with the host and the call's number before
    /// each dispatch.
    fn run_with(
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
            InterfaceLimits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let interface =
            Interface::check(&declarations(), &[], InterfaceLimits::default())
                .unwrap();
        let profile = Rc::new(Host::profile(interface).unwrap());
        let mut machine = CheckedMachine::new(profile, FUEL);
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

    fn run(environment: Environment, text: &str) -> Value {
        run_with(&mut host(environment), text, |_, _| {})
    }

    fn shown(environment: Environment, expression: &str) -> Value {
        run(
            environment,
            &format!("use std.env\nuse environment\nshow ({expression})"),
        )
    }

    fn text(value: &str) -> Value {
        Value::text(value)
    }

    const fn granted() -> Environment {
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

    /// The legacy and native routes have no `environment` member: the
    /// rows are the checked profile's alone.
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
        let program = compile::compile(&unit);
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
