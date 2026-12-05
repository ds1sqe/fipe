//! The std host's `time_effects` rows over the engine's clock code: one
//! monotonic source, shared by the Instants and the sleeps, and the
//! platform wall clock, each call under the grants of
//! [`crate::Host::with_time`]. A sleep runs on the engine's timer job:
//! a plain dispatch blocks on it, `fipe_host_runner::HostRun::dispatch` parks it.
use crate::answer::constructor;
use fipe_embed::embed::Reply;
use fipe_hir::hir::Tables;
use fipe_host_runtime::{
    time::{ClockDomain, Error, Failure, TimeGroups, WallSource},
    work::{self, Site, Sleep},
};
use fipe_value::value::{resource::ResourceType, Prelude, Value};
use std::time::Duration;

/// The time grants, the engine that owns the clock and the sleeps, and
/// the binding of the Instants issued so far.
pub struct Time {
    pub grants: TimeGroups,
    /// Made at the first granted reading or sleep, so an ungranted call
    /// samples nothing. Its clock source outlives every binding.
    timers: Option<work::Host>,
    /// Keyed by the `Instant` witness of the tables that made it, if
    /// they name one: readings over other tables get a new binding of
    /// the same source. Boxed to keep `Host` small.
    clock: Option<Box<(Option<ResourceType>, ClockDomain)>>,
    /// Set only inside `fipe_host_runner::HostRun::dispatch`: a sleep then parks and
    /// clears it.
    pub parking: bool,
    parked: Option<Parked>,
}

/// The one operation a parking dispatch left owed.
enum Parked {
    Sleep(Sleep),
}

impl Time {
    pub const fn new() -> Self {
        Self {
            grants: TimeGroups {
                monotonic: false,
                wall: false,
                timer: false,
            },
            timers: None,
            clock: None,
            parking: false,
            parked: None,
        }
    }

    /// The engine, made on first use, under the current grants.
    fn timers(&mut self) -> &mut work::Host {
        let timers = self.timers.get_or_insert_with(work::Host::default);
        timers.grant_time(self.grants);
        timers
    }

    /// The binding of these tables' `Instant`, made on first use.
    fn clock(&mut self, tables: &Tables) -> &mut ClockDomain {
        let witness =
            ResourceType::registered(tables, "time_types", "Instant").ok();
        if !self.clock.as_deref().is_some_and(|made| made.0 == witness) {
            let domain = self.timers().clock_domain(witness.clone());
            self.clock = Some(Box::new((witness, domain)));
        }
        &mut self.clock.as_mut().expect("made above").1
    }

    /// `time_effects.monotonic_now`.
    pub fn monotonic_now(&mut self, tables: &Tables) -> Result<Value, String> {
        let outcome = if self.grants.monotonic {
            self.clock(tables).monotonic_now(true, true)
        } else {
            Err(Error::Denied.into())
        };
        reply(tables, outcome)
    }

    /// `time_effects.elapsed`, without sampling the clock.
    pub fn elapsed(
        &self,
        tables: &Tables,
        arguments: &[Value],
    ) -> Result<Value, String> {
        let [Value::Resource(start), Value::Resource(end)] = arguments else {
            return reply(tables, Err(Failure::Fault));
        };
        let witness =
            ResourceType::registered(tables, "time_types", "Instant").ok();
        let outcome = match self.clock.as_deref() {
            Some((known @ Some(_), clock)) if *known == witness => clock
                .elapsed(start, end, self.grants.monotonic, true)
                .map(|nanos| Value::integer(false, nanos.into())),
            // No binding of these tables issued them.
            _ => Err(Error::Domain.into()),
        };
        reply(tables, outcome)
    }

    /// `time_effects.wall_now`.
    pub fn wall_now(&self, tables: &Tables) -> Result<Value, String> {
        let outcome = if self.grants.wall {
            WallSource::standard().sample().map(Value::Int)
        } else {
            Err(Error::Denied)
        };
        reply(tables, outcome.map_err(Into::into))
    }

    /// `time_effects.sleep`: a malformed duration, the grant and a zero
    /// duration are answered before any job. Otherwise the engine
    /// starts a timer job; a parking dispatch keeps it and its reply is
    /// discarded, any other dispatch blocks until the job is joined.
    pub fn sleep(
        &mut self,
        tables: &Tables,
        arguments: &[Value],
        site: Site,
    ) -> Result<Value, String> {
        let nanos = match arguments {
            [Value::Int(value)] => u64::try_from(*value).ok(),
            [Value::Big(value)] if !value.negative => value.magnitude.to_u64(),
            _ => None,
        }
        .ok_or("MalformedDuration")?;
        if !self.grants.timer {
            return reply(tables, Err(Error::Denied.into()));
        }
        if nanos == 0 {
            return reply(tables, Ok(Value::Unit));
        }
        let timers = self.timers();
        // Join finished jobs first: abandoned sleeps a driver never
        // polled would otherwise hold the engine's operation slots.
        timers.drive();
        let sleep = match timers.start_sleep(nanos, site) {
            Ok(sleep) => sleep,
            Err(failure) => return reply(tables, Err(failure)),
        };
        if self.parking {
            // The dispatch discards this reply; `poll` gives the real one.
            self.parking = false;
            self.parked = Some(Parked::Sleep(sleep));
            return Err(String::from("parked"));
        }
        let timers = self.timers();
        let outcome = loop {
            timers.drive();
            if let Some(outcome) = sleep.outcome() {
                break outcome;
            }
            timers.wait_for_event(None);
        };
        reply(tables, slept(outcome))
    }

    /// Drive the engine; the parked call's reply once its job is joined.
    pub fn poll(&mut self, tables: &Tables) -> Option<Reply> {
        let Parked::Sleep(sleep) = self.parked.as_ref()?;
        self.timers.as_mut()?.drive();
        let outcome = sleep.outcome()?;
        self.parked = None;
        Some(Reply::Value(reply(tables, slept(outcome))))
    }

    /// Until the parked call may be ready; `None` when nothing is parked.
    pub fn park_timeout(&self) -> Option<Duration> {
        self.parked.as_ref()?;
        self.timers.as_ref()?.park_timeout()
    }

    /// Park until an engine event while a call is parked.
    pub fn wait(&self) {
        if let (Some(_), Some(timers)) = (&self.parked, &self.timers) {
            timers.wait_for_event(None);
        }
    }

    /// Drop the parked operation: its job is told to stop (D29).
    pub fn abandon(&mut self) {
        self.parked = None;
    }

    /// Abandon, join every engine job, then drop the `Instant` binding:
    /// the next reading makes a fresh one over the same source (D28).
    pub fn drain(&mut self) {
        self.abandon();
        if let Some(timers) = &mut self.timers {
            loop {
                timers.drive();
                if timers.physical() == 0 {
                    break;
                }
                timers.wait_for_event(None);
            }
        }
        self.clock = None;
    }

    /// The engine's live physical jobs.
    pub fn physical(&self) -> usize {
        self.timers.as_ref().map_or(0, work::Host::physical)
    }
}

fn slept(outcome: Result<(), Error>) -> Result<Value, Failure> {
    outcome.map(|()| Value::Unit).map_err(Into::into)
}

/// The declared `Result<_, time_types.Error>` of an outcome; a malformed
/// operand is a host defect, so a Fault.
fn reply(
    tables: &Tables,
    outcome: Result<Value, Failure>,
) -> Result<Value, String> {
    let prelude = Prelude::new(tables);
    match outcome {
        Ok(value) => Ok(prelude.ok(value)),
        Err(Failure::Fault) => Err(String::from("MalformedInstant")),
        Err(Failure::Error(error)) => {
            // The engine names each error after its constructor.
            let label = format!("{error:?}");
            let error = constructor(tables, "time_types", "Error", &label)
                .ok_or("the unit names no time_types.Error")?;
            Ok(prelude.err(error))
        }
    }
}
