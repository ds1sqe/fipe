//! Isolate producer failure from a task's own deadline enforcement.
use super::*;
use crate::time::ClockSource;
use fipe_value::value::Reason;
use std::{io::Write, os::unix::net::UnixStream, time::Duration};

#[derive(Clone, Copy, Debug)]
enum Mode {
    Ordinary,
    ClockBefore,
    ClockAfter,
    ClockNever,
}
const MODES: [Mode; 4] = [
    Mode::Ordinary,
    Mode::ClockBefore,
    Mode::ClockAfter,
    Mode::ClockNever,
];

fn test_host() -> Host {
    Host::with_clock_source(
        Limits::default(),
        ClockSource::custom(0, 1_000_000_000).unwrap(),
    )
    .unwrap()
}
fn unavailable(host: &Host, available: bool) {
    host.set_clock_available(available);
}

const fn expected_terminal(mode: Mode) -> super::super::Terminal {
    if matches!(mode, Mode::Ordinary) {
        super::super::Terminal::Error(std::io::ErrorKind::InvalidData)
    } else {
        super::super::Terminal::ClockFault(crate::time::Error::Unavailable)
    }
}

struct Fixture {
    host: Host,
    context: Context,
    scope: Scope,
    peers: Vec<UnixStream>,
}
impl Fixture {
    fn new() -> Self {
        let mut host = test_host();
        host.grant_observe(true);
        host.grant_cancel(true);
        let mut peers = vec![];
        for name in ["a", "b"] {
            let (stream, peer) = UnixStream::pair().unwrap();
            host.register_stream(name, stream).unwrap();
            host.grant_start(name, true).unwrap();
            peers.push(peer);
        }
        let mut limits = Limits::default();
        limits.stops = 1;
        let scope = host.scope(limits).unwrap();
        Self {
            host,
            context: Context::default(),
            scope,
            peers,
        }
    }
    fn execute(
        &mut self,
        source: &str,
        input: Option<Value>,
        timed: bool,
    ) -> Task {
        let checked = self.context.prepare(source).unwrap();
        self.scope
            .execute(
                &mut self.context,
                &mut self.host,
                &checked,
                input,
                if timed {
                    OperationOptions::After(Duration::from_secs(60))
                } else {
                    OperationOptions::None
                },
            )
            .unwrap()
            .0
    }
    fn until(&mut self, condition: impl Fn(&Self) -> bool) {
        for _ in 0..400 {
            if condition(self) {
                return;
            }
            self.scope.drive(&mut self.host).unwrap();
        }
        panic!("state not reached");
    }
    fn entry(&self, task: &Task) -> &Entry {
        &self.scope.entries[self.scope.index(task).unwrap()]
    }
    fn started(&mut self, task: &Task, isolate: bool) {
        self.until(|f| {
            f.host
                .state
                .borrow()
                .operations
                .works
                .iter()
                .any(|w| w.scope == Some(f.scope.id) && w.task == Some(task.id))
        });
        assert!(self.entry(task).end.is_none());
        assert!(self.entry(task).running.borrow().pending.is_none());
        if isolate {
            // Retain the producer deadline, isolating its failure from the task clock.
            let i = self.scope.index(task).unwrap();
            self.scope.entries[i].deadline = None;
        }
    }
    fn waiting(&mut self, task: &Task) {
        self.until(|f| f.entry(task).running.borrow().pending.is_some());
        assert!(self.entry(task).end.is_none());
    }
    fn done(&mut self, task: &Task) -> TaskReport {
        self.until(|f| f.entry(task).end.is_some());
        let ScopedProgress::Done(report) =
            self.scope.progress(self.scope.index(task).unwrap())
        else {
            unreachable!()
        };
        assert_eq!(report.publications, 1);
        report
    }
    fn fail(&mut self, mode: Mode, work: usize) {
        let original = self.host.state.borrow().operations.works[work]
            .status
            .terminal
            .clone();
        if matches!(mode, Mode::Ordinary) {
            let endpoint = self.host.state.borrow().operations.works[work]
                .kind
                .read()
                .unwrap()
                .endpoint;
            self.peers[endpoint].write_all(&[0xff, 0xfe, 0xfd]).unwrap();
        } else {
            unavailable(&self.host, false);
        }
        for _ in 0..400 {
            self.host.drive();
            if self.host.state.borrow().operations.works[work]
                .status
                .terminal
                .is_some()
            {
                let expected =
                    original.unwrap_or_else(|| expected_terminal(mode));
                assert_eq!(
                    self.host.state.borrow().operations.works[work]
                        .status
                        .terminal,
                    Some(expected)
                );
                assert_eq!(
                    self.host.state.borrow().operations.works[work]
                        .status
                        .publications,
                    1
                );
                if matches!(mode, Mode::ClockBefore) {
                    unavailable(&self.host, true);
                }
                return;
            }
        }
        panic!("producer not terminal");
    }
    fn pass(&mut self, mode: Mode) {
        self.scope.drive(&mut self.host).unwrap();
        if matches!(mode, Mode::ClockAfter) {
            unavailable(&self.host, true);
        }
    }
    fn check(
        &mut self,
        row: &str,
        mode: Mode,
        owner: &Task,
        sibling: &Task,
        expected: &(&str, &str, Vec<FailureClassification>),
    ) {
        let owner = self.done(owner);
        let sibling = self.done(sibling);
        assert_eq!(kind(&owner.end), expected.0, "{row} {mode:?}");
        assert_eq!(kind(&sibling.end), expected.1, "{row} {mode:?}");
        assert_eq!(self.scope.status().failures, expected.2, "{row} {mode:?}");
        println!(
            "STATE {row} {mode:?} owner={} sibling={} failures={:?}",
            kind(&owner.end),
            kind(&sibling.end),
            self.scope.status().failures
        );
        self.scope.drive(&mut self.host).unwrap();
        assert_eq!(self.scope.status().failures, expected.2);
        assert_eq!(self.scope.entries[0].end.as_ref(), Some(&owner.end));
    }
}
const fn kind(end: &TaskEnd) -> &'static str {
    match end {
        TaskEnd::Computed {
            value: Value::Int(42),
            ..
        } => "Computed(42)",
        TaskEnd::Computed { .. } => "Computed(Work)",
        TaskEnd::Fault { .. } => "Fault",
        TaskEnd::Cancelled { .. } => "Cancelled",
        TaskEnd::TimedOut { .. } => "TimedOut",
    }
}
fn fault_reason(report: &TaskReport, mode: Mode, producer: bool) {
    let TaskEnd::Fault { fault, source } = &report.end else {
        panic!("expected fault")
    };
    assert_eq!(
        fault.reason,
        Reason::Host(if matches!(mode, Mode::Ordinary) {
            "InvalidData".into()
        } else {
            "Unavailable".into()
        })
    );
    let location = &source[fault.span.start..fault.span.end];
    if producer {
        if matches!(mode, Mode::Ordinary) {
            assert!(location.starts_with("work.wait"), "{location}");
        } else {
            assert_eq!(location, "work.start_stream_read (work.stream \"a\")");
        }
    } else {
        assert!(location.starts_with("work.wait"), "{location}");
    }
}

fn running(later_wait: bool, isolate: bool) {
    for mode in MODES {
        let mut f = Fixture::new();
        let source = match (later_wait, isolate) {
            (false, true) => "{ w => 40 + 2 } (work.start_stream_read (work.stream \"a\"))",
            (true, true) => "{ w => work.wait w } (work.start_stream_read (work.stream \"a\"))",
            (false, false) => "{ w => { other => 40 + 2 } (work.stream \"b\") } (work.start_stream_read (work.stream \"a\"))",
            (true, false) => "{ w => { other => work.wait w } (work.stream \"b\") } (work.start_stream_read (work.stream \"a\"))",
        };
        let owner = f.execute(source, None, true);
        f.started(&owner, isolate);
        if !isolate {
            f.until(|f| {
                f.entry(&owner).site.span
                    != f.host.state.borrow().operations.works[0]
                        .status
                        .start
                        .span
            });
            assert!(f.entry(&owner).end.is_none());
            assert!(f.entry(&owner).running.borrow().pending.is_none());
        }
        let sibling = f.execute("40 + 2", None, false);
        f.fail(mode, 0);
        f.pass(mode);
        let own_clock =
            !isolate && matches!(mode, Mode::ClockAfter | Mode::ClockNever);
        let fails = later_wait || own_clock;
        let failures = if fails {
            vec![FailureClassification::ExecutionFault { task: owner.id }]
        } else {
            vec![]
        };
        if fails {
            let result = f.done(&owner);
            if own_clock {
                let TaskEnd::Fault { fault, source } = result.end else {
                    unreachable!()
                };
                assert_eq!(fault.reason, Reason::Host("Unavailable".into()));
                let producer =
                    &f.host.state.borrow().operations.works[0].status.start;
                assert_ne!(
                    fault.span, producer.span,
                    "own deadline checkpoint, source={source}"
                );
            } else {
                fault_reason(&result, mode, false);
            }
        }
        f.check(
            match (later_wait, isolate) {
                (false, true) => "running-no-wait",
                (true, true) => "running-later-wait",
                (false, false) => "public-running-no-wait",
                (true, false) => "public-running-later-wait",
            },
            mode,
            &owner,
            &sibling,
            &(
                if fails { "Fault" } else { "Computed(42)" },
                if own_clock {
                    "Cancelled"
                } else {
                    "Computed(42)"
                },
                failures,
            ),
        );
    }
}
#[test]
fn running_nonwaiting_owner_ignores_producer_fault() {
    running(false, true);
}
#[test]
fn later_wait_delivers_retained_producer_fault() {
    running(true, true);
}
#[test]
fn public_nonwaiting_owner_distinguishes_own_clock_failure() {
    running(false, false);
}
#[test]
fn public_later_wait_distinguishes_own_clock_failure() {
    running(true, false);
}

#[test]
fn waiting_owner_receives_only_its_pending_producer_fault() {
    for mode in MODES {
        let mut f = Fixture::new();
        let owner = f.execute(
            "work.wait (work.start_stream_read (work.stream \"a\"))",
            None,
            true,
        );
        f.started(&owner, true);
        f.waiting(&owner);
        let sibling = f.execute("40 + 2", None, false);
        f.fail(mode, 0);
        f.pass(mode);
        fault_reason(&f.done(&owner), mode, true);
        f.check(
            "waiting-own",
            mode,
            &owner,
            &sibling,
            &(
                "Fault",
                "Cancelled",
                vec![FailureClassification::ExecutionFault { task: owner.id }],
            ),
        );
    }
}

#[test]
fn waiting_on_another_owned_work_ignores_failed_producer_until_its_wait() {
    for later_wait in [false, true] {
        for mode in MODES {
            let mut f = Fixture::new();
            let source = if later_wait {
                "{ a => { text => work.wait a } (work.wait (work.start_stream_read (work.stream \"b\"))) } (work.start_stream_read (work.stream \"a\"))"
            } else {
                "{ a => { text => 42 } (work.wait (work.start_stream_read (work.stream \"b\"))) } (work.start_stream_read (work.stream \"a\"))"
            };
            let owner = f.execute(source, None, true);
            f.started(&owner, true);
            f.waiting(&owner);
            let pending = f
                .entry(&owner)
                .running
                .borrow()
                .pending_association()
                .unwrap()
                .work;
            assert_eq!(
                pending,
                f.host.state.borrow().operations.works[1].status.id
            );
            assert!(f.host.state.borrow().operations.works[1]
                .control
                .borrow()
                .timing
                .deadline
                .is_none());
            let sibling = f.execute("40 + 2", None, false);
            f.fail(mode, 0);
            f.pass(mode);
            assert!(f.entry(&owner).end.is_none());
            assert!(f.scope.status().failures.is_empty());
            f.peers[1].write_all(b"abc").unwrap();
            let result = f.done(&owner);
            if later_wait {
                fault_reason(&result, mode, false);
            }
            let sibling_kind = kind(&f.done(&sibling).end);
            // The sibling runs while the owner awaits the unrelated producer.
            assert_eq!(sibling_kind, "Computed(42)");
            f.check(
                if later_wait {
                    "different-own-later-wait"
                } else {
                    "different-own"
                },
                mode,
                &owner,
                &sibling,
                &(
                    if later_wait { "Fault" } else { "Computed(42)" },
                    "Computed(42)",
                    if later_wait {
                        vec![FailureClassification::ExecutionFault {
                            task: owner.id,
                        }]
                    } else {
                        vec![]
                    },
                ),
            );
        }
    }
}

#[test]
fn waiting_on_unowned_work_ignores_own_failed_producer_until_its_wait() {
    for later_wait in [false, true] {
        for (mode, isolate) in MODES
            .into_iter()
            .map(|mode| (mode, true))
            .chain([(Mode::ClockBefore, false)])
        {
            let mut f = Fixture::new();
            let mut other = f.host.scope(Limits::default()).unwrap();
            let checked = f
                .context
                .prepare("work.start_stream_read (work.stream \"b\")")
                .unwrap();
            let (task, _) = other
                .execute(
                    &mut f.context,
                    &mut f.host,
                    &checked,
                    None,
                    OperationOptions::None,
                )
                .unwrap();
            let value = loop {
                if let ScopedProgress::Done(TaskReport {
                    end: TaskEnd::Computed { value, .. },
                    ..
                }) = other.observe(&mut f.host, &task).unwrap()
                {
                    break value;
                }
            };
            let source = if later_wait {
                "{ external => { a => { text => work.wait a } (work.wait external) } (work.start_stream_read (work.stream \"a\")) }"
            } else {
                "{ external => { a => { text => 42 } (work.wait external) } (work.start_stream_read (work.stream \"a\")) }"
            };
            let owner = f.execute(source, Some(value), true);
            f.started(&owner, isolate);
            f.waiting(&owner);
            let sibling = f.execute("40 + 2", None, false);
            f.fail(mode, 1);
            f.pass(mode);
            assert!(f.entry(&owner).end.is_none());
            assert!(f.scope.status().failures.is_empty());
            f.peers[1].write_all(b"abc").unwrap();
            let result = f.done(&owner);
            if later_wait {
                fault_reason(&result, mode, false);
            }
            f.check(
                match (later_wait, isolate) {
                    (false, true) => "unowned",
                    (true, true) => "unowned-later-wait",
                    (false, false) => "public-unowned",
                    (true, false) => "public-unowned-later-wait",
                },
                mode,
                &owner,
                &sibling,
                &(
                    if later_wait { "Fault" } else { "Computed(42)" },
                    "Computed(42)",
                    if later_wait {
                        vec![FailureClassification::ExecutionFault {
                            task: owner.id,
                        }]
                    } else {
                        vec![]
                    },
                ),
            );
        }
    }
}

#[test]
fn computed_owner_and_fresh_external_waiter_keep_independent_outcomes() {
    for with_waiter in [false, true] {
        for mode in MODES {
            let mut f = Fixture::new();
            let owner = f.execute(
                "work.start_stream_read (work.stream \"a\")",
                None,
                true,
            );
            let original = f.done(&owner);
            let TaskEnd::Computed { value, .. } = &original.end else {
                unreachable!()
            };
            f.fail(mode, 0);
            let waiter = with_waiter
                .then(|| f.execute("work.wait", Some(value.clone()), false));
            if let Some(waiter) = &waiter {
                assert!(f.entry(waiter).running.borrow().pending.is_none());
                assert!(f.entry(waiter).end.is_none());
            }
            let sibling = f.execute("40 + 2", None, false);
            f.pass(mode);
            if let Some(waiter) = &waiter {
                fault_reason(&f.done(waiter), mode, false);
            }
            f.check(
                if with_waiter {
                    "computed-fresh-waiter"
                } else {
                    "computed"
                },
                mode,
                &owner,
                &sibling,
                &(
                    "Computed(Work)",
                    if with_waiter {
                        "Cancelled"
                    } else {
                        "Computed(42)"
                    },
                    waiter.as_ref().map_or_else(Vec::new, |t| {
                        vec![FailureClassification::ExecutionFault {
                            task: t.id,
                        }]
                    }),
                ),
            );
            assert_eq!(f.done(&owner).end, original.end);
        }
    }
}

#[test]
fn cancelled_or_faulted_owner_stops_producer_before_any_later_failure() {
    for fault in [false, true] {
        for mode in MODES {
            let mut f = Fixture::new();
            let owner = f.execute(if fault {
                "{ w => work.file \"missing\" } (work.start_stream_read (work.stream \"a\"))"
            } else {
                "work.wait (work.start_stream_read (work.stream \"a\"))"
            }, None, true);
            f.started(&owner, true);
            let sibling = f.execute("40 + 2", None, false);
            if !fault {
                f.scope.cancel(&mut f.host).unwrap();
            }
            f.done(&owner);
            assert_eq!(
                f.host.state.borrow().operations.works[0].status.terminal,
                Some(super::super::Terminal::Cancelled)
            );
            f.fail(mode, 0);
            f.pass(mode);
            assert_eq!(
                f.host.state.borrow().operations.works[0].status.terminal,
                Some(super::super::Terminal::Cancelled)
            );
            f.check(
                if fault {
                    "already-fault"
                } else {
                    "already-cancelled"
                },
                mode,
                &owner,
                &sibling,
                &(
                    if fault { "Fault" } else { "Cancelled" },
                    if fault { "Computed(42)" } else { "Cancelled" },
                    if fault {
                        vec![FailureClassification::ExecutionFault {
                            task: owner.id,
                        }]
                    } else {
                        vec![]
                    },
                ),
            );
        }
    }
}

#[test]
fn public_wait_on_different_work_ignores_own_producer_fault_after_recovery() {
    for later_wait in [false, true] {
        let mut f = Fixture::new();
        let source = if later_wait {
            "{ a => { text => work.wait a } (work.wait (work.start_stream_read (work.stream \"b\"))) } (work.start_stream_read (work.stream \"a\"))"
        } else {
            "{ a => { text => 42 } (work.wait (work.start_stream_read (work.stream \"b\"))) } (work.start_stream_read (work.stream \"a\"))"
        };
        let owner = f.execute(source, None, true);
        f.started(&owner, false);
        f.waiting(&owner);
        // Leave the ready reply pending: the owner still waits on b, not a.
        f.peers[1].write_all(b"abc").unwrap();
        for _ in 0..400 {
            f.host.drive();
            if f.host.state.borrow().operations.works[1]
                .status
                .terminal
                .is_some()
            {
                break;
            }
        }
        assert!(f.host.state.borrow().operations.works[1]
            .status
            .terminal
            .is_some());
        let sibling = f.execute("40 + 2", None, false);
        f.fail(Mode::ClockBefore, 0);
        f.pass(Mode::ClockBefore);
        assert!(f.entry(&owner).end.is_none());
        assert!(f.scope.status().failures.is_empty());
        let result = f.done(&owner);
        if later_wait {
            fault_reason(&result, Mode::ClockBefore, false);
        }
        f.check(
            if later_wait {
                "public-different-later-wait"
            } else {
                "public-different"
            },
            Mode::ClockBefore,
            &owner,
            &sibling,
            &(
                if later_wait { "Fault" } else { "Computed(42)" },
                "Computed(42)",
                if later_wait {
                    vec![FailureClassification::ExecutionFault {
                        task: owner.id,
                    }]
                } else {
                    vec![]
                },
            ),
        );
    }
}

#[test]
fn timed_out_owner_and_producer_keep_their_published_outcomes() {
    for mode in MODES {
        let mut f = Fixture::new();
        let owner = f.execute(
            "work.wait (work.start_stream_read (work.stream \"a\"))",
            None,
            true,
        );
        f.started(&owner, false);
        f.waiting(&owner);
        let sibling = f.execute("40 + 2", None, false);
        f.host.advance_clock(60_000_000_000).unwrap();
        assert!(matches!(f.done(&owner).end, TaskEnd::TimedOut { .. }));
        assert_eq!(
            f.host.state.borrow().operations.works[0].status.terminal,
            Some(super::super::Terminal::TimedOut)
        );
        f.fail(mode, 0);
        f.pass(mode);
        assert_eq!(
            f.host.state.borrow().operations.works[0].status.terminal,
            Some(super::super::Terminal::TimedOut)
        );
        f.check(
            "already-timeout",
            mode,
            &owner,
            &sibling,
            &("TimedOut", "Computed(42)", vec![]),
        );
    }
}

#[test]
fn start_read_defers_when_another_start_spends_the_pass_attempt() {
    let mut fixture = Fixture::new();
    let path = std::env::temp_dir()
        .join(format!("attempt-file-{}", std::process::id()));
    std::fs::write(&path, b"abc").unwrap();
    fixture.host.register_file("f", path.clone()).unwrap();
    fixture.host.grant_start("f", true).unwrap();
    fixture.execute("work.start_stream_read (work.stream \"a\")", None, false);
    fixture.execute("work.start_read (work.file \"f\")", None, false);
    for entry in &fixture.scope.entries {
        let mut running = entry.running.borrow_mut();
        for _ in 0..100 {
            let stop = running.machine.next_stop(RunLimits::default()).unwrap();
            assert!(!matches!(stop, Stop::Done(_)), "unexpected {stop:?}");
            if let Stop::Request(request @ Request::Call { declaration, .. }) =
                stop
            {
                let start = {
                    let view = running.machine.view().unwrap();
                    view.tables().declarations[declaration]
                        .label
                        .starts_with("start_")
                };
                if start {
                    break;
                }
                let Route::Reply(result) =
                    running.dispatch(&fixture.host, request).unwrap()
                else {
                    panic!("inline acquisition")
                };
                running
                    .answer(result.map_err(|e| format!("{e:?}")))
                    .unwrap();
            }
        }
    }
    std::fs::remove_file(path).unwrap();
    // No grant: dispatching the deferred File start would visibly fault.
    fixture.host.grant_start("f", false).unwrap();
    fixture.scope.limits.attempts = 1;
    fixture.scope.limits.stops = 2;
    fixture.scope.cursor = 0;
    fixture.scope.drive(&mut fixture.host).unwrap();
    assert_eq!(fixture.host.state.borrow().operations.works.len(), 1);
    let mut deferred = fixture.scope.entries[1].running.borrow_mut();
    assert!(matches!(
        deferred.machine.next_stop(RunLimits::default()).unwrap(),
        Stop::Request(_)
    ));
}
