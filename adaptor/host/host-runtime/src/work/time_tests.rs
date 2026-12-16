use super::*;
use crate::work::TimeGroups;
use crate::{
    time::ClockSource,
    work::{Context, Limits, Progress, Refusal, Selection},
};
use fipe_library::library;

#[test]
fn time_replies_select_the_calls_own_constructors() {
    use crate::work::interface::Machine;
    use fipe_base::meter::RunLimits;
    use fipe_embed::embed::Outcome;

    let mut context = context(true, false);
    let checked = context.prepare("time.now ()").unwrap();
    let mut machine = Machine::new(context.offers.clone(), Some(100_000));
    let limits = RunLimits::default();
    assert!(matches!(
        machine.run(&checked.code, limits),
        Ok(Outcome::Request(_))
    ));
    let (_, call) = machine.dispatch(&mut (), limits).unwrap().into_parts();
    let reply = call.time_reply.unwrap();
    let view = machine.view().unwrap();
    let errors = &view.tables().meanings[reply.error].constructors;
    assert_eq!(reply.errors.len(), 9);
    for (reason, &(known, i)) in [
        Error::Range,
        Error::Overflow,
        Error::Order,
        Error::Domain,
        Error::Retired,
        Error::Denied,
        Error::Unavailable,
        Error::ClockRollback,
        Error::Provider,
    ]
    .into_iter()
    .zip(&reply.errors)
    {
        assert_eq!(reason, known);
        let Value::Record(result) = reply.encode(Err(reason.into())).unwrap()
        else {
            panic!("expected Err")
        };
        assert_eq!(result.constructor, reply.err);
        let [Value::Record(error)] = &result.fields[..] else {
            panic!("expected time error")
        };
        assert_eq!(error.meaning, reply.error);
        assert_eq!(error.constructor, i);
        assert!(error.fields.is_empty());
        assert_eq!(errors[i].label, reason.label());
    }
}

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
        library::time::SOURCES,
        "use std.time",
    )
    .unwrap()
}
#[test]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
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
fn scoped_external_instant_refuses_before_admission_accounting_or_sampling() {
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
    let last = host.state.borrow().clock.last_standard_sample().unwrap();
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
    assert_eq!(host.state.borrow().clock.last_standard_sample(), Some(last));
}
