//! Interrupts, cancellation, close and exit reset at driver boundaries.

use super::*;

#[test]
fn interrupted_start_is_abandoned_once_before_withdrawal() {
    use fipe_repl_core::RunEnd;
    let mut repl = hosted_ping();
    written(test_feed(&mut repl, b"earlier = 7\n\n"));
    let (run, start) = start_gate(&repl.feed(b"pending = ping 1\n\n"));
    let (terminal_run, result, end) = end_gate(&repl.interrupt());
    assert_eq!(run, terminal_run);
    assert_eq!(result, RunEnd::Abandoned);
    assert_eq!(repl.resume(&start), Err(DriveError::WrongContinuation));
    assert!(repl.interrupt().is_empty());
    assert_eq!(repl.close(), Err(DriveError::Busy));
    assert!(repl
        .complete("pend")
        .candidates
        .contains(&"pending".to_owned()));
    written(repl.resume(&end).unwrap());
    assert!(!repl
        .complete("pend")
        .candidates
        .contains(&"pending".to_owned()));
    assert_eq!(written(test_feed(&mut repl, b"earlier\n\n")), "7\nfipe> ");
    let text = written(repl.feed(b"pending\n\n"));
    assert!(text.contains("was withdrawn;"), "{text}");
    assert!(!text.contains("Faulted"), "{text}");
}

#[test]
fn interrupted_call_rejects_late_answers_and_preserves_prior_globals() {
    let mut repl = hosted_ping();
    written(test_feed(&mut repl, b"earlier = 4\n\n"));
    let (run, start) = start_gate(&repl.feed(b"pending = ping 1\n\n"));
    let old = call_request(&repl.resume(&start).unwrap());
    let (terminal, result, end) = end_gate(&repl.interrupt());
    assert_eq!(run, terminal);
    assert_eq!(result, fipe_repl_core::RunEnd::Abandoned);
    let calls = repl.host_mut().calls;
    assert_eq!(
        answer(&mut repl, &old, |_| Reply::Value(Ok(Value::Int(9)))),
        Err(DriveError::WrongRequest)
    );
    written(repl.resume(&end).unwrap());
    let (_, start) = start_gate(&repl.feed(b"ping earlier\n\n"));
    let current = call_request(&repl.resume(&start).unwrap());
    assert_ne!(old, current);
    assert_eq!(
        answer(&mut repl, &old, |_| Reply::Value(Ok(Value::Int(9)))),
        Err(DriveError::WrongRequest)
    );
    assert_eq!(repl.host_mut().calls, calls);
    let (_, _, end) = end_gate(
        &answer(&mut repl, &current, |call| {
            assert_eq!(call.arguments(), &[Value::Int(4)]);
            Reply::Value(Ok(Value::Int(4)))
        })
        .unwrap(),
    );
    written(repl.resume(&end).unwrap());
    assert_eq!(repl.host_mut().calls, calls + 1);
}

#[test]
fn interrupt_and_close_preserve_actual_success_and_fault_terminals() {
    for source in ["1\n\n", "1 / ([0] | head)\n\n"] {
        let mut repl = Repl::new();
        let (_, start) = start_gate(&repl.feed(source.as_bytes()));
        let (_, terminal, end) = end_gate(&repl.resume(&start).unwrap());
        assert_ne!(terminal, fipe_repl_core::RunEnd::Abandoned);
        assert_eq!(repl.close(), Err(DriveError::Busy));
        assert!(repl.interrupt().is_empty());
        assert_eq!(repl.close(), Err(DriveError::Busy));
        let text = written(repl.resume(&end).unwrap());
        assert!(text.contains(if source.starts_with("1 /") {
            "error[RUN005] run.refuted: division by zero"
        } else {
            "1\n"
        }));
        let outs = repl.close().unwrap();
        exit_gate(&mut repl, &outs);
    }
}

#[test]
fn check_and_candidate_file_cancellation_reject_old_same_path_ids() {
    let mut repl = Repl::new();
    let old = file_request(&repl.feed(b":t use data\n"), "data.fipe");
    written(repl.interrupt());
    assert_eq!(
        repl.file(&old, "data.fipe", Some("pub bad = 8")),
        Err(DriveError::WrongRequest)
    );
    let current = file_request(&repl.feed(b":t use data\n"), "data.fipe");
    assert_ne!(old, current);
    written(
        repl.file(&current, "data.fipe", Some("pub answer = 9"))
            .unwrap(),
    );
    let old = file_request(
        &repl.host_directory("candidate").unwrap(),
        "candidate/commands.fipe",
    );
    written(repl.interrupt());
    let current = file_request(
        &repl.host_directory("candidate").unwrap(),
        "candidate/commands.fipe",
    );
    assert_eq!(
        repl.file(&old, "candidate/commands.fipe", None),
        Err(DriveError::WrongRequest)
    );
    let outs = repl.close().unwrap();
    assert_eq!(
        repl.file(&current, "candidate/commands.fipe", None),
        Err(DriveError::WrongRequest)
    );
    exit_gate(&mut repl, &outs);
    assert_eq!(
        repl.file(&current, "candidate/commands.fipe", None),
        Err(DriveError::WrongRequest)
    );
}

#[test]
fn close_at_start_or_call_yields_abandoned_then_exit_reset_and_stays_closed() {
    for call in [false, true] {
        let mut repl = hosted_ping();
        let (_, start) = start_gate(&repl.feed(b"x = ping 1\n\n99\n\n"));
        let pending = call.then(|| call_request(&repl.resume(&start).unwrap()));
        let (_, result, end) = end_gate(&repl.close().unwrap());
        assert_eq!(result, fipe_repl_core::RunEnd::Abandoned);
        assert_eq!(repl.close(), Err(DriveError::Busy));
        assert!(repl.feed(b"100\n\n").is_empty());
        assert!(repl.interrupt().is_empty());
        let outs = repl.resume(&end).unwrap();
        let reset = reset_gate(&outs, fipe_repl_core::ResetReason::Exit);
        assert_eq!(repl.close(), Err(DriveError::Busy));
        assert!(repl.interrupt().is_empty());
        assert_eq!(repl.resume(&end), Err(DriveError::WrongContinuation));
        if let Some(id) = &pending {
            assert_eq!(
                answer(&mut repl, id, |_| panic!("closed call")),
                Err(DriveError::WrongRequest)
            );
        }
        let disposed = true;
        assert_eq!(repl.resume(&reset).unwrap(), [Out::Exit]);
        assert!(disposed);
        if let Some(id) = &pending {
            assert_eq!(
                answer(&mut repl, id, |_| panic!("exited call")),
                Err(DriveError::WrongRequest)
            );
        }
        assert_eq!(repl.close(), Ok(vec![]));
        assert!(repl.feed(b"x = 8\n\n").is_empty());
        assert!(repl.flush().is_empty());
        assert!(repl.interrupt().is_empty());
        assert_eq!(repl.host_sources("host", &[]), Err(DriveError::Closed));
        assert_eq!(repl.host_directory("host"), Err(DriveError::Closed));
        assert_eq!(repl.resume(&reset), Err(DriveError::WrongContinuation));
        assert!(!repl.complete("x").candidates.contains(&"x".to_owned()));
    }
}

#[test]
fn buffered_quit_and_drained_eof_require_explicit_exit_reset() {
    use fipe_repl_core::ResetReason;
    let mut repl = Repl::new();
    let (_, start) = start_gate(&repl.feed(b"1\n\n:q\n99\n\n"));
    let (_, _, end) = end_gate(&repl.resume(&start).unwrap());
    let outs = repl.resume(&end).unwrap();
    let [Out::Write(text), Out::Reset { reason, resume }] = outs.as_slice()
    else {
        panic!("{outs:?}")
    };
    assert_eq!(text, b"1\n");
    assert_eq!(*reason, ResetReason::Exit);
    assert_eq!(repl.resume(resume).unwrap(), [Out::Exit]);
    let mut repl = Repl::new();
    assert!(repl.feed(b"42").is_empty());
    let (_, start) = start_gate(&repl.flush());
    assert!(repl.flush().is_empty());
    let (_, _, end) = end_gate(&repl.resume(&start).unwrap());
    assert!(repl.flush().is_empty());
    assert_eq!(written(repl.resume(&end).unwrap()), "42\n");
    let outs = repl.close().unwrap();
    exit_gate(&mut repl, &outs);
}
