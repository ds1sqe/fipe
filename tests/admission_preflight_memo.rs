//! Stored-value preflight is shared by passes, while each proof stays fresh.
mod common;

use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, CheckedSession, Entry, Executable,
        Invocation, Limits, ProducerLimits, Profile, ProfileLimits, RunBound,
        RunError, RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    session::Session,
    value::Value,
    vm::Machine,
};
use std::rc::Rc;

fn header() -> Declarations {
    common::host::header(
        "pub good: Integer -> Integer\npub sentinel: Integer -> Integer",
    )
}

fn profile() -> Rc<Profile<'static, (), Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let entries = (0..checked_declarations.members().len())
        .map(|index| {
            Entry::new(
                checked_declarations.declaration(index).unwrap(),
                Transport::Value,
                |(): &mut (), _: Invocation<'_>| {
                    panic!("the fold has no Host calls")
                },
            )
        })
        .collect();
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    )
}

fn entries(show: bool, n: usize) -> Vec<String> {
    let mut entries = if show {
        vec![
            "type Leaf: Show { n: Integer }".into(),
            "x = Leaf 5".into(),
            "g = u => x.show".into(),
        ]
    } else {
        vec![
            "type Leaf: Default { n: Integer = 5 }".into(),
            "g = u => (Leaf.default).n".into(),
        ]
    };
    entries.extend([
        format!("type Iter {{ units: [(); {n}] }}"),
        "items = (Iter).units".into(),
        format!(
            "items.fold {} (n u => g ())",
            if show { "\"\"" } else { "0" }
        ),
    ]);
    entries
}

fn checked_session(
    entries: &[String],
    limits: RunLimits,
) -> Result<(Value, u64), RunError> {
    let mut source = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(profile(), None);
    let mut last = Value::Unit;
    for (index, entry) in entries.iter().enumerate() {
        let Outcome::Done(report) = source.line(entry) else {
            panic!("no files")
        };
        let code = report.unwrap().into_executable().unwrap();
        let event_limits = if index + 1 == entries.len() {
            limits
        } else {
            RunLimits::default()
        };
        let Outcome::Done(Ok(value)) = machine.run(&code, event_limits)? else {
            panic!("pure fold")
        };
        last = value;
    }
    Ok((last, machine.charged()))
}

#[test]
fn stored_fold_event_counts_pin_one_traversal() {
    for show in [false, true] {
        for n in [10, 100] {
            // Exact event formulas, including charged memo lookup/insertion,
            // the value fit's lookup unit for the one allocation it meets, and
            // the bounded preflight scan's paid first lookup.
            let (nodes, edges, work) = if show {
                (9_266 + 3 * n, 9_567 + 4 * n, 153_439 + 11 * n)
            } else {
                (3_760 + 3 * n, 4_206 + 4 * n, 55_417 + 11 * n)
            };
            let exact = RunLimits {
                nodes,
                edges,
                members: 65_536,
                work: u64::try_from(work).unwrap(),
            };
            let entries = entries(show, n);
            assert!(
                checked_session(&entries, exact).is_ok(),
                "show={show} n={n} exact={exact:?}"
            );
            for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
                let mut short = exact;
                match bound {
                    RunBound::Nodes => short.nodes -= 1,
                    RunBound::Edges => short.edges -= 1,
                    RunBound::Work => short.work -= 1,
                    RunBound::Members => unreachable!(),
                }
                assert!(
                    matches!(checked_session(&entries, short), Err(RunError::LimitExceeded { bound: actual, .. }) if actual == bound),
                    "show={show} n={n} bound={bound:?}"
                );
            }
        }
    }
}

#[test]
fn stored_folds_keep_result_and_vm_fuel_on_all_four_paths() {
    for show in [false, true] {
        let entries = entries(show, 100);
        let text = entries.join("\n");
        let ast = fipe::parse::parse(fipe::lex::lex(&text)).unwrap();
        let unit =
            check::check(&ast, &header(), &[], check::Options::default())
                .unwrap();
        let mut machine = Machine::new(None);
        let Outcome::Done(Ok(legacy_script)) =
            machine.run(&fipe::check::program(&unit))
        else {
            panic!("pure script")
        };
        let script_fuel = machine.charged();
        let code = Executable::check_script(
            &text,
            "fold",
            Vec::new(),
            &header(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap()
        .into_executable()
        .unwrap();
        let mut checked = CheckedMachine::new(profile(), None);
        let Outcome::Done(Ok(checked_script)) =
            checked.run(&code, RunLimits::default()).unwrap()
        else {
            panic!("pure script")
        };
        assert_eq!(
            (checked_script, checked.charged()),
            (legacy_script.clone(), script_fuel)
        );
        let mut source = Session::new(header());
        let mut machine = Machine::new(None);
        let mut last = Value::Unit;
        for entry in &entries {
            let Outcome::Done(report) = source.line(entry) else {
                panic!("no files")
            };
            let program = fipe::check::program(report.unit.as_ref().unwrap());
            let Outcome::Done(Ok(value)) = machine.run(&program) else {
                panic!("pure session")
            };
            last = value;
        }
        assert_eq!(last, legacy_script);
        assert_eq!(
            checked_session(&entries, RunLimits::default()).unwrap(),
            (last, machine.charged())
        );
        assert_eq!(
            legacy_script,
            if show {
                Value::text("Leaf 5")
            } else {
                Value::Int(5)
            }
        );
    }
}

#[test]
fn stored_callable_fold_still_refuses_a_later_missing_member() {
    let checked_declarations =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let good = checked_declarations
        .members()
        .iter()
        .position(|member| member.member.name == "good")
        .unwrap();
    let entries = vec![Entry::new(
        checked_declarations.declaration(good).unwrap(),
        Transport::Value,
        |(): &mut (), _: Invocation<'_>| -> Reply {
            panic!("proof must refuse before Host entry")
        },
    )];
    let profile = Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    );
    let mut machine = CheckedMachine::new(profile, None);
    let mut source = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let definitions = "use host\ninitial: Integer -> Integer = n => host.good n\nprovide_other = _ => { callback: Integer -> Integer = n => host.sentinel n\ncallback }\nchoose = flag => if flag { initial } else { provide_other () }\nrelay = callback => callback\ninvoke = callback => callback 7\nchoices = [relay]\nwrapper = flag => invoke (choices.fold (flag | choose) (acc pick => pick acc))\n";
    let Outcome::Done(report) = source.line(definitions) else {
        panic!("no files")
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    assert!(matches!(
        machine
            .run(&report.into_executable().unwrap(), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(_))
    ));
    let fuel = machine.charged();
    let Outcome::Done(report) = source.line("False | wrapper") else {
        panic!("no files")
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    assert!(matches!(
        machine.run(&report.into_executable().unwrap(), RunLimits::default()),
        Err(RunError::MissingMember { .. })
    ));
    assert_eq!(machine.charged(), fuel);
}
