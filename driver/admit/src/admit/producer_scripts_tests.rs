//! `Scripts`: many scripts through one value give what `check_script`
//! gives for each, with the Prelude and the host declarations checked once.
use super::*;
use crate::admit::{
    CheckedMachine, Limits, Offer, OfferLimits, Offers, ProducerLimits,
    RunLimits, Transport,
};
use crate::embed::{Outcome, Reply};
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::{Charges, RunMeter};
use crate::value::Value;
use crate::{check, decl::Declarations};
use alloc::{format, string::ToString, vec};

const IO: &str = "pub read: () -> Integer\npub write: Integer -> ()";

fn host() -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("io", IO).unwrap();
    declarations
}
fn files(stem: &str, text: &str) -> Vec<(String, String)> {
    vec![(stem.to_string(), text.to_string())]
}
fn counts() -> (usize, usize) {
    (
        PRELUDE_CHECKS.with(core::cell::Cell::get),
        HOST_CHECKS.with(core::cell::Cell::get),
    )
}
fn alone(
    (source, files): &(&str, Vec<(String, String)>),
    limits: ProducerLimits,
) -> Result<CheckedReport, PrepareError> {
    Executable::check_script(
        source,
        "main",
        files.clone(),
        &host(),
        check::Options::default(),
        Limits::default(),
        limits,
    )
}
fn through(
    scripts: &Scripts,
    (source, files): &(&str, Vec<(String, String)>),
) -> Result<CheckedReport, PrepareError> {
    scripts.check(source, "main", files.clone(), check::Options::default())
}
/// Everything of a report a host reads, with the charges of its code.
fn shape(report: Result<CheckedReport, PrepareError>) -> String {
    report.map_or_else(
        |error| format!("{error:?}"),
        |report| {
            format!(
                "{:?} {} {:?} {:?} {:?} {:?}",
                report.source(),
                report.offset(),
                report.warnings(),
                report.diagnostics(),
                report.entries(),
                report.executable().map(Executable::preparation_charges),
            )
        },
    )
}

/// Scripts that pass, that fail with diagnostics, that fail to parse, that
/// bring files and one whose file does not parse.
fn cases() -> Vec<(&'static str, Vec<(String, String)>)> {
    vec![
        ("1", vec![]),
        ("use io\nio.read ()", vec![]),
        ("missing_name", vec![]),
        ("use io\nio.write 3", vec![]),
        ("1 +", vec![]),
        ("use io\nio.read 1", vec![]),
        ("x = 1\nx + 1", vec![]),
        ("use extra\nextra.value", files("extra", "pub value = 7")),
        ("use extra\nextra.value", files("extra", "pub value = ")),
        ("use io\nio.write 4", vec![]),
    ]
}

fn scripts(limits: ProducerLimits) -> Scripts {
    Scripts::new(host(), Limits::default(), limits).unwrap()
}

#[test]
fn every_script_gives_what_check_script_gives_in_any_order() {
    let cases = cases();
    let expected: Vec<_> = cases
        .iter()
        .map(|case| shape(alone(case, ProducerLimits::default())))
        .collect();
    let shared = scripts(ProducerLimits::default());
    // Forward, backward, and each script twice in a row.
    let order: Vec<usize> = (0..cases.len())
        .chain((0..cases.len()).rev())
        .flat_map(|n| [n, n])
        .collect();
    for n in order {
        assert_eq!(
            shape(through(&shared, &cases[n])),
            expected[n],
            "script {n}: {}",
            cases[n].0
        );
    }
}

#[test]
fn limits_refuse_a_script_as_when_checked_alone() {
    let case = ("use io\nio.write 3", vec![]);
    // The Prelude is the largest charge of a check; limits just under
    // and at what it needs.
    let needed = Producer::prelude(
        &host(),
        None,
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .2
    .work;
    for work in [needed - 1, needed] {
        let limits = ProducerLimits {
            work,
            ..ProducerLimits::default()
        };
        let expected = shape(alone(&case, limits));
        let shared = Scripts::new(host(), Limits::default(), limits);
        for _ in 0..2 {
            let given = shared.as_ref().map_or_else(
                |error| format!("{error:?}"),
                |shared| shape(through(shared, &case)),
            );
            assert_eq!(given, expected, "work limit {work}");
        }
        assert_eq!(shared.is_ok(), work == needed);
    }
}

#[test]
fn kept_declarations_charge_a_script_what_checking_them_charged() {
    let checked = Rc::new(
        CheckedDeclarations::check(&host(), &[], Limits::default()).unwrap(),
    );
    let kept = scripts::SharedDeclarations::default();
    let none = Charges::default();
    let paid = Charges {
        nodes: 2,
        edges: 3,
        members: 1,
        work: 10,
    };
    let limits = |work| ProducerLimits {
        work,
        ..ProducerLimits::default()
    };
    assert!(
        kept.replay(&RunMeter::new(limits(10))).is_none(),
        "nothing kept"
    );
    kept.keep(&checked, paid, Charges { work: 17, ..paid });
    let meter = RunMeter::new(limits(6));
    assert!(kept.replay(&meter).is_none(), "7 does not fit under 6");
    assert_eq!((meter.charges(), meter.exhausted()), (none, None));
    let meter = RunMeter::new(limits(7));
    assert!(Rc::ptr_eq(&kept.replay(&meter).unwrap(), &checked));
    assert_eq!(meter.charges(), Charges { work: 7, ..none });
}

#[test]
/// Counts `Producer::prelude` calls (the Prelude checked on its own) and
/// the checks of host declarations by scripts (each covers the Prelude
/// module again).
fn many_scripts_make_one_prelude_check_and_one_host_declarations_check() {
    let (prelude, declarations) = counts();
    let shared = scripts(ProducerLimits::default());
    for source in ["1", "2", "use io\nio.read ()", "missing_name", "3 +", "4"] {
        let _ = through(&shared, &(source, vec![])).unwrap();
    }
    // The script that fails to parse never reaches the declarations.
    let (prelude_after, declarations_after) = counts();
    assert_eq!(prelude_after - prelude, 1);
    assert_eq!(declarations_after - declarations, 1);
}

#[test]
fn a_script_with_files_checks_its_declarations_with_them() {
    let shared = scripts(ProducerLimits::default());
    let plain = ("1", vec![]);
    let with = ("use extra\nextra.value", files("extra", "pub value = 7"));
    through(&shared, &plain).unwrap();
    let (_, before) = counts();
    through(&shared, &with).unwrap();
    through(&shared, &with).unwrap();
    let (_, after) = counts();
    assert_eq!(after - before, 2, "each with its own files");
    through(&shared, &plain).unwrap();
    assert_eq!(counts().1, after, "the script without files still shares");
}

#[test]
fn separate_calls_make_a_prelude_check_and_a_declarations_check_each_time() {
    let (prelude, declarations) = counts();
    for _ in 0..3 {
        alone(&("1", vec![]), ProducerLimits::default()).unwrap();
    }
    let (prelude_after, declarations_after) = counts();
    assert_eq!(prelude_after - prelude, 3);
    assert_eq!(declarations_after - declarations, 3);
}

#[test]
fn an_executable_admitted_after_others_were_checked_is_not_compiled_again() {
    let shared = scripts(ProducerLimits::default());
    let codes: Vec<Executable> = (0..5)
        .map(|n| {
            through(&shared, &(&*format!("{n}").leak(), vec![]))
                .unwrap()
                .into_executable()
                .unwrap()
        })
        .collect();
    for code in &codes {
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let latest = code.in_latest(&meter).unwrap();
        assert!(Rc::ptr_eq(&latest.0, &code.0), "the same code");
        // The newest catalog is looked up and confirmed, nothing more.
        assert_eq!(meter.charges().edges, 2);
    }
}

#[test]
fn a_prepared_library_gives_what_check_prepared_script_gives() {
    use crate::library::{self, Source};
    let declarations = host();
    let prepared = library::prepare_bound(
        &[Source {
            name: "lib",
            text: "pub value = 7",
            dependencies: &[],
        }],
        &["lib"],
        &declarations,
        library::Limits {
            modules: 1,
            source_bytes: 100,
        },
        &[],
    )
    .unwrap();
    let shared = Scripts::with_prepared(
        prepared.clone(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let cases = [
        ("use lib\nlib.value", vec![]),
        ("use io\nio.read ()", vec![]),
        ("use lib\nlib.value", files("lib", "pub value = 1")),
        ("use extra\nextra.value", files("extra", "pub value = 7")),
        ("missing_name", vec![]),
    ];
    let expected: Vec<_> = cases
        .iter()
        .map(|case| {
            shape(Executable::check_prepared_script(
                case.0,
                "main",
                case.1.clone(),
                &prepared,
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            ))
        })
        .collect();
    let before = counts().1;
    for _ in 0..2 {
        for (case, expected) in cases.iter().zip(&expected) {
            assert_eq!(&shape(through(&shared, case)), expected, "{}", case.0);
        }
    }
    // Three scripts bring no files, and one check serves them in both
    // rounds. One with files is refused for a stem the library has; the
    // other checks its own declarations each time.
    assert_eq!(counts().1 - before, 1 + 2);
}

#[test]
fn a_hundred_one_line_scripts_are_prepared_admitted_and_run() {
    let checked =
        CheckedDeclarations::check(&host(), &[], Limits::default()).unwrap();
    let write = checked
        .members()
        .iter()
        .position(|source| source.member.name == "write")
        .and_then(|selector| checked.declaration(selector))
        .unwrap();
    let rows = vec![Offer::new(
        write,
        Transport::Scalar,
        |printed: &mut Vec<i64>, call| {
            let [Value::Int(n)] = call.arguments() else {
                return Reply::Value(Err(String::from("one Integer")));
            };
            printed.push(*n);
            Reply::Value(Ok(Value::Unit))
        },
    )];
    let offers =
        Rc::new(Offers::new(checked, rows, OfferLimits::default()).unwrap());
    let shared = scripts(ProducerLimits::default());
    let codes: Vec<Executable> = (0..100)
        .map(|n| {
            let text = format!("use io\nio.write {n}");
            through(&shared, &(&*text, vec![]))
                .unwrap()
                .into_executable()
                .unwrap()
        })
        .collect();
    let (mut printed, limits) = (Vec::new(), RunLimits::default());
    // Admission comes after every script was checked.
    for code in &codes {
        let mut machine = CheckedMachine::new(Rc::clone(&offers), None);
        let mut outcome = machine.run(code, limits).unwrap();
        while let Outcome::Request(_) = outcome {
            let (call, reply) =
                machine.dispatch(&mut printed, limits).unwrap().into_parts();
            outcome = machine.reply(&call, reply, limits).unwrap();
        }
        assert!(matches!(outcome, Outcome::Done(Ok(Value::Unit))));
    }
    assert_eq!(printed, (0..100).collect::<Vec<i64>>());
}
