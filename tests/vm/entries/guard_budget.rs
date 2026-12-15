//! Budget checkpoints and retries for captured guards.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GuardBudgetCheckpoint {
    BeforeAttachment,
    Attached,
    BeforeInvocation,
    TestBody,
    AfterRequest,
}

#[derive(Debug)]
struct GuardBudgetReport {
    points: [Option<u64>; 5],
    requests: Vec<String>,
    budget_failed: bool,
    test_seen: bool,
    reached: Option<GuardBudgetCheckpoint>,
    total: u64,
}

fn mark_guard_budget_checkpoint(
    machine: &mut Machine,
    report: &mut GuardBudgetReport,
    stop_at: Option<GuardBudgetCheckpoint>,
    checkpoint: GuardBudgetCheckpoint,
) -> bool {
    let index = match checkpoint {
        GuardBudgetCheckpoint::BeforeAttachment => 0,
        GuardBudgetCheckpoint::Attached => 1,
        GuardBudgetCheckpoint::BeforeInvocation => 2,
        GuardBudgetCheckpoint::TestBody => 3,
        GuardBudgetCheckpoint::AfterRequest => 4,
    };
    assert!(report.points[index].replace(machine.charged()).is_none());
    if stop_at == Some(checkpoint) {
        report.reached = Some(checkpoint);
        report.total = machine.charged();
        assert!(
            machine.abandon(),
            "checkpoint run is deliberately abandoned, not complete"
        );
        return true;
    }
    false
}

fn guard_budget_attachment_position(
    machine: &Machine,
    go: usize,
    test: usize,
) -> Option<(usize, usize, usize, usize)> {
    use fipe::{mir, value::Value, vm::Frame};
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return None;
    };
    if frame.body != go {
        return None;
    }
    let program = machine.program().unwrap();
    let body = &program.bodies[frame.body];
    let block = &body.blocks[frame.block];
    let Some(mir::Statement::Enter {
        entry,
        value: mir::Operand::Local(local),
    }) = block.statements.get(frame.statement)
    else {
        return None;
    };
    let tables = program.tables.borrow();
    fully_applied_partial_test_parameters(
        &tables.entries[*entry].predicate,
        test,
    )?;
    let Value::Function(function) = &frame.locals[*local] else {
        panic!("actual factory operand")
    };
    assert_eq!(program.bodies[function.body].arity, 1);
    assert!(
        !function.guards.iter().any(|guard| {
            fully_applied_partial_test_parameters(&guard.predicate, test)
                .is_some()
        }),
        "capture checkpoint precedes semantic guard attachment"
    );
    assert!(!matches!(block.statements.get(frame.statement + 1), Some(mir::Statement::Charge(_))),
        "adjacent attachment checkpoint must not include an unrelated block charge");
    Some((frame.body, frame.block, frame.statement, *local))
}

fn assert_guard_budget_attachment(
    machine: &Machine,
    position: (usize, usize, usize, usize),
    test: usize,
) {
    use fipe::{value::Value, vm::Frame};
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        panic!("adjacent body stop after attachment")
    };
    assert_eq!(
        (frame.body, frame.block, frame.statement),
        (position.0, position.1, position.2 + 1)
    );
    let Value::Function(function) = &frame.locals[position.3] else {
        panic!("same guarded local after attachment")
    };
    let guard = function
        .guards
        .iter()
        .find(|guard| {
            fully_applied_partial_test_parameters(&guard.predicate, test)
                .is_some()
        })
        .expect("actual semantic guard installed at adjacent stop");
    assert_eq!(guard.spot, 1);
    assert!(!guard.witnesses.is_empty());
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    for parameter in
        fully_applied_partial_test_parameters(&guard.predicate, test).unwrap()
    {
        assert!(program.bodies[frame.body].hidden.contains(&parameter));
        let (_, meaning) = guard
            .witnesses
            .iter()
            .find(|(id, _)| *id == parameter)
            .unwrap();
        let fipe::hir::Type::Meaning { index, arguments } = meaning.as_type()
        else {
            panic!("actual captured Integer")
        };
        assert_eq!(tables.meanings[*index].label, "Integer");
        assert_eq!(
            tables.namespaces[tables.meanings[*index].namespace],
            "prelude"
        );
        assert!(arguments.is_empty());
    }
}

fn guard_budget_final_call(machine: &Machine, apply: usize) -> bool {
    use fipe::{mir, vm::Frame};

    if let Some(Frame::Body(frame)) = machine.frames().last() {
        let joined = machine.program().unwrap();
        let block = &joined.bodies[frame.body].blocks[frame.block];
        let tables = joined.tables.borrow();
        frame.body == apply
            && frame.statement == block.statements.len()
            && block.nodes.last().is_some_and(|node| {
                let site = &tables.nodes[*node];
                tables.namespaces[site.namespace] == "main"
                    && BEYOND_RETURN_SOURCE.get(site.span.start..site.span.end)
                        == Some("next y")
            })
            && matches!(
                block.terminator,
                mir::Terminator::Call {
                    callee: mir::Callee::Value(_),
                    ..
                }
            )
    } else {
        false
    }
}

fn guard_budget_request(
    machine: &mut Machine,
    request: &fipe::embed::Request,
    report: &mut GuardBudgetReport,
    stop_at: Option<GuardBudgetCheckpoint>,
    before: Option<&(usize, fipe::value::Guard)>,
    factory_seen: bool,
    test: usize,
) -> bool {
    use fipe::embed::{Reply, Request};
    let Request::Call { declaration, .. } = request else {
        panic!("actual declared request")
    };
    let is_after = machine.program().unwrap().tables.borrow().declarations
        [*declaration]
        .label
        == "after";
    let reply = beyond_return_reply(
        machine,
        request,
        true,
        before,
        factory_seen,
        test,
        &mut report.requests,
    );
    if is_after
        && mark_guard_budget_checkpoint(
            machine,
            report,
            stop_at,
            GuardBudgetCheckpoint::AfterRequest,
        )
    {
        return true;
    }
    machine.answer(Reply::Value(Ok(reply)));
    false
}

fn guard_budget_done(
    machine: &Machine,
    report: &mut GuardBudgetReport,
    result: Result<fipe::value::Value, fipe::vm::Fault>,
    complete: bool,
) {
    use fipe::value::{Reason, Value};
    match result {
        Err(fault) => {
            assert_eq!(
                fault.reason,
                Reason::Budget,
                "only measured budget refusal is admitted"
            );
            assert_eq!(Some(machine.charged()), machine.budget());
            report.budget_failed = true;
        }
        Ok(value) => {
            assert_eq!(value, Value::Int(7));
            assert!(complete);
            assert!(
                report.points.iter().all(Option::is_some),
                "all semantic boundaries measured: {report:?}"
            );
            assert_eq!(report.requests, ["items", "made", "relay", "after"]);
        }
    }
}

fn guard_budget_test_body(
    machine: &mut Machine,
    report: &mut GuardBudgetReport,
    stop_at: Option<GuardBudgetCheckpoint>,
    test_body: usize,
) -> bool {
    use fipe::vm::Frame;
    if report.points[3].is_none()
        && matches!(machine.frames().last(), Some(Frame::Body(frame)) if frame.body == test_body)
    {
        assert!(
            machine.charged()
                > report.points[2].expect("observed final guarded call")
        );
        if mark_guard_budget_checkpoint(
            machine,
            report,
            stop_at,
            GuardBudgetCheckpoint::TestBody,
        ) {
            return true;
        }
    }
    false
}

const fn guard_budget_report() -> GuardBudgetReport {
    GuardBudgetReport {
        points: [None; 5],
        requests: Vec::new(),
        budget_failed: false,
        test_seen: false,
        reached: None,
        total: 0,
    }
}

fn guard_budget_factory_seen(
    machine: &Machine,
    before: Option<&(usize, fipe::value::Guard)>,
) -> bool {
    use fipe::vm::Frame;
    if let (Some((factory, _)), Some(Frame::Body(frame))) =
        (before, machine.frames().last())
    {
        frame.body == *factory
    } else {
        false
    }
}

fn guard_budget_run(
    machine: &mut Machine,
    program: &fipe::mir::Program,
    stop_at: Option<GuardBudgetCheckpoint>,
) -> GuardBudgetReport {
    use fipe::vm::Stop;
    machine.begin(program);
    let joined = machine.program().unwrap();
    let (test, test_body) =
        sorted_runtime_test_identity(joined, BEYOND_RETURN_SOURCE);
    let (apply, go, call_node) = beyond_return_bodies(joined);
    let mut report = guard_budget_report();
    let mut attachment = None;
    let mut before = None;
    let mut factory_seen = false;
    let mut tested = std::collections::BTreeSet::new();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        observe_sorted_integer_witnesses(machine, test_body, &mut tested);
        report.test_seen |= !tested.is_empty();
        factory_seen |= guard_budget_factory_seen(machine, before.as_ref());
        if matches!(&stop, Stop::Before(_)) {
            if let Some(position) = attachment.take() {
                assert_guard_budget_attachment(machine, position, test);
                assert!(
                    machine.charged() > report.points[0].unwrap(),
                    "actual attachment work is nonzero"
                );
                if mark_guard_budget_checkpoint(
                    machine,
                    &mut report,
                    stop_at,
                    GuardBudgetCheckpoint::Attached,
                ) {
                    return report;
                }
            }
            if let Some(position) =
                guard_budget_attachment_position(machine, go, test)
            {
                attachment = Some(position);
                if mark_guard_budget_checkpoint(
                    machine,
                    &mut report,
                    stop_at,
                    GuardBudgetCheckpoint::BeforeAttachment,
                ) {
                    return report;
                }
            }
            if let Some(observed) = observe_beyond_return_operand(
                machine, apply, go, test, call_node,
            ) {
                assert!(before.replace(observed).is_none());
            }
            let final_call = guard_budget_final_call(machine, apply);
            if final_call {
                assert_eq!(report.requests, ["items", "made", "relay"]);
                assert!(before.is_some());
                if mark_guard_budget_checkpoint(
                    machine,
                    &mut report,
                    stop_at,
                    GuardBudgetCheckpoint::BeforeInvocation,
                ) {
                    return report;
                }
            }
            if guard_budget_test_body(machine, &mut report, stop_at, test_body)
            {
                return report;
            }
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(request) => {
                if guard_budget_request(
                    machine,
                    &request,
                    &mut report,
                    stop_at,
                    before.as_ref(),
                    factory_seen,
                    test,
                ) {
                    return report;
                }
            }
            Stop::Done(result) => {
                report.total = machine.charged();
                guard_budget_done(
                    machine,
                    &mut report,
                    result,
                    before.is_some() && factory_seen && !tested.is_empty(),
                );
                return report;
            }
        }
    }
    panic!("bounded budget producer must finish or reach its chosen checkpoint")
}

#[test]
fn captured_guard_budget_boundaries_precede_effects_and_allow_healthy_retry() {
    use GuardBudgetCheckpoint::{AfterRequest, Attached, TestBody};
    let mut declarations = Declarations::new();
    declarations.module("host", BEYOND_RETURN_HOST).unwrap();
    let module = parse(lex(BEYOND_RETURN_SOURCE)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let calibration = guard_budget_run(&mut Machine::new(None), &program, None);
    let repeat = guard_budget_run(&mut Machine::new(None), &program, None);
    assert_eq!(repeat.points, calibration.points);
    assert_eq!(repeat.total, calibration.total);
    let [c0, c1, i0, i1, e0] = calibration.points.map(Option::unwrap);
    assert!(
        c0 < c1 && c1 <= i0 && i0 < i1 && i1 < e0 && e0 <= calibration.total
    );
    eprintln!("GUARD_BUDGET attachment={c0}..{c1}, invocation={i0}..{i1}, after={e0}, complete={}", calibration.total);
    for (allowance, prefix, forbidden_point) in [
        (c0, vec!["items"], 1),
        (c1 - 1, vec!["items"], 1),
        (i0, vec!["items", "made", "relay"], 3),
        (i1 - 1, vec!["items", "made", "relay"], 3),
        (e0 - 1, vec!["items", "made", "relay"], 4),
    ] {
        let mut machine = Machine::new(Some(allowance));
        let failed = guard_budget_run(&mut machine, &program, None);
        assert!(failed.budget_failed, "allowance {allowance}: {failed:?}");
        assert_eq!(failed.total, allowance);
        assert_eq!(failed.requests, prefix);
        assert!(failed.points[forbidden_point].is_none(),
            "allowance {allowance} must not reach checkpoint {forbidden_point}: {failed:?}");
        if allowance == i0 {
            assert!(
                !failed.test_seen,
                "zero-remaining invocation must not execute the semantic test"
            );
        }
        machine.set_budget(None);
        let healthy = guard_budget_run(&mut machine, &program, None);
        assert!(!healthy.budget_failed);
        assert!(healthy.points.iter().all(Option::is_some));
        // A retried Machine retains legitimate globals; only its fresh
        // semantic checkpoints and result, not cold-run cost, are required.
    }
    for (allowance, checkpoint) in
        [(c1, Attached), (i1, TestBody), (e0, AfterRequest)]
    {
        let mut machine = Machine::new(Some(allowance));
        let reached =
            guard_budget_run(&mut machine, &program, Some(checkpoint));
        assert_eq!(reached.reached, Some(checkpoint));
        assert_eq!(reached.total, allowance);
        assert!(
            !reached.budget_failed,
            "checkpoint reach is distinct from whole-program completion"
        );
    }
    let complete = guard_budget_run(
        &mut Machine::new(Some(calibration.total)),
        &program,
        None,
    );
    assert!(!complete.budget_failed);
    assert_eq!(complete.total, calibration.total);
}
