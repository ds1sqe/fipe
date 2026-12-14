//! Replacing offers and withdrawing installed code.

use super::{CheckedMachine, Offers, RunError, RunMeter};
use crate::admit::CheckedWithdrawal;
use alloc::{rc::Rc, vec::Vec};

impl<'handler, H, R> CheckedMachine<'handler, H, R> {
    /// Replace the offers used for later runs, requests and reply code.
    ///
    /// Between runs the machine installs `offers` immediately and checks
    /// the next run against them. A run with a queued terminal result
    /// has ended, so replacement requires no further check. In that state
    /// [`Self::withdraw`] still returns [`RunError::RunPaused`] until
    /// [`Self::next_stop`] consumes the result.
    ///
    /// A run is paused from [`Self::begin`] until it ends, even without an
    /// owed call or queued stop. Before replacing offers, the machine
    /// rechecks the graph traced from the run's entries, its input and
    /// each accepted reply carrying a callable. This covers everything
    /// still reachable. Success advances the epoch and installs the new
    /// offers. An owed call keeps its original handler and `CallId` until
    /// it retires, even if it has yet to be dispatched.
    ///
    /// # Errors
    /// The graph refusals of `begin` (`MissingMember`,
    /// `IncompatibleInterface`, `UnsupportedTransport`, `Incomplete`,
    /// `LimitExceeded`, ...). Refusal preserves the machine, the owed
    /// call, the offers, the epoch and the run's handler selections.
    pub fn replace_offers(
        &mut self,
        offers: Rc<Offers<'handler, H, R>>,
        limits: super::RunLimits,
    ) -> Result<(), RunError> {
        let paused = !super::machine::idle(&self.machine)
            && (super::machine::waiting(&self.machine)
                || super::machine::stop_ready(&self.machine));
        let Some(installed) = self.installed.as_ref().filter(|_| paused) else {
            self.offers = offers;
            return Ok(());
        };
        let meter = Rc::new(RunMeter::new(limits));
        let prepared = self.prepare_installed(installed, &meter)?;
        let mut roots = super::graph::InputRoots {
            callables: Vec::new(),
        };
        if let Some(input) = &installed.input {
            let found = if let Some(root) = &installed.root {
                let shape = super::machine::root_application(
                    prepared.program(),
                    prepared.shapes(),
                    &root.0,
                    true,
                    &meter,
                )?
                .ok_or(RunError::InvalidCall)?;
                super::graph::InputRoots::collect(
                    input,
                    &shape.parameters()[0],
                    &prepared.program().tables.borrow(),
                    prepared.prelude(),
                    &meter,
                )?
            } else {
                super::machine::input_spot(
                    prepared.program(),
                    &meter,
                    |spot, tables| {
                        super::graph::InputRoots::collect(
                            input,
                            spot,
                            tables,
                            prepared.prelude(),
                            &meter,
                        )
                    },
                )?
            };
            roots.callables.extend(found.callables);
        }
        for (value, ty) in &installed.replies {
            let found = super::graph::InputRoots::collect(
                value,
                ty,
                &prepared.program().tables.borrow(),
                prepared.prelude(),
                &meter,
            )
            .map_err(|error| match error {
                RunError::InputMismatch { .. }
                | RunError::InvalidInputReference { .. } => {
                    RunError::InvalidReply
                }
                other => other,
            })?;
            roots.callables.extend(found.callables);
        }
        // The installed table of intrinsic natives stays in place.
        // Only host offers and their transports change.
        let (hosts, _, deferred) = self
            .prove(
                &offers,
                &prepared,
                roots,
                installed.input.as_ref(),
                installed.facts.as_ref(),
                &meter,
            )
            .map_err(|error| match error {
                RunError::InputMismatch { .. }
                | RunError::InvalidInputReference { .. } => {
                    RunError::InvalidReply
                }
                other => other,
            })?;
        self.spent(&meter);
        let installed = self.installed.as_mut().ok_or(RunError::InvalidCall)?;
        // Later calls use the new offers. An owed call keeps the original
        // handler and the frozen shape its reply must satisfy.
        self.machine.ordinary_resources = false;
        installed.hosts = hosts;
        installed.deferred = deferred;
        installed.offers = Rc::clone(&offers);
        installed.epoch += 1;
        self.offers = offers;
        Ok(())
    }

    /// Apply a checked source withdrawal to this machine, as the ordinary
    /// `Machine::withdraw` after `Session::withdraw`: the installed program
    /// moves to the withdrawal's post-journal catalog and forgets the
    /// withdrawn line's definitions, globals, tests and module inits.
    /// Retained bodies of the live prefix stay usable; later lines may
    /// reuse the freed indices under fresh creation generations.
    ///
    /// # Errors
    /// `InvalidWithdrawal` unless the ticket comes from the producer of the
    /// installed code and names a line this machine joined and has not
    /// withdrawn or moved past (foreign, never joined or duplicate).
    /// `RunPaused` while a run is in progress, even with no owed call or
    /// queued stop. Paused code may still reach the line. Even after the run
    /// ends, a queued terminal result must be consumed with [`Self::next_stop`]
    /// before withdrawal; [`Self::replace_offers`] already accepts a
    /// replacement without re-proof in that state. Every refusal leaves the
    /// machine unchanged.
    pub fn withdraw(
        &mut self,
        withdrawal: &CheckedWithdrawal,
    ) -> Result<(), RunError> {
        let installed = self.installed.as_mut().filter(|installed| {
            Rc::ptr_eq(&installed.code.0.owner, &withdrawal.owner)
                && withdrawal.removed_revision <= installed.catalog.revision
                && installed.catalog.revision < withdrawal.catalog.revision
        });
        let Some(installed) = installed else {
            return Err(RunError::InvalidWithdrawal);
        };
        if super::machine::waiting(&self.machine)
            || super::machine::stop_ready(&self.machine)
        {
            return Err(RunError::RunPaused);
        }
        super::machine::withdraw_installed(
            &mut self.machine,
            Rc::clone(&withdrawal.catalog.tables),
            &withdrawal.original,
        );
        installed.catalog = Rc::clone(&withdrawal.catalog);
        installed.facts = None;
        Ok(())
    }
}
