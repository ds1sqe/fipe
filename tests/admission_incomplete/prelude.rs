//! Prelude natives for packed values and refusals for uninstalled rows.

use super::*;

/// A packed payload's primitive row is chosen by the VM's walk at run time,
/// by whether its native is installed: every valid Prelude native is, so
/// these end as the Machine, also after an earlier effect.
#[test]
fn packed_primitive_payloads_run_their_prelude_natives() {
    let show = "a: Show = \"s\"\nshow a";
    assert_lines_equal(&[show]);
    assert_lines_equal(&[&format!("use methods\ne0 = methods.good 1\n{show}")]);
    assert_lines_equal(&["use methods\nmethods.good 1", show]);
    for text in [
        "xs: Vec<Show> = [1, 2.5, \"a\"]\nxs | map show",
        "s = x => show x\na: Show = 3\ns a",
        "xs: Vec<Eq> = [1, 2]\nxs == xs",
    ] {
        assert_lines_equal(&[&format!(
            "use methods\ne0 = methods.good 1\n{text}"
        )]);
    }
}

/// Every valid Prelude native is installed, but a declaration that does not
/// correspond to its intrinsic is not: a traced use refuses typed before any
/// effect, and a run that never selects it is unaffected.
#[test]
fn mismatched_prelude_declarations_stay_uninstalled_and_refuse_when_used() {
    let canonical = fipe::decl::prelude_source();
    let mismatched = canonical.replacen(
        "pub sqrt: F64 -> F64",
        "pub sqrt: F64 -> String",
        1,
    );
    assert_ne!(mismatched, canonical);
    let header = || {
        let mut declarations = header(ECHO);
        declarations.prelude =
            fipe::decl::Namespace::parse("prelude", &mismatched).unwrap();
        declarations
    };
    let run = |text: &str| {
        let mut session = CheckedSession::new(
            header(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(report) = session.line(text) else {
            panic!("no file modules are used")
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = report.into_executable().unwrap();
        let limits = RunLimits::default();
        let mut machine = CheckedMachine::new(offers(ECHO), Some(10_000_000));
        let mut host = Host::default();
        let ran = machine.run(&code, limits);
        let ran = ran.map(|mut outcome| {
            while let Outcome::Request(_) = outcome {
                let (call, reply) =
                    machine.dispatch(&mut host, limits).unwrap().into_parts();
                outcome = machine.reply(&call, reply, limits).unwrap();
            }
            outcome
        });
        (ran, host.calls)
    };
    let (ran, calls) = run("use methods\ng = methods.good 1\nsqrt 4.0");
    assert!(
        matches!(ran, Err(RunError::IncompatibleIntrinsic { .. })),
        "{ran:?}"
    );
    assert!(calls.is_empty());
    // A written row picked by the tag of a packed value uses it too.
    let (ran, calls) = run("use methods\ntype T: Show { n: F64 }\nimpl T: Show { show = self => show (sqrt self.n) }\ng = methods.good 1\na: Show = T 4.0\nshow a");
    assert!(
        matches!(ran, Err(RunError::IncompatibleIntrinsic { .. })),
        "{ran:?}"
    );
    assert!(calls.is_empty());
    let (ran, calls) =
        run("use methods\ng = methods.good 1\na: Show = 5\nshow a");
    assert_eq!(
        ran,
        Ok(Outcome::Done(Ok(Value::Text(Rc::new("5".to_string())))))
    );
    assert_eq!(calls, ["good"]);
}

/// The bundled Prelude plus a `Tag` whose written `show` (and, with `eq`,
/// `eq`) row is a Prelude declaration that corresponds to no intrinsic.
fn tag_prelude(eq: bool) -> Declarations {
    let extra = if eq {
        "\npub type Tag: Show & Eq { pub n: Integer }\nimpl Tag: Show { show: (self: Self) -> String }\nimpl Tag: Eq { eq: Self -> (self: Self) -> Bool }\n"
    } else {
        "\npub type Tag: Show { pub n: Integer }\nimpl Tag: Show { show: (self: Self) -> String }\n"
    };
    let mut declarations = header(ECHO);
    declarations.prelude = fipe::decl::Namespace::parse(
        "prelude",
        &format!("{}{extra}", fipe::decl::prelude_source()),
    )
    .unwrap();
    declarations
}

/// Each line's outcome, host call count and charged fuel.
type TagLine = (Result<Outcome<Result<Value, Fault>>, RunError>, usize, u64);

fn tag_checked_lines(eq: bool, lines: &[&str]) -> Vec<TagLine> {
    let mut session = CheckedSession::new(
        tag_prelude(eq),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(offers(ECHO), Some(10_000_000));
    let limits = RunLimits::default();
    lines
        .iter()
        .map(|text| {
            let code = line(&mut session, text);
            let mut host = Host::default();
            let ran = machine.run(&code, limits).map(|mut outcome| {
                while let Outcome::Request(_) = outcome {
                    let (call, reply) = machine
                        .dispatch(&mut host, limits)
                        .unwrap()
                        .into_parts();
                    outcome = machine.reply(&call, reply, limits).unwrap();
                }
                outcome
            });
            (ran, host.calls.len(), machine.charged())
        })
        .collect()
}

fn tag_ordinary_lines(eq: bool, lines: &[&str]) -> Vec<TagLine> {
    let mut session = fipe::session::Session::new(tag_prelude(eq));
    let mut machine = Machine::new(Some(10_000_000));
    lines
        .iter()
        .map(|text| {
            let Outcome::Done(report) = session.line(text) else {
                panic!("no file modules are used")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            let program = fipe::check::program(report.unit.as_ref().unwrap());
            let mut outcome = machine.run(&program);
            let mut calls = 0;
            while let Outcome::Request(Request::Call { arguments, .. }) =
                outcome
            {
                calls += 1;
                outcome = machine
                    .reply(&program, Reply::Value(Ok(arguments[0].clone())));
            }
            (Ok(outcome), calls, machine.charged())
        })
        .collect()
}

/// A walk by tag routes an uninstalled Prelude row of its member to a
/// fault, so a run whose trace walks that member is refused typed at
/// admission, before any effect, also after an earlier line's effect.
#[test]
fn a_walk_that_can_reach_an_uninstalled_prelude_row_is_refused() {
    let shapes = [
        (false, "show (Tag 1)"),
        (false, "show [Tag 1]"),
        (false, "a: Show = Tag 1\nshow a"),
        (false, "xs: Vec<Show> = [Tag 1, 2]\nxs | map show"),
        (false, "xs: Vec<Show> = [Tag 1]\nshow xs"),
        (true, "show (Tag 1)"),
        (true, "show [Tag 1]"),
        (true, "a: Show = Tag 1\nshow a"),
        (true, "xs: Vec<Show> = [Tag 1, 2]\nxs | map show"),
        (true, "xs: Vec<Show> = [Tag 1]\nshow xs"),
        (true, "xs: Vec<Eq> = [Tag 1]\nxs == xs"),
    ];
    let refused = |line: &TagLine| {
        matches!(
            line,
            (
                Err(
                    RunError::MissingIntrinsic { at, .. }
                        | RunError::IncompatibleIntrinsic { at, .. }
                ),
                0, _
            ) if at.body.is_some()
        )
    };
    for (eq, text) in shapes {
        for lines in [
            vec![text.to_string()],
            vec![format!("use methods\ne0 = methods.good 7\n{text}")],
            vec!["use methods\nmethods.good 7".to_string(), text.to_string()],
        ] {
            let lines = lines.iter().map(String::as_str).collect::<Vec<_>>();
            let checked = tag_checked_lines(eq, &lines);
            let (last, earlier) = checked.split_last().unwrap();
            assert!(refused(last), "{lines:?}: {checked:?}");
            for (ran, calls, _) in earlier {
                assert!(matches!(ran, Ok(Outcome::Done(Ok(_)))), "{ran:?}");
                assert_eq!(*calls, 1);
            }
        }
    }
}

/// With the same Prelude, a run that walks no member with an uninstalled
/// row, or whose program has no such row, ends as the Machine; the dot call
/// refuses as a traced use.
#[test]
fn an_uninstalled_prelude_row_leaves_other_runs_alone() {
    for (eq, lines) in [
        (true, &["1 + 2"][..]),
        (true, &["use methods\nmethods.good 1"]),
        (true, &["use methods\nmethods.good 1", "sqrt 4.0"]),
        (true, &["(Tag 1).n"]),
        (true, &["[3, 1, 2] | sort"]),
        (false, &["5 == 5"]),
        // Its rows are in a program only when `Tag` is: these walk `show`
        // and `eq` over values that cannot hold one.
        (false, &["show 5"]),
        (
            true,
            &["use methods\ne0 = methods.good 1\na: Show = 1\nshow a"],
        ),
        (true, &["xs: Vec<Eq> = [1, 2]\nxs == xs"]),
        (
            false,
            &["use methods\ne0 = methods.good 1\nt = Tag 1\n[3, 1, 2] | sort"],
        ),
        // The closure puts Tag.show in the tables, but the run never calls it.
        (false, &["t = Tag 1\nf = x => show x\nlen \"ab\""]),
        (false, &["f = u => show (Tag 1)\nlen \"ab\""]),
        (
            false,
            &["use methods\ne0 = methods.good 1\nt = Tag 1\nf = x => show x\nlen \"ab\""],
        ),
    ] {
        let checked = tag_checked_lines(eq, lines);
        let ordinary = tag_ordinary_lines(eq, lines);
        assert_eq!(checked, ordinary, "{lines:?}");
    }
    for text in ["show (Tag 1)", "(Tag 1).show"] {
        let checked = tag_checked_lines(false, &[text]);
        assert!(
            matches!(
                checked[..],
                [(Err(RunError::MissingIntrinsic { .. }), 0, _)]
            ),
            "{text}: {checked:?}"
        );
    }
}
