//! One native predicate lock for source changes, timer stop and driver wakes.
use super::{ClockSource, Error};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
    time::Duration,
};

pub(super) struct ClockState {
    pub(super) source: ClockSource,
    pub(super) available: bool,
    timer_available: bool,
    wake: bool,
    loss: Arc<()>,
    #[cfg(test)]
    probes: Probes,
}

pub struct NativeClock {
    state: Mutex<ClockState>,
    waits: Condvar,
    driver: Condvar,
    #[cfg(test)]
    transition_probe: Mutex<Option<std::sync::mpsc::Sender<()>>>,
}

impl NativeClock {
    pub(super) fn new(source: ClockSource) -> Self {
        Self {
            state: Mutex::new(ClockState {
                source,
                available: true,
                timer_available: true,
                wake: false,
                loss: Arc::default(),
                #[cfg(test)]
                probes: Probes::default(),
            }),
            waits: Condvar::new(),
            driver: Condvar::new(),
            #[cfg(test)]
            transition_probe: Mutex::default(),
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, ClockState> {
        self.recover(self.state.lock())
    }

    fn recover<'a>(
        &self,
        result: std::sync::LockResult<MutexGuard<'a, ClockState>>,
    ) -> MutexGuard<'a, ClockState> {
        result.unwrap_or_else(|poison| {
            let mut state = poison.into_inner();
            if self.state.is_poisoned() {
                state.source.provider_failed();
                self.state.clear_poison();
                self.notify(&mut state);
            }
            state
        })
    }

    fn wake_driver(&self, state: &mut ClockState) {
        state.wake = true;
        self.driver.notify_all();
    }

    fn notify(&self, state: &mut ClockState) {
        #[cfg(test)]
        {
            state.probes.notifications += 1;
        }
        self.wake_driver(state);
        self.waits.notify_all();
    }

    pub(super) fn change<T>(
        &self,
        change: impl FnOnce(&mut ClockState) -> T,
    ) -> T {
        #[cfg(test)]
        self.reach_transition();
        let mut state = self.lock();
        let result = change(&mut state);
        self.notify(&mut state);
        result
    }

    pub(super) fn sample(&self, state: &mut ClockState) -> Result<u64, Error> {
        let was_healthy = state.source.status().is_ok();
        let sampled = state.source.sample();
        if was_healthy && sampled.is_err() {
            self.notify(state);
        }
        sampled
    }

    pub(crate) fn set_timer_available(&self, available: bool) {
        self.change(|state| {
            if state.timer_available && !available {
                state.loss = Arc::default();
            }
            state.timer_available = available;
        });
    }

    pub(super) fn set_available(&self, available: bool) {
        self.change(|state| {
            if state.available && !available {
                state.loss = Arc::default();
            }
            state.available = available;
        });
    }

    pub(crate) fn timer_available(&self) -> bool {
        self.lock().timer_available
    }

    pub(crate) fn wake(&self) {
        self.wake_driver(&mut self.lock());
    }

    pub(crate) fn park(&self, timeout: Option<Duration>) {
        let state = self.lock();
        let mut state = match timeout {
            Some(duration) => self.recover(
                self.driver
                    .wait_timeout_while(state, duration, |state| !state.wake)
                    .map(|(state, _)| state)
                    .map_err(|poison| {
                        std::sync::PoisonError::new(poison.into_inner().0)
                    }),
            ),
            None => {
                self.recover(self.driver.wait_while(state, |state| !state.wake))
            }
        };
        state.wake = false;
    }

    fn wait(&self, timer: &TimerWait) -> Result<(), Error> {
        let mut state = self.lock();
        let due = timer.due;
        loop {
            if timer.signal.stopped.load(Ordering::Relaxed) {
                return Ok(());
            }
            timer.access_state(&state)?;
            let offset = self.sample(&mut state)?;
            if offset >= due {
                return Ok(());
            }
            #[cfg(test)]
            {
                state.probes.waits += 1;
                state.probes.reach_before_park();
            }
            state = if state.source.is_custom() {
                self.recover(self.waits.wait(state))
            } else {
                // Standard samples and due offsets share the same captured origin.
                self.recover(
                    self.waits
                        .wait_timeout(state, Duration::from_nanos(due - offset))
                        .map(|(state, _)| state)
                        .map_err(|poison| {
                            std::sync::PoisonError::new(poison.into_inner().0)
                        }),
                )
            };
        }
    }
}

#[derive(Default)]
struct TimerSignal {
    // The clock lock serializes all writes with the clock's wait predicates.
    stopped: AtomicBool,
    completed: AtomicBool,
}

#[derive(Clone)]
pub struct TimerWait {
    clock: Arc<NativeClock>,
    signal: Arc<TimerSignal>,
    loss: Arc<()>,
    due: u64,
}

impl TimerWait {
    pub(super) fn new(clock: Arc<NativeClock>, due: u64) -> Self {
        let loss = clock.lock().loss.clone();
        Self {
            clock,
            loss,
            due,
            signal: Arc::default(),
        }
    }

    pub(crate) fn stop(&self) {
        #[cfg(test)]
        self.clock.reach_transition();
        let mut state = self.clock.lock();
        if !self.signal.stopped.swap(true, Ordering::Relaxed) {
            self.clock.notify(&mut state);
        }
    }

    pub(crate) fn access(&self) -> Result<(), Error> {
        self.access_state(&self.clock.lock())
    }

    fn access_state(&self, state: &ClockState) -> Result<(), Error> {
        state.source.status()?;
        if !Arc::ptr_eq(&self.loss, &state.loss)
            || !state.available
            || !state.timer_available
        {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    pub(crate) fn can_wake(&self) -> bool {
        let state = self.clock.lock();
        !state.source.is_custom()
            || self.signal.stopped.load(Ordering::Relaxed)
            || self.completed()
            || self.access_state(&state).is_err()
            || state.source.offset >= self.due
    }

    pub(crate) const fn due(&self) -> u64 {
        self.due
    }

    pub(crate) fn completed(&self) -> bool {
        self.signal.completed.load(Ordering::Acquire)
    }

    pub(crate) fn run(self) -> Result<(), Error> {
        let exit = Exit(&self);
        let result = self.clock.wait(&self);
        drop(exit);
        #[cfg(test)]
        {
            let gate = self.clock.lock().probes.after_signal.take();
            if let Some(gate) = gate {
                gate.reach();
            }
        }
        result
    }
}

struct Exit<'a>(&'a TimerWait);
impl Drop for Exit<'_> {
    fn drop(&mut self) {
        let wait = self.0;
        let mut state = wait.clock.lock();
        wait.signal.completed.store(true, Ordering::Release);
        wait.clock.wake_driver(&mut state);
    }
}

#[cfg(test)]
#[derive(Default)]
pub struct Probes {
    pub(crate) notifications: usize,
    pub(crate) waits: usize,
    pub(crate) spawned: usize,
    pub(crate) joined: usize,
    pub(crate) before_park: Option<Gate>,
    pub(crate) after_signal: Option<Gate>,
}
#[cfg(test)]
impl Probes {
    fn reach_before_park(&mut self) {
        if let Some(gate) = self.before_park.take() {
            gate.reach();
        }
    }
}
#[cfg(test)]
pub struct Gate {
    pub(crate) arrived: std::sync::mpsc::Sender<()>,
    pub(crate) release: std::sync::mpsc::Receiver<()>,
}
#[cfg(test)]
impl Gate {
    fn reach(self) {
        let _ = self.arrived.send(());
        self.release
            .recv_timeout(Duration::from_secs(5))
            .expect("timer test gate watchdog");
    }
}

#[cfg(test)]
impl NativeClock {
    pub(crate) fn probes<T>(
        &self,
        inspect: impl FnOnce(&mut Probes) -> T,
    ) -> T {
        inspect(&mut self.lock().probes)
    }
    #[cfg(feature = "runner")]
    pub(crate) fn transition_probe(&self, notify: std::sync::mpsc::Sender<()>) {
        *self.transition_probe.lock().unwrap() = Some(notify);
    }
    fn reach_transition(&self) {
        let probe = self.transition_probe.lock().unwrap().take();
        if let Some(probe) = probe {
            let _ = probe.send(());
        }
    }
    #[cfg(feature = "runner")]
    pub(crate) fn spurious_wake(&self) {
        self.waits.notify_all();
    }
}

#[cfg(test)]
impl TimerWait {
    pub(crate) fn record_spawn(&self) {
        self.clock.probes(|probes| probes.spawned += 1);
    }
    pub(crate) fn record_join(&self) {
        self.clock.probes(|probes| probes.joined += 1);
    }
}
