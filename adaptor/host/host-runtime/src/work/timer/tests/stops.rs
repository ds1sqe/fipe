use super::{
    context, drain, host, pending, site, Cause, Duration, Error, Progress,
    Reason, Terminal, WorkOutcome, SLEEP,
};

#[test]
fn pending_timer_keeps_the_first_stop_and_replies_once() {
    let mut context = context();
    let checked = context.prepare(SLEEP).unwrap();
    for (cause, terminal, label) in [
        (Cause::Requested, Terminal::Cancelled, "Cancelled"),
        (Cause::SiblingFailed, Terminal::Cancelled, "Cancelled"),
        (Cause::ScopeExit, Terminal::Cancelled, "Cancelled"),
        (Cause::Deadline, Terminal::TimedOut, "TimedOut"),
        (
            Cause::ClockFault(Error::Provider),
            Terminal::ClockFault(Error::Provider),
            "Provider",
        ),
    ] {
        let mut host = host();
        let (mut execution, observer) =
            pending(&mut context, &mut host, &checked);
        let cancel = execution.timer_cancel(&host, &observer).unwrap();
        {
            let mut state = host.state.borrow_mut();
            state.request_stop(0, cause);
            state.request_stop(0, Cause::Requested);
            state.request_stop(0, Cause::Deadline);
            state.checkpoint(0);
            state.checkpoint(0);
            let work = &state.operations.works[0];
            let start = &work.status.start;
            let expected = match cause {
                Cause::Requested | Cause::ScopeExit | Cause::SiblingFailed => {
                    WorkOutcome::Cancelled
                }
                Cause::Deadline => WorkOutcome::TimedOut,
                Cause::ClockFault(_) => WorkOutcome::Fault {
                    fault: crate::work::Fault {
                        span: start.span,
                        namespace: start.namespace,
                        reason: Reason::Host("Provider".into()),
                    },
                    source: start.source.clone(),
                },
            };
            let control = work.control.borrow();
            assert_eq!(control.outcome, Some(expected));
            assert_eq!(control.timing.checkpoint, Some(state.clock.now()));
            assert_eq!(work.status.terminal.as_ref(), Some(&terminal));
            assert_eq!(work.status.publications, 1);
            assert_eq!(work.status.deliveries, 0);
        }
        assert_eq!(cancel.status().requested, Some(cause));
        assert!(cancel.status().acknowledged);
        let Progress::Done(Err(fault)) =
            execution.observe(&mut host, &observer).unwrap()
        else {
            panic!("expected stopped timer")
        };
        assert_eq!(fault.reason, Reason::Host(label.into()));
        assert_eq!(fault.reason.entry().id, "RUN008");
        drain(&mut host);
        assert!(!cancel.status().physical);
        assert_eq!(cancel.status().requested, Some(cause));
    }
}

#[test]
fn a_deadline_can_stop_a_timer_without_a_request() {
    for cause in [Cause::Deadline, Cause::ClockFault(Error::Provider)] {
        let mut host = host();
        let deadline = host.deadline_after(Duration::from_millis(1)).unwrap();
        let id = host
            .state
            .borrow_mut()
            .admit_timer(25_000_000, site(), Some(deadline), |_| None)
            .ok()
            .unwrap();
        host.advance_clock(111).unwrap();
        if cause == Cause::ClockFault(Error::Provider) {
            assert_eq!(host.clock_provider_failed(), Error::Provider);
        }
        {
            let mut state = host.state.borrow_mut();
            let index = state.operation_index(id).unwrap();
            assert_eq!(
                state.operations.works[index]
                    .control
                    .borrow()
                    .status
                    .requested,
                None
            );
            state.checkpoint(index);
            let work = &state.operations.works[index];
            let control = work.control.borrow();
            assert_eq!(control.status.requested, Some(cause));
            assert!(control.status.acknowledged);
            assert_eq!(work.status.publications, 1);
            if cause == Cause::Deadline {
                assert_eq!(control.outcome, Some(WorkOutcome::TimedOut));
            } else {
                let Some(WorkOutcome::Fault { fault, .. }) = &control.outcome
                else {
                    panic!("expected a clock error")
                };
                assert_eq!(fault.reason, Reason::Host("Provider".into()));
                assert_eq!(fault.reason.entry().id, "RUN008");
            }
        }
        drain(&mut host);
    }
}
