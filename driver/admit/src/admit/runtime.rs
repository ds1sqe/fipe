//! The checked machine and its state (installed run, owed call, deferred
//! transport checks), its constructor and accessors, and the view of a run.

use super::{
    graph, input, machine, offers, producer, Error, Limits, RunBound,
    RunLimits, SourceContract, TransferError,
};
use super::{
    offers::{CallId, Offers},
    producer::{Catalog, Executable},
};
use crate::{
    embed::Request,
    meter::{RunError, RunMeter},
    value::Value,
};
pub use admitted::Admitted;
use alloc::{rc::Rc, vec::Vec};
pub use external::ExternalCall;
use external::ExternalSite;

mod admitted;
mod drive;
mod enter;
mod external;
mod proof;
mod replace;
mod transfer;

/// A read-only view of a [`CheckedMachine`]'s installed code: its tables
/// and bodies, borrowed from the machine for the view's lifetime.
///
/// The view hands out shared references only, never the code's shared
/// table cell, so it cannot alias the tables mutably, and it cannot outlive
/// a borrow of the machine. A view is read, then dropped:
///
/// ```
/// # fn read(machine: &mut fipe_admit::admit::CheckedMachine<'_, (), ()>) {
/// if let Some(view) = machine.view() {
///     let _ = (view.tables().namespaces.len(), view.bodies().len());
/// }
/// machine.set_budget(None);
/// # }
/// ```
///
/// Holding it across a mutation of the machine does not compile:
///
/// ```compile_fail
/// # fn hold(machine: &mut fipe_admit::admit::CheckedMachine<'_, (), ()>) {
/// let view = machine.view();
/// machine.set_budget(None);
/// drop(view);
/// # }
/// ```
pub struct RunView<'machine> {
    program: &'machine crate::mir::Program,
    tables: core::cell::Ref<'machine, crate::hir::Tables>,
}
impl RunView<'_> {
    /// The installed tables: declarations, nodes, slots, namespaces.
    #[must_use]
    pub fn tables(&self) -> &crate::hir::Tables {
        &self.tables
    }
    /// Every installed body, indexed as frames and function values index
    /// them.
    #[must_use]
    pub fn bodies(&self) -> &[crate::mir::Body] {
        &self.program.bodies
    }
    /// The immutable invocation gate of each body, by body index.
    #[must_use]
    pub fn receiver_contexts(&self) -> &[Option<crate::mir::ReceiverContext>] {
        &self.program.receiver_contexts
    }
    /// The body of the last run's main lines.
    #[must_use]
    pub const fn main(&self) -> usize {
        self.program.main
    }
}

/// Original VM state and the authentic owners of its installed body map.
/// Admission checks each run against an immutable set of [`Offers`].
pub struct CheckedMachine<'handler, H, R> {
    pub(super) machine: crate::vm::Machine,
    offers: Rc<Offers<'handler, H, R>>,
    installed: Option<Installed<'handler, H, R>>,
    owed: Option<OwedCall<'handler, H, R>>,
    /// The owner identity every `CallId` of this machine carries.
    pub(super) identity: Rc<()>,
    pub(super) terminal: Option<super::transfer::Terminal>,
    data_entry: bool,
    runs: u64,
    requests: u64,
    /// Per counter, the largest charge of an accepting entry meter since
    /// the last reset: an entry's measured requirement (tests only).
    #[cfg(test)]
    peak: core::cell::Cell<super::Charges>,
}
struct Installed<'handler, H, R> {
    code: Executable,
    catalog: Rc<Catalog>,
    bodies: Vec<Rc<Catalog>>,
    run: u64,
    /// The offers used to admit this run and their epoch.
    offers: Rc<Offers<'handler, H, R>>,
    epoch: u64,
    /// Each admitted host declaration paired with its offer selector.
    hosts: Vec<(usize, usize)>,
    /// For a run an external engine executes: each direct call site of an
    /// admitted Host declaration.
    external: Option<Vec<ExternalSite>>,
    /// Intrinsic declarations whose natives are installed.
    natives: Vec<usize>,
    /// Generic scalar transports the gate could only check at the actual call.
    deferred: Vec<Deferred>,
    /// Replacing offers rechecks these live roots. They include the input
    /// and each accepted reply carrying a callable, with its owed type.
    input: Option<Value>,
    replies: Vec<(Value, crate::hir::Type)>,
    facts: Option<Rc<super::graph::EntryFacts>>,
    coverage: Option<Rc<super::transfer::source::Coverage>>,
    root: Option<RetainedEntry>,
}
struct RetainedEntry(Value);
impl RetainedEntry {
    const fn take(&mut self) -> Value {
        core::mem::replace(&mut self.0, Value::Unit)
    }
}
impl Drop for RetainedEntry {
    fn drop(&mut self) {
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.0,
            Value::Unit,
        ));
    }
}
impl<H, R> Installed<'_, H, R> {
    fn clear_values(&mut self) {
        self.root = None;
        self.facts = None;
        if let Some(value) = self.input.take() {
            crate::value::resource::Values::drain(value);
        }
        for (value, ty) in self.replies.drain(..) {
            crate::value::resource::Values::drain(value);
            drop(crate::hir::owned::Forest(alloc::vec![ty]));
        }
    }
}
#[cfg(test)]
impl<'handler, H, R> Installed<'handler, H, R> {
    /// Install code without selecting host handlers for proof tests.
    fn bare(
        code: Executable,
        bodies: Vec<Rc<Catalog>>,
        offers: Rc<Offers<'handler, H, R>>,
    ) -> Self {
        Self {
            catalog: Rc::clone(&code.0.catalog),
            bodies,
            code,
            run: 0,
            offers,
            epoch: 0,
            hosts: Vec::new(),
            external: None,
            natives: Vec::new(),
            deferred: Vec::new(),
            input: None,
            replies: Vec::new(),
            facts: None,
            coverage: None,
            root: None,
        }
    }
}
#[derive(Clone, Copy)]
struct Deferred {
    declaration: usize,
    place: TransportPlace,
    required: usize,
}

#[cfg(test)]
mod transfer_entry_proof_tests;
/// Keep the emitted request and its original handler until the reply arrives.
struct OwedCall<'handler, H, R> {
    call: CallId,
    request: Request,
    declaration: usize,
    offers: Rc<Offers<'handler, H, R>>,
    selector: usize,
    deferred: Vec<Deferred>,
    dispatched: bool,
    ordinary_reply: bool,
}
impl<'handler, H, R> CheckedMachine<'handler, H, R> {
    pub(super) fn terminal_code(&self) -> Option<Executable> {
        self.installed
            .as_ref()
            .map(|installed| installed.code.clone())
    }

    /// An idle machine with `offers` and the ordinary VM budget `fuel`.
    #[must_use]
    pub fn new(offers: Rc<Offers<'handler, H, R>>, fuel: Option<u64>) -> Self {
        Self {
            machine: crate::vm::Machine::new(fuel),
            offers,
            installed: None,
            owed: None,
            identity: Rc::new(()),
            terminal: None,
            data_entry: false,
            runs: 0,
            requests: 0,
            #[cfg(test)]
            peak: core::cell::Cell::default(),
        }
    }

    #[cfg(test)]
    fn spent(&self, meter: &RunMeter) {
        let (used, peak) = (meter.charges(), self.peak.get());
        self.peak.set(super::Charges {
            nodes: peak.nodes.max(used.nodes),
            edges: peak.edges.max(used.edges),
            members: peak.members.max(used.members),
            work: peak.work.max(used.work),
        });
    }
    #[cfg(not(test))]
    #[allow(clippy::unused_self)]
    const fn spent(&self, _: &RunMeter) {}

    /// The resource pricing the admission gate chose for the installed run,
    /// as the VM applies it: true for ordinary prices, false for the full
    /// resource price. A program without resource declarations pays the
    /// same either way.
    #[must_use]
    pub const fn ordinary_resources(&self) -> bool {
        self.machine.ordinary_resources
    }

    /// The value each line of the runs so far ended with, by line node.
    #[must_use]
    pub fn lines(&self) -> &[(usize, Value)] {
        self.machine.lines()
    }

    /// The frames of the run in progress, the innermost last; empty
    /// between runs.
    #[must_use]
    pub fn frames(&self) -> &[crate::vm::Frame] {
        self.machine.frames()
    }

    /// The values the runs so far stored for value definitions, by index
    /// into the tables' definitions.
    pub fn globals(&self) -> impl Iterator<Item = (usize, &Value)> {
        self.machine.globals()
    }

    /// The charge units of the run in progress, or of the last run.
    #[must_use]
    pub const fn charged(&self) -> u64 {
        self.machine.charged()
    }

    /// The ordinary VM budget of each run; `None` is unbounded.
    #[must_use]
    pub const fn budget(&self) -> Option<u64> {
        self.machine.budget()
    }

    /// The ordinary VM budget of the runs to come; `None` is unbounded.
    pub const fn set_budget(&mut self, budget: Option<u64>) {
        self.machine.set_budget(budget);
    }

    /// A read-only view of the code installed so far, or `None` before the
    /// first run. See [`RunView`].
    #[must_use]
    pub fn view(&self) -> Option<RunView<'_>> {
        let program = self.machine.program()?;
        Some(RunView {
            tables: program.tables.borrow(),
            program,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransportPlace {
    Parameter(usize),
    Result,
}

#[cfg(test)]
mod admitted_tests;
#[cfg(test)]
mod bounds_tests;
#[cfg(test)]
mod caller_tests;
#[cfg(test)]
mod checkpoint_tests;
#[cfg(test)]
mod dispatch_tests;
#[cfg(test)]
mod external_tests;
#[cfg(test)]
mod replace_tests;
#[cfg(test)]
mod reply_tests;
#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod test_host;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod withdraw_tests;

#[cfg(test)]
mod authority_tests;

#[cfg(test)]
mod value_proof_tests;

#[cfg(test)]
mod reply_metadata_tests;

#[cfg(test)]
mod entry_fact_tests;
