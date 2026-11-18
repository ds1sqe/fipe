//! Observation replies use the pending call's original Result and Error schema.
use super::{
    interface::{Call, TimeOp},
    routing::{Route, Running},
    Host, TimeGroups, WallSource,
};
use crate::time::{Error, Failure};
use fipe::{
    admission::Invocation,
    ir::Type,
    value::{Record, Value},
};
use std::rc::Rc;

impl Host {
    /// Set current time authority, independently of the context's selected entries.
    /// Grants default to false and survive reset; changing them never samples a clock.
    pub fn grant_time(&mut self, groups: TimeGroups) {
        self.state.borrow_mut().time_grants = groups;
    }
    /// Replace the wall source without changing the monotonic binding or deadlines.
    pub fn set_wall_source(&mut self, source: WallSource) {
        self.state.borrow_mut().wall = source;
    }
    /// Wall service availability is independent of monotonic service availability.
    pub fn set_wall_available(&self, available: bool) {
        self.state.borrow_mut().wall_available = available;
    }
}

pub(super) struct TimeReply {
    result: usize,
    ok: usize,
    err: usize,
    error: usize,
    errors: Vec<(Error, usize)>,
}
impl TimeReply {
    pub(super) fn new(call: &Invocation<'_>) -> Option<Self> {
        let Type::Meaning { index, arguments } = call.result() else {
            return None;
        };
        let tables = call.tables();
        let result = tables.meanings.get(*index)?;
        if Some(result.namespace) != tables.prelude_namespace
            || result.label != "Result"
            || arguments.len() != 2
        {
            return None;
        }
        let Type::Meaning {
            index: error_index,
            arguments: error_arguments,
        } = &arguments[1]
        else {
            return None;
        };
        let error = tables.meanings.get(*error_index)?;
        if !error_arguments.is_empty()
            || tables.namespaces.get(error.namespace)? != "time_types"
            || error.label != "Error"
        {
            return None;
        }
        let constructor = |label: &str| {
            result
                .constructors
                .iter()
                .position(|c| c.label == label && c.fields.len() == 1)
        };
        let errors = [
            (Error::Range, "Range"),
            (Error::Overflow, "Overflow"),
            (Error::Order, "Order"),
            (Error::Domain, "Domain"),
            (Error::Retired, "Retired"),
            (Error::Denied, "Denied"),
            (Error::Unavailable, "Unavailable"),
            (Error::ClockRollback, "ClockRollback"),
            (Error::Provider, "Provider"),
        ]
        .into_iter()
        .map(|(reason, label)| {
            error
                .constructors
                .iter()
                .position(|c| c.label == label && c.fields.is_empty())
                .map(|i| (reason, i))
        })
        .collect::<Option<Vec<_>>>()?;
        Some(Self {
            result: *index,
            ok: constructor("Ok")?,
            err: constructor("Err")?,
            error: *error_index,
            errors,
        })
    }
    fn encode(&self, outcome: Result<Value, Failure>) -> Result<Value, String> {
        let (constructor, field) = match outcome {
            Ok(value) => (self.ok, value),
            Err(Failure::Fault) => return Err("MalformedInstant".into()),
            Err(Failure::Error(reason)) => {
                let constructor = self
                    .errors
                    .iter()
                    .find(|(known, _)| *known == reason)
                    .expect("complete time error schema")
                    .1;
                (
                    self.err,
                    Value::Record(Rc::new(Record {
                        meaning: self.error,
                        constructor,
                        fields: vec![],
                    })),
                )
            }
        };
        Ok(Value::Record(Rc::new(Record {
            meaning: self.result,
            constructor,
            fields: vec![field],
        })))
    }
}
impl Running {
    pub(super) fn route_time(host: &Host, call: &Call, op: TimeOp) -> Route {
        let Some(schema) = &call.time_reply else {
            return Route::Encoded(Err("InvalidTimeSchema".into()));
        };
        #[cfg(test)]
        CALLS.with(|calls| calls.set(calls.get() + 1));
        let state = host.state.borrow();
        let mut clock = state.clock.borrow_mut();
        let outcome = match op {
            TimeOp::MonotonicNow => {
                call.witness.as_ref().ok_or(Failure::Fault).and_then(
                    |witness| {
                        clock.monotonic_now(
                            witness,
                            state.time_grants.monotonic,
                            true,
                        )
                    },
                )
            }
            TimeOp::Elapsed => match (&call.arguments[..], &call.witness) {
                (
                    [Value::Resource(start), Value::Resource(end)],
                    Some(witness),
                ) => clock
                    .elapsed(
                        witness,
                        start,
                        end,
                        state.time_grants.monotonic,
                        true,
                    )
                    .map(|nanos| Value::integer(false, nanos.into())),
                _ => Err(Failure::Fault),
            },
            TimeOp::WallNow => clock
                .liveness(state.time_grants.wall)
                .and_then(|()| {
                    if !state.wall_available {
                        return Err(Error::Unavailable);
                    }
                    state.wall.sample()
                })
                .map(Value::Int)
                .map_err(Failure::from),
        };
        Route::Encoded(schema.encode(outcome))
    }
}

#[cfg(test)]
std::thread_local! { static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        time::ClockSource,
        work::{Context, Limits, Progress, Refusal, Selection},
    };
    fn context(monotonic: bool, wall: bool) -> Context {
        Context::new(
            &Selection {
                time: Some(TimeGroups {
                    monotonic,
                    wall,
                    timer: false,
                }),
                ..Selection::default()
            },
            fipe::library::time::SOURCES,
            "use std.time",
        )
        .unwrap()
    }
    #[test]
    fn group_gate_refuses_before_every_call_and_counts_selected_handlers() {
        for monotonic in [false, true] {
            for wall in [false, true] {
                let mut context = context(monotonic, wall);
                let mut host = Host::with_clock_source(
                    Limits::default(),
                    ClockSource::custom(0, 1000).unwrap(),
                )
                .unwrap();
                host.grant_time(TimeGroups {
                    monotonic: true,
                    wall: true,
                    timer: false,
                });
                for (source, selected, calls) in [
                    ("time.now ()", monotonic, 1),
                    ("time.wall_now ()", wall, 1),
                    ("time.now () | { Ok a => time.elapsed a a, Err e => Err e }", monotonic, 2),
                    ("{ a = time.now ()\n time.wall_now () }", monotonic && wall, 2),
                ] {
                    let checked = context.prepare(source).unwrap();
                    let before = host.accounting().unwrap();
                    CALLS.with(|count| count.set(0));
                    let result = context.execute(&mut host, &checked, None);
                    if selected {
                        assert!(matches!(result.unwrap().1, Progress::Done(Ok(_))));
                    } else { assert_eq!(result.err(), Some(Refusal::Member)); }
                    assert_eq!(CALLS.with(std::cell::Cell::get), if selected { calls } else { 0 });
                    assert_eq!(host.accounting().unwrap(), before);
                    CALLS.with(|count| count.set(0));
                    let mut scope = host.scope(Limits::default()).unwrap();
                    let scoped = scope.execute(&mut context, &mut host, &checked, None, super::super::OperationOptions::None);
                    if selected {
                        let (task, _) = scoped.unwrap();
                        let mut done = false;
                        for _ in 0..1000 {
                            if matches!(scope.observe(&mut host, &task).unwrap(), super::super::ScopedProgress::Done(_)) { done = true; break; }
                        }
                        assert!(done);
                    } else { assert_eq!(scoped.err(), Some(Refusal::Member)); }
                    assert_eq!(CALLS.with(std::cell::Cell::get), if selected { calls } else { 0 });
                    drop(scope);
                    assert_eq!(host.accounting().unwrap(), before);
                }
            }
        }
    }

    #[test]
    fn reset_rejects_old_witness_before_any_handler_or_charge() {
        let mut context = context(true, false);
        let mut host = Host::with_clock_source(
            Limits::default(),
            ClockSource::custom(0, 1000).unwrap(),
        )
        .unwrap();
        host.grant_time(TimeGroups {
            monotonic: true,
            ..TimeGroups::default()
        });
        let checked = context.prepare("time.now ()").unwrap();
        let Progress::Done(Ok(Value::Record(value))) =
            context.execute(&mut host, &checked, None).unwrap().1
        else {
            panic!("Instant result")
        };
        let retained = value.fields[0].clone();
        context.reset(&mut host).unwrap();
        let checked = context.prepare("a => time.elapsed a a").unwrap();
        let before = host.accounting().unwrap();
        CALLS.with(|calls| calls.set(0));
        assert_eq!(
            context.execute(&mut host, &checked, Some(retained)).err(),
            Some(Refusal::Input)
        );
        assert_eq!(CALLS.with(std::cell::Cell::get), 0);
        assert_eq!(host.accounting().unwrap(), before);
        assert!(host.clock_now().is_ok());
    }

    #[test]
    fn scoped_external_instant_refuses_before_admission_accounting_or_sampling()
    {
        let mut context = context(true, false);
        let mut host = Host::with_limits(Limits::default()).unwrap();
        host.grant_time(TimeGroups {
            monotonic: true,
            ..TimeGroups::default()
        });
        let checked = context.prepare("time.now ()").unwrap();
        let Progress::Done(Ok(Value::Record(result))) =
            context.execute(&mut host, &checked, None).unwrap().1
        else {
            panic!("Instant")
        };
        let retained = result.fields[0].clone();
        let checked = context.prepare("a => time.elapsed a a").unwrap();
        let mut scope = host.scope(Limits::default()).unwrap();
        let clock = host.state.borrow().clock.clone();
        let last = clock.borrow().source.last_standard_sample().unwrap();
        let global = host.accounting().unwrap();
        let local = scope.accounting();
        CALLS.with(|calls| calls.set(0));
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert_eq!(
            scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    Some(retained),
                    super::super::OperationOptions::None
                )
                .err(),
            Some(Refusal::Issuer)
        );
        assert_eq!(CALLS.with(std::cell::Cell::get), 0);
        assert_eq!(host.accounting().unwrap(), global);
        assert_eq!(scope.accounting(), local);
        assert_eq!(clock.borrow().source.last_standard_sample(), Some(last));
        assert!(Rc::ptr_eq(&clock, &host.state.borrow().clock));
    }

    #[cfg(all(unix, feature = "native-io"))]
    #[test]
    fn ten_thousand_work_resets_release_every_old_clock_binding() {
        use std::os::unix::net::UnixStream;
        let mut host = Host::with_clock_source(
            Limits::default()
                .with(super::super::Dimension::HandoffBytes, 30_000),
            ClockSource::custom(0, 1000).unwrap(),
        )
        .unwrap();
        let mut context = Context::default();
        let checked = context
            .prepare("work.start_stream_read (work.stream \"s\")")
            .unwrap();
        let binding = |host: &Host| Rc::downgrade(&host.state.borrow().clock);
        let mut previous = Vec::new();
        for _ in 0..10_000 {
            let (stream, _peer) = UnixStream::pair().unwrap();
            host.register_stream("s", stream).unwrap();
            host.grant_start("s", true).unwrap();
            let scope = host.scope(Limits::default()).unwrap();
            assert!(matches!(
                context.execute(&mut host, &checked, None).unwrap().1,
                Progress::Done(Ok(_))
            ));
            let old = binding(&host);
            let control = host.state.borrow().native.works[0].control.clone();
            {
                let mut state = host.state.borrow_mut();
                state.invalidate();
                state.replace_clock();
                state.generation += 1;
            }
            assert_eq!(
                old.strong_count(),
                1,
                "only the old Scope still needs its binding"
            );
            drop(scope);
            assert!(old.upgrade().is_none(), "cleaned Work must release its clock even with retained control");
            drop(control);
            previous.push(old);
        }
        assert_eq!(
            previous
                .iter()
                .filter(|clock| clock.strong_count() > 0)
                .count(),
            0
        );
        assert_eq!(binding(&host).strong_count(), 1);
    }
}
