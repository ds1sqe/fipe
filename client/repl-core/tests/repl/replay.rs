//! Host replacement, replay progress, interruption and disposal.

use super::*;

#[test]
fn replacement_is_atomic_and_reset_tokens_preserve_the_candidate() {
    use fipe_repl_core::ResetReason;
    let mut repl = hosted_ping();
    assert!(written(
        repl.host_sources("invalid", &[("commands", "pub broken: ???")])
            .unwrap()
    )
    .contains("invalid/commands.fipe:1:13: error[SYN002] syntax.expected: expected a type"));
    assert!(repl.complete("pi").candidates.contains(&"ping".to_owned()));
    assert!(written(repl.host_directory("bad\0path").unwrap()).contains("NUL"));
    let file = file_request(
        &repl.host_directory("absent").unwrap(),
        "absent/commands.fipe",
    );
    assert!(
        written(repl.file(&file, "absent/commands.fipe", None).unwrap())
            .contains("not found")
    );
    let reset = reset_gate(
        &repl
            .host_sources(
                "fresh",
                &[("commands", "pub pong: Integer -> Integer")],
            )
            .unwrap(),
        ResetReason::HostReplacement,
    );
    assert!(repl.complete("pi").candidates.contains(&"ping".to_owned()));
    assert!(!repl.complete("po").candidates.contains(&"pong".to_owned()));
    let mut other = Repl::new();
    let foreign = reset_gate(&other.close().unwrap(), ResetReason::Exit);
    assert_eq!(repl.resume(&foreign), Err(DriveError::WrongContinuation));
    assert_eq!(repl.close(), Err(DriveError::Busy));
    assert!(repl.interrupt().is_empty());
    assert_eq!(repl.host_sources("another", &[]), Err(DriveError::Busy));
    assert_eq!(written(repl.resume(&reset).unwrap()), "host: fresh\nfipe> ");
    assert!(!repl.complete("pi").candidates.contains(&"ping".to_owned()));
    assert!(repl.complete("po").candidates.contains(&"pong".to_owned()));
    assert_eq!(repl.resume(&reset), Err(DriveError::WrongContinuation));
}

#[test]
fn replacement_replay_is_gated_cached_and_host_calls_are_refused() {
    let mut repl = hosted_ping();
    let file =
        file_request(&test_feed(&mut repl, b"use data\n\n"), "data.fipe");
    written(
        test_file(&mut repl, &file, "data.fipe", Some("pub answer = 3"))
            .unwrap(),
    );
    let call = call_request(&test_feed(&mut repl, b"x = ping data.answer\n\n"));
    written(
        test_answer(&mut repl, &call, |_| Reply::Value(Ok(Value::Int(3))))
            .unwrap(),
    );
    written(test_feed(&mut repl, b"y = 4\n\n"));
    let reset = reset_gate(
        &repl
            .host_sources(
                "replacement",
                &[("commands", "pub ping: Integer -> Integer")],
            )
            .unwrap(),
        fipe_repl_core::ResetReason::HostReplacement,
    );
    let mut outs = repl.resume(&reset).unwrap();
    let mut runs = Vec::new();
    for fault in [false, true, false] {
        let (run, start) = start_gate(&outs);
        assert!(!runs.contains(&run));
        runs.push(run.clone());
        let (terminal_run, result, end) =
            end_gate(&repl.resume(&start).unwrap());
        assert_eq!(run, terminal_run);
        assert_eq!(matches!(result, fipe_repl_core::RunEnd::Fault(_)), fault);
        // An unexpected host call or file request fails these checks.
        outs = repl.resume(&end).unwrap();
    }
    assert_eq!(written(outs), "host: replacement\nfipe> ");
    assert!(!repl.complete("x").candidates.contains(&"x".to_owned()));
    assert_eq!(
        written(test_feed(&mut repl, b"y + data.answer\n\n")),
        "7\nfipe> "
    );
}

#[test]
fn original_path_grouped_children_survive_invalid_replacement_and_cached_replay(
) {
    use fipe_repl_core::{ResetReason, RunEnd};
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load project/01-feature.fipe\n");
    assert_eq!(outs[0], Out::Write(b"01-feature as feature\n".to_vec()));
    let file = file_request(&outs[1..], "project/01-feature.fipe");
    let outs = test_file(
        &mut repl,
        &file,
        "project/01-feature.fipe",
        Some("pub use self.helper as child\npub use child.[n as answer,Point as View]"),
    ).unwrap();
    let child = file_request(&outs, "project/01-feature/helper.fipe");
    assert_eq!(
        written(
            test_file(
                &mut repl,
                &child,
                "project/01-feature/helper.fipe",
                Some("pub n = 7\npub type Point { pub x: Integer }"),
            )
            .unwrap()
        ),
        "fipe> "
    );
    for source in [
        "use feature as alias\n\n",
        "use alias.[answer as n,View]\n\n",
        "p: View = alias.child.Point { x: n }\n\n",
        "frozen = alias.answer\n\n",
    ] {
        assert_eq!(written(test_feed(&mut repl, source.as_bytes())), "fipe> ");
    }
    let expression = b"frozen + p.x + alias.child.n\n\n";
    assert_eq!(written(test_feed(&mut repl, expression)), "21\nfipe> ");
    for prefix in ["feature.", "alias."] {
        assert_eq!(
            repl.complete(prefix).candidates,
            ["View", "answer", "child"]
        );
    }
    assert_eq!(repl.complete("alias.child.").candidates, ["Point", "n"]);

    let diagnostic = written(
        repl.host_sources("invalid", &[("commands", "pub broken: ???")])
            .unwrap(),
    );
    assert!(
        diagnostic.contains("invalid/commands.fipe:1:13: error[SYN002] syntax.expected: expected a type"),
        "{diagnostic}"
    );
    assert_eq!(written(test_feed(&mut repl, expression)), "21\nfipe> ");
    let completions = ["feature.", "alias.", "alias.child."]
        .map(|prefix| repl.complete(prefix).candidates);
    assert_eq!(completions[0], ["View", "answer", "child"]);
    assert_eq!(completions[1], completions[0]);
    assert_eq!(completions[2], ["Point", "n"]);

    let reset = reset_gate(
        &repl.host_sources("replacement", &[]).unwrap(),
        ResetReason::HostReplacement,
    );
    for (prefix, expected) in ["feature.", "alias.", "alias.child."]
        .into_iter()
        .zip(&completions)
    {
        assert_eq!(&repl.complete(prefix).candidates, expected);
    }
    let mut outs = repl.resume(&reset).unwrap();
    let mut runs = Vec::new();
    // The load's use, four declarations, and two value probes are accepted units.
    for _ in 0..7 {
        let (run, start) = start_gate(&outs);
        assert!(!runs.contains(&run));
        runs.push(run.clone());
        let (terminal_run, result, end) =
            end_gate(&repl.resume(&start).unwrap());
        assert_eq!(run, terminal_run);
        assert_eq!(result, RunEnd::Success);
        outs = repl.resume(&end).unwrap();
    }
    assert_eq!(written(outs), "host: replacement\nfipe> ");
    assert_eq!(written(test_feed(&mut repl, expression)), "21\nfipe> ");
    for (prefix, expected) in ["feature.", "alias.", "alias.child."]
        .into_iter()
        .zip(&completions)
    {
        assert_eq!(&repl.complete(prefix).candidates, expected);
    }
}

#[test]
fn interrupted_replay_drops_tail_but_computed_terminal_keeps_cursor() {
    use fipe_repl_core::{ResetReason, RunEnd};
    for terminal in [false, true] {
        let mut repl = Repl::new();
        written(test_feed(&mut repl, b"a = 1\n\nb = 2\n\n"));
        let reset = reset_gate(
            &repl.host_sources("fresh", &[]).unwrap(),
            ResetReason::HostReplacement,
        );
        assert!(repl.interrupt().is_empty()); // Reset candidate is preserved.
        let (_, start) = start_gate(&repl.resume(&reset).unwrap());
        let end = if terminal {
            let (_, result, end) = end_gate(&repl.resume(&start).unwrap());
            assert_eq!(result, RunEnd::Success);
            assert!(repl.interrupt().is_empty());
            end
        } else {
            let (_, result, end) = end_gate(&repl.interrupt());
            assert_eq!(result, RunEnd::Abandoned);
            end
        };
        let outs = repl.resume(&end).unwrap();
        if terminal {
            let (_, start) = start_gate(&outs);
            let (_, _, end) = end_gate(&repl.resume(&start).unwrap());
            assert_eq!(
                written(repl.resume(&end).unwrap()),
                "host: fresh\nfipe> "
            );
            assert_eq!(
                written(test_feed(&mut repl, b"a + b\n\n")),
                "3\nfipe> "
            );
        } else {
            assert_eq!(written(outs), "host: fresh\nfipe> ");
            assert!(!repl.complete("a").candidates.contains(&"a".to_owned()));
            assert!(!repl.complete("b").candidates.contains(&"b".to_owned()));
        }
    }
}

#[test]
fn replay_interrupt_retains_completed_prefix_and_close_preserves_evidence() {
    let mut repl = Repl::new();
    written(test_feed(&mut repl, b"a = 1\n\nb = 2\n\nc = 3\n\n"));
    let reset = reset_gate(
        &repl.host_sources("fresh", &[]).unwrap(),
        fipe_repl_core::ResetReason::HostReplacement,
    );
    let (_, start) = start_gate(&repl.resume(&reset).unwrap());
    let (_, _, end) = end_gate(&repl.resume(&start).unwrap());
    assert_eq!(repl.close(), Err(DriveError::Busy));
    let (_, _) = start_gate(&repl.resume(&end).unwrap());
    let (_, result, end) = end_gate(&repl.interrupt());
    assert_eq!(result, fipe_repl_core::RunEnd::Abandoned);
    written(repl.resume(&end).unwrap());
    assert_eq!(written(test_feed(&mut repl, b"a\n\n")), "1\nfipe> ");
    assert!(!repl.complete("b").candidates.contains(&"b".to_owned()));
    assert!(!repl.complete("c").candidates.contains(&"c".to_owned()));
    let reset = reset_gate(
        &repl.host_sources("again", &[]).unwrap(),
        fipe_repl_core::ResetReason::HostReplacement,
    );
    let (_, _) = start_gate(&repl.resume(&reset).unwrap());
    let (_, result, end) = end_gate(&repl.close().unwrap());
    assert_eq!(result, fipe_repl_core::RunEnd::Abandoned);
    let outs = repl.resume(&end).unwrap();
    exit_gate(&mut repl, &outs);
}

#[test]
fn driver_can_sequence_abandon_cleanup_replacement_replay_and_eof_disposal() {
    use fipe_repl_core::{ResetReason, RunEnd};
    let mut repl = hosted_ping();
    written(test_feed(&mut repl, b"kept = 3\n\n"));
    let (_, start) = start_gate(&repl.feed(b"new = ping kept\n\n"));
    let call = call_request(&repl.resume(&start).unwrap());
    let (_, result, end) = end_gate(&repl.interrupt());
    assert_eq!(result, RunEnd::Abandoned);
    let mut actions = vec!["run-revoked"];
    assert_eq!(
        answer(&mut repl, &call, |_| panic!("late effect")),
        Err(DriveError::WrongRequest)
    );
    written(repl.resume(&end).unwrap());
    let reset = reset_gate(
        &repl.host_sources("replacement", &[]).unwrap(),
        ResetReason::HostReplacement,
    );
    actions.push("old-session-disposed");
    let (_, start) = start_gate(&repl.resume(&reset).unwrap());
    actions.push("replay-run-started");
    let (_, result, end) = end_gate(&repl.resume(&start).unwrap());
    assert_eq!(result, RunEnd::Success);
    actions.push("replay-run-committed");
    written(repl.resume(&end).unwrap());
    assert!(written(repl.flush()).ends_with('\n'));
    let reset = reset_gate(&repl.close().unwrap(), ResetReason::Exit);
    actions.push("new-session-disposed");
    assert_eq!(repl.resume(&reset).unwrap(), [Out::Exit]);
    assert_eq!(
        actions,
        [
            "run-revoked",
            "old-session-disposed",
            "replay-run-started",
            "replay-run-committed",
            "new-session-disposed"
        ]
    );
}

#[test]
fn replay_check_errors_are_diagnostics_without_execution_boundaries() {
    let mut repl = hosted_ping();
    let call = call_request(&test_feed(&mut repl, b"x = ping 1\n\n"));
    written(
        test_answer(&mut repl, &call, |_| Reply::Value(Ok(Value::Int(1))))
            .unwrap(),
    );
    let reset = reset_gate(
        &repl.host_sources("without-ping", &[]).unwrap(),
        fipe_repl_core::ResetReason::HostReplacement,
    );
    let text = written(repl.resume(&reset).unwrap());
    assert!(text.contains("unknown name"), "{text}");
    assert!(text.ends_with("host: without-ping\nfipe> "), "{text}");
    assert!(!repl.complete("x").candidates.contains(&"x".to_owned()));
}

#[test]
fn host_duplicate_names_both_sites_and_marks_the_second() {
    let mut repl = Repl::new();
    let output = written(
        repl.host_sources("demo", &[("fs", "x = 1\nx = 2")])
            .unwrap(),
    );
    assert_eq!(output, "demo/fs.fipe:2:1: error[DCL008] decl.duplicate: already declared: first declared at 1:1\nx = 2\n^\nfipe> ");
}

#[test]
fn module_name_and_conflict_have_no_source_site() {
    let mut repl = Repl::new();
    assert_eq!(
        written(repl.host_sources("demo", &[("A", "")]).unwrap()),
        "demo/A.fipe: error[DCL001] decl.module-name: invalid host module name `A`\nfipe> "
    );
    assert_eq!(
        written(repl.host_sources("demo", &[("a", "pub b: Integer"), ("a.b", "")]).unwrap()),
        "demo/a.b.fipe: error[DCL002] decl.module-conflict: host submodule `a.b` conflicts with a declared value\nfipe> "
    );
}
