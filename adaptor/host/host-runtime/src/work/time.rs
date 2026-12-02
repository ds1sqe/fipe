//! Observation replies use the pending call's original Result and Error schema.
use super::{
    interface::{Call, TimeOp},
    routing::{Route, Running},
    Host, TimeGroups, WallSource,
};
use crate::time::{ClockDomain, Error, Failure};
use fipe::{
    admission::Invocation,
    hir::Type,
    value::{resource::ResourceType, Record, Value},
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
    /// A fresh binding of this Host's live clock for a driver that owns
    /// its own `Instant` witness: a new issuer, so Instants of another
    /// binding are `Domain`, over the same source and supplier state as
    /// this Host's deadlines and timers (D28). `None` gives a
    /// deadline-only domain.
    #[must_use]
    pub fn clock_domain(&self, witness: Option<ResourceType>) -> ClockDomain {
        ClockDomain::bind(self.state.borrow().clock.bind(), witness)
    }
}

#[derive(Clone)]
pub(super) struct TimeReply {
    result: usize,
    ok: usize,
    err: usize,
    error: usize,
    errors: Vec<(Error, usize)>,
}
impl TimeReply {
    pub(super) fn new(call: &Invocation<'_>, unit: bool) -> Option<Self> {
        let Type::Meaning { index, arguments } = call.result() else {
            return None;
        };
        let tables = call.tables();
        let result = tables.meanings.get(*index)?;
        if Some(result.namespace) != tables.prelude_namespace
            || result.label != "Result"
            || arguments.len() != 2
            || (unit && arguments[0] != Type::Unit)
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
    pub(super) fn encode(
        &self,
        outcome: Result<Value, Failure>,
    ) -> Result<Value, String> {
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
impl TimeReply {
    fn reply(
        &self,
        call: &Call,
        state: &super::State,
        op: TimeOp,
    ) -> Result<Value, String> {
        let clock = &state.clock;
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
            TimeOp::Sleep => unreachable!("sleep can suspend"),
            TimeOp::WallNow => (|| {
                if !state.time_grants.wall {
                    return Err(Error::Denied);
                }
                if !state.wall_available {
                    return Err(Error::Unavailable);
                }
                state.wall.sample()
            })()
            .map(Value::Int)
            .map_err(Failure::from),
        };
        self.encode(outcome)
    }
}
impl Running {
    pub(super) fn route_time(host: &Host, call: &Call, op: TimeOp) -> Route {
        let Some(schema) = &call.time_reply else {
            return Route::Encoded(Err("InvalidTimeSchema".into()));
        };
        #[cfg(test)]
        CALLS.with(|calls| calls.set(calls.get() + 1));
        Route::Encoded(schema.reply(call, &host.state.borrow(), op))
    }
}

#[cfg(test)]
std::thread_local! { static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
#[path = "time_tests.rs"]
mod tests;
