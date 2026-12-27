//! Run start and end acknowledgements around effects, faults and file waits.

use super::*;

#[test]
fn driver_refusals_name_the_cause_and_keep_the_pending_operation() {
    use fipe_base::error::Kind;
    use fipe_repl_core::rep;
    let mut repl = Repl::new();
    let file = file_request(&repl.feed(b"use m\nm.value\n\n"), "m.fipe");
    let request = repl.file(&file, "different.fipe", None).unwrap_err();
    let busy = repl.host_sources("new", &[]).unwrap_err();
    let accepted = repl.file(&file, "m.fipe", Some("pub value = 42")).unwrap();
    let (run, start) = start_gate(&accepted);
    let (ended, _, end) = end_gate(&repl.resume(&start).unwrap());
    assert_eq!(run, ended);
    let continuation = repl.resume(&start).unwrap_err();
    assert_eq!(repl.close().unwrap_err(), busy);
    assert_eq!(written(repl.resume(&end).unwrap()), "42\nfipe> ");
    let close = repl.close().unwrap();
    exit_gate(&mut repl, &close);
    let closed = repl.host_directory("new").unwrap_err();
    assert!(repl.close().unwrap().is_empty());

    for (error, entry, text) in [
        (request, &rep::WRONG_REQUEST, "error[REP001] repl.wrong-request: no pending request matches the reply kind, ID and any file path"),
        (continuation, &rep::WRONG_CONTINUATION, "error[REP002] repl.wrong-continuation: no pending boundary matches this continuation"),
        (busy, &rep::BUSY, "error[REP003] repl.busy: a request, boundary or replay is still pending"),
        (closed, &rep::CLOSED, "error[REP004] repl.closed: the REPL has already exited"),
    ] {
        assert_eq!(error.entry(), entry);
        assert_eq!(error.kind(), Kind::Usage);
        assert_eq!(error.diagnostic().to_string(), text);
    }
}

#[test]
fn a_host_reply_keeps_its_line_break_in_the_fault_only() {
    const DETAIL: &str = "first\nsecond\té";
    let mut repl = hosted_ping();
    let (_, start) = start_gate(&repl.feed(b"ping 1\n\n"));
    let id = call_request(&repl.resume(&start).unwrap());
    let reply =
        answer(&mut repl, &id, |_| Reply::Value(Err(DETAIL.into()))).unwrap();
    let (_, result, end) = end_gate(&reply);
    let fipe_repl_core::RunEnd::Fault(fault) = result else {
        panic!()
    };
    assert_eq!(fault.reason, value::Reason::Host(DETAIL.into()));
    assert_eq!(written(repl.resume(&end).unwrap()),
        "fault at 1:1: error[RUN008] run.host: host: first\\nsecond\\té\nping 1\n^^^^^^\nfipe> ");
}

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

/// The run that a refused call ends lets go of the `with` value first, so the
/// REPL is the last to hold it. A debug build has no room here for a frame
/// for each of the 10,000 layers.
#[test]
fn a_refused_call_inside_a_deep_with_block_needs_no_deep_stack() {
    let run = || {
        let mut repl = Repl::new();
        let sources = [("commands", "pub ping: Integer -> Integer")];
        written(test_host_sources(&mut repl, "host", &sources).unwrap());
        let lines = "\
type Nest: Vec<Nest> where (len self) < 5

zero: Nest = []

ten: Vec<Integer> = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]

one: Nest -> Nest = l => ten | fold l (a i => [a])

two: Nest -> Nest = l => ten | fold l (a i => one a)

three: Nest -> Nest = l => ten | fold l (a i => two a)

with k (ten | fold zero (a i => three a)) { ping 1 }

";
        let text = written(test_feed(&mut repl, lines.as_bytes()));
        assert!(text.contains("no host for commands.ping"), "{text}");
    };
    let small = std::thread::Builder::new().stack_size(512 * 1024);
    small.spawn(run).unwrap().join().unwrap();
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
