//! The gate's proof made once, and any number of machines started from it.

use super::{
    enter::SharedEntry, CheckedMachine, Executable, RunError, RunLimits,
    RunMeter,
};
use crate::{admit::Offers, meter::Locator};
use alloc::rc::Rc;

/// A program admitted once against its offers.
///
/// It keeps the proof of the gate that [`CheckedMachine::begin`] runs on
/// every start, so that each [`Admitted::start`] makes a new machine with
/// the run begun and proves nothing again. Every machine it starts has the
/// offers it was admitted against and no other state, so the machines run
/// independently: globals, module initializers, host calls and faults of
/// one do not reach another.
///
/// ```
/// use fipe_admit::admit::{
///     CheckedDeclarations, Executable, Limits, OfferLimits, Offers,
///     ProducerLimits, RunLimits,
/// };
/// use fipe_check::check;
/// use fipe_semantic::decl::Declarations;
/// use fipe_vm::vm::Stop;
/// use std::rc::Rc;
///
/// let declarations = Declarations::new();
/// let code = Executable::check_script(
///     "1 + 2",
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
/// let offers = Rc::new(
///     Offers::<(), ()>::new(checked, vec![], OfferLimits::default()).unwrap(),
/// );
/// let limits = RunLimits::default();
///
/// // The proof is made here, once.
/// let admitted = code.admit(&offers, limits).unwrap();
/// for _ in 0..2 {
///     // Each start makes a machine and proves nothing.
///     let mut machine = admitted.start(Some(10_000), limits).unwrap();
///     let stop = loop {
///         match machine.next_stop(limits).unwrap() {
///             Stop::Before(_) | Stop::After(..) => {}
///             stop => break stop,
///         }
///     };
///     assert!(matches!(stop, Stop::Done(Ok(_))));
/// }
/// ```
pub struct Admitted<'handler, H, R> {
    offers: Rc<Offers<'handler, H, R>>,
    /// The proof of a run that takes no input.
    no_input: SharedEntry,
}

impl Executable {
    /// Prove `self` against `offers` once, as [`CheckedMachine::begin`]
    /// does for a new machine, and keep the proof.
    ///
    /// The proof is of a run with no input, the one `begin` makes, also
    /// for a program whose last line takes an input: that line's value is
    /// then a function nobody applies. A run with an input is proved each
    /// time, because the value is part of what the trace reads: start a
    /// machine with [`CheckedMachine::new`] and call
    /// [`CheckedMachine::begin_with_input`].
    ///
    /// The tables of the program stay shared and writable: a native engine
    /// that writes them through `external_program` after `admit` makes
    /// changes this proof does not see, and no start proves them again.
    ///
    /// # Errors
    /// The refusals of `begin` on a new machine with `offers`, before any
    /// effect, equal to those `begin` gives.
    pub fn admit<'handler, H, R>(
        &self,
        offers: &Rc<Offers<'handler, H, R>>,
        limits: RunLimits,
    ) -> Result<Admitted<'handler, H, R>, RunError> {
        let machine = CheckedMachine::new(Rc::clone(offers), None);
        let no_input = machine.prove_entry(self, None, limits, false)?.shared();
        Ok(Admitted {
            offers: Rc::clone(offers),
            no_input,
        })
    }
}

impl<'handler, H, R> Admitted<'handler, H, R> {
    /// A new machine with the offers of the admission and a run of the
    /// program begun, as after [`CheckedMachine::begin`] on a new machine;
    /// `fuel` is its ordinary VM budget, as for [`CheckedMachine::new`].
    /// `limits` bound what this start itself does, which is a check that
    /// the program is still the newest of its producer.
    ///
    /// # Errors
    /// `StaleContext` when the producer published or withdrew a source
    /// since the admission; `MissingProducer` when it holds none;
    /// `LimitExceeded` when `limits` are too small for the start.
    pub fn start(
        &self,
        fuel: Option<u64>,
        limits: RunLimits,
    ) -> Result<CheckedMachine<'handler, H, R>, RunError> {
        let meter = self.current(limits)?;
        let mut machine = CheckedMachine::new(Rc::clone(&self.offers), fuel);
        machine.install_entry(self.no_input.entered(), None, false);
        machine.spent(&meter);
        Ok(machine)
    }

    /// A meter for one start, after checking that no source was published
    /// or withdrawn since the admission.
    fn current(&self, limits: RunLimits) -> Result<Rc<RunMeter>, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        let latest = self
            .no_input
            .program()
            .code()
            .0
            .owner
            .latest(&meter)?
            .ok_or(RunError::MissingProducer)?;
        if !Rc::ptr_eq(&latest, &self.no_input.program().code().0.catalog) {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            });
        }
        Ok(meter)
    }
}
