//! `Scripts`: many scripts through one value give what `check_script`
//! gives for each. The Prelude is checked on its own once for the value.
//! Scripts with no files share the first check of the host declarations
//! that passes, Prelude module included; a script with a syntax, name or
//! type error does not reach that check, and each script that brings
//! files makes its own. The comparisons of Prelude types with that check
//! are shared the same way.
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
                "{:?} {} {:?} {:?} {:?} {:?} {:?}",
                report.source(),
                report.offset(),
                report.warnings(),
                report.diagnostics(),
                report.entries(),
                report.executable().map(Executable::preparation_charges),
                report.executable().map(|code| (
                    code.0.catalog.revision,
                    &code.0.catalog.generations.spaces,
                    &code.0.catalog.generations.rows,
                )),
            )
        },
    )
}

/// Scripts that pass, that fail with diagnostics, that fail to parse, that
/// bring files and one whose file does not parse.
fn cases() -> Vec<(&'static str, Vec<(String, String)>)> {
    vec![
        ("1", vec![]),
        // Each names a Prelude type that `1` does not compare.
        ("Ok 1", vec![]),
        ("True", vec![]),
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

/// One input of the table: everything `check_script` takes.
struct Case {
    source: &'static str,
    home: &'static str,
    files: Vec<(String, String)>,
    options: check::Options,
    limits: ProducerLimits,
    declaration_limits: Limits,
}
fn case(source: &'static str) -> Case {
    Case {
        source,
        home: "main",
        files: vec![],
        options: check::Options::default(),
        limits: ProducerLimits::default(),
        declaration_limits: Limits::default(),
    }
}
fn prepared_library() -> crate::library::Prepared {
    use crate::library::{self, Source};
    library::prepare_bound(
        &[Source {
            name: "lib",
            text: "pub value = 7",
            dependencies: &[],
        }],
        &["lib"],
        &host(),
        library::Limits {
            modules: 1,
            source_bytes: 100,
        },
        &[],
    )
    .unwrap()
}
/// Both entry points of one host: what `check_script` or
/// `check_prepared_script` gives, and what a `Scripts` made for the case's
/// limits gives for the same inputs.
fn both_ways(prepared: Option<&crate::library::Prepared>, case: &Case) {
    let given = || {
        let files = case.files.clone();
        match prepared {
            None => Executable::check_script(
                case.source,
                case.home,
                files,
                &host(),
                case.options,
                case.declaration_limits,
                case.limits,
            ),
            Some(prepared) => Executable::check_prepared_script(
                case.source,
                case.home,
                files,
                prepared,
                case.options,
                case.declaration_limits,
                case.limits,
            ),
        }
    };
    let expected = shape(given());
    let made = prepared.map_or_else(
        || Scripts::new(host(), case.declaration_limits, case.limits),
        |prepared| {
            Scripts::with_prepared(
                prepared.clone(),
                case.declaration_limits,
                case.limits,
            )
        },
    );
    let check = |scripts: &Scripts, source, files| {
        shape(scripts.check(source, case.home, files, case.options))
    };
    let name = format!(
        "{:?} {} prepared {}",
        case.source,
        case.home,
        prepared.is_some()
    );
    let Ok(scripts) = made else {
        // Refused for the Prelude: `check_script` is refused the same way.
        assert_eq!(expected, format!("{:?}", made.err().unwrap()), "{name}");
        return;
    };
    // A script with no files first, so the kept declarations are there
    // for the second and third call.
    let _ = check(&scripts, "1", vec![]);
    for _ in 0..3 {
        assert_eq!(
            check(&scripts, case.source, case.files.clone()),
            expected,
            "{name}"
        );
    }
}

/// The cases that bring their own options, home, files or declaration limits.
fn own_cases() -> Vec<Case> {
    let script = SCRIPT;
    vec![
        case("1"),
        case("use io\nio.write 3"),
        case("missing_name"),
        case("1 +"),
        // A script that warns.
        case("g = x (y = 0) => x\ng(1, 2)"),
        // The options of the check.
        Case {
            options: check::Options {
                strict: true,
                ..check::Options::default()
            },
            ..case(
                "f: Integer -> Integer -> Integer = (a, b) => a + b\n1 | f(2)",
            )
        },
        Case {
            options: check::Options {
                compile_budget: 3,
                ..check::Options::default()
            },
            ..case("[1, 2] | fold(0)(a b => a + b)")
        },
        Case {
            options: check::Options {
                compile_budget: 0,
                ..check::Options::default()
            },
            ..case("Compile (1 + 2)")
        },
        Case {
            options: check::Options {
                strict: true,
                ..check::Options::default()
            },
            ..case("x => x")
        },
        // A script that does not parse never reaches the host
        // declarations, so only the value's own check of the Prelude
        // can refuse it.
        Case {
            declaration_limits: Limits {
                nodes: 1000,
                ..Limits::default()
            },
            ..case("1 +")
        },
        // Another home, with a file beside it.
        Case {
            home: "base",
            files: files("base.child", "pub value = 7"),
            ..case("use self.child\nchild.value")
        },
        // An empty file, and a file the script does not use.
        Case {
            files: files("extra", ""),
            ..case("1")
        },
        Case {
            files: files("extra", "pub value = 7"),
            ..case("use io\nio.read ()")
        },
        // Declaration limits other than the default.
        Case {
            declaration_limits: Limits {
                modules: 0,
                ..Limits::default()
            },
            ..case(script)
        },
        Case {
            declaration_limits: Limits {
                modules: 1,
                ..Limits::default()
            },
            files: files("extra", "pub value = 7"),
            ..case("use extra\nextra.value")
        },
        Case {
            declaration_limits: Limits {
                nodes: 1000,
                ..Limits::default()
            },
            ..case(script)
        },
    ]
}

const SCRIPT: &str = "use io\nio.write 3";

#[test]
fn a_table_of_cases_gives_what_the_single_entry_points_give() {
    let prepared = prepared_library();
    let need = |prepared: Option<&crate::library::Prepared>| {
        let declarations =
            prepared.map_or_else(host, |p| p.declarations().clone());
        Producer::prelude(
            &declarations,
            None,
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap()
        .2
    };
    let mut cases = own_cases();
    let script = SCRIPT;
    // Limits on the producer: each counter at what the Prelude needs, so
    // the value is made. The script is then refused inside `check` for
    // nodes, edges and members, and passes for work, of which the
    // Prelude needs more than the script. Work and nodes one under the
    // need refuse the value.
    for needed in [need(None), need(Some(&prepared))] {
        for limits in [
            ProducerLimits {
                nodes: needed.nodes,
                ..Default::default()
            },
            ProducerLimits {
                edges: needed.edges,
                ..Default::default()
            },
            ProducerLimits {
                members: needed.members,
                ..Default::default()
            },
            ProducerLimits {
                work: needed.work,
                ..Default::default()
            },
            ProducerLimits {
                work: needed.work - 1,
                ..Default::default()
            },
            ProducerLimits {
                nodes: needed.nodes - 1,
                ..Default::default()
            },
        ] {
            cases.push(Case {
                limits,
                ..case(script)
            });
        }
    }
    for case in &cases {
        both_ways(None, case);
        both_ways(Some(&prepared), case);
    }
    // A file with the name of a prepared source is refused by both.
    let clash = Case {
        files: files("lib", "pub value = 1"),
        ..case("use lib\nlib.value")
    };
    both_ways(Some(&prepared), &clash);
}

/// Lowering a generic use charges nodes before the host declarations are
/// asked for, so kept charges can fail to fit a meter for nodes. The
/// script then checks the declarations itself and names that bound.
#[test]
fn kept_charges_that_do_not_fit_name_the_bound_of_a_single_check() {
    let mut wide = host();
    for module in 0..40 {
        let text = ["f0", "f1", "f2", "f3"]
            .map(|name| format!("pub {name}: Integer -> Integer\n"))
            .concat();
        wide.module(&format!("m{module}"), &text).unwrap();
    }
    let alone = |source, limits| {
        Executable::check_script(
            source,
            "main",
            vec![],
            &wide,
            check::Options::default(),
            Limits::default(),
            limits,
        )
    };
    // What checking these declarations charges, as a value keeps it.
    let measured = Scripts::new(
        wide.clone(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    through(&measured, &("1", vec![])).unwrap();
    // Just enough nodes for that check: it passes and is kept, and any
    // node charged before it leaves no room for the kept charges.
    let limits = ProducerLimits {
        nodes: measured.kept_charges().unwrap().nodes,
        ..ProducerLimits::default()
    };
    let shared = Scripts::new(wide.clone(), Limits::default(), limits).unwrap();
    let _ = through(&shared, &("1", vec![]));
    assert!(shared.kept_charges().is_some(), "`1` leaves them kept");
    let generic = "f = x => x\nf 1";
    let expected = shape(alone(generic, limits));
    assert_eq!(expected, "LimitExceeded { bound: Nodes }");
    assert_eq!(shape(through(&shared, &(generic, vec![]))), expected);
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

fn comparisons() -> usize {
    BUILTIN_COMPARISONS.with(core::cell::Cell::get)
}
/// The comparisons `run` made, not counting kept ones.
fn compared(run: impl FnOnce()) -> usize {
    let before = comparisons();
    run();
    comparisons() - before
}

#[test]
fn a_later_script_of_one_value_compares_no_prelude_type_again() {
    let shared = scripts(ProducerLimits::default());
    let check = |source| {
        compared(|| {
            through(&shared, &(source, vec![])).unwrap();
        })
    };
    assert_eq!(check("1"), 4, "the first script makes them");
    for source in ["2", "use io\nio.read ()", "f = x => x\nf 1", "1"] {
        assert_eq!(check(source), 0, "{source}");
    }
    let alone = compared(|| {
        alone(&("1", vec![]), ProducerLimits::default()).unwrap();
    });
    assert_eq!(alone, 4, "a single check makes its own");
}

/// The limit is what the first script needs. The second is charged nodes
/// for its generic uses before the comparisons, so the kept check of the
/// declarations fits and a kept comparison does not.
#[test]
fn a_kept_comparison_that_does_not_fit_is_made_and_names_its_bound() {
    let first = alone(&("1", vec![]), ProducerLimits::default()).unwrap();
    let limits = ProducerLimits {
        nodes: first.executable().unwrap().preparation_charges().nodes,
        ..ProducerLimits::default()
    };
    let shared = scripts(limits);
    through(&shared, &("1", vec![])).unwrap();
    assert_eq!(shared.kept_comparisons().len(), 4, "all four are kept");
    let uses = (0..400)
        .map(|n| format!("y{n} = f 1\n"))
        .collect::<Vec<_>>()
        .concat();
    let source = format!("f = x => x\n{uses}1");
    let generic = (source.as_str(), vec![]);
    let expected = shape(alone(&generic, limits));
    assert_eq!(expected, "LimitExceeded { bound: Nodes }");
    let made = compared(|| {
        assert_eq!(shape(through(&shared, &generic)), expected);
    });
    assert_eq!(made, 1, "the kept ones that fit are not made again");

    // The other order: a comparison that is refused is not kept.
    let shared = scripts(limits);
    assert_eq!(shape(through(&shared, &generic)), expected);
    let kept = shared.kept_comparisons().len();
    assert!(
        (1..4).contains(&kept),
        "some passed, one was refused: {kept}"
    );
    let small = ("1", vec![]);
    assert_eq!(
        shape(through(&shared, &small)),
        shape(alone(&small, limits))
    );
}

#[test]
fn scripts_with_files_and_without_give_what_check_script_gives() {
    let plain = ("1", vec![]);
    let with = ("use extra\nextra.value", files("extra", "pub value = 7"));
    for order in [[&plain, &with, &plain], [&with, &plain, &with]] {
        let shared = scripts(ProducerLimits::default());
        for case in order {
            assert_eq!(
                shape(through(&shared, case)),
                shape(alone(case, ProducerLimits::default())),
                "{}",
                case.0
            );
        }
    }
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
        let latest = code.to_run(None, &meter).unwrap();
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
