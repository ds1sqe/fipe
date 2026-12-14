//! Prepared source identity and metering on the guarded producer routes.
use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, CheckedReport, CheckedSession,
        Executable, Limits, PrepareError, ProducerLimits, Profile,
        ProfileLimits, RunBound, RunLimits,
    },
    check::Options,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    library::{self, Binding, Prepared, Source},
    value::Value,
};
use std::rc::Rc;

const INPUT_LIMITS: library::Limits = library::Limits {
    modules: 16,
    source_bytes: 200_000,
};

fn script(
    input: &Prepared,
    source: &str,
    raw: Vec<(String, String)>,
) -> Result<CheckedReport, PrepareError> {
    Executable::check_prepared_script(
        source,
        "main",
        raw,
        input,
        Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
}

fn session(input: Prepared) -> CheckedSession {
    CheckedSession::with_prepared(
        input,
        Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

fn machine() -> CheckedMachine<'static, (), Reply> {
    let checked_declarations = CheckedDeclarations::check(
        &Declarations::new(),
        &[],
        Limits::default(),
    )
    .unwrap();
    let profile =
        Profile::new(checked_declarations, vec![], ProfileLimits::default())
            .unwrap();
    CheckedMachine::new(Rc::new(profile), Some(10_000_000))
}

fn report(
    outcome: Outcome<Result<CheckedReport, PrepareError>>,
) -> CheckedReport {
    let Outcome::Done(result) = outcome else {
        panic!("unexpected request")
    };
    let report = result.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report
}

fn run(
    machine: &mut CheckedMachine<'static, (), Reply>,
    report: &CheckedReport,
) -> Value {
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let outcome = machine
        .run(report.executable().unwrap(), RunLimits::default())
        .unwrap();
    let Outcome::Done(value) = outcome else {
        panic!("unexpected request")
    };
    value.unwrap()
}

fn path_input() -> Prepared {
    library::prepare_bound(
        &[
            Source { name: "std", text: "pub use self.path\npub use self.env", dependencies: &["std.path", "std.env"] },
            library::path::PATH,
            Source { name: "std.env", text: "use path\npub cwd: () -> path.Path = _ => path.Path \"workspace/data\"", dependencies: &["std.path"] },
        ],
        &["std"], &Declarations::new(), INPUT_LIMITS,
        &[Binding { owner: "std.env", local: "path", target: "std.path" }],
    ).unwrap()
}

#[test]
fn checked_script_keeps_original_path_identity() {
    let source = "use std.[env, path]\np: path.Path = env.cwd ()\npath.text p";
    assert_eq!(
        run(
            &mut machine(),
            &script(&path_input(), source, vec![]).unwrap()
        ),
        Value::text("workspace/data")
    );
}

#[test]
fn checked_session_and_query_keep_original_path_identity() {
    let mut session = session(path_input());
    let query =
        report(session.query(
            "use std.[env, path]\np: path.Path = env.cwd ()\npath.text p",
        ));
    assert!(query.typed().is_some());
    assert!(query.accepted().is_none());
    let mut machine = machine();
    for line in ["use std.[env, path]", "p: path.Path = env.cwd ()"] {
        run(&mut machine, &report(session.line(line)));
    }
    assert_eq!(
        run(&mut machine, &report(session.line("path.text p"))),
        Value::text("workspace/data")
    );
}

fn binding_input(declarations: &Declarations) -> Prepared {
    bound_owner(declarations, "use leaf\npub value = leaf.value")
}

fn bound_owner(declarations: &Declarations, owner: &str) -> Prepared {
    library::prepare_bound(
        &[
            Source {
                name: "owner",
                text: owner,
                dependencies: &["target"],
            },
            Source {
                name: "target",
                text: "pub value = 7",
                dependencies: &[],
            },
        ],
        &["owner"],
        declarations,
        INPUT_LIMITS,
        &[Binding {
            owner: "owner",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap()
}

#[test]
fn selected_source_collision_is_refused_before_parsing() {
    let input = binding_input(&Declarations::new());
    for name in ["owner", "target"] {
        assert!(matches!(
            script(&input, "1", vec![(name.into(), "(".into())]),
            Err(PrepareError::InvalidSource { .. })
        ));
    }
}

#[test]
fn adjacent_file_with_row_local_name_cannot_redirect_the_owner() {
    let input = binding_input(&Declarations::new());
    let report = script(
        &input,
        "use owner\nuse leaf\n(owner.value, leaf.value)",
        vec![("leaf".into(), "pub value = 99".into())],
    )
    .unwrap();
    assert_eq!(
        run(&mut machine(), &report),
        Value::Tuple(Rc::new(vec![Value::Int(7), Value::Int(99)]))
    );
}

#[test]
fn projected_file_field_default_matches_the_direct_import() {
    use fipe::admit::{Entry, Invocation, Transport};

    let mut declarations = Declarations::new();
    declarations
        .module("h", "use owner.Box\npub take: Box -> ()")
        .unwrap();
    let input = bound_owner(
        &declarations,
        "use leaf.value\npub type Box { pub n: Integer = value }",
    );
    // The provider checks the declarations with the same import written directly.
    let files: Vec<_> = input
        .sources()
        .map(|(name, text)| {
            let direct = text.replace("use leaf.value", "use target.value");
            (
                name.to_owned(),
                fipe::parse::parse(fipe::lex::lex(&direct)).unwrap(),
            )
        })
        .collect();
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &files, Limits::default())
            .unwrap();
    let take = checked_declarations
        .members()
        .iter()
        .position(|m| m.member.name == "take")
        .unwrap();
    let entry = Entry::new(
        checked_declarations.declaration(take).unwrap(),
        Transport::Value,
        |(): &mut (), _: Invocation<'_>| Reply::Value(Ok(Value::Unit)),
    );
    let profile = Profile::new(
        checked_declarations,
        vec![entry],
        ProfileLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(Rc::new(profile), Some(10_000_000));
    let report =
        script(&input, "use h\nuse owner\nh.take (owner.Box {})", vec![])
            .unwrap();
    machine
        .begin(report.executable().unwrap(), RunLimits::default())
        .expect(
            "the bound field default must match the provider's direct import",
        );
}

fn projected_input() -> Prepared {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "h",
            "use owner.value\npub get: (n: Integer = value) -> Integer",
        )
        .unwrap();
    binding_input(&declarations)
}

#[test]
fn projects_bound_file_contract_on_script_and_session() {
    let input = projected_input();
    let r = script(&input, "use owner\nowner.value", vec![]).unwrap();
    assert_eq!(run(&mut machine(), &r), Value::Int(7));
    let mut s = session(input);
    assert_eq!(
        run(&mut machine(), &report(s.line("use owner\nowner.value"))),
        Value::Int(7)
    );
}

#[test]
fn withdrawing_a_raw_reply_rebuilds_the_bound_interface() {
    let mut s = session(projected_input());
    let mut m = machine();
    run(&mut m, &report(s.line("use owner")));
    let raw = "use leaf\n(owner.value, leaf.value)";
    for _ in 0..2 {
        assert!(
            matches!(s.line(raw), Outcome::Request(Request::File { stem }) if stem == "leaf")
        );
        let accepted = report(
            s.reply(Reply::File(Some("pub value = 99".into()))).unwrap(),
        );
        assert_eq!(
            run(&mut m, &accepted),
            Value::Tuple(Rc::new(vec![Value::Int(7), Value::Int(99)]))
        );
        let undo = s.withdraw(accepted.accepted().unwrap()).unwrap().unwrap();
        m.withdraw(&undo).unwrap();
        assert_eq!(run(&mut m, &report(s.line("owner.value"))), Value::Int(7));
    }
}

fn padded(text: &str) -> Prepared {
    library::prepare_bound(
        &[Source {
            name: "m",
            text,
            dependencies: &[],
        }],
        &["m"],
        &Declarations::new(),
        INPUT_LIMITS,
        &[],
    )
    .unwrap()
}

#[test]
fn prepared_text_is_charged_once_at_the_file_reply_rate() {
    let short = padded("pub n = 7");
    let long = padded(&format!("pub n = 7{}", " ".repeat(4096)));
    let check = |input: &Prepared| {
        script(input, "use m\nm.n", vec![])
            .unwrap()
            .executable()
            .unwrap()
            .preparation_charges()
    };
    for input in [&short, &long] {
        let (_, text) = input.sources().next().unwrap();
        let raw = Executable::check_script(
            "use m\nm.n",
            "main",
            vec![("m".into(), text.into())],
            &Declarations::new(),
            Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        assert_eq!(
            check(input),
            raw.executable().unwrap().preparation_charges()
        );

        let mut prepared_session = session(input.clone());
        let mut raw_session = CheckedSession::new(
            Declarations::new(),
            Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        assert!(
            matches!(raw_session.line("use m"), Outcome::Request(Request::File { stem }) if stem == "m")
        );
        report(raw_session.reply(Reply::File(Some(text.into()))).unwrap());
        report(prepared_session.line("use m"));
        for line in ["m.n", "m.n"] {
            let charges = |s: &mut CheckedSession| {
                report(s.line(line))
                    .executable()
                    .unwrap()
                    .preparation_charges()
            };
            assert_eq!(
                charges(&mut prepared_session),
                charges(&mut raw_session)
            );
        }
    }
    // Find the exact construction boundary for the shorter source.
    let construct = |input: &Prepared, work| {
        CheckedSession::with_prepared(
            input.clone(),
            Options::default(),
            Limits::default(),
            ProducerLimits {
                work,
                ..ProducerLimits::default()
            },
        )
    };
    let (mut lo, mut hi) = (0, ProducerLimits::default().work);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match construct(&short, mid) {
            Ok(_) => hi = mid,
            Err(PrepareError::LimitExceeded {
                bound: RunBound::Work,
            }) => lo = mid + 1,
            Err(e) => panic!("{e:?}"),
        }
    }
    assert!(matches!(
        construct(&long, hi + 4095),
        Err(PrepareError::LimitExceeded {
            bound: RunBound::Work
        })
    ));
    assert!(construct(&long, hi + 4096).is_ok());
}

#[test]
fn builtin_comparison_resolves_the_bound_default_before_refusing_the_schema() {
    let mut declarations = Declarations::new();
    let text = fipe::decl::prelude_source()
        .replace("pub at: Natural,", "pub at: Natural = bound_n,");
    declarations.prelude = fipe::decl::Namespace::parse(
        "prelude",
        &format!("{text}\nuse owner.value as bound_n"),
    )
    .unwrap();
    let input = binding_input(&declarations);
    // The owner and its imported default are valid. The extra field default
    // makes the projected Utf8Error incompatible with the VM representation.
    assert!(matches!(
        script(&input, "Utf8Error {}", vec![]),
        Err(PrepareError::InvalidDeclarations(fipe::admit::Error::InvalidContract {module:0, site})) if site == fipe::token::Span::default()
    ));
}
