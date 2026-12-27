//! Going back. Each arrival of a frame at a line has a number. The run goes
//! back to one of them from the nearest checkpoint before it, and runs on
//! from there without a word: every reply it gets is kept, so it is the same
//! run and has no effect again.
use super::{Debuggee, Mode, Phase, PipeState, Track};
use crate::protocol::{diagnostic, Outgoing};
use fipe_base::error::cli;
use fipe_value::value::Value;
use std::{
    any::Any,
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};

/// Of more checkpoints than this, the one whose two neighbours lie closest
/// goes. The first stays, so the run can go back to its first line, and so
/// does the newest.
const KEPT: usize = 64;

/// The next checkpoint is due after work of this many times the time the last
/// one took to make, and not before `LEAST`: in a short loop one takes about a
/// microsecond, and the run would make one every few lines.
const APART: u32 = 20;
const LEAST: Duration = Duration::from_millis(1);

/// The run as a frame arrived at a line, before anything on it ran.
pub(super) struct Moment {
    /// The number of the arrival, from 1.
    arrival: usize,
    /// How long the run worked up to here.
    worked: Duration,
    /// The checkpoint [`Run::checkpoint`](crate::run::Run::checkpoint) gave.
    machine: Box<dyn Any>,
    /// The node the line starts with.
    node: usize,
    calls: usize,
    seen: BTreeMap<usize, Value>,
    states: BTreeMap<usize, PipeState>,
    tracks: Vec<Rc<Track>>,
}

/// Which of the checkpoints goes, by how long the run had worked at each: the
/// one whose two neighbours lie closest, never the first or the newest.
///
/// The ways from neighbour to neighbour over all `n` in between are together
/// at most twice the whole. So the gap this leaves is at most `2 / n` of it.
fn closest(worked: &[Duration]) -> usize {
    (1..worked.len() - 1)
        .min_by_key(|at| worked[at + 1].saturating_sub(worked[at - 1]))
        .expect("there are more than two")
}

impl Debuggee {
    /// The run arrived at the line `node` starts: keep a checkpoint if one is
    /// due. Lines it was at before it went back have theirs.
    pub(super) fn keep(&mut self, node: usize) {
        self.look();
        if let Some(newest) = self.moments.last() {
            if self.arrivals == newest.arrival {
                // The run is through what it did again, which does not count
                // a second time.
                self.worked = newest.worked;
                self.since = Instant::now();
            }
            if self.arrivals <= newest.arrival {
                return;
            }
        }
        let worked = self.worked_now();
        let due = self.each.map_or(worked >= self.due, |each| {
            (self.arrivals - 1).is_multiple_of(each)
        });
        if !due {
            return;
        }
        self.moments.push(Moment {
            arrival: self.arrivals,
            worked,
            machine: self.run.checkpoint(),
            node,
            calls: self.calls,
            seen: self.seen.clone(),
            states: self.states.clone(),
            tracks: self.tracks.clone(),
        });
        // Dropping one below is no part of what the next one will cost.
        let made = self.worked_now();
        self.due = made + (made.saturating_sub(worked) * APART).max(LEAST);
        if self.moments.len() > KEPT {
            let worked: Vec<_> =
                self.moments.iter().map(|kept| kept.worked).collect();
            self.moments.remove(closest(&worked));
        }
    }

    /// How long the run worked up to now.
    pub(super) fn worked_now(&self) -> Duration {
        self.worked + self.since.elapsed()
    }

    /// Go back by `command`. `stepBack` goes to the last arrival before the
    /// line the client sees or, after a Fault, to the arrival at the line that
    /// failed, `reverseContinue` to the last arrival before that line with a
    /// breakpoint on its own. Without such a one it is the first.
    ///
    /// # Errors
    /// When the run is not stopped, or has not arrived at a line yet.
    pub(crate) fn back(&mut self, command: &str) -> Result<(), String> {
        let stopped = matches!(self.phase, Phase::Stopped | Phase::Faulted(_));
        if !stopped || self.arrivals == 0 {
            return Err(diagnostic(
                &cli::DAP_NOT_STOPPED,
                "the program is not stopped at a line",
            ));
        }
        let top = self.depth().checked_sub(1);
        let here =
            top.and_then(|top| self.tracks.get(top)).is_some_and(|top| {
                top.arrived.get(&top.line) == Some(&self.arrivals)
            });
        let last = (self.arrivals - usize::from(here)).max(1);
        if command == "stepBack" {
            let failed = self.failed();
            self.go_to(failed.unwrap_or(last));
        } else if self.breakpoints.is_empty() {
            self.go_to(1);
        } else {
            self.seek(last);
        }
        self.references.clear();
        self.phase = Phase::Running;
        Ok(())
    }

    /// The last arrival at the line of the Fault, in a frame that was there
    /// when the run failed.
    fn failed(&self) -> Option<usize> {
        let Phase::Faulted(fault) = &self.phase else {
            return None;
        };
        let at = self.files.at(self.view().tables(), fault.namespace);
        let line = Some((fault.namespace, at.line_col(fault.span.start).0));
        let mut frames = self.tracks.iter().rev();
        frames.find_map(|track| track.arrived.get(&line).copied())
    }

    fn go_to(&mut self, to: usize) {
        self.start_before(to);
        self.mode = Mode::Back { to };
    }

    /// Look for a breakpoint from the last checkpoint up to arrival `last`.
    fn seek(&mut self, last: usize) {
        self.mode = Mode::Seek {
            from: self.start_before(last),
            last,
            found: None,
        };
        self.look();
    }

    /// Note the arrival the run is at, if it looks for a breakpoint and the
    /// line has one.
    fn look(&mut self) {
        let Mode::Seek { from, last, .. } = self.mode else {
            return;
        };
        if !self.breakpoints_here().is_empty() {
            let found = Some(self.arrivals);
            self.mode = Mode::Seek { from, last, found };
        }
    }

    /// The breakpoints on the line of the arrival the run is at.
    fn breakpoints_here(&self) -> Vec<u64> {
        self.breakpoints_on(self.tracks.last().and_then(|track| track.line))
    }

    /// Put the run at the last checkpoint up to `arrival`; the arrival there.
    fn start_before(&mut self, arrival: usize) -> usize {
        let kept = self
            .moments
            .iter()
            .rfind(|kept| kept.arrival <= arrival)
            .expect("the first arrival has a checkpoint");
        self.run.go_back(kept.machine.as_ref());
        self.parked = None;
        self.arrivals = kept.arrival;
        self.worked = kept.worked;
        self.since = Instant::now();
        self.current = Some(kept.node);
        self.calls = kept.calls;
        self.seen.clone_from(&kept.seen);
        self.states.clone_from(&kept.states);
        self.tracks.clone_from(&kept.tracks);
        kept.arrival
    }

    /// Whether a run without a word came to its end: it stops there, or goes
    /// to the breakpoint it found, or looks for one further back.
    pub(super) fn arrived_back(&mut self, out: &mut Outgoing) -> bool {
        match self.mode {
            Mode::Back { to } if self.arrivals == to => {
                let hits = self.breakpoints_here();
                let reason = if hits.is_empty() {
                    "step"
                } else {
                    "breakpoint"
                };
                let text = (to == 1).then_some("no line ran before this one");
                self.stopped(reason, &hits, text, out);
            }
            Mode::Seek { from, last, found } if self.arrivals == last => {
                match found {
                    Some(to) => self.go_to(to),
                    None if from > 1 => self.seek(from - 1),
                    None => self.go_to(1),
                }
            }
            Mode::Back { .. }
            | Mode::Seek { .. }
            | Mode::Continue { .. }
            | Mode::Next(_)
            | Mode::StepIn(_)
            | Mode::StepOut { .. } => return false,
        }
        true
    }
}

#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;
