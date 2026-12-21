use super::checked_session::{CheckedReport, CheckedSession};
use super::code::Executable;
use super::preparation::CompileContext;
use super::*;
use crate::admit::{Limits, PrepareError, ProducerLimits};
use crate::check;
use crate::embed::{Outcome, Reply, Request};
use crate::hir;
use crate::infer::catalog::CheckedDeclarations;
use alloc::format;

/// Ten steps: plain lines, a diagnostic, and a file reply that changes
/// the file set mid-session.
const LINES: [&str; 10] = [
    "a1 = 1",
    "a2 = a1 + 1",
    "s = \"text\"",
    "missing_name",
    "use definitions\ndefinitions.answer",
    "a3 = a2 + definitions.answer",
    "make = n => [n, n + 1]\nk = make a3\nk",
    "pair = (s, 1.5)",
    "a4 = a3 * 7",
    "(a4, pair, k)",
];
const FILE: &str = "pub answer = 7";

fn session(limits: ProducerLimits) -> CheckedSession {
    CheckedSession::new(
        crate::decl::Declarations::new(),
        check::Options::default(),
        Limits::default(),
        limits,
    )
    .unwrap()
}
fn forget(session: &CheckedSession) {
    *session.owner.remembered.borrow_mut() = None;
}
fn remembered(session: &CheckedSession) -> Option<Rc<CheckedDeclarations>> {
    session
        .owner
        .remembered
        .borrow()
        .as_ref()
        .map(|entry| Rc::clone(&entry.checked_declarations))
}
fn compared(session: &CheckedSession) -> (Vec<String>, Vec<(usize, bool)>) {
    session.owner.remembered.borrow().as_ref().map_or_else(
        Default::default,
        |entry| {
            (
                entry.compared.builtins.iter().cloned().collect(),
                entry
                    .compared
                    .declarations
                    .iter()
                    .map(|(k, v)| (*k, *v))
                    .collect(),
            )
        },
    )
}
/// One step to its report, answering the file request; `cold` forgets
/// the producer's entry before every check so each one rebuilds.
fn step(
    session: &mut CheckedSession,
    text: &str,
    cold: bool,
) -> Result<CheckedReport, PrepareError> {
    if cold {
        forget(session);
    }
    match session.line(text) {
        Outcome::Done(report) => report,
        Outcome::Request(Request::File { .. }) => {
            if cold {
                forget(session);
            }
            match session.reply(Reply::File(Some(FILE.into()))).unwrap() {
                Outcome::Done(report) => report,
                Outcome::Request(_) => panic!("second request"),
            }
        }
        Outcome::Request(_) => panic!("host call"),
    }
}
#[test]
fn prepared_session_reuses_then_rebuilds_its_declarations() {
    use crate::library::{self, Binding, Source};
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module(
            "h",
            "use owner.value\npub get: (n: Integer = value) -> Integer",
        )
        .unwrap();
    let input = library::prepare_bound(
        &[
            Source {
                name: "owner",
                text: "use leaf\npub value = leaf.value",
                dependencies: &["target"],
            },
            Source {
                name: "target",
                text: "pub value = 7",
                dependencies: &[],
            },
        ],
        &["owner"],
        &declarations,
        library::Limits {
            modules: 2,
            source_bytes: 1000,
        },
        &[Binding {
            owner: "owner",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap();
    let mut session = CheckedSession::with_prepared(
        input,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut accept = |line| {
        let report = step(&mut session, line, false).unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        remembered(&session).unwrap()
    };
    let first = accept("use owner");
    assert!(Rc::ptr_eq(&first, &accept("owner.value")));
    let changed = accept("use definitions");
    assert!(!Rc::ptr_eq(&first, &changed));
    assert!(Rc::ptr_eq(&changed, &accept("owner.value")));
}

fn rebuilt(session: &CheckedSession) -> String {
    format!(
        "{:?}",
        crate::infer::declarations::check_context_bounded(
            session.source.admission_declarations(),
            SourceContext::raw(session.source.admission_files()),
            Limits::default(),
            Rc::new(RunMeter::new(ProducerLimits::default())),
        )
        .unwrap()
    )
}
fn at_most(
    charges: super::super::Charges,
    bound: super::super::Charges,
) -> bool {
    charges.nodes <= bound.nodes
        && charges.edges <= bound.edges
        && charges.members <= bound.members
        && charges.work <= bound.work
}

#[test]
fn remembered_declarations_and_comparisons_match_rebuilding_every_step() {
    let mut warm = session(ProducerLimits::default());
    let mut cold = session(ProducerLimits::default());
    let mut previous = None;
    for (index, text) in LINES.into_iter().enumerate() {
        let hot = step(&mut warm, text, false).unwrap();
        let rebuilt_report = step(&mut cold, text, true).unwrap();
        assert_eq!(hot.source(), rebuilt_report.source());
        assert_eq!(
            format!("{:?}", hot.diagnostics()),
            format!("{:?}", rebuilt_report.diagnostics()),
            "line {index}"
        );
        assert_eq!(
            format!("{:?}", hot.warnings()),
            format!("{:?}", rebuilt_report.warnings())
        );
        assert_eq!(
            hot.accepted().is_some(),
            rebuilt_report.accepted().is_some()
        );
        assert_eq!(
            hot.executable().is_some(),
            rebuilt_report.executable().is_some()
        );
        assert_eq!(warm.source.source(), cold.source.source());
        let remembered_declarations = remembered(&warm).unwrap();
        // A cold executable keeps the declarations its step just checked.
        // For other steps, check them again here for comparison.
        if let (Some(hot), Some(rebuilt_executable)) =
            (hot.executable(), rebuilt_report.executable())
        {
            assert!(Rc::ptr_eq(
                &hot.0.catalog.checked_declarations,
                &remembered_declarations
            ));
            assert_eq!(
                format!("{:?}", hot.0.catalog.checked_declarations),
                format!(
                    "{:?}",
                    rebuilt_executable.0.catalog.checked_declarations
                )
            );
            assert_eq!(
                *hot.0.catalog.tables.borrow(),
                *rebuilt_executable.0.catalog.tables.borrow()
            );
            assert_eq!(
                hot.0.catalog.prelude_selectors,
                rebuilt_executable.0.catalog.prelude_selectors
            );
            // Recalling only removes charges; it never adds any.
            assert!(at_most(
                hot.preparation_charges(),
                rebuilt_executable.preparation_charges()
            ));
        } else {
            assert_eq!(format!("{remembered_declarations:?}"), rebuilt(&warm));
        }
        match index {
            0 => assert!(previous.is_none()),
            // The file reply changed the file set: that step must miss.
            4 => {
                assert!(!Rc::ptr_eq(
                    previous.as_ref().unwrap(),
                    &remembered_declarations
                ));
            }
            _ => {
                assert!(Rc::ptr_eq(
                    previous.as_ref().unwrap(),
                    &remembered_declarations
                ));
            }
        }
        previous = Some(remembered_declarations);
    }
    comparisons_match_fresh_ones(&warm);
}
/// Every remembered comparison is the verdict a fresh comparison gives.
fn comparisons_match_fresh_ones(warm: &CheckedSession) {
    let checked_declarations = remembered(warm).unwrap();
    let (builtins, declarations) = compared(warm);
    assert!(!builtins.is_empty());
    assert!(!declarations.is_empty());
    let intrinsics = &warm.owner.intrinsics;
    for label in &builtins {
        crate::infer::declarations::compatible_builtin_type(
            warm.source.admission_declarations(),
            SourceContext::raw(warm.source.admission_files()),
            &checked_declarations,
            &warm.owner.canonical,
            intrinsics,
            label,
            &mut crate::meter::declarations::DeclarationMeter::with_run(
                Limits::default(),
                Rc::new(RunMeter::new(ProducerLimits::default())),
            ),
        )
        .unwrap();
    }
    let context = CompileContext::new(
        Rc::clone(&warm.owner),
        Rc::new(RunMeter::new(ProducerLimits::default())),
        Limits::default(),
    );
    for (index, verdict) in declarations {
        let declaration = hir::Declaration {
            index,
            ..warm
                .source
                .admission_tables()
                .unwrap()
                .declarations
                .iter()
                .find(|d| d.index == index)
                .unwrap()
                .clone()
        };
        assert_eq!(
            context
                .compare_declaration(
                    warm.source.admission_declarations(),
                    &checked_declarations,
                    &declaration,
                )
                .unwrap(),
            verdict
        );
    }
}

#[test]
fn any_change_to_the_key_misses() {
    let mut warm = session(ProducerLimits::default());
    step(&mut warm, LINES[4], false).unwrap();
    let declarations = warm.source.admission_declarations().clone();
    let files = warm.source.admission_files().to_vec();
    let owner = &warm.owner;
    assert!(owner
        .recall(&declarations, &files, Limits::default())
        .is_some());
    assert!(owner
        .recall(&declarations, &[], Limits::default())
        .is_none());
    let mut edited = files.clone();
    edited[0].1 =
        crate::parse::parse(crate::lex::lex("pub answer = 8")).unwrap();
    assert!(owner
        .recall(&declarations, &edited, Limits::default())
        .is_none());
    let mut renamed = files.clone();
    renamed[0].0 = "other".into();
    assert!(owner
        .recall(&declarations, &renamed, Limits::default())
        .is_none());
    let mut host = declarations.clone();
    host.module("host", "pub extra: Integer").unwrap();
    assert!(owner.recall(&host, &files, Limits::default()).is_none());
    let tighter = Limits {
        work: Limits::default().work - 1,
        ..Limits::default()
    };
    assert!(owner.recall(&declarations, &files, tighter).is_none());
}

#[test]
fn first_line_at_the_declaration_limit_is_refused_as_before() {
    let charged = step(&mut session(ProducerLimits::default()), "x = 1", false)
        .unwrap()
        .executable()
        .unwrap()
        .preparation_charges();
    // Construction uses its own meter; only the line's meter is limited.
    let limited = |limits| {
        let mut session = session(ProducerLimits::default());
        session.limits = limits;
        session
    };
    // Exactly the charged quota admits the building line.
    let exact = ProducerLimits {
        nodes: charged.nodes,
        edges: charged.edges,
        members: charged.members,
        work: charged.work,
    };
    let mut admitted = limited(exact);
    let report = step(&mut admitted, "x = 1", false).unwrap();
    assert_eq!(report.executable().unwrap().preparation_charges(), charged);
    assert!(remembered(&admitted).is_some());
    // One less in any charged counter refuses it, remembering nothing.
    for (bound, charge, limit) in [
        (
            RunBound::Nodes,
            charged.nodes,
            ProducerLimits {
                nodes: charged.nodes.saturating_sub(1),
                ..exact
            },
        ),
        (
            RunBound::Edges,
            charged.edges,
            ProducerLimits {
                edges: charged.edges.saturating_sub(1),
                ..exact
            },
        ),
        (
            RunBound::Members,
            charged.members,
            ProducerLimits {
                members: charged.members.saturating_sub(1),
                ..exact
            },
        ),
        (
            RunBound::Work,
            usize::try_from(charged.work).unwrap(),
            ProducerLimits {
                work: charged.work.saturating_sub(1),
                ..exact
            },
        ),
    ] {
        if charge == 0 {
            continue;
        }
        let mut refused = limited(limit);
        assert!(
            matches!(
                step(&mut refused, "x = 1", false),
                Err(PrepareError::LimitExceeded { bound: refused_bound }) if refused_bound == bound
            ),
            "{bound:?}"
        );
        assert!(remembered(&refused).is_none());
        assert_eq!(refused.source.source(), "");
        assert!(refused.owner.published.borrow().latest.is_none());
    }
}

#[test]
fn a_recalling_line_is_refused_wherever_its_rebuilding_twin_is() {
    let mut warm = session(ProducerLimits::default());
    let mut cold = session(ProducerLimits::default());
    step(&mut warm, "x = 1", false).unwrap();
    step(&mut cold, "x = 1", false).unwrap();
    let text = "y = x + 1";
    let hit = step(&mut warm, text, false)
        .unwrap()
        .executable()
        .unwrap()
        .preparation_charges();
    let miss = step(&mut cold, text, true)
        .unwrap()
        .executable()
        .unwrap()
        .preparation_charges();
    assert!(hit.nodes <= miss.nodes && hit.edges <= miss.edges);
    assert!(hit.members <= miss.members && hit.work < miss.work);
    // Below the cost of reuse in any counter, both reuse and a fresh
    // check must fail. Neither may change the session or its cached
    // declarations.
    let full = ProducerLimits::default();
    for (bound, limits) in [
        (
            RunBound::Nodes,
            ProducerLimits {
                nodes: hit.nodes - 1,
                ..full
            },
        ),
        (
            RunBound::Edges,
            ProducerLimits {
                edges: hit.edges - 1,
                ..full
            },
        ),
        (
            RunBound::Work,
            ProducerLimits {
                work: hit.work - 1,
                ..full
            },
        ),
    ] {
        for recall in [true, false] {
            let mut limited = session(full);
            step(&mut limited, "x = 1", false).unwrap();
            // Tighten only the later line's meter.
            limited.limits = limits;
            let before = remembered(&limited).unwrap();
            let compared_before = compared(&limited);
            let source = String::from(limited.source.source());
            assert!(
                matches!(
                    step(&mut limited, text, !recall),
                    Err(PrepareError::LimitExceeded { bound: refused }) if refused == bound
                ),
                "{bound:?} recall={recall}"
            );
            assert_eq!(limited.source.source(), source);
            if recall {
                assert!(Rc::ptr_eq(&remembered(&limited).unwrap(), &before));
                assert_eq!(compared(&limited), compared_before);
            } else {
                assert!(remembered(&limited).is_none());
            }
        }
    }
    // Exactly the recalling line's charge admits it.
    let mut exact = session(ProducerLimits::default());
    step(&mut exact, "x = 1", false).unwrap();
    exact.limits = ProducerLimits {
        nodes: hit.nodes,
        edges: hit.edges,
        members: hit.members,
        work: hit.work,
    };
    assert_eq!(
        step(&mut exact, text, false)
            .unwrap()
            .executable()
            .unwrap()
            .preparation_charges(),
        hit
    );
}

/// Charges of `text` as the first line of a fresh session; `reuse:
/// false` turns comparison reuse off, as every attempt was before.
fn first_line(
    text: &str,
    reuse: bool,
    limits: ProducerLimits,
) -> Result<super::super::Charges, PrepareError> {
    let mut session = session(ProducerLimits::default());
    session.owner.reuse.set(reuse);
    // Construction uses its own meter; only the line's meter is limited.
    session.limits = limits;
    let charged = step(&mut session, text, false)
        .map(|report| report.executable().unwrap().preparation_charges());
    if charged.is_err() {
        assert!(remembered(&session).is_none());
        assert_eq!(session.source.source(), "");
    }
    charged
}
fn script(
    text: &str,
    limits: ProducerLimits,
) -> Result<super::super::Charges, PrepareError> {
    Executable::check_script(
        text,
        "main",
        Vec::new(),
        &crate::decl::Declarations::new(),
        check::Options::default(),
        Limits::default(),
        limits,
    )
    .map(|report| report.executable().unwrap().preparation_charges())
}
/// Exactly `charged` admits `run`; one less in any counter refuses it
/// at that counter.
fn refused_just_below(
    charged: super::super::Charges,
    run: impl Fn(ProducerLimits) -> Result<super::super::Charges, PrepareError>,
) {
    let exact = ProducerLimits {
        nodes: charged.nodes,
        edges: charged.edges,
        members: charged.members,
        work: charged.work,
    };
    assert_eq!(run(exact).unwrap(), charged);
    for (bound, limits) in [
        (
            RunBound::Nodes,
            ProducerLimits {
                nodes: charged.nodes - 1,
                ..exact
            },
        ),
        (
            RunBound::Edges,
            ProducerLimits {
                edges: charged.edges - 1,
                ..exact
            },
        ),
        (
            RunBound::Members,
            ProducerLimits {
                members: charged.members - 1,
                ..exact
            },
        ),
        (
            RunBound::Work,
            ProducerLimits {
                work: charged.work - 1,
                ..exact
            },
        ),
    ] {
        assert!(
            matches!(
                run(limits),
                Err(PrepareError::LimitExceeded { bound: refused }) if refused == bound
            ),
            "{bound:?}"
        );
    }
}

/// Repeated literals, compile-time units and declarations each repeat
/// an intrinsic comparison within one attempt. A building line and a
/// script pay for every repeat, exactly as with nothing reused.
#[test]
fn repeated_comparisons_in_one_attempt_are_each_charged() {
    let full = ProducerLimits::default();
    for text in [
        "x = 1 + 2 + 3 + 4 + 5",
        "Compile (1 + 2)\nCompile (3 + 4)",
        "u: U8 = 3\nv: U8 = 4\nw: U8 = 5",
    ] {
        assert_eq!(
            first_line(text, true, full).unwrap(),
            first_line(text, false, full).unwrap(),
            "{text:?}"
        );
    }
    let text = "x = 1 + 2 + 3 + 4 + 5";
    let base = first_line(text, false, full).unwrap();
    refused_just_below(base, |limits| first_line(text, true, limits));
    // A script differs from a session line by a fixed source charge
    // only, which `x = 1` (no repeated comparison) measures. Its
    // construction meters separately under the same limits, so only
    // the charges are compared.
    let line = first_line("x = 1", false, full).unwrap();
    let single = script("x = 1", full).unwrap();
    assert_eq!(
        (single.nodes, single.edges, single.members),
        (line.nodes, line.edges, line.members)
    );
    assert_eq!(
        script(text, full).unwrap(),
        super::super::Charges {
            work: base.work - (line.work - single.work),
            ..base
        }
    );
}

/// A cached verdict applies only to the declarations it was checked
/// against. Plant false Prelude verdicts for other declarations and
/// verify that the line is still admitted.
#[test]
fn verdicts_against_other_declarations_are_ignored() {
    let mut session = session(ProducerLimits::default());
    let declarations = session.source.admission_declarations().clone();
    let count =
        crate::lowering::declaration_names(&declarations.prelude.module)
            .count();
    let other = Rc::new(
        crate::infer::declarations::check_context_bounded(
            &declarations,
            SourceContext::raw(&[]),
            Limits::default(),
            Rc::new(RunMeter::new(ProducerLimits::default())),
        )
        .unwrap(),
    );
    *session.owner.remembered.borrow_mut() = Some(Remembered {
        declarations,
        files: alloc::vec![(
            "other".into(),
            crate::parse::parse(crate::lex::lex("pub z = 1")).unwrap(),
        )],
        limits: Limits::default(),
        checked_declarations: Rc::clone(&other),
        compared: Compared {
            builtins: BTreeSet::new(),
            declarations: (0..count).map(|index| (index, false)).collect(),
        },
    });
    let report = step(&mut session, "x = 1 + 2", false).unwrap();
    assert!(report.executable().is_some());
    assert!(!Rc::ptr_eq(&remembered(&session).unwrap(), &other));
    let (_, verdicts) = compared(&session);
    assert!(verdicts.iter().any(|(_, verdict)| *verdict));
}

/// Only comparisons against this attempt's checked declarations are staged.
#[test]
fn only_comparisons_against_the_own_declarations_are_staged() {
    let session = session(ProducerLimits::default());
    let context = CompileContext::new(
        Rc::clone(&session.owner),
        Rc::new(RunMeter::new(ProducerLimits::default())),
        Limits::default(),
    );
    let own = context
        .original(
            session.source.admission_declarations(),
            SourceContext::raw(&[]),
        )
        .unwrap();
    let record = |compared: &mut Compared| {
        compared.builtins.insert("Integer".into());
        compared.declarations.insert(0, true);
    };
    context.stage(&session.owner.intrinsics, record);
    assert!(context.compared.borrow().builtins.is_empty());
    assert!(context.compared.borrow().declarations.is_empty());
    context.stage(&own, record);
    assert_eq!(context.compared.borrow().builtins.len(), 1);
    assert_eq!(context.compared.borrow().declarations.len(), 1);
}

/// A withdrawal that rebuilds and is then refused by a later step keeps
/// the committed entry, the source and the latest catalog.
#[test]
fn a_withdrawal_refused_after_its_rebuild_keeps_the_entry() {
    let mut session = session(ProducerLimits::default());
    step(&mut session, "x = 0", false).unwrap();
    let ticket = step(&mut session, LINES[4], false)
        .unwrap()
        .accepted()
        .unwrap()
        .clone();
    let entry = remembered(&session).unwrap();
    // Withdrawing drops the file: a miss that rebuilds. Allow exactly
    // the preview and the rebuild, so a later step is refused.
    let meter = Rc::new(RunMeter::new(ProducerLimits::default()));
    let preview = session
        .source
        .admission_withdraw_preview(
            ticket.original,
            session.previous_last.as_ref(),
            session.declaration_limits,
            &meter,
        )
        .unwrap()
        .unwrap();
    assert!(preview.files.is_empty());
    crate::infer::declarations::check_context_bounded(
        session.source.admission_declarations(),
        SourceContext::raw(&preview.files),
        session.declaration_limits,
        Rc::clone(&meter),
    )
    .unwrap();
    let source = String::from(session.source.source());
    let latest = session.owner.published.borrow().latest.clone().unwrap();
    session.limits = ProducerLimits {
        work: meter.charges().work,
        ..ProducerLimits::default()
    };
    assert!(matches!(
        session.withdraw(&ticket),
        Err(PrepareError::LimitExceeded { .. })
    ));
    assert!(Rc::ptr_eq(&remembered(&session).unwrap(), &entry));
    assert_eq!(session.source.source(), source);
    assert!(Rc::ptr_eq(
        session.owner.published.borrow().latest.as_ref().unwrap(),
        &latest
    ));
    session.limits = ProducerLimits::default();
    assert!(session.withdraw(&ticket).unwrap().is_some());
    assert!(!Rc::ptr_eq(&remembered(&session).unwrap(), &entry));
}
