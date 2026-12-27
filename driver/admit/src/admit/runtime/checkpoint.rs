//! A machine's state at one moment, and the machines started from it.

use super::{
    CallId, CheckedMachine, Installed, OwedCall, RetainedEntry, RunError,
};
use crate::vm::resource::copy_type;
use alloc::rc::Rc;

/// The whole state of a [`CheckedMachine`] at one moment.
///
/// [`CheckedMachine::checkpoint`] takes one, and each [`Checkpoint::start`]
/// gives a machine that goes on from there. To go back, start one and drop
/// the machine that ran on; to try another way, keep both.
///
/// It holds the globals, the frames of the run, the host call that waits, the
/// charge and the offers. Of the host it holds nothing. What a handler did is
/// not undone, and a resource the host closed stays closed. A host that keeps
/// state of its own keeps a copy of it beside the checkpoint.
///
/// A Fault, `Budget` included, ends a run and removes its frames, so only a
/// checkpoint taken before it still has them.
///
/// Values are shared and not copied. The cost of taking a checkpoint, and of
/// starting from one, follows the number of globals, of frames and of their
/// locals, and the size of the types that generic bodies carry. Inside a
/// comparison or a `show` it also follows the parts still to visit, their
/// types and the text so far. Inside `map`, `filter`, `sort` and `count` it
/// also follows the number of results so far, which each checkpoint copies:
/// one kept at each host call of a long `map` costs time and memory by the
/// square of its length. No [`RunLimits`](super::RunLimits) bound the cost. A
/// checkpoint keeps the values of its moment alive until it is dropped.
///
/// ```
/// use fipe_admit::admit::{
///     CheckedDeclarations, CheckedMachine, Executable, HostCall, Limits,
///     Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits,
///     Transport,
/// };
/// use fipe_check::check;
/// use fipe_embed::embed::{Outcome, Reply};
/// use fipe_semantic::decl::Declarations;
/// use fipe_value::value::Value;
/// use std::rc::Rc;
///
/// let mut declarations = Declarations::new();
/// declarations.module("user", "pub age: () -> Integer").unwrap();
/// let code = Executable::check_script(
///     "use user\n(user.age ()) + 1",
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
/// // The host's state is the answer it gives.
/// let age = Offer::new(
///     checked.declaration(0).unwrap(),
///     Transport::Scalar,
///     |age: &mut i64, _: HostCall<'_>| Reply::Value(Ok(Value::Int(*age))),
/// );
/// let offers = Rc::new(
///     Offers::new(checked, vec![age], OfferLimits::default()).unwrap(),
/// );
/// let limits = RunLimits::default();
///
/// let mut machine = CheckedMachine::new(offers, Some(1_000));
/// // Stops at the call.
/// assert!(matches!(machine.run(&code, limits), Ok(Outcome::Request(_))));
/// let kept = machine.checkpoint().unwrap();
/// let (first, reply) =
///     machine.dispatch(&mut 30, limits).unwrap().into_parts();
/// assert_eq!(
///     machine.reply(&first, reply, limits),
///     Ok(Outcome::Done(Ok(Value::Int(31)))),
/// );
///
/// // The same call again, with another answer.
/// let mut again = kept.start(Some(1_000));
/// let (call, reply) = again.dispatch(&mut 40, limits).unwrap().into_parts();
/// // A reply for the call of the first machine is refused.
/// let late = Reply::Value(Ok(Value::Int(30)));
/// assert_eq!(again.answer(&first, late, limits), Err(RunError::InvalidCall));
/// assert_eq!(
///     again.reply(&call, reply, limits),
///     Ok(Outcome::Done(Ok(Value::Int(41)))),
/// );
/// ```
pub struct Checkpoint<'handler, H, R>(
    /// Never run: each start copies it.
    CheckedMachine<'handler, H, R>,
);

impl<'handler, H, R> CheckedMachine<'handler, H, R> {
    /// The state of this machine now, to start other machines from. This one
    /// does not change.
    ///
    /// It can be taken whenever the host has control: between runs, at each
    /// stop, while a host call waits, dispatched or not, and before the
    /// result of a run is taken.
    ///
    /// ```
    /// use fipe_admit::admit::{
    ///     CheckedDeclarations, CheckedMachine, Limits, OfferLimits, Offers,
    /// };
    /// use fipe_semantic::decl::Declarations;
    /// use std::rc::Rc;
    ///
    /// let checked = CheckedDeclarations::check(
    ///     &Declarations::new(),
    ///     &[],
    ///     Limits::default(),
    /// )
    /// .unwrap();
    /// let offers =
    ///     Offers::<(), ()>::new(checked, vec![], OfferLimits::default())
    ///         .unwrap();
    /// let machine = CheckedMachine::new(Rc::new(offers), Some(10));
    /// let kept = machine.checkpoint().unwrap();
    /// drop(machine);
    /// assert_eq!(kept.start(Some(20)).budget(), Some(20));
    /// ```
    ///
    /// # Errors
    /// `InvalidCall` while a program of [`Self::begin_external`] is
    /// installed: its run is in the external engine.
    pub fn checkpoint(&self) -> Result<Checkpoint<'handler, H, R>, RunError> {
        let external = self
            .installed
            .as_ref()
            .is_some_and(|installed| installed.external.is_some());
        if external {
            return Err(RunError::InvalidCall);
        }
        Ok(Checkpoint(self.copy()))
    }

    /// A machine in the same state with an identity of its own. A waiting
    /// call takes that identity and is not dispatched.
    fn copy(&self) -> Self {
        let identity = Rc::new(());
        Self {
            machine: self.machine.copy(),
            offers: Rc::clone(&self.offers),
            installed: self.installed.as_ref().map(Installed::copy),
            owed: self.owed.as_ref().map(|owed| owed.copy(&identity)),
            identity,
            terminal: None,
            data_entry: self.data_entry,
            at_call: self.at_call,
            runs: self.runs,
            requests: self.requests,
            #[cfg(test)]
            peak: core::cell::Cell::default(),
        }
    }
}

impl<'handler, H, R> Checkpoint<'handler, H, R> {
    /// A new machine that goes on from here, as often as wanted. Nothing is
    /// proved again and no handler runs. The offers, the setting of
    /// [`CheckedMachine::at_call`] and the charge are those of the
    /// checkpoint.
    ///
    /// `fuel` is the whole budget of the run, as for
    /// [`Admitted::start`](super::Admitted::start): what the run had spent
    /// before the checkpoint counts against it.
    ///
    /// A host call that waits is reported again by
    /// [`CheckedMachine::next_stop`] and is not dispatched, also when it was
    /// at the checkpoint. The new machine refuses every
    /// [`CallId`](super::CallId) and every
    /// [`TransferRoot`](crate::admit::TransferRoot) of another machine with
    /// `InvalidCall`, those of the machine the checkpoint was taken of
    /// included. [`CheckedMachine::retain_result`] gives the results it
    /// reaches itself.
    ///
    /// A run that its budget ended goes on from an earlier checkpoint with a
    /// larger one:
    ///
    /// ```
    /// use fipe_admit::admit::{
    ///     CheckedDeclarations, CheckedMachine, Executable, Limits,
    ///     OfferLimits, Offers, ProducerLimits, RunLimits,
    /// };
    /// use fipe_check::check;
    /// use fipe_embed::embed::Outcome;
    /// use fipe_semantic::decl::Declarations;
    /// use fipe_value::value::{Reason, Value};
    /// use fipe_vm::vm::Stop;
    /// use std::rc::Rc;
    ///
    /// let declarations = Declarations::new();
    /// let code = Executable::check_script(
    ///     "sum (map (n => n * n) [1, 2, 3])",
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
    /// let offers =
    ///     Offers::<(), ()>::new(checked, vec![], OfferLimits::default())
    ///         .unwrap();
    /// let limits = RunLimits::default();
    ///
    /// let mut machine = CheckedMachine::new(Rc::new(offers), Some(20));
    /// machine.begin(&code, limits).unwrap();
    /// let mut kept = machine.checkpoint().unwrap();
    /// let end = loop {
    ///     match machine.next_stop(limits).unwrap() {
    ///         Stop::Done(end) => break end,
    ///         _ => kept = machine.checkpoint().unwrap(),
    ///     }
    /// };
    /// assert_eq!(end.unwrap_err().reason, Reason::Budget);
    /// assert!(machine.frames().is_empty());
    ///
    /// let mut machine = kept.start(Some(1_000));
    /// assert!(!machine.frames().is_empty());
    /// let end = loop {
    ///     if let Stop::Done(end) = machine.next_stop(limits).unwrap() {
    ///         break end;
    ///     }
    /// };
    /// assert_eq!(end, Ok(Value::Int(14)));
    /// ```
    #[must_use]
    pub fn start(&self, fuel: Option<u64>) -> CheckedMachine<'handler, H, R> {
        let mut machine = self.0.copy();
        machine.set_budget(fuel);
        machine
    }
}

impl<H, R> Installed<'_, H, R> {
    /// `external` stays behind: `checkpoint` refuses a machine with one.
    fn copy(&self) -> Self {
        Self {
            code: self.code.clone(),
            catalog: Rc::clone(&self.catalog),
            bodies: self.bodies.clone(),
            run: self.run,
            offers: Rc::clone(&self.offers),
            epoch: self.epoch,
            hosts: self.hosts.clone(),
            external: None,
            natives: self.natives.clone(),
            deferred: self.deferred.clone(),
            input: self.input.clone(),
            replies: self
                .replies
                .iter()
                .map(|(value, ty)| (value.clone(), copy_type(ty)))
                .collect(),
            facts: self.facts.clone(),
            coverage: self.coverage.clone(),
            root: self.root.as_ref().map(|root| RetainedEntry(root.0.clone())),
        }
    }
}

impl<H, R> OwedCall<'_, H, R> {
    fn copy(&self, machine: &Rc<()>) -> Self {
        Self {
            call: CallId {
                machine: Rc::clone(machine),
                ..self.call.clone()
            },
            request: self.request.clone(),
            declaration: self.declaration,
            offers: Rc::clone(&self.offers),
            selector: self.selector,
            deferred: self.deferred.clone(),
            dispatched: false,
            ordinary_reply: self.ordinary_reply,
        }
    }
}
