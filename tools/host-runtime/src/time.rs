//! Checked monotonic clock arithmetic and original-domain Instant validation.
//!
//! No scheduler or authority is attached to a source; callers supply current
//! grants and availability before each operation. All offsets are nanoseconds.
use fipe::value::{
    resource::{ResourceDomain, ResourceRef, ResourceType},
    Value,
};
use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod wait;
#[cfg(test)]
pub(crate) use wait::Gate;
pub(crate) use wait::TimerWait;
use wait::{ClockState, NativeClock};

const NANOS: u128 = 1_000_000_000;

/// Recoverable time outcomes, named after the checked language contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Range,
    Overflow,
    Order,
    Domain,
    Retired,
    Denied,
    Unavailable,
    ClockRollback,
    Provider,
}

/// A malformed checked operand is a boundary fault, never a time error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Fault,
    Error(Error),
}
impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

#[derive(Debug)]
enum Mode {
    Custom {
        origin: u64,
        frequency: u64,
        tick: u64,
    },
    Standard {
        origin: Instant,
        last: Instant,
    },
}

/// One fixed monotonic source, with no threads, waits or language authority.
///
/// Observations floor rational ticks to u64 nanoseconds; due conversion ceils
/// nanoseconds to ticks. Rollback, observation overflow and provider failure
/// poison the source until retirement; deadline overflow does not poison it.
#[derive(Debug)]
pub struct ClockSource {
    mode: Mode,
    offset: u64,
    poison: Option<Error>,
    retired: bool,
}
impl ClockSource {
    pub(crate) const fn is_custom(&self) -> bool {
        matches!(self.mode, Mode::Custom { .. })
    }

    /// Bind immutable u64 tick origin and ticks per second. Zero frequency is
    /// Range. Construction does not sample a platform clock.
    pub const fn custom(origin: u64, frequency: u64) -> Result<Self, Error> {
        if frequency == 0 {
            return Err(Error::Range);
        }
        Ok(Self::new(Mode::Custom {
            origin,
            frequency,
            tick: origin,
        }))
    }

    /// Capture exactly one platform monotonic origin. Samples use checked
    /// differences against both this origin and the previous accepted sample.
    #[must_use]
    pub fn standard() -> Self {
        let origin = Instant::now();
        Self::new(Mode::Standard {
            origin,
            last: origin,
        })
    }

    const fn new(mode: Mode) -> Self {
        Self {
            mode,
            offset: 0,
            poison: None,
            retired: false,
        }
    }

    const fn status(&self) -> Result<(), Error> {
        if self.retired {
            Err(Error::Retired)
        } else if let Some(error) = self.poison {
            Err(error)
        } else {
            Ok(())
        }
    }

    /// Publish a custom raw tick. Equal ticks are valid. A tick below the last
    /// accepted tick/origin poisons `ClockRollback`; an offset beyond u64 ns
    /// poisons Overflow. Calling this on a Standard source poisons Provider.
    pub fn advance(&mut self, next: u64) -> Result<u64, Error> {
        self.status()?;
        let Mode::Custom {
            origin,
            frequency,
            tick,
        } = &mut self.mode
        else {
            return Err(self.fail(Error::Provider));
        };
        if next < *tick || next < *origin {
            return Err(self.fail(Error::ClockRollback));
        }
        let nanos = u128::from(next - *origin) * NANOS / u128::from(*frequency);
        let Ok(offset) = u64::try_from(nanos) else {
            return Err(self.fail(Error::Overflow));
        };
        *tick = next;
        self.offset = offset;
        Ok(offset)
    }

    #[cfg(test)]
    pub(crate) const fn last_standard_sample(&self) -> Option<Instant> {
        match self.mode {
            Mode::Standard { last, .. } => Some(last),
            Mode::Custom { .. } => None,
        }
    }

    fn sample(&mut self) -> Result<u64, Error> {
        self.status()?;
        if matches!(self.mode, Mode::Standard { .. }) {
            return self.sample_standard(Instant::now());
        }
        Ok(self.offset)
    }

    fn sample_standard(&mut self, now: Instant) -> Result<u64, Error> {
        self.status()?;
        let Mode::Standard { origin, last } = &mut self.mode else {
            return Err(self.fail(Error::Provider));
        };
        let Some(duration) = now.checked_duration_since(*origin) else {
            return Err(self.fail(Error::ClockRollback));
        };
        if now.checked_duration_since(*last).is_none() {
            return Err(self.fail(Error::ClockRollback));
        }
        let Ok(offset) = u64::try_from(duration.as_nanos()) else {
            return Err(self.fail(Error::Overflow));
        };
        *last = now;
        self.offset = offset;
        Ok(offset)
    }

    // This is pure range validation, even when the source is retired/poisoned.
    fn representable(&self, offset: u64) -> Result<(), Error> {
        match self.mode {
            Mode::Custom {
                origin, frequency, ..
            } => {
                let numerator = u128::from(offset) * u128::from(frequency);
                let ticks =
                    numerator / NANOS + u128::from(numerator % NANOS != 0);
                let ticks =
                    u64::try_from(ticks).map_err(|_| Error::Overflow)?;
                origin.checked_add(ticks).ok_or(Error::Overflow)?;
            }
            Mode::Standard { origin, .. } => {
                origin
                    .checked_add(Duration::from_nanos(offset))
                    .ok_or(Error::Overflow)?;
            }
        }
        Ok(())
    }

    fn fail(&mut self, reason: Error) -> Error {
        *self.poison.get_or_insert(reason)
    }

    /// Record a provider failure without overwriting earlier poison. After
    /// explicit retirement, Retired wins over every poison reason.
    pub fn provider_failed(&mut self) -> Error {
        if self.retired {
            Error::Retired
        } else {
            self.fail(Error::Provider)
        }
    }

    /// Permanently retire this source. Cleanup needs neither grants nor reads.
    pub const fn retire(&mut self) {
        self.retired = true;
    }
}

/// Time effect groups, independent of declaration installation.
///
/// Monotonic observations, wall observations and sleep are independently
/// selectable or granted. All false installs types only.
/// In a `work::Context`, a reset creates new checked type witnesses: earlier
/// Instants are refused at the input boundary before a handler runs. With the
/// same original witness, a foreign clock issuer instead produces the time
/// error `Domain`. Scoped tasks accept Work/View inputs only and obtain
/// Instants by reading the clock inside the program; `Context::execute` can
/// take Instant inputs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeGroups {
    /// `monotonic_now` and `elapsed` (also `now` through its source alias).
    pub monotonic: bool,
    /// `wall_now`.
    pub wall: bool,
    /// `sleep`.
    pub timer: bool,
}
/// An independent Unix-epoch wall source. It never supplies monotonic readings.
#[derive(Debug)]
pub struct WallSource(Option<i64>);
impl WallSource {
    /// Read the platform wall clock on every authorized observation.
    #[must_use]
    pub const fn standard() -> Self {
        Self(None)
    }

    /// Supply a signed Unix-epoch nanosecond reading, including pre-epoch values.
    #[must_use]
    pub const fn custom(nanoseconds: i64) -> Self {
        Self(Some(nanoseconds))
    }

    /// Signed Unix-epoch nanoseconds: the custom reading, or the platform
    /// wall clock now. Callers check grants and availability first.
    pub fn sample(&self) -> Result<i64, Error> {
        self.0
            .map_or_else(|| wall_nanoseconds(SystemTime::now()), Ok)
    }
}
fn wall_nanoseconds(time: SystemTime) -> Result<i64, Error> {
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => {
            i128::try_from(duration.as_nanos()).map_err(|_| Error::Overflow)?
        }
        Err(error) => -i128::try_from(error.duration().as_nanos())
            .map_err(|_| Error::Overflow)?,
    };
    i64::try_from(nanos).map_err(|_| Error::Overflow)
}

/// A checked due offset bound to exactly one issuing domain. It grants nothing
/// and retains no clock service. There is deliberately no cross-domain Ord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Due {
    domain: ResourceDomain,
    offset: u64,
}

/// A retained reading in one clock domain, in normalized nanoseconds.
/// A failed observation is represented by `Result<Reading, Error>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    domain: ResourceDomain,
    offset: u64,
}
impl Reading {
    /// Nanoseconds since this domain's origin; offsets from different domains
    /// must never be compared.
    #[must_use]
    pub const fn nanoseconds(&self) -> u64 {
        self.offset
    }
}
impl Due {
    /// Normalized due offset, for inspecting deadlines and timing reports.
    #[must_use]
    pub const fn nanoseconds(&self) -> u64 {
        self.offset
    }
}

// Shared by the engine and the checked language association. Neither needs a
// synthetic language witness just to own deadlines or observe timing.
pub(crate) struct Clock {
    pub(crate) native: Arc<NativeClock>,
    issuer: ResourceDomain,
    locally_retired: bool,
    custom: bool,
}
impl Clock {
    pub(crate) fn new(source: ClockSource) -> Self {
        Self {
            custom: source.is_custom(),
            native: Arc::new(NativeClock::new(source)),
            issuer: ResourceDomain::new(),
            locally_retired: false,
        }
    }
    pub(crate) const fn is_custom(&self) -> bool {
        self.custom
    }
    /// A new issuer over the same live source and supplier state (D28).
    pub(crate) fn bind(&self) -> Self {
        Self {
            native: self.native.clone(),
            issuer: ResourceDomain::new(),
            locally_retired: false,
            custom: self.custom,
        }
    }
    pub(crate) fn advance(&self, tick: u64) -> Result<u64, Error> {
        if self.locally_retired {
            return Err(Error::Retired);
        }
        self.native.change(|state| state.source.advance(tick))
    }
    pub(crate) fn provider_failed(&self) -> Error {
        if self.locally_retired {
            return Error::Retired;
        }
        self.native.change(|state| state.source.provider_failed())
    }
    pub(crate) fn retire(&self) {
        self.native.change(|state| state.source.retire());
    }
    pub(crate) fn set_available(&self, available: bool) {
        self.native.set_available(available);
    }
    pub(crate) fn timer_wait(&self, due: &Due) -> TimerWait {
        TimerWait::new(self.native.clone(), due.offset)
    }
    #[cfg(test)]
    pub(crate) fn last_standard_sample(&self) -> Option<Instant> {
        self.native.lock().source.last_standard_sample()
    }
    pub(crate) fn access(
        &self,
        granted: bool,
        available: bool,
    ) -> Result<(), Error> {
        self.access_state(&self.native.lock(), granted, available)
    }
    fn access_state(
        &self,
        state: &ClockState,
        granted: bool,
        available: bool,
    ) -> Result<(), Error> {
        if !granted {
            return Err(Error::Denied);
        }
        if self.locally_retired {
            return Err(Error::Retired);
        }
        state.source.status()?;
        if !state.available || !available {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    pub(crate) fn now(&self) -> Result<Reading, Error> {
        let mut state = self.native.lock();
        self.access_state(&state, true, true)?;
        Ok(Reading {
            domain: self.issuer.clone(),
            offset: self.native.sample(&mut state)?,
        })
    }
    fn due_offset(&self, offset: u64) -> Result<Due, Error> {
        let state = self.native.lock();
        self.access_state(&state, true, true)?;
        state.source.representable(offset)?;
        Ok(Due {
            domain: self.issuer.clone(),
            offset,
        })
    }
    pub(crate) fn due_after(
        &self,
        duration: u64,
    ) -> Result<(Reading, Due), Error> {
        let reading = self.now()?;
        let offset = reading
            .offset
            .checked_add(duration)
            .ok_or(Error::Overflow)?;
        Ok((reading, self.due_offset(offset)?))
    }
    pub(crate) fn validate(&self, due: &Due) -> Result<(), Error> {
        if due.domain != self.issuer {
            return Err(Error::Domain);
        }
        let state = self.native.lock();
        self.access_state(&state, true, true)?;
        state.source.representable(due.offset)
    }
    pub(crate) fn is_due(&self, due: &Due) -> Result<bool, Error> {
        self.validate(due)?;
        Ok(self.now()?.offset >= due.offset)
    }
    pub(crate) fn park_timeout(&self, due: &Due) -> Option<Duration> {
        self.park_after(due.offset)
    }
    pub(crate) fn park_after(&self, offset: u64) -> Option<Duration> {
        if self.is_custom() {
            return None;
        }
        Some(self.now().map_or(Duration::ZERO, |now| {
            Duration::from_nanos(offset.saturating_sub(now.offset))
        }))
    }
    fn decode(
        &self,
        operand: &ResourceRef,
        witness: &ResourceType,
    ) -> Result<u64, Failure> {
        if operand.resource_type() != witness {
            return Err(Failure::Fault);
        }
        let bytes: [u8; 8] =
            operand.key().try_into().map_err(|_| Failure::Fault)?;
        let offset = u64::from_le_bytes(bytes);
        self.native
            .lock()
            .source
            .representable(offset)
            .map_err(|_| Failure::Fault)?;
        Ok(offset)
    }

    fn domains(&self, domains: &[&ResourceDomain]) -> Result<(), Failure> {
        if domains.iter().any(|domain| *domain != &self.issuer) {
            return Err(Error::Domain.into());
        }
        Ok(())
    }

    /// Observe floor-rounded nanoseconds and issue exactly eight private bytes.
    /// Denial, retirement, stable poison and unavailability precede sampling.
    pub(crate) fn monotonic_now(
        &self,
        witness: &ResourceType,
        granted: bool,
        available: bool,
    ) -> Result<Value, Failure> {
        let offset = {
            let mut state = self.native.lock();
            self.access_state(&state, granted, available)?;
            self.native.sample(&mut state)?
        };
        Ok(self.issuer.issue(witness, Rc::from(offset.to_le_bytes())))
    }

    /// Subtract retained offsets without sampling. Precedence is malformed
    /// witness/payload, Domain, Denied, Retired/poison, Unavailable, then Order.
    /// Wrong length or an offset outside the fixed source range is Fault.
    /// In-range future offsets are well-formed: only end < start yields Order.
    pub(crate) fn elapsed(
        &self,
        witness: &ResourceType,
        start: &ResourceRef,
        end: &ResourceRef,
        granted: bool,
        available: bool,
    ) -> Result<u64, Failure> {
        let start_offset = self.decode(start, witness)?;
        let end_offset = self.decode(end, witness)?;
        self.domains(&[start.domain(), end.domain()])?;
        self.access(granted, available)?;
        end_offset
            .checked_sub(start_offset)
            .ok_or_else(|| Error::Order.into())
    }
}

/// Owner-thread association of one source, original resource witness and issuer.
///
/// Instant payloads are private little-endian u64 normalized nanoseconds.
/// No per-reading registry or retired-domain table is needed.
pub struct ClockDomain {
    clock: Clock,
    /// `None` for a deadline-only domain, which issues no Instant.
    witness: Option<ResourceType>,
}
impl ClockDomain {
    /// Associate an activated source with the exact checked Instant witness.
    /// The caller must obtain that witness from the admitted original schema.
    #[must_use]
    pub fn new(source: ClockSource, witness: ResourceType) -> Self {
        Self {
            clock: Clock::new(source),
            witness: Some(witness),
        }
    }

    /// A deadline-only domain, for a schema that names no Instant: its
    /// deadlines are those of [`ClockDomain::new`]; a reading or `elapsed`
    /// is malformed (`Failure::Fault`).
    #[must_use]
    pub fn deadlines(source: ClockSource) -> Self {
        Self {
            clock: Clock::new(source),
            witness: None,
        }
    }

    pub(crate) const fn bind(
        clock: Clock,
        witness: Option<ResourceType>,
    ) -> Self {
        Self { clock, witness }
    }

    fn witness(&self) -> Result<&ResourceType, Failure> {
        self.witness.as_ref().ok_or(Failure::Fault)
    }

    /// Supplier control only; this is not a language observation or a grant.
    pub fn advance(&mut self, tick: u64) -> Result<u64, Error> {
        self.clock.advance(tick)
    }

    /// Record stable Provider poison without sampling or checking grants.
    pub fn provider_failed(&mut self) -> Error {
        self.clock.provider_failed()
    }

    /// Retire the original binding; foreign bindings still report Domain.
    pub const fn retire(&mut self) {
        // A standalone domain never starts native waits.
        self.clock.locally_retired = true;
    }

    fn access(&self, granted: bool, available: bool) -> Result<(), Failure> {
        self.clock.access(granted, available).map_err(Into::into)
    }

    /// Observe floor-rounded nanoseconds with this original witness and issuer.
    pub fn monotonic_now(
        &mut self,
        granted: bool,
        available: bool,
    ) -> Result<Value, Failure> {
        self.clock
            .monotonic_now(self.witness()?, granted, available)
    }

    /// Validate original operands and subtract without sampling the source.
    pub fn elapsed(
        &self,
        start: &ResourceRef,
        end: &ResourceRef,
        granted: bool,
        available: bool,
    ) -> Result<u64, Failure> {
        self.clock
            .elapsed(self.witness()?, start, end, granted, available)
    }

    /// Admit an absolute u64 nanosecond due offset, ceiling-rounded to custom
    /// ticks or checked against the Standard origin. Overflow does not poison.
    pub fn due_at(
        &self,
        offset: u64,
        granted: bool,
        available: bool,
    ) -> Result<Due, Failure> {
        self.access(granted, available)?;
        self.clock.due_offset(offset).map_err(Into::into)
    }

    /// Sample once, add u64 nanoseconds and check mode representability before
    /// any caller reserves or dispatches work. Overflow does not poison.
    pub fn due_after(
        &mut self,
        duration: u64,
        granted: bool,
        available: bool,
    ) -> Result<Due, Failure> {
        self.access(granted, available)?;
        self.clock
            .due_after(duration)
            .map(|(_, due)| due)
            .map_err(Into::into)
    }

    /// Compare a bound due against a fresh same-source sample; equality is due.
    /// Domain precedes grant/liveness/availability, and no failed gate samples.
    pub fn is_due(
        &mut self,
        due: &Due,
        granted: bool,
        available: bool,
    ) -> Result<bool, Failure> {
        self.clock.domains(&[&due.domain])?;
        self.access(granted, available)?;
        self.clock.is_due(due).map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_wall_conversion_checks_both_sides_of_the_epoch() {
        for nanos in [0, 1, i64::MAX.unsigned_abs()] {
            assert_eq!(
                wall_nanoseconds(UNIX_EPOCH + Duration::from_nanos(nanos)),
                i64::try_from(nanos).map_err(|_| Error::Overflow)
            );
            assert_eq!(
                wall_nanoseconds(UNIX_EPOCH - Duration::from_nanos(nanos)),
                i64::try_from(nanos)
                    .map(|n| -n)
                    .map_err(|_| Error::Overflow)
            );
        }
        let minimum = i64::MIN.unsigned_abs();
        assert_eq!(
            wall_nanoseconds(UNIX_EPOCH - Duration::from_nanos(minimum)),
            Ok(i64::MIN)
        );
        assert_eq!(
            wall_nanoseconds(UNIX_EPOCH + Duration::from_nanos(minimum)),
            Err(Error::Overflow)
        );
        assert_eq!(
            wall_nanoseconds(UNIX_EPOCH - Duration::from_nanos(minimum + 1)),
            Err(Error::Overflow)
        );
        assert!(WallSource::standard().sample().is_ok());
    }

    fn witness(name: &str) -> ResourceType {
        let mut declarations = fipe::decl::Declarations::new();
        declarations
            .module(
                "time_types",
                &format!("pub type resource Instant\npub type resource Other\npub acquire: () -> {name}"),
            )
            .unwrap();
        let mut session = fipe::session::Session::new(declarations);
        let fipe::embed::Outcome::Done(report) =
            session.line("time_types.acquire ()")
        else {
            panic!("checked Instant witness");
        };
        ResourceType::registered(
            &report.unit.unwrap().tables(),
            "time_types",
            name,
        )
        .unwrap()
    }

    fn domain(origin: u64, frequency: u64) -> ClockDomain {
        ClockDomain::new(
            ClockSource::custom(origin, frequency).unwrap(),
            witness("Instant"),
        )
    }

    fn reference(value: &Value) -> &ResourceRef {
        let Value::Resource(reference) = value else {
            panic!("Instant resource")
        };
        reference
    }

    fn payload(domain: &ClockDomain, offset: u64) -> Value {
        domain
            .clock
            .issuer
            .issue(domain.witness().unwrap(), Rc::from(offset.to_le_bytes()))
    }

    fn error(error: Error) -> Failure {
        Failure::Error(error)
    }

    // Decompose whole seconds before multiplying: independent of the source's
    // multiply-then-divide implementation and safe even at both u64 limits.
    fn observed(delta: u64, frequency: u64) -> u128 {
        u128::from(delta / frequency) * 1_000_000_000
            + u128::from(delta % frequency) * 1_000_000_000
                / u128::from(frequency)
    }

    fn raw_due(origin: u64, frequency: u64, nanos: u64) -> Option<u64> {
        let ticks =
            (u128::from(nanos) * u128::from(frequency)).div_ceil(1_000_000_000);
        origin.checked_add(u64::try_from(ticks).ok()?)
    }

    #[test]
    fn custom_contract_readings_and_equal_ticks() {
        let mut clock = domain(100, 1000);
        assert_eq!(clock.advance(110), Ok(10_000_000));
        let start = clock.monotonic_now(true, true).unwrap();
        assert_eq!(clock.advance(135), Ok(35_000_000));
        let end = clock.monotonic_now(true, true).unwrap();
        assert_eq!(
            clock.elapsed(reference(&start), reference(&end), true, true),
            Ok(25_000_000)
        );
        assert_eq!(clock.advance(135), Ok(35_000_000));
        let same = clock.monotonic_now(true, true).unwrap();
        assert_eq!(
            clock.elapsed(reference(&end), reference(&same), true, true),
            Ok(0)
        );
        assert_eq!(reference(&end).key(), &35_000_000_u64.to_le_bytes());
    }

    #[test]
    fn custom_observation_floors_rational_offsets() {
        let mut clock = domain(9, 3);
        let mut values = Vec::new();
        for delta in 0..=7 {
            let nanos = clock.advance(9 + delta).unwrap();
            assert_eq!(u128::from(nanos), observed(delta, 3));
            values.push(clock.monotonic_now(true, true).unwrap());
        }
        assert_eq!(
            clock.elapsed(
                reference(&values[1]),
                reference(&values[2]),
                true,
                true
            ),
            Ok(333_333_333)
        );
    }

    #[test]
    fn custom_due_ceils_to_first_proving_tick() {
        for frequency in [1, 3, 1000, 1_000_000_000, u64::MAX] {
            for nanos in [0, 1, 2, 333_333_333, 1_000_000_000, u64::MAX] {
                let mut clock = domain(0, frequency);
                match raw_due(0, frequency, nanos) {
                    Some(tick) => {
                        let due = clock.due_at(nanos, true, true).unwrap();
                        if tick > 0 {
                            clock.advance(tick - 1).unwrap();
                            assert_eq!(
                                clock.is_due(&due, true, true),
                                Ok(false)
                            );
                        }
                        // A very coarse last tick may exceed the normalized
                        // range; that is observation overflow, never success.
                        if observed(tick, frequency) > u128::from(u64::MAX) {
                            assert_eq!(
                                clock.advance(tick),
                                Err(Error::Overflow)
                            );
                        } else {
                            clock.advance(tick).unwrap();
                            assert_eq!(
                                clock.is_due(&due, true, true),
                                Ok(true)
                            );
                        }
                    }
                    None => assert_eq!(
                        clock.due_at(nanos, true, true).unwrap_err(),
                        error(Error::Overflow)
                    ),
                }
            }
        }
        let mut clock = domain(100, 3);
        let due = clock.due_after(1, true, true).unwrap();
        assert_eq!(clock.is_due(&due, true, true), Ok(false));
        clock.advance(101).unwrap();
        assert_eq!(clock.is_due(&due, true, true), Ok(true));
    }

    #[test]
    fn custom_large_intermediates_and_raw_limits() {
        assert_eq!(ClockSource::custom(0, 0).unwrap_err(), Error::Range);
        for (origin, frequency, tick) in [
            (0, u64::MAX, u64::MAX),
            (0, 1_000_000_000, u64::MAX),
            (u64::MAX - 1, u64::MAX, u64::MAX),
            (u64::MAX, 1, u64::MAX),
        ] {
            let mut clock = domain(origin, frequency);
            assert_eq!(
                u128::from(clock.advance(tick).unwrap()),
                observed(tick - origin, frequency)
            );
        }
        let clock = domain(0, u64::MAX);
        assert!(clock.due_at(1_000_000_000, true, true).is_ok());
        assert_eq!(
            clock.due_at(1_000_000_001, true, true).unwrap_err(),
            error(Error::Overflow)
        );
        let clock = domain(u64::MAX - 1, 1_000_000_000);
        assert!(clock.due_at(1, true, true).is_ok());
        assert_eq!(
            clock.due_at(2, true, true).unwrap_err(),
            error(Error::Overflow)
        );
        let mut clock = domain(u64::MAX, 1);
        assert!(clock.due_at(0, true, true).is_ok());
        assert_eq!(
            clock.due_at(1, true, true).unwrap_err(),
            error(Error::Overflow)
        );
        assert_eq!(clock.advance(u64::MAX - 1), Err(Error::ClockRollback));
    }

    #[test]
    fn observation_overflow_is_sticky_but_due_overflow_is_not() {
        let mut clock = domain(0, 1);
        let limit = u64::MAX / 1_000_000_000;
        assert_eq!(
            u128::from(clock.advance(limit).unwrap()),
            observed(limit, 1)
        );
        assert_eq!(clock.advance(limit + 1), Err(Error::Overflow));
        assert_eq!(clock.advance(limit), Err(Error::Overflow));
        assert_eq!(clock.provider_failed(), Error::Overflow);
        let mut clock = domain(0, 1_000_000_000);
        clock.advance(u64::MAX).unwrap();
        assert_eq!(
            clock.due_after(1, true, true).unwrap_err(),
            error(Error::Overflow)
        );
        assert!(clock.monotonic_now(true, true).is_ok());
        assert!(clock.due_after(0, true, true).is_ok());
    }

    #[test]
    fn rollback_poison_is_sticky_for_every_operation() {
        let mut clock = domain(100, 1000);
        clock.advance(135).unwrap();
        let value = clock.monotonic_now(true, true).unwrap();
        let due = clock.due_after(1, true, true).unwrap();
        assert_eq!(clock.advance(134), Err(Error::ClockRollback));
        assert_eq!(clock.advance(136), Err(Error::ClockRollback));
        assert_eq!(clock.provider_failed(), Error::ClockRollback);
        assert_eq!(
            clock.monotonic_now(true, true).unwrap_err(),
            error(Error::ClockRollback)
        );
        assert_eq!(
            clock.elapsed(reference(&value), reference(&value), true, true),
            Err(error(Error::ClockRollback))
        );
        assert_eq!(
            clock.due_at(0, true, true).unwrap_err(),
            error(Error::ClockRollback)
        );
        assert_eq!(
            clock.due_after(0, true, true).unwrap_err(),
            error(Error::ClockRollback)
        );
        assert_eq!(
            clock.is_due(&due, true, true),
            Err(error(Error::ClockRollback))
        );
    }

    #[test]
    fn payload_shape_range_witness_roundtrip_and_future_order() {
        let mut clock = domain(u64::MAX - 10, 1_000_000_000);
        let now = clock.monotonic_now(true, true).unwrap();
        let cloned = now.clone();
        assert_eq!(
            clock.elapsed(reference(&now), reference(&cloned), true, true),
            Ok(0)
        );
        let future = payload(&clock, 10);
        assert_eq!(
            clock.elapsed(reference(&now), reference(&future), true, true),
            Ok(10)
        );
        assert_eq!(
            clock.elapsed(reference(&future), reference(&now), true, true),
            Err(error(Error::Order))
        );
        for length in [0, 7, 9, 16] {
            let bad = clock
                .clock
                .issuer
                .issue(clock.witness().unwrap(), Rc::from(vec![0; length]));
            assert_eq!(
                clock.elapsed(reference(&bad), reference(&now), false, false),
                Err(Failure::Fault)
            );
            assert_eq!(
                clock.elapsed(reference(&now), reference(&bad), false, false),
                Err(Failure::Fault)
            );
        }
        let out_of_range = payload(&clock, 11);
        assert_eq!(
            clock.elapsed(
                reference(&out_of_range),
                reference(&now),
                false,
                false
            ),
            Err(Failure::Fault)
        );
        let wrong = clock
            .clock
            .issuer
            .issue(&witness("Other"), Rc::from(0_u64.to_le_bytes()));
        assert_eq!(
            clock.elapsed(reference(&wrong), reference(&now), false, false),
            Err(Failure::Fault)
        );
        let wrong_session =
            domain(0, 1_000_000_000).monotonic_now(true, true).unwrap();
        assert_eq!(
            clock.elapsed(
                reference(&wrong_session),
                reference(&now),
                true,
                true
            ),
            Err(Failure::Fault)
        );
    }

    #[test]
    fn identical_payloads_in_distinct_domains_are_not_interchangeable() {
        let ty = witness("Instant");
        let mut first =
            ClockDomain::new(ClockSource::custom(0, 1000).unwrap(), ty.clone());
        let mut second =
            ClockDomain::new(ClockSource::custom(0, 1000).unwrap(), ty);
        let a = first.monotonic_now(true, true).unwrap();
        let b = second.monotonic_now(true, true).unwrap();
        assert_eq!(reference(&a).key(), reference(&b).key());
        for (start, end) in [(&a, &b), (&b, &a), (&b, &b)] {
            assert_eq!(
                first.elapsed(reference(start), reference(end), false, false),
                Err(error(Error::Domain))
            );
        }
        first.retire();
        assert_eq!(
            first.elapsed(reference(&a), reference(&a), true, true),
            Err(error(Error::Retired))
        );
        assert_eq!(
            second.elapsed(reference(&a), reference(&a), true, true),
            Err(error(Error::Domain))
        );
        let due = second.due_at(0, true, true).unwrap();
        assert_eq!(first.is_due(&due, false, false), Err(error(Error::Domain)));
    }

    #[test]
    fn every_pair_of_elapsed_failures_obeys_precedence() {
        let expected = [
            Failure::Fault,
            error(Error::Domain),
            error(Error::Denied),
            error(Error::Retired),
            error(Error::Provider),
            error(Error::Unavailable),
            error(Error::Order),
        ];
        let mut rows = 0;
        for earlier in 0..expected.len() {
            for later in earlier + 1..expected.len() {
                let active =
                    |condition| earlier == condition || later == condition;
                let mut clock = domain(0, 1_000_000_000);
                let start = payload(&clock, 10);
                let end = payload(&clock, if active(6) { 5 } else { 10 });
                let mut end_ref = reference(&end).clone();
                if active(1) {
                    end_ref = reference(&ResourceDomain::new().issue(
                        clock.witness().unwrap(),
                        Rc::from(end_ref.key()),
                    ))
                    .clone();
                }
                if active(0) {
                    end_ref = reference(&end_ref.domain().issue(
                        clock.witness().unwrap(),
                        Rc::from(&b"bad"[..]),
                    ))
                    .clone();
                }
                if active(4) {
                    clock.provider_failed();
                }
                if active(3) {
                    clock.retire();
                }
                assert_eq!(
                    clock.elapsed(
                        reference(&start),
                        &end_ref,
                        !active(2),
                        !active(5)
                    ),
                    Err(expected[earlier]),
                    "pair {earlier}, {later}"
                );
                rows += 1;
            }
        }
        assert_eq!(rows, 21);
    }

    #[test]
    fn all_operation_gates_retirement_and_unavailability() {
        let mut clock = domain(0, 1_000_000_000);
        let value = clock.monotonic_now(true, true).unwrap();
        let due = clock.due_at(0, true, true).unwrap();
        for stage in 0..3 {
            if stage == 1 {
                clock.provider_failed();
            }
            if stage == 2 {
                clock.retire();
            }
            for granted in [true, false] {
                let expected = if granted {
                    match stage {
                        0 => Error::Unavailable,
                        1 => Error::Provider,
                        _ => Error::Retired,
                    }
                } else {
                    Error::Denied
                };
                assert_eq!(
                    clock.monotonic_now(granted, false).unwrap_err(),
                    error(expected)
                );
                assert_eq!(
                    clock.elapsed(
                        reference(&value),
                        reference(&value),
                        granted,
                        false
                    ),
                    Err(error(expected))
                );
                assert_eq!(
                    clock.due_at(u64::MAX, granted, false).unwrap_err(),
                    error(expected)
                );
                assert_eq!(
                    clock.due_after(u64::MAX, granted, false).unwrap_err(),
                    error(expected)
                );
                assert_eq!(
                    clock.is_due(&due, granted, false),
                    Err(error(expected))
                );
            }
        }
        assert_eq!(clock.advance(1), Err(Error::Retired));
        assert_eq!(clock.provider_failed(), Error::Retired);
    }

    #[test]
    fn standard_checked_samples_and_due_share_one_origin() {
        let mut source = ClockSource::standard();
        let Mode::Standard { origin, .. } = source.mode else {
            unreachable!()
        };
        let next = origin.checked_add(Duration::from_nanos(35)).unwrap();
        assert_eq!(source.sample_standard(next), Ok(35));
        assert_eq!(source.sample_standard(next), Ok(35));
        assert!(source.representable(u64::MAX).is_ok());
        assert_eq!(
            source.sample_standard(origin + Duration::from_nanos(34)),
            Err(Error::ClockRollback)
        );
        assert_eq!(source.sample_standard(next), Err(Error::ClockRollback));
        let mut clock =
            ClockDomain::new(ClockSource::standard(), witness("Instant"));
        let due = clock.due_after(0, true, true).unwrap();
        assert_eq!(clock.is_due(&due, true, true), Ok(true));
        let before = clock.monotonic_now(true, true).unwrap();
        let after = clock.monotonic_now(true, true).unwrap();
        assert!(clock
            .elapsed(reference(&before), reference(&after), true, true)
            .is_ok());
    }

    #[test]
    fn standard_before_origin_and_observation_overflow_poison() {
        let mut source = ClockSource::standard();
        let Mode::Standard { origin, .. } = source.mode else {
            unreachable!()
        };
        assert_eq!(
            source.sample_standard(
                origin.checked_sub(Duration::from_nanos(1)).unwrap()
            ),
            Err(Error::ClockRollback)
        );
        let mut source = ClockSource::standard();
        let Mode::Standard { origin, .. } = source.mode else {
            unreachable!()
        };
        assert_eq!(
            source.sample_standard(
                origin.checked_add(Duration::from_nanos(u64::MAX)).unwrap()
            ),
            Ok(u64::MAX)
        );
        let over = origin
            .checked_add(Duration::new(u64::MAX / 1_000_000_000 + 1, 0))
            .unwrap();
        assert_eq!(source.sample_standard(over), Err(Error::Overflow));
        assert_eq!(source.sample_standard(origin), Err(Error::Overflow));
        assert_eq!(source.provider_failed(), Error::Overflow);
    }

    #[test]
    fn denied_or_unavailable_standard_operations_do_not_sample() {
        let mut source = ClockSource::standard();
        let Mode::Standard { origin, .. } = source.mode else {
            unreachable!()
        };
        source
            .sample_standard(
                origin.checked_add(Duration::from_secs(60)).unwrap(),
            )
            .unwrap();
        let mut clock = ClockDomain::new(source, witness("Instant"));
        let value = payload(&clock, 0);
        assert_eq!(
            clock.monotonic_now(false, true).unwrap_err(),
            error(Error::Denied)
        );
        assert_eq!(
            clock.monotonic_now(true, false).unwrap_err(),
            error(Error::Unavailable)
        );
        assert_eq!(
            clock.due_after(0, false, true).unwrap_err(),
            error(Error::Denied)
        );
        assert_eq!(
            clock.elapsed(reference(&value), reference(&value), true, true),
            Ok(0)
        );
        assert_eq!(clock.clock.native.lock().source.poison, None);
        assert_eq!(
            clock.monotonic_now(true, true).unwrap_err(),
            error(Error::ClockRollback)
        );
    }

    #[test]
    fn a_deadline_only_domain_waits_but_issues_no_instant() {
        let mut clock = ClockDomain::deadlines(ClockSource::standard());
        assert_eq!(clock.monotonic_now(true, true), Err(Failure::Fault));
        assert_eq!(
            clock.due_after(1, false, true).unwrap_err(),
            error(Error::Denied)
        );
        let due = clock.due_after(1_000, true, true).unwrap();
        std::thread::sleep(Duration::from_micros(1));
        assert_eq!(clock.is_due(&due, true, true), Ok(true));
        assert_eq!(
            clock.due_after(u64::MAX, true, true).unwrap_err(),
            error(Error::Overflow)
        );
    }
}
