//! The checked machine and its state (installed run, owed call, deferred
//! transport checks), its constructor and accessors, and the view of a run.

use super::{
    graph, input, machine, offers, producer, Error, RunBound, RunLimits,
    SourceContract, TransferError,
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
pub use checkpoint::Checkpoint;
pub use external::ExternalCall;
use external::ExternalSite;

mod admitted;
mod checkpoint;
mod drive;
mod enter;
mod external;
mod proof;
pub(super) use proof::joined_or_apart;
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
    /// Host calls are looked up when they are reached, not traced before.
    at_call: bool,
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
    /// Each admitted host declaration paired with its offer selector. A run
    /// that looks calls up as it reaches them adds each member it finds.
    hosts: Vec<(usize, usize)>,
    /// For a run an external engine executes: each direct call site of an
    /// admitted Host declaration.
    external: Option<Vec<ExternalSite>>,
    /// Intrinsic declarations whose natives are installed.
    natives: Vec<usize>,
    /// Scalar transports still to be checked at each actual call.
    deferred: Vec<Deferred>,
    /// Replacing offers rechecks these live roots. They include the input
    /// and each accepted reply carrying a callable, with its owed type.
    input: Option<Value>,
    replies: Vec<(Value, crate::hir::Type)>,
    facts: Option<Rc<super::graph::EntryFacts>>,
    coverage: Option<Rc<super::transfer::source::Coverage>>,
    root: Option<RetainedEntry>,
}
/// A value the machine was given, let go without a deep stack.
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
impl<H, R> Drop for Installed<'_, H, R> {
    fn drop(&mut self) {
        self.clear_values();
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
    /// `None` until `dispatch` looks up a member the run was not proved for.
    selector: Option<usize>,
    deferred: Vec<Deferred>,
    dispatched: bool,
    /// The reply must hold data only.
    ordinary_reply: bool,
}
impl<H, R> Drop for OwedCall<'_, H, R> {
    fn drop(&mut self) {
        let stem = alloc::string::String::new();
        core::mem::replace(&mut self.request, Request::File { stem }).release();
    }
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
            at_call: false,
            runs: 0,
            requests: 0,
            #[cfg(test)]
            peak: core::cell::Cell::default(),
        }
    }

    /// This machine, set to look up the offer of each host call when the run
    /// reaches it instead of following every call before the run starts.
    ///
    /// A run then starts without a proof of its host calls: a program that a
    /// proof refuses may start, and host calls may be made before one that
    /// has no offer. For that one [`Self::dispatch`] returns the refusal a
    /// proof gives (`MissingMember`, `IncompatibleDeclaration` or
    /// `UnsupportedTransport`), and no handler runs. The call stays
    /// waiting; [`Self::abandon`] ends the run. The types of the input, of
    /// each reply and of the parts of their functions are checked as before.
    /// Each reply of a `Transport::Data` offer must hold data only. With
    /// [`Self::run_with_input_from`] the input is read before a later call
    /// is refused.
    ///
    /// A record at a type such as `Show` that another script made is read as
    /// a type of this one, so a handler of [`Offer::new`](super::Offer::new)
    /// can get a value of another type. In the run that gets such a reply, a
    /// proof refuses to show it; this setting does not. Declare the type of
    /// plain data where a host hands values from one script to another.
    ///
    /// The setting is for the life of the machine. A machine imported with
    /// code holds only the code that a proof has reached, so its runs are
    /// still proved; one imported with plain data takes the setting.
    /// [`Self::begin_external`] refuses a machine with it.
    ///
    /// ```
    /// use fipe_admit::admit::{
    ///     CheckedDeclarations, CheckedMachine, Executable, Limits,
    ///     OfferLimits, Offers, ProducerLimits, RunError, RunLimits,
    /// };
    /// use fipe_check::check;
    /// use fipe_semantic::decl::Declarations;
    /// use std::rc::Rc;
    ///
    /// let mut declarations = Declarations::new();
    /// declarations.module("net", "pub tcp: Integer -> Integer").unwrap();
    /// let code = Executable::check_script(
    ///     "use net\nnet.tcp 1",
    ///     "main",
    ///     vec![],
    ///     &declarations,
    ///     check::Options::default(),
    ///     Limits::default(),
    ///     ProducerLimits::default(),
    /// )
    /// .unwrap()
    /// .into_executable()
    /// .unwrap();
    /// let checked =
    ///     CheckedDeclarations::check(&declarations, &[], Limits::default())
    ///         .unwrap();
    /// // The host offers nothing.
    /// let offers = Rc::new(
    ///     Offers::<(), ()>::new(checked, vec![], OfferLimits::default())
    ///         .unwrap(),
    /// );
    /// let limits = RunLimits::default();
    ///
    /// let mut proved = CheckedMachine::new(Rc::clone(&offers), None);
    /// assert!(matches!(
    ///     proved.run(&code, limits),
    ///     Err(RunError::MissingMember { .. })
    /// ));
    ///
    /// let mut machine = CheckedMachine::new(offers, None).at_call();
    /// machine.run(&code, limits).unwrap(); // stops at the call
    /// assert!(matches!(
    ///     machine.dispatch(&mut (), limits),
    ///     Err(RunError::MissingMember { .. })
    /// ));
    /// assert!(machine.abandon());
    /// ```
    #[must_use]
    pub fn at_call(mut self) -> Self {
        self.at_call = self
            .installed
            .as_ref()
            .is_none_or(|installed| installed.coverage.is_none());
        self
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

impl TransportPlace {
    const fn parameter(self) -> Option<usize> {
        match self {
            Self::Parameter(position) => Some(position),
            Self::Result => None,
        }
    }
}

#[cfg(test)]
mod admitted_tests;
#[cfg(test)]
mod at_call_tests;
#[cfg(test)]
mod bounds_tests;
#[cfg(test)]
mod caller_tests;
#[cfg(test)]
mod checkpoint_tests;
#[cfg(test)]
mod deep_checkpoint_tests;
#[cfg(test)]
mod dispatch_tests;
#[cfg(test)]
mod external_tests;
#[cfg(test)]
mod joined_or_apart_tests;
#[cfg(test)]
mod kept_comparisons_tests;
#[cfg(test)]
mod offer_lookup_tests;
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
