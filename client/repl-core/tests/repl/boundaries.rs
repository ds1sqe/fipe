//! Run start and end acknowledgements around effects, faults and file waits.

use super::*;

#[test]
fn buffered_runs_yield_before_effects_and_before_the_next_start() {
    use fipe_repl_core::RunEnd;
    let mut repl = hosted_ping();
    let callbacks = |repl: &mut Hosted| repl.host_mut().calls;
    let (first_run, first_start) =
        start_gate(&repl.feed(b"x = ping 1\n\nping x\n\n"));
    assert_eq!(format!("{first_run:?}"), "RunId(..)");
    assert_eq!(format!("{first_start:?}"), "ResumeId(..)");
    assert_eq!(first_run, first_run.clone());
    assert_eq!(callbacks(&mut repl), 0);
    let call = call_request(&repl.resume(&first_start).unwrap());
    assert_eq!(callbacks(&mut repl), 0);
    let (end_run, result, first_end) = end_gate(
        &answer(&mut repl, &call, |_| Reply::Value(Ok(Value::Int(1)))).unwrap(),
    );
    assert_eq!(first_run, end_run);
    assert_eq!(result, RunEnd::Success);
    assert_eq!(
        repl.resume(&first_start),
        Err(DriveError::WrongContinuation)
    );
    assert_eq!(
        answer(&mut repl, &call, |_| panic!("terminal is not a request")),
        Err(DriveError::WrongRequest)
    );
    assert_eq!(callbacks(&mut repl), 1);
    let (second_run, second_start) =
        start_gate(&repl.resume(&first_end).unwrap());
    assert_ne!(first_run, second_run);
    assert_eq!(repl.resume(&first_end), Err(DriveError::WrongContinuation));
    assert_eq!(callbacks(&mut repl), 1);
    let call = call_request(&repl.resume(&second_start).unwrap());
    assert_eq!(callbacks(&mut repl), 1);
    assert_eq!(
        repl.resume(&second_start),
        Err(DriveError::WrongContinuation)
    );
    let (end_run, result, end) = end_gate(
        &answer(&mut repl, &call, |call| {
            assert_eq!(call.arguments(), &[Value::Int(1)]);
            Reply::Value(Ok(Value::Int(7)))
        })
        .unwrap(),
    );
    assert_eq!(callbacks(&mut repl), 2);
    assert_eq!(second_run, end_run);
    assert_eq!(result, RunEnd::Success);
    assert_eq!(written(repl.resume(&end).unwrap()), "7\nfipe> ");
    assert_eq!(repl.resume(&end), Err(DriveError::WrongContinuation));
    assert_eq!(callbacks(&mut repl), 2);
}

#[test]
fn boundary_tokens_are_foreign_safe_and_busy_operations_preserve_both_gates() {
    let mut repl = Repl::new();
    let (_, start) = start_gate(&repl.feed(b"42\n\n"));
    let mut foreign = Repl::new();
    let (_, other) = start_gate(&foreign.feed(b"1\n\n"));
    assert_eq!(repl.resume(&other), Err(DriveError::WrongContinuation));
    for token in [&start, &other] {
        assert_eq!(token, &token.clone());
    }
    assert!(repl.feed(b"99\n\n").is_empty());
    assert!(repl.flush().is_empty());
    assert_eq!(
        test_host_sources(&mut repl, "other", &[]),
        Err(DriveError::Busy)
    );
    assert_eq!(repl.host_directory("other"), Err(DriveError::Busy));
    let (_, result, end) = end_gate(&repl.resume(&start).unwrap());
    assert_eq!(result, fipe_repl_core::RunEnd::Success);
    assert_eq!(repl.resume(&other), Err(DriveError::WrongContinuation));
    assert!(repl.feed(b"99\n\n").is_empty());
    assert!(repl.flush().is_empty());
    assert!(repl.interrupt().is_empty());
    assert_eq!(
        test_host_sources(&mut repl, "other", &[]),
        Err(DriveError::Busy)
    );
    assert_eq!(repl.host_directory("other"), Err(DriveError::Busy));
    assert_eq!(written(repl.resume(&end).unwrap()), "42\n");
}

#[test]
fn pure_values_and_language_errors_are_successful_terminals_before_presentation(
) {
    for (source, expected) in [
        ("42\n\n", "42\nfipe> "),
        ("()\n\n", "fipe> "),
        ("Err \"data\"\n\n", "Err \"data\"\nfipe> "),
    ] {
        let mut repl = Repl::new();
        let (run, start) = start_gate(&repl.feed(source.as_bytes()));
        let (terminal_run, result, end) =
            end_gate(&repl.resume(&start).unwrap());
        assert_eq!(run, terminal_run);
        assert_eq!(result, fipe_repl_core::RunEnd::Success);
        assert_eq!(written(repl.resume(&end).unwrap()), expected);
    }
}

#[test]
fn faults_yield_typed_terminals_and_withdraw_only_after_acknowledgement() {
    let mut repl = Repl::new();
    written(test_feed(&mut repl, b"earlier = 11\n\n"));
    let (_, start) =
        start_gate(&repl.feed(b"failed: Integer = 1 / ([0] | head)\n\n"));
    let (_, result, end) = end_gate(&repl.resume(&start).unwrap());
    let fipe_repl_core::RunEnd::Fault(fault) = result else {
        panic!("not a fault")
    };
    assert_eq!(fault.span, token::Span { start: 36, end: 48 });
    assert!(repl
        .complete("fail")
        .candidates
        .contains(&"failed".to_owned()));
    let text = written(repl.resume(&end).unwrap());
    assert!(
        text.contains("error[RUN005] run.refuted: division by zero"),
        "{text}"
    );
    assert!(!repl
        .complete("fail")
        .candidates
        .contains(&"failed".to_owned()));
    assert_eq!(written(test_feed(&mut repl, b"earlier\n\n")), "11\nfipe> ");
}

#[test]
fn denied_and_unhosted_calls_report_fault_end_before_diagnostics() {
    let mut repl = hosted_ping();
    let (_, start) = start_gate(&repl.feed(b"ping 1\n\n"));
    let call = call_request(&repl.resume(&start).unwrap());
    let outs =
        answer(&mut repl, &call, |_| Reply::Value(Err("denied".to_owned())))
            .unwrap();
    let (_, result, end) = end_gate(&outs);
    assert!(matches!(result, fipe_repl_core::RunEnd::Fault(_)));
    assert!(written(repl.resume(&end).unwrap())
        .contains("error[RUN008] run.host: host: denied"));
    let mut repl = Repl::new();
    written(
        test_host_sources(
            &mut repl,
            "host",
            &[("commands", "pub ping: Integer -> Integer")],
        )
        .unwrap(),
    );
    let (_, start) = start_gate(&repl.feed(b"ping 1\n\n"));
    let (_, result, end) = end_gate(&repl.resume(&start).unwrap());
    assert!(matches!(result, fipe_repl_core::RunEnd::Fault(_)));
    assert!(written(repl.resume(&end).unwrap())
        .contains("error[RUN008] run.host: host: no host for commands.ping"));
}

#[test]
fn checking_queries_and_file_waits_do_not_fake_runtime_boundaries() {
    let mut repl = Repl::new();
    for command in [
        ":help\n",
        ":t 1\n",
        ":r len\n",
        ":ir 1\n",
        ":mir 1\n",
        "unknown_name\n\n",
    ] {
        written(repl.feed(command.as_bytes()));
    }
    let query_file = file_request(&repl.feed(b":t use query\n"), "query.fipe");
    written(
        repl.file(&query_file, "query.fipe", Some("pub answer = 9"))
            .unwrap(),
    );
    let file = file_request(&repl.feed(b":load data\n"), "data.fipe");
    let mut other = Repl::new();
    let (_, continuation) = start_gate(&other.feed(b"1\n\n"));
    assert_eq!(
        repl.resume(&continuation),
        Err(DriveError::WrongContinuation)
    );
    let outs = repl
        .file(&file, "data.fipe", Some("pub answer = 8"))
        .unwrap();
    let (_, start) = start_gate(&outs);
    let (_, _, end) = end_gate(&repl.resume(&start).unwrap());
    written(repl.resume(&end).unwrap());
}

#[test]
fn executable_module_initialization_waits_for_start_acknowledgement() {
    let mut repl = hosted();
    written(
        test_host_sources(&mut repl, "host", &[("cli", "pub port: Integer")])
            .unwrap(),
    );
    let file = file_request(&repl.feed(b":load data\n"), "data.fipe");
    let (_, start) = start_gate(
        &repl
            .file(&file, "data.fipe", Some("use cli\npub answer = cli.port"))
            .unwrap(),
    );
    assert_eq!(
        answer(&mut repl, &file, |_| panic!("start is not a call")),
        Err(DriveError::WrongRequest)
    );
    assert_eq!(
        repl.file(&file, "data.fipe", None),
        Err(DriveError::WrongRequest)
    );
    let call = call_request(&repl.resume(&start).unwrap());
    let (_, _, end) = end_gate(
        &answer(&mut repl, &call, |_| Reply::Value(Ok(Value::Int(8)))).unwrap(),
    );
    written(repl.resume(&end).unwrap());
}
