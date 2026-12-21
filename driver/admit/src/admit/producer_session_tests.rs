use super::catalog::Space;
use super::checked_session::{CheckedReport, CheckedSession};
use super::preparation::CompileContext;
use super::*;
use crate::admit::{Limits, PrepareError, ProducerLimits};
use crate::check;
use crate::check::Preparation;
use crate::embed::{Outcome, Reply, Request};
use crate::session::Session;

fn new() -> CheckedSession {
    CheckedSession::new(
        crate::decl::Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}
fn done(
    outcome: Outcome<Result<CheckedReport, PrepareError>>,
) -> Result<CheckedReport, PrepareError> {
    let Outcome::Done(report) = outcome else {
        panic!("source unexpectedly requested a file")
    };
    report
}
fn files(session: &CheckedSession) -> Vec<(String, crate::ast::Module)> {
    session.source.admission_files().to_vec()
}

fn ordinary(session: &mut CheckedSession) {
    let report = done(session.line("1")).unwrap();
    assert!(report.diagnostics().is_empty());
    value(session, &report, 1);
}

fn value(session: &CheckedSession, report: &CheckedReport, expected: i64) {
    let checked_declarations =
        crate::infer::catalog::CheckedDeclarations::check(
            session.source.admission_declarations(),
            &[],
            Limits::default(),
        )
        .unwrap();
    let offers: crate::admit::Offers<'static, (), Reply> =
        crate::admit::Offers::new(
            checked_declarations,
            Vec::new(),
            crate::admit::OfferLimits::default(),
        )
        .unwrap();
    let mut machine =
        crate::admit::CheckedMachine::new(Rc::new(offers), Some(100_000));
    assert_eq!(
        machine.run(
            report.executable().unwrap(),
            super::super::RunLimits::default()
        ),
        Ok(Outcome::Done(Ok(crate::value::Value::Int(expected))))
    );
}

fn request(session: &mut CheckedSession, query: bool, text: &str, name: &str) {
    let outcome = if query {
        session.query(text)
    } else {
        session.line(text)
    };
    assert!(
        matches!(outcome, Outcome::Request(Request::File { stem }) if stem == name)
    );
}

#[test]
fn compile_limit_refusal_rolls_back_the_public_session_journal() {
    let mut session = new();
    let checked_declarations =
        crate::infer::catalog::CheckedDeclarations::check(
            &crate::decl::Declarations::new(),
            &[],
            Limits::default(),
        )
        .unwrap();
    let offers: crate::admit::Offers<'static, (), Reply> =
        crate::admit::Offers::new(
            checked_declarations,
            Vec::new(),
            crate::admit::OfferLimits::default(),
        )
        .unwrap();
    let mut machine =
        crate::admit::CheckedMachine::new(Rc::new(offers), Some(100_000));
    let lines = [
        "a = [1, 2, 3, 4, 5, 6, 7, 8]",
        "b = [a, a, a, a, a, a, a, a]",
        "c = [b, b, b, b, b, b, b, b]",
        "d = [c, c, c, c, c, c, c, c]",
        "e = [d, d, d, d, d, d, d, d]",
        "g = [e, e, e, e, e, e, e, e]",
    ];
    for line in &lines {
        let report = done(session.line(line)).unwrap();
        assert!(report.diagnostics().is_empty());
        assert!(report.accepted().is_some());
        assert!(matches!(
            machine.run(
                report.executable().unwrap(),
                super::super::RunLimits::default()
            ),
            Ok(Outcome::Done(Ok(_)))
        ));
    }
    let source = String::from(session.source());
    let tables = session.source.admission_tables().unwrap().clone();
    for _ in 0..2 {
        let result = done(session.line("xg = Compile (g)"));
        assert!(
            matches!(
                result,
                Err(PrepareError::LimitExceeded {
                    bound: RunBound::Edges
                })
            ),
            "{:?}",
            result.as_ref().map(CheckedReport::diagnostics)
        );
        assert_eq!(session.source(), source);
        assert_eq!(session.lines().collect::<Vec<_>>(), lines);
    }
    assert_eq!(*session.source.admission_tables().unwrap(), tables);
    for (line, expected) in [("1", 1), ("a | sum", 36)] {
        let report = done(session.line(line)).unwrap();
        assert!(report.diagnostics().is_empty());
        assert_eq!(
            machine.run(
                report.executable().unwrap(),
                super::super::RunLimits::default()
            ),
            Ok(Outcome::Done(Ok(crate::value::Value::Int(expected))))
        );
    }
}

#[test]
fn invalid_file_graph_undo_drops_cached_field_defaults() {
    let mut session = new();
    ordinary(&mut session);
    let before = session.source.admission_copy_size();
    request(&mut session, false, "use raw\nuse bad\n(raw.P {}).n", "raw");
    assert!(matches!(
        session.reply(Reply::File(Some(
            "pub type P { pub n: Integer = 5 }".into()
        ))).unwrap(),
        Outcome::Request(Request::File { stem }) if stem == "bad"
    ));
    let report = done(
        session
            .reply(Reply::File(Some("pub value: Integer = True".into())))
            .unwrap(),
    )
    .unwrap();
    assert!(!report.diagnostics().is_empty());
    assert!(report.accepted().is_none());
    assert!(files(&session).is_empty());
    // Guard against charging query copies for declarations from withdrawn files.
    assert_eq!(session.source.admission_copy_size(), before);
    request(&mut session, false, "use raw\n(raw.P {}).n", "raw");
    let report = done(
        session
            .reply(Reply::File(Some(
                "pub type P { pub n: Integer = 6 }".into(),
            )))
            .unwrap(),
    )
    .unwrap();
    assert!(report.diagnostics().is_empty());
    value(&session, &report, 6);
}

#[test]
fn oversized_file_refusal_restores_files_and_allows_different_replies() {
    let mut session = new();
    let before = files(&session);
    let oversized =
        alloc::format!("pub value = 7\n{}", "# x\n".repeat(1_000_000));
    for query in [false, true, false] {
        request(&mut session, query, "use raw\nraw.value", "raw");
        let result =
            done(session.reply(Reply::File(Some(oversized.clone()))).unwrap());
        assert!(matches!(
            result,
            Err(PrepareError::LimitExceeded {
                bound: RunBound::Nodes
            })
        ));
        assert_eq!(files(&session), before);
        ordinary(&mut session);
    }
    request(&mut session, false, "use raw\nraw.value", "raw");
    let report = done(
        session
            .reply(Reply::File(Some("pub value = 23".into())))
            .unwrap(),
    )
    .unwrap();
    assert!(report.diagnostics().is_empty());
    assert!(report.executable().is_some());
    assert_eq!(session.source.admission_files()[0].0, "raw");
    value(&session, &report, 23);
}

#[test]
fn checked_invalid_file_replies_never_poison_a_line_or_query() {
    for prior in [false, true] {
        for query in [false, true] {
            for text in [
                "pub type resource Fake",
                "pub value = (",
                "pub value: Integer = True",
            ] {
                let mut session = new();
                if prior {
                    ordinary(&mut session);
                }
                let before = files(&session);
                request(&mut session, query, "use raw\nraw.value", "raw");
                let report = done(
                    session.reply(Reply::File(Some(text.into()))).unwrap(),
                )
                .unwrap();
                assert!(!report.diagnostics().is_empty(), "{text}");
                assert!(report.accepted().is_none());
                assert_eq!(files(&session), before);
                ordinary(&mut session);
                request(&mut session, query, "use raw\nraw.value", "raw");
                let report = done(
                    session
                        .reply(Reply::File(Some("pub value = 23".into())))
                        .unwrap(),
                )
                .unwrap();
                assert!(
                    report.diagnostics().is_empty(),
                    "{text}: {:?}",
                    report.diagnostics()
                );
                assert_eq!(report.executable().is_some(), !query);
            }
        }
    }
}

#[test]
fn invalid_file_graph_undo_keeps_earlier_files_and_their_ticket() {
    let mut session = new();
    request(&mut session, false, "use earlier\nearlier.value", "earlier");
    let report = done(
        session
            .reply(Reply::File(Some("pub value = 9".into())))
            .unwrap(),
    )
    .unwrap();
    let ticket = report.accepted().unwrap().clone();
    let before = files(&session);
    request(
        &mut session,
        false,
        "use earlier\nuse parent\nparent.value",
        "parent",
    );
    assert!(
        matches!(session.reply(Reply::File(Some("use child\npub value = child.value".into()))).unwrap(), Outcome::Request(Request::File { stem }) if stem == "child")
    );
    let report = done(
        session
            .reply(Reply::File(Some("pub value: Integer = True".into())))
            .unwrap(),
    )
    .unwrap();
    assert!(!report.diagnostics().is_empty());
    assert_eq!(files(&session), before);
    assert!(session.withdraw(&ticket).unwrap().is_some());
    assert!(files(&session).is_empty());
    ordinary(&mut session);
}

#[test]
fn terminal_context_errors_undo_the_file_graph_and_preserve_old_tickets() {
    for error in [
        PrepareError::InvalidDeclarations(
            crate::admit::Error::InvalidContract {
                module: 0,
                site: crate::token::Span { start: 0, end: 0 },
            },
        ),
        PrepareError::InvalidSource {
            site: crate::token::Span { start: 0, end: 0 },
        },
        PrepareError::LimitExceeded {
            bound: RunBound::Nodes,
        },
        PrepareError::RevisionExhausted,
    ] {
        let mut session = new();
        let previous = done(session.line("saved = 9")).unwrap();
        let ticket = previous.accepted().unwrap().clone();
        request(&mut session, false, "use parent\nparent.value", "parent");
        assert!(matches!(
            session
                .reply(Reply::File(Some(
                    "use child\npub value = child.value".into()
                )))
                .unwrap(),
            Outcome::Request(_)
        ));
        let context = CompileContext::new(
            Rc::clone(&session.owner),
            Rc::new(RunMeter::new(session.limits)),
            session.declaration_limits,
        );
        context.failed(error.clone());
        let result = session.source.admission_reply(
            Reply::File(Some("pub value = 7".into())),
            &context,
        );
        assert!(
            matches!(session.finish(result, &context), Outcome::Done(Err(ref actual)) if *actual == error)
        );
        assert!(files(&session).is_empty());
        assert!(session.withdraw(&ticket).unwrap().is_some());
        ordinary(&mut session);
    }
}

#[test]
fn producer_refusal_restores_prepared_sharing_and_earlier_owned_files() {
    use crate::library::{self, Source};
    let prepared = library::prepare_bound(
        &[Source {
            name: "prepared",
            text: "pub value = 3",
            dependencies: &[],
        }],
        &["prepared"],
        &crate::decl::Declarations::new(),
        library::Limits {
            modules: 2,
            source_bytes: 1024,
        },
        &[],
    )
    .unwrap();
    for owned in [false, true] {
        let mut session = new();
        session.source = Session::with_prepared(prepared.clone());
        if owned {
            request(
                &mut session,
                false,
                "use earlier\nearlier.value",
                "earlier",
            );
            done(
                session
                    .reply(Reply::File(Some("pub value = 9".into())))
                    .unwrap(),
            )
            .unwrap();
        }
        let before = files(&session);
        request(&mut session, false, "use raw\nraw.value", "raw");
        let context = CompileContext::new(
            Rc::clone(&session.owner),
            Rc::new(RunMeter::new(session.limits)),
            session.declaration_limits,
        );
        context.failed(PrepareError::LimitExceeded {
            bound: RunBound::Nodes,
        });
        let outcome = session.source.admission_reply(
            Reply::File(Some("pub value = 7".into())),
            &context,
        );
        assert!(matches!(
            session.finish(outcome, &context),
            Outcome::Done(Err(_))
        ));
        assert_eq!(files(&session), before);
        if !owned {
            assert_eq!(
                session.source.admission_files().as_ptr(),
                prepared.modules().as_ptr()
            );
        }
        ordinary(&mut session);
    }
}

#[test]
fn withdrawing_an_earlier_prepared_line_keeps_later_valid_cached_files() {
    let prepared = crate::library::prepare_bound(
        &[crate::library::Source {
            name: "prepared",
            text: "pub value = 3",
            dependencies: &[],
        }],
        &["prepared"],
        &crate::decl::Declarations::new(),
        crate::library::Limits {
            modules: 2,
            source_bytes: 1024,
        },
        &[],
    )
    .unwrap();
    let mut session = new();
    session.source = Session::with_prepared(prepared);
    let report = done(session.line("saved = 9")).unwrap();
    let ticket = report.accepted().unwrap().clone();
    request(&mut session, false, "use raw\nmissing_name", "raw");
    let report = done(
        session
            .reply(Reply::File(Some("pub value = 7".into())))
            .unwrap(),
    )
    .unwrap();
    assert!(!report.diagnostics().is_empty());
    assert_eq!(files(&session).len(), 2);
    assert!(session.withdraw(&ticket).unwrap().is_some());
    assert_eq!(files(&session).len(), 2);
    assert!(done(session.line("use raw\nraw.value"))
        .unwrap()
        .executable()
        .is_some());
}

#[test]
fn failed_file_attempt_keeps_stored_values_and_later_written_members() {
    let mut session = new();
    let checked_declarations =
        crate::infer::catalog::CheckedDeclarations::check(
            &crate::decl::Declarations::new(),
            &[],
            Limits::default(),
        )
        .unwrap();
    let offers: super::super::Offers<'static, (), Reply> =
        super::super::Offers::new(
            checked_declarations,
            Vec::new(),
            super::super::OfferLimits::default(),
        )
        .unwrap();
    let mut machine =
        super::super::CheckedMachine::new(Rc::new(offers), Some(100_000));
    for line in [
        "type Leaf: Default { n: Integer = 5 }",
        "saved = 9\ng = u => (Leaf.default).n",
        "impl Leaf: Default { default = Leaf 73 }",
    ] {
        let report = done(session.line(line)).unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        assert!(matches!(
            machine.run(
                report.executable().unwrap(),
                super::super::RunLimits::default()
            ),
            Ok(Outcome::Done(Ok(_)))
        ));
    }
    let before = session.source.admission_tables().unwrap().clone();
    request(&mut session, false, "use raw\nraw.value", "raw");
    let context = CompileContext::new(
        Rc::clone(&session.owner),
        Rc::new(RunMeter::new(session.limits)),
        session.declaration_limits,
    );
    context.failed(PrepareError::LimitExceeded {
        bound: RunBound::Nodes,
    });
    let outcome = session
        .source
        .admission_reply(Reply::File(Some("pub value = 7".into())), &context);
    assert!(matches!(
        session.finish(outcome, &context),
        Outcome::Done(Err(_))
    ));
    assert_eq!(*session.source.admission_tables().unwrap(), before);
    let report = done(session.line("(g ()) + saved")).unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    assert_eq!(
        machine.run(
            report.executable().unwrap(),
            super::super::RunLimits::default()
        ),
        Ok(Outcome::Done(Ok(crate::value::Value::Int(82))))
    );
}

#[test]
fn retryable_boundary_errors_keep_the_request_and_do_not_poison_later_lines() {
    let mut session = new();
    assert!(matches!(
        session.reply(Reply::File(None)),
        Err(PrepareError::InvalidState)
    ));
    ordinary(&mut session);
    let mut other = new();
    let foreign = done(other.line("9")).unwrap();
    assert!(matches!(
        session.withdraw(foreign.accepted().unwrap()),
        Err(PrepareError::InvalidTicket)
    ));
    ordinary(&mut session);
    request(&mut session, false, "use raw\nraw.value", "raw");
    assert!(matches!(
        session.reply(Reply::Value(Ok(crate::value::Value::Unit))),
        Err(PrepareError::InvalidState)
    ));
    assert!(session.source.admission_waiting());
    ordinary(&mut session);
    assert!(files(&session).is_empty());
}

#[test]
fn ordinary_line_diagnostics_keep_valid_files_without_another_request() {
    for line in [
        "use raw\nmissing_name",
        "use raw\n1 + True",
        "use raw\nCompile (1.0 / 0.0)",
    ] {
        let mut session = new();
        request(&mut session, false, line, "raw");
        let report = done(
            session
                .reply(Reply::File(Some("pub value = 7".into())))
                .unwrap(),
        )
        .unwrap();
        assert!(!report.diagnostics().is_empty());
        assert_eq!(files(&session).len(), 1);
        ordinary(&mut session);
        let report = done(session.line("use raw\nraw.value")).unwrap();
        assert!(report.executable().is_some());
    }
}

#[test]
fn abandoning_a_partial_file_graph_undoes_only_that_attempt() {
    for query in [false, true] {
        let mut session = new();
        request(&mut session, false, "use earlier\nearlier.value", "earlier");
        done(
            session
                .reply(Reply::File(Some("pub value = 9".into())))
                .unwrap(),
        )
        .unwrap();
        let before = files(&session);
        request(&mut session, false, "use parent\nparent.value", "parent");
        let parent = alloc::format!(
            "use child\npub value = child.value\n{}",
            "# x\n".repeat(1_000_000)
        );
        assert!(
            matches!(session.reply(Reply::File(Some(parent))).unwrap(), Outcome::Request(Request::File { stem }) if stem == "child")
        );
        if query {
            let report = done(session.query("1")).unwrap();
            assert!(report.diagnostics().is_empty());
            assert!(
                session.source.admission_waiting(),
                "query preserves the live request"
            );
            assert_eq!(files(&session).len(), before.len() + 1);
        }
        ordinary(&mut session);
        assert_eq!(files(&session), before);
        request(&mut session, false, "use parent\nparent.value", "parent");
        assert!(done(
            session
                .reply(Reply::File(Some("pub value = 23".into())))
                .unwrap()
        )
        .unwrap()
        .executable()
        .is_some());
    }
}

#[test]
fn early_reply_limit_is_retryable_with_the_same_partial_graph() {
    let mut session = new();
    request(&mut session, false, "use parent\nparent.value", "parent");
    assert!(matches!(
        session
            .reply(Reply::File(Some(
                "use child\npub value = child.value".into()
            )))
            .unwrap(),
        Outcome::Request(_)
    ));
    let before = files(&session);
    session.limits.work = 10_000_000;
    assert!(matches!(
        session.reply(Reply::File(Some("# x\n".repeat(2_500_001)))),
        Err(PrepareError::LimitExceeded {
            bound: RunBound::Work
        })
    ));
    assert!(session.source.admission_waiting());
    assert_eq!(files(&session), before);
    let report = done(
        session
            .reply(Reply::File(Some("pub value = 7".into())))
            .unwrap(),
    )
    .unwrap();
    assert!(report.diagnostics().is_empty());
    assert!(report.executable().is_some());
    assert_eq!(files(&session).len(), 2);
    ordinary(&mut session);
}

#[test]
fn successful_withdrawal_abandons_an_unvalidated_pending_graph() {
    let mut session = new();
    let report = done(session.line("saved = 9")).unwrap();
    let ticket = report.accepted().unwrap().clone();
    request(&mut session, false, "use parent\nparent.value", "parent");
    let parent = alloc::format!(
        "use child\npub value = child.value\n{}",
        "# x\n".repeat(1_000_000)
    );
    assert!(matches!(
        session.reply(Reply::File(Some(parent))).unwrap(),
        Outcome::Request(_)
    ));
    assert!(session.withdraw(&ticket).unwrap().is_some());
    assert!(files(&session).is_empty());
    assert!(!session.source.admission_waiting());
    ordinary(&mut session);
}

#[test]
fn known_limitation_ordinary_diagnostic_caches_an_over_budget_file() {
    // Known limitation: ordinary line diagnostics skip producer validation.
    // Change these refusal expectations when cached-file admission changes.
    let mut session = new();
    request(&mut session, false, "use raw\nmissing_name", "raw");
    let text = alloc::format!("pub value = 7\n{}", "# x\n".repeat(1_000_000));
    let report = done(session.reply(Reply::File(Some(text))).unwrap()).unwrap();
    assert!(
        matches!(report.diagnostics(), [check::Error::Resolve(error)] if error.reason == crate::resolve::Reason::UnknownName)
    );
    assert!(report.accepted().is_none());
    let retained = files(&session);
    assert_eq!(retained.len(), 1);
    for _ in 0..2 {
        assert!(matches!(
            done(session.line("1")),
            Err(PrepareError::LimitExceeded {
                bound: RunBound::Nodes
            })
        ));
        assert_eq!(files(&session), retained);
        assert_eq!(session.source.lines().count(), 0);
        assert!(session.owner.published.borrow().latest.is_none());
        assert_eq!(session.owner.published.borrow().next_revision, 1);
    }
    // Core resets its immutable source context by replacement.
    session = new();
    assert!(files(&session).is_empty());
    ordinary(&mut session);
}

#[test]
fn source_owner_freezes_original_code_and_rejects_forged_metadata() {
    let mut session = new();
    let report = done(session.line("x = 1\nx + 2")).unwrap();
    assert!(report.diagnostics().is_empty());
    let executable = report.executable().unwrap();
    let original = session.source.admission_tables().unwrap();
    let snapshot = executable.0.catalog.tables.borrow();
    assert!(!core::ptr::eq(&raw const *original, &raw const *snapshot));
    assert!(executable.preparation_charges().nodes > 0);
    assert_eq!(executable.0.shapes.len(), executable.0.program.bodies.len());
    assert!(!executable.0.roots.is_empty());
    assert_eq!(
        executable.0.roots.last().copied(),
        Some(executable.0.program.bodies[executable.0.program.main].node)
    );
    for root in &executable.0.roots {
        assert!(executable
            .0
            .catalog
            .generations
            .get(Space::Node, *root)
            .is_some());
    }
    let latest = executable
        .0
        .owner
        .latest(&RunMeter::new(super::super::RunLimits::default()))
        .unwrap()
        .unwrap();
    assert!(Rc::ptr_eq(&latest, &executable.0.catalog));
    let mut declarations = crate::decl::Declarations::new();
    declarations.prelude.values[0].name.push_str("forged");
    assert!(matches!(
        CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default()
        ),
        Err(PrepareError::InvalidDeclarations(_))
    ));
}
#[test]
fn genuine_file_reply_and_typed_wrong_state() {
    let mut session = new();
    assert!(matches!(
        session.reply(Reply::File(None)),
        Err(PrepareError::InvalidState)
    ));
    let Outcome::Request(Request::File { stem }) =
        session.line("use definitions\ndefinitions.answer")
    else {
        panic!("genuine file request")
    };
    assert_eq!(stem, "definitions");
    assert!(matches!(
        session.reply(Reply::Value(Ok(crate::value::Value::Unit))),
        Err(PrepareError::InvalidState)
    ));
    assert!(session.source.admission_waiting());
    let report = done(
        session
            .reply(Reply::File(Some("pub answer = 7".into())))
            .unwrap(),
    )
    .unwrap();
    assert!(report.diagnostics().is_empty());
    assert!(report.executable().is_some());
    assert!(report.accepted().is_some());
    assert!(!session.source.admission_waiting());
    assert!(matches!(
        session.reply(Reply::File(None)),
        Err(PrepareError::InvalidState)
    ));
}
#[test]
fn absent_and_malformed_source_files_do_not_publish_code() {
    for text in [None, Some("pub answer = (".into())] {
        let mut session = new();
        assert!(matches!(
            session.line("use definitions\ndefinitions.answer"),
            Outcome::Request(Request::File { .. })
        ));
        let report = done(session.reply(Reply::File(text)).unwrap()).unwrap();
        assert!(!report.diagnostics().is_empty());
        assert!(report.executable().is_none());
        assert!(report.accepted().is_none());
        assert!(session.owner.published.borrow().latest.is_none());
    }
}
#[test]
fn late_semantic_catalog_failure_rolls_back_the_actual_accepted_journal() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub bad: Missing").unwrap();
    let mut session = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(matches!(
        done(session.line("1")),
        Err(PrepareError::InvalidDeclarations(_))
    ));
    assert_eq!(session.source.source(), "");
    assert!(session.owner.published.borrow().latest.is_none());
    assert!(session.last.is_none());
    assert!(!session.source.admission_waiting());
}
#[test]
fn unaccepted_preparation_keeps_loaded_file_and_old_withdrawal_ticket() {
    let mut session = new();
    let report = done(session.line("x = 1")).unwrap();
    let accepted = report.accepted().unwrap().clone();
    assert!(matches!(
        session.line("use definitions\nmissing_name"),
        Outcome::Request(Request::File { .. })
    ));
    let report = done(
        session
            .reply(Reply::File(Some("pub answer = 7".into())))
            .unwrap(),
    )
    .unwrap();
    assert!(!report.diagnostics().is_empty());
    assert!(report.accepted().is_none());
    assert!(session
        .source
        .admission_files()
        .iter()
        .any(|(stem, _)| stem == "definitions"));
    let cut = session.withdraw(&accepted).unwrap().unwrap();
    assert_eq!(cut.removed_revision, accepted.revision);
    assert_eq!(session.source.source(), "");
    assert!(session
        .source
        .admission_files()
        .iter()
        .any(|(stem, _)| stem == "definitions"));
    assert!(matches!(
        session.withdraw(&accepted),
        Err(PrepareError::InvalidTicket)
    ));
    let report =
        done(session.line("use definitions\ndefinitions.answer")).unwrap();
    assert!(report.executable().is_some());
}
#[test]
fn pending_file_withdrawal_abandons_that_request_after_the_pure_plan() {
    let mut session = new();
    let report = done(session.line("x = 1")).unwrap();
    let accepted = report.accepted().unwrap().clone();
    assert!(matches!(
        session.line("use definitions\ndefinitions.answer"),
        Outcome::Request(Request::File { .. })
    ));
    assert!(session.withdraw(&accepted).unwrap().is_some());
    assert!(!session.source.admission_waiting());
    assert!(matches!(
        session.reply(Reply::File(Some("pub answer = 7".into()))),
        Err(PrepareError::InvalidState)
    ));
    assert_eq!(session.source.source(), "");
}
#[test]
fn foreign_tickets_do_not_withdraw_an_equal_original_serial() {
    let mut first = new();
    let first_report = done(first.line("x = 1")).unwrap();
    let ticket = first_report.accepted().unwrap();
    let mut second = new();
    let second_report = done(second.line("x = 1")).unwrap();
    assert!(matches!(
        second.withdraw(ticket),
        Err(PrepareError::InvalidTicket)
    ));
    assert_eq!(second.source.source(), "x = 1\n\n");
    assert!(second
        .withdraw(second_report.accepted().unwrap())
        .unwrap()
        .is_some());
}
#[test]
fn late_snapshot_limit_preserves_prefix_catalog_cache_and_old_ticket() {
    let mut measured = new();
    let report = done(measured.line("x = 1")).unwrap();
    let first = report.executable().unwrap().preparation_charges();
    // Construction is this same default context plus its independent prefix.
    // Twice the measured work covers both, while staying below defaults.
    let cap = first
        .work
        .saturating_mul(2)
        .min(ProducerLimits::default().work);
    // The first line paid to check the declarations. The test line
    // reuses them (C9), so measure another line that does the same.
    let report = done(measured.line("text = \"a\"")).unwrap();
    let baseline = report.executable().unwrap().preparation_charges();
    assert!(baseline.work < first.work);
    let mut session = CheckedSession::new(
        crate::decl::Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits {
            work: cap,
            ..ProducerLimits::default()
        },
    )
    .unwrap();
    let report = done(session.line("x = 1")).unwrap();
    let accepted = report.accepted().unwrap().clone();
    let catalog =
        Rc::clone(session.owner.published.borrow().latest.as_ref().unwrap());
    // Four copies are reserved before checking; the original literal and
    // frozen source require two more. Fail in that real post-accept copy,
    // without making the ordinary checker process a huge list of nodes.
    let length = usize::try_from((cap - baseline.work) / 5).unwrap() + 64;
    // The text charge and the recalled line's own work still fit, so the
    // limit is reached only after acceptance.
    assert!(baseline.work + 4 * u64::try_from(length).unwrap() < cap);
    let mut source = String::from("text = \"");
    source.extend(core::iter::repeat_n('a', length));
    source.push('"');
    assert!(matches!(
        done(session.line(&source)),
        Err(PrepareError::LimitExceeded {
            bound: RunBound::Work
        })
    ));
    assert_eq!(session.source.source(), "x = 1\n\n");
    assert!(Rc::ptr_eq(
        session.owner.published.borrow().latest.as_ref().unwrap(),
        &catalog
    ));
    let original = session.source.admission_tables().unwrap();
    let snapshot = catalog.tables.borrow();
    assert_eq!(*original, *snapshot);
    for index in 0..original.meanings.len() {
        assert!(Rc::ptr_eq(
            &original.resource_cache.stamp(index),
            &snapshot.resource_cache.stamp(index)
        ));
    }
    drop(original);
    drop(snapshot);
    assert!(session.withdraw(&accepted).unwrap().is_some());
}
