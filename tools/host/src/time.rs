//! The std host's `time_effects` rows over the engine's clock code: one
//! monotonic domain made at the first granted use and the platform wall
//! clock, each call under the grants of [`crate::Host::with_time`].
use crate::answer::meaning;
use fipe::{
    ir::Tables,
    value::{resource::ResourceType, Prelude, Record, Value},
};
use fipe_host_runtime::time::{
    ClockDomain, ClockSource, Error, Failure, TimeGroups, WallSource,
};
use std::{rc::Rc, thread, time::Duration};

/// The time grants and the clock of the Instants issued so far.
pub struct Time {
    pub grants: TimeGroups,
    /// Made at the first granted reading or sleep, so an ungranted call
    /// samples nothing. Keyed by the `Instant` witness of the tables that
    /// made it, if they name one: readings over other tables get a new
    /// domain, while a deadline needs none. Boxed to keep `Host` small.
    clock: Option<Box<(Option<ResourceType>, ClockDomain)>>,
}

impl Time {
    pub const fn new() -> Self {
        Self {
            grants: TimeGroups {
                monotonic: false,
                wall: false,
                timer: false,
            },
            clock: None,
        }
    }

    /// The domain of these tables' `Instant`, made on first use; for a
    /// deadline (`issuing` false) any domain serves.
    fn clock(&mut self, tables: &Tables, issuing: bool) -> &mut ClockDomain {
        let witness =
            ResourceType::registered(tables, "time_types", "Instant").ok();
        let fits = |made: &(Option<ResourceType>, ClockDomain)| {
            !issuing || made.0 == witness
        };
        if !self.clock.as_deref().is_some_and(fits) {
            let source = ClockSource::standard();
            let domain = match witness.clone() {
                Some(witness) => ClockDomain::new(source, witness),
                None => ClockDomain::deadlines(source),
            };
            self.clock = Some(Box::new((witness, domain)));
        }
        &mut self.clock.as_mut().expect("made above").1
    }

    /// `time_effects.monotonic_now`.
    pub fn monotonic_now(&mut self, tables: &Tables) -> Result<Value, String> {
        let outcome = if self.grants.monotonic {
            self.clock(tables, true).monotonic_now(true, true)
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
            // No clock of these tables issued them.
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

    /// `time_effects.sleep`: the grant and the deadline are checked before
    /// any wait, then the owner thread blocks until the clock is due.
    pub fn sleep(
        &mut self,
        tables: &Tables,
        arguments: &[Value],
    ) -> Result<Value, String> {
        let nanos = match arguments {
            [Value::Int(value)] => u64::try_from(*value).ok(),
            [Value::Big(value)] if !value.negative => value.magnitude.to_u64(),
            _ => None,
        }
        .ok_or("MalformedDuration")?;
        let outcome = if !self.grants.timer {
            Err(Error::Denied.into())
        } else if nanos == 0 {
            Ok(Value::Unit)
        } else {
            wait(self.clock(tables, false), nanos)
        };
        reply(tables, outcome)
    }
}

// ponytail: blocks the owner thread for the whole sleep; the parking
// driver that lets a host serve other work meanwhile is a later step.
fn wait(clock: &mut ClockDomain, nanos: u64) -> Result<Value, Failure> {
    let due = clock.due_after(nanos, true, true)?;
    thread::sleep(Duration::from_nanos(nanos));
    while !clock.is_due(&due, true, true)? {
        thread::sleep(Duration::from_millis(1));
    }
    Ok(Value::Unit)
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
            let error = meaning(tables, "time_types", "Error")
                .and_then(|meaning| {
                    tables.meanings[meaning]
                        .constructors
                        .iter()
                        .position(|constructor| constructor.label == label)
                        .map(|constructor| (meaning, constructor))
                })
                .ok_or("the unit names no time_types.Error")?;
            Ok(prelude.err(Value::Record(Rc::new(Record {
                meaning: error.0,
                constructor: error.1,
                fields: Vec::new(),
            }))))
        }
    }
}
