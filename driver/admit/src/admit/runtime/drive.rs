#![deny(clippy::wildcard_enum_match_arm)]

//! Driving a begun run: stepping to its stops, dispatching the owed Host
//! call, checking and committing its reply, running on to the next request,
//! and abandoning it.

use super::{
    proof::joined_or_apart, CallId, CheckedMachine, Deferred, Executable,
    Installed, OwedCall, RunError, RunMeter, TransportPlace, Value,
};
use crate::{
    admit::{
        AcquireError, Dispatched, HostCall, InputDescriptor, Offer, Transport,
    },
    embed::{Outcome, Reply, Request},
    meter::Locator,
    types::Type,
    vm::Stop,
};
use alloc::{rc::Rc, vec::Vec};

/// A value supplied as a reply must fit the call's result.
pub(super) const fn reply_error(error: RunError) -> RunError {
    match error {
        RunError::InputMismatch { .. }
        | RunError::InvalidInputReference { .. } => RunError::InvalidReply,
        RunError::MissingProducer
        | RunError::StaleContext { .. }
        | RunError::InvalidContract { .. }
        | RunError::InvalidReference { .. }
        | RunError::InputArity { .. }
        | RunError::ValueProof { .. }
        | RunError::MissingMember { .. }
        | RunError::IncompatibleDeclaration { .. }
        | RunError::MissingIntrinsic { .. }
        | RunError::IncompatibleIntrinsic { .. }
        | RunError::UnsupportedTransport { .. }
        | RunError::Incomplete { .. }
        | RunError::InvalidOffer { .. }
        | RunError::DuplicateOffer { .. }
        | RunError::InvalidCall
        | RunError::AlreadyDispatched
        | RunError::InvalidReply
        | RunError::InvalidWithdrawal
        | RunError::RunPaused
        | RunError::LimitExceeded { .. } => error,
    }
}

impl<'handler, H, R> CheckedMachine<'handler, H, R> {
    /// Step the begun run to its next stop from its current state. An owed
    /// Host call is reported again, from its retained Request, until replied.
    ///
    /// # Errors
    /// `InvalidCall` if no run can stop, or `InvalidContract` if the machine
    /// emits a host call for which admission selected no handler. A machine
    /// set by [`Self::at_call`] looks for the handler in [`Self::dispatch`].
    pub fn next_stop(
        &mut self,
        limits: super::RunLimits,
    ) -> Result<Stop, RunError> {
        let meter = RunMeter::new(limits);
        if self.data_entry {
            let stop = super::machine::take_retained_data(&mut self.machine)
                .ok_or(RunError::InvalidCall)?;
            let Stop::Done(result) = &stop else {
                return Err(RunError::InvalidCall);
            };
            self.terminal = result
                .as_ref()
                .ok()
                .map(super::super::transfer::Terminal::new);
            self.data_entry = false;
            if let Some(installed) = &mut self.installed {
                installed.root = None;
            }
            return Ok(stop);
        }
        if let Some(owed) = &self.owed {
            if super::machine::waiting(&self.machine) {
                return Ok(Stop::Request(owed.request.clone()));
            }
            self.owed = None;
        }
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        if !super::machine::stop_ready(&self.machine) {
            return Err(RunError::InvalidCall);
        }
        lookup(&meter, installed.hosts.len(), installed.deferred.len())?;
        self.spent(&meter);
        let stop = self.machine.next_stop();
        if let Stop::Done(result) = &stop {
            self.terminal = result
                .as_ref()
                .ok()
                .map(super::super::transfer::Terminal::new);
        }
        let Stop::Request(request) = &stop else {
            if matches!(stop, Stop::Done(_)) {
                let installed =
                    self.installed.as_mut().ok_or(RunError::InvalidCall)?;
                installed.facts = None;
                installed.root = None;
            }
            return Ok(stop);
        };
        let at = Locator {
            span: super::machine::pending_site(&self.machine)
                .unwrap_or_default(),
            ..Locator::default()
        };
        let Request::Call { declaration, .. } = request else {
            return Err(RunError::InvalidContract { at });
        };
        let selector = installed
            .hosts
            .iter()
            .rev()
            .find(|(original, _)| original == declaration)
            .map(|(_, bound)| *bound);
        if selector.is_none() && !self.at_call {
            return Err(RunError::InvalidContract { at });
        }
        let deferred = installed
            .deferred
            .iter()
            .filter(|obligation| obligation.declaration == *declaration)
            .copied()
            .collect();
        self.requests += 1;
        self.owed = Some(OwedCall {
            ordinary_reply: self.machine.ordinary_resources,
            call: CallId {
                machine: Rc::clone(&self.identity),
                run: installed.run,
                request: self.requests,
                offers: installed.epoch,
            },
            request: request.clone(),
            declaration: *declaration,
            offers: Rc::clone(&installed.offers),
            selector,
            deferred,
            dispatched: false,
        });
        Ok(stop)
    }

    /// The retained owed call `call` names, if it is this machine's current
    /// one.
    pub(super) fn current(
        &self,
        call: &CallId,
    ) -> Result<&OwedCall<'handler, H, R>, RunError> {
        let waiting = super::machine::waiting(&self.machine);
        self.owed
            .as_ref()
            .filter(|owed| waiting && owed.call == *call)
            .ok_or(RunError::InvalidCall)
    }

    /// Invoke the owed call's original bound handler exactly once, after the
    /// pure gate: a current call, not yet dispatched, whose deferred generic
    /// transports fit the actual arguments. Grants stay the handler's policy.
    ///
    /// # Errors
    /// `InvalidCall` without an owed call, `AlreadyDispatched` on a repeat,
    /// `UnsupportedTransport` for an actual non-scalar deferred transport.
    /// On a machine set by [`Self::at_call`] also `MissingMember` and
    /// `IncompatibleDeclaration`. No handler runs on any refusal, and the
    /// call stays waiting.
    pub fn dispatch(
        &mut self,
        host: &mut H,
        limits: super::RunLimits,
    ) -> Result<Dispatched<R>, RunError> {
        let (call, result) = self.hand_out(limits, |offer, host_call| {
            offer.invoke(host, host_call)
        })?;
        Ok(Dispatched { call, result })
    }

    /// Take the owed call to answer it without its handler, as with a reply
    /// recorded in an earlier run or one a person gives. The call counts as
    /// dispatched and no handler runs. [`Self::answer`] or [`Self::reply`]
    /// takes the id, and the reply is checked as one of a handler.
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
    /// // The host's state counts the runs of the handler.
    /// let age = Offer::new(
    ///     checked.declaration(0).unwrap(),
    ///     Transport::Scalar,
    ///     |asked: &mut u32, _: HostCall<'_>| {
    ///         *asked += 1;
    ///         Reply::Value(Ok(Value::Int(30)))
    ///     },
    /// );
    /// let offers = Rc::new(
    ///     Offers::new(checked, vec![age], OfferLimits::default()).unwrap(),
    /// );
    /// let limits = RunLimits::default();
    /// let mut asked = 0;
    ///
    /// let mut machine = CheckedMachine::new(offers, None);
    /// machine.run(&code, limits).unwrap(); // stops at the call
    /// let kept = machine.checkpoint().unwrap();
    /// let (call, reply) =
    ///     machine.dispatch(&mut asked, limits).unwrap().into_parts();
    /// let end = machine.reply(&call, reply.clone(), limits);
    ///
    /// // Back at the call: the reply is known, so nobody is asked again.
    /// let mut machine = kept.start(None);
    /// let call = machine.take_call(limits).unwrap();
    /// assert_eq!(
    ///     machine.dispatch(&mut asked, limits).err(),
    ///     Some(RunError::AlreadyDispatched),
    /// );
    /// assert_eq!(machine.reply(&call, reply, limits), end);
    /// assert_eq!(end, Ok(Outcome::Done(Ok(Value::Int(31)))));
    /// assert_eq!(asked, 1);
    /// ```
    ///
    /// # Errors
    /// The refusals of [`Self::dispatch`], that of a member with no offer
    /// included. The call stays waiting.
    pub fn take_call(
        &mut self,
        limits: super::RunLimits,
    ) -> Result<CallId, RunError> {
        let (call, ()) = self.hand_out(limits, |_, _| ())?;
        Ok(call)
    }

    /// Check the owed call as [`Self::dispatch`] says, mark it dispatched
    /// and pass it with its offer to `take`.
    fn hand_out<T>(
        &mut self,
        limits: super::RunLimits,
        take: impl FnOnce(&Offer<'handler, H, R>, HostCall<'_>) -> T,
    ) -> Result<(CallId, T), RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        self.find_offer(&meter)?;
        let waiting = super::machine::waiting(&self.machine);
        let owed = self
            .owed
            .as_mut()
            .filter(|_| waiting)
            .ok_or(RunError::InvalidCall)?;
        if owed.dispatched {
            return Err(RunError::AlreadyDispatched);
        }
        let site = super::machine::pending_site(&self.machine)
            .ok_or(RunError::InvalidCall)?;
        let at = Locator {
            span: site,
            ..Locator::default()
        };
        let Request::Call {
            arguments,
            environment,
            ..
        } = &owed.request
        else {
            return Err(RunError::InvalidCall);
        };
        for obligation in &owed.deferred {
            meter.work(1)?;
            if !super::machine::pending_scalar(
                &self.machine,
                arguments,
                obligation.place.parameter(),
            ) {
                return Err(RunError::UnsupportedTransport {
                    required: obligation.required,
                    at,
                });
            }
        }
        let (parameters, result, meanings) =
            super::machine::pending_shape(&self.machine)
                .ok_or(RunError::InvalidContract { at })?;
        let offers = Rc::clone(&owed.offers);
        let selector = owed.selector.ok_or(RunError::InvalidContract { at })?;
        let offer = offers
            .offer(selector, &meter)?
            .ok_or(RunError::InvalidContract { at })?;
        // With a proof this is known for the whole run, or not at all.
        owed.ordinary_reply |=
            self.at_call && offer.transport() == Transport::Data;
        let program = self
            .machine
            .program()
            .ok_or(RunError::InvalidContract { at })?;
        let tables = program.tables.borrow();
        // The frames keep the exact current call node until it is replied.
        let node = match self.machine.frames().last() {
            Some(crate::vm::Frame::Native(frame)) => Some(frame.node),
            Some(crate::vm::Frame::Body(frame)) => program
                .bodies
                .get(frame.body)
                .and_then(|body| body.blocks.get(frame.block))
                .and_then(|block| block.nodes.last().copied()),
            None => None,
        };
        let namespace = node
            .and_then(|node| tables.nodes.get(node))
            .map(|node| node.namespace)
            .ok_or(RunError::InvalidContract { at })?;
        // Marked before `take` has it: no path can run a handler twice.
        owed.dispatched = true;
        let owed = &*owed;
        let machine = &self.machine;
        // Projections borrow the frozen expectation and pay the dispatch
        // meter; the mutating, fuel-charging legacy projection is not used.
        let mut project = |path: &[crate::value::resource::ResourceStep]| {
            if path.is_empty() {
                machine.pending_resource_type()
            } else {
                super::machine::pending_projection(
                    machine,
                    path,
                    Rc::clone(&meter),
                )
            }
        };
        let result = take(
            offer,
            HostCall {
                declaration: owed.declaration,
                selector,
                site,
                namespace,
                tables: &tables,
                arguments,
                environment,
                parameters,
                result,
                meanings,
                project: &mut project,
            },
        );
        drop(tables);
        let call = owed.call.clone();
        self.spent(&meter);
        Ok((call, result))
    }

    /// Look up the offer of an owed call whose member the run was not proved
    /// for, and keep it with its transport checks for this call and for the
    /// later calls of the member. Nothing is kept on a refusal.
    fn find_offer(&mut self, meter: &Rc<RunMeter>) -> Result<(), RunError> {
        let waiting = super::machine::waiting(&self.machine);
        let owed = self
            .owed
            .as_mut()
            .filter(|owed| waiting && owed.selector.is_none());
        let (Some(owed), Some(installed)) = (owed, self.installed.as_mut())
        else {
            return Ok(());
        };
        let at = Locator {
            span: super::machine::pending_site(&self.machine)
                .unwrap_or_default(),
            ..Locator::default()
        };
        let declaration = owed.declaration;
        let (required, selector, scalar) = Self::selector_at_call(
            &owed.offers,
            &installed.catalog,
            declaration,
            at,
            meter,
        )?;
        let mut deferred = Vec::new();
        // A place declared with one type is settled by this call; one of a
        // type parameter is checked at each.
        let mut open = Vec::new();
        if scalar {
            let (parameters, _, _) =
                super::machine::pending_shape(&self.machine)
                    .ok_or(RunError::InvalidContract { at })?;
            let mut declared = &installed
                .catalog
                .checked_declarations
                .members()
                .get(required)
                .ok_or(RunError::InvalidContract { at })?
                .scheme
                .ty;
            let places = (0..parameters.len())
                .map(TransportPlace::Parameter)
                .chain(core::iter::once(TransportPlace::Result));
            for place in places {
                meter.edges(1)?;
                let check = Deferred {
                    declaration,
                    place,
                    required,
                };
                deferred.push(check);
                let ty = match (place, declared) {
                    (
                        TransportPlace::Parameter(_),
                        Type::Function { parameter, result },
                    ) => {
                        declared = result;
                        parameter
                    }
                    _ => declared,
                };
                if !matches!(ty, Type::Unit | Type::Named { .. }) {
                    open.push(check);
                }
            }
        }
        // A call that waited while the offers were replaced keeps its own;
        // later calls of the member use the new ones.
        if Rc::ptr_eq(&owed.offers, &installed.offers) {
            meter.edges(1)?;
            installed.hosts.push((declaration, selector));
            installed.deferred.append(&mut open);
        }
        owed.selector = Some(selector);
        owed.deferred = deferred;
        Ok(())
    }

    /// Check a reply without consuming it (C8). The call must be current
    /// and dispatched. A value must fit the frozen result shape and domain.
    /// Check every callable the reply carries against the current offers.
    /// The machine stays unchanged on refusal.
    fn preflight(
        &self,
        call: &CallId,
        reply: &Reply,
        joining: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<ReplyPlan>, RunError> {
        if !self.current(call)?.dispatched {
            return Err(RunError::InvalidCall);
        }
        let value = match reply {
            Reply::File(_) => return Err(RunError::InvalidReply),
            // A Host failure is an ordinary runtime Fault at the call.
            Reply::Value(Err(_)) => return Ok(None),
            Reply::Value(Ok(value)) => value,
        };
        if !super::machine::pending_result_fits(&self.machine, value, meter)? {
            return Err(RunError::InvalidReply);
        }

        if !self.reply_has_callable(call, value, meter)? {
            // Its statically known transport was admitted with the run.
            return Ok(None);
        }
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        let at = Locator {
            span: super::machine::pending_site(&self.machine)
                .unwrap_or_default(),
            ..Locator::default()
        };
        let (_, result, _) = super::machine::pending_shape(&self.machine)
            .ok_or(RunError::InvalidContract { at })?;
        // New reply code is gated now, over the current run's own join.
        let prepared = self.prepare_installed(installed, meter)?;
        let roots = super::graph::InputRoots::collect(
            value,
            result,
            &prepared.program().tables.borrow(),
            prepared.prelude(),
            meter,
        )
        .map_err(reply_error)?;
        // New reply code runs after the owed call retires. It therefore
        // uses the current offers even if the call used earlier ones.
        let (hosts, natives, deferred) = self
            .prove(
                &installed.offers,
                &prepared,
                roots,
                (installed.input.as_ref(), installed.facts.as_ref()),
                joining,
                meter,
            )
            .map_err(reply_error)?;
        if self.at_call {
            // Only the proof for replaced offers reads the replies again.
            return Ok(None);
        }
        let mut plan = ReplyPlan {
            hosts: Vec::new(),
            deferred: Vec::new(),
            natives: None,
            root: (value.clone(), result.clone()),
        };

        plan.add_hosts(installed, hosts, at, meter)?;
        plan.add_deferred(installed, deferred, meter)?;
        plan.add_natives(installed, natives, &prepared, meter)?;
        Ok(Some(plan))
    }

    fn reply_has_callable(
        &self,
        call: &CallId,
        value: &Value,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let (mut callable, mut finite) = (false, true);
        let restricted = self.current(call)?.ordinary_reply;
        crate::vm::retained::visit_values(value, meter, |part| {
            if restricted
                && matches!(
                    part,
                    Value::Meaning(_)
                        | Value::Packed(_)
                        | Value::Resource(_)
                        | Value::Function(_)
                )
            {
                return Err(RunError::InvalidReply);
            }
            callable |= matches!(part, Value::Function(_));
            finite &= crate::value::resource::finite(part);
            Ok(())
        })?;
        // As for an input in `InputRoots::collect`.
        if !finite {
            return Err(RunError::InvalidReply);
        }
        Ok(callable)
    }

    /// Accept the reply, retire the owed call and add the selectors and
    /// transport checks for the new code to the current run.
    fn commit(&mut self, reply: Reply, plan: Option<ReplyPlan>) {
        if let (Some(plan), Some(installed)) = (plan, self.installed.as_mut()) {
            installed.hosts.extend(plan.hosts);
            installed.deferred.extend(plan.deferred);
            installed.replies.push(plan.root);
            if let Some((selected, table)) = plan.natives {
                installed.natives = selected;
                super::machine::install_native_table(&mut self.machine, table);
            }
        }
        self.owed = None;
        self.machine.answer(reply);
        if super::machine::idle(&self.machine) {
            if let Some(installed) = &mut self.installed {
                installed.facts = None;
            }
        }
    }

    /// Reply to the dispatched call `call` and stop: the next `next_stop`
    /// continues from the delivered value.
    ///
    /// # Errors
    /// `InvalidCall` for a stale, foreign, undispatched or already replied
    /// call; `InvalidReply` for a reply of the wrong kind, shape or domain;
    /// the admission refusals of a callable the reply carries. Every refusal
    /// leaves the waiting call, the owed call, the offers and fuel intact.
    pub fn answer(
        &mut self,
        call: &CallId,
        reply: Reply,
        limits: super::RunLimits,
    ) -> Result<(), RunError> {
        let plan = match joined_or_apart(|joining| {
            let meter = Rc::new(RunMeter::new(limits));
            let plan = self.preflight(call, &reply, joining, &meter)?;
            self.spent(&meter);
            Ok(plan)
        }) {
            Ok(plan) => plan,
            Err(error) => return Err(refused(reply, error)),
        };
        self.commit(reply, plan);
        Ok(())
    }

    /// Reply to the dispatched call `call`, then run on to the next Host
    /// request or the end of the run.
    ///
    /// # Errors
    /// As [`Self::answer`] before the reply is accepted; afterwards, the
    /// refusals of `next_stop`. An accepted reply is never rolled back.
    pub fn reply(
        &mut self,
        call: &CallId,
        reply: Reply,
        limits: super::RunLimits,
    ) -> Result<Outcome<Result<Value, crate::vm::Fault>>, RunError> {
        let plan = match joined_or_apart(|joining| {
            self.preflight_step(call, &reply, limits, joining)
        }) {
            Ok(plan) => plan,
            Err(error) => return Err(refused(reply, error)),
        };
        self.commit(reply, plan);
        self.advance(limits)
    }

    /// Check a reply as [`Self::preflight`] does, and the next step's lookup.
    fn preflight_step(
        &self,
        call: &CallId,
        reply: &Reply,
        limits: super::RunLimits,
        joining: bool,
    ) -> Result<Option<ReplyPlan>, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        let plan = self.preflight(call, reply, joining, &meter)?;
        self.spent(&meter);
        // The next step pays for handler lookup on a fresh meter (C9).
        // Checking the reply need not cover that cost. Reserve it now so a
        // refusal leaves the reply unconsumed.
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        let added = plan
            .as_ref()
            .map_or((0, 0), |plan| (plan.hosts.len(), plan.deferred.len()));
        let step = RunMeter::new(limits);
        lookup(
            &step,
            installed.hosts.len() + added.0,
            installed.deferred.len() + added.1,
        )?;
        self.spent(&step);
        Ok(plan)
    }

    /// Run `code` after the complete admission gate of [`Self::begin`] to
    /// its first Host request or its end.
    ///
    /// As for `begin`, a line refused here stays published in its
    /// [`CheckedSession`]; the caller withdraws it with
    /// [`CheckedSession::withdraw`].
    ///
    /// [`CheckedSession`]: super::super::CheckedSession
    /// [`CheckedSession::withdraw`]: super::super::CheckedSession::withdraw
    ///
    /// # Errors
    /// The refusals of `begin`, before any effect, with the old Machine
    /// untouched; afterwards, the refusals of `next_stop`.
    pub fn run(
        &mut self,
        code: &Executable,
        limits: super::RunLimits,
    ) -> Result<Outcome<Result<Value, crate::vm::Fault>>, RunError> {
        // For each host selector and deferred transport check, `begin`
        // charged an edge and its work. These charges cover each step's
        // lookup on every counter, so a run admitted by `begin` stays
        // within the same lookup limits after installation.
        self.begin(code, limits)?;
        self.advance(limits)
    }

    /// Run `code` applied to `input` after the complete admission gate of
    /// [`Self::begin_with_input`] to its first Host request or its end.
    ///
    /// # Errors
    /// As [`Self::run`], with the input refusals of `begin_with_input`.
    pub fn run_with_input(
        &mut self,
        code: &Executable,
        input: Value,
        limits: super::RunLimits,
    ) -> Result<Outcome<Result<Value, crate::vm::Fault>>, RunError> {
        self.begin_with_input(code, input, limits)?;
        self.advance(limits)
    }

    /// Run `code` applied to host input that `read` supplies only once
    /// the run can take it (C8): first the pure gate of code, input arity
    /// and the graph (for a text or bytes spot, applied to an empty input
    /// of that kind, which carries no code); then `read` is
    /// called exactly once with the spot's [`InputDescriptor`]; then the
    /// complete gate of [`Self::run_with_input`] proves the actual value
    /// against the current source and offers and commits the run.
    ///
    /// A run whose last line takes no input is [`Self::run`], and `read`
    /// is never called. A withdrawal of the line while `read` runs is
    /// seen by the final gate; a line checked meanwhile gives this run
    /// nothing.
    ///
    /// # Errors
    /// `Refused` with the refusals of `run_with_input` (`InputArity` for
    /// more than one spot), before `read` is called or after it; `Reader`
    /// with `read`'s own error. Every refusal and reader error leaves the
    /// Machine, its waiting call, module inits and the Host untouched; the
    /// input `read` consumed is not rolled back.
    pub fn run_with_input_from<E>(
        &mut self,
        code: &Executable,
        limits: super::RunLimits,
        read: impl FnOnce(InputDescriptor) -> Result<Value, E>,
    ) -> Result<Outcome<Result<Value, crate::vm::Fault>>, AcquireError<E>> {
        let Some(descriptor) = self.input_gate(code, limits)? else {
            return Ok(self.run(code, limits)?);
        };
        let input = read(descriptor).map_err(AcquireError::Reader)?;
        Ok(self.run_with_input(code, input, limits)?)
    }

    /// End the run in progress without invoking the Host or undoing any
    /// effect. The owed call, dispatched or not, is dropped: its `CallId`
    /// is stale from now on, and a late reply to it is `InvalidCall`. The
    /// machine is no longer paused, so a checked withdrawal is accepted.
    /// Globals, module initializations, lines, charges, offers and
    /// installed code all stay unchanged.
    ///
    /// Returns true when a run was abandoned. False, as for the ordinary
    /// Machine, leaves an already queued terminal stop intact; consume it
    /// with `next_stop`.
    pub fn abandon(&mut self) -> bool {
        self.owed = None;
        if let Some(installed) = &mut self.installed {
            installed.facts = None;
            installed.root = None;
        }
        self.machine.abandon()
    }

    /// Step to the next Host request or the end of the run.
    pub(in super::super) fn advance(
        &mut self,
        limits: super::RunLimits,
    ) -> Result<Outcome<Result<Value, crate::vm::Fault>>, RunError> {
        loop {
            match self.next_stop(limits)? {
                Stop::Request(request) => return Ok(Outcome::Request(request)),
                Stop::Done(result) => return Ok(Outcome::Done(result)),
                Stop::Before(_) | Stop::After(..) => {}
            }
        }
    }
}

/// Let the value of a refused reply go without a deep stack.
fn refused(reply: Reply, error: RunError) -> RunError {
    if let Reply::Value(Ok(value)) = reply {
        value.release();
    }
    error
}

/// Charge for looking up handlers and deferred transport checks before
/// the step runs. A later refusal would lose the request it emits.
fn lookup(
    meter: &RunMeter,
    hosts: usize,
    deferred: usize,
) -> Result<(), RunError> {
    let count = |items: usize| {
        u64::try_from(items).map_err(|_| meter.refuse(super::RunBound::Work))
    };
    meter.work(count(hosts)?)?;
    meter.work(count(deferred)?)?;
    meter.edges(deferred)?;
    Ok(())
}

/// The selectors, checks, natives and live root an accepted reply adds.
struct ReplyPlan {
    hosts: Vec<(usize, usize)>,
    deferred: Vec<Deferred>,
    natives: Option<(Vec<usize>, Rc<crate::vm::Natives>)>,
    /// The reply value and its owed result type, kept as a live root.
    root: (Value, crate::hir::Type),
}

impl ReplyPlan {
    fn add_hosts<H, R>(
        &mut self,
        installed: &Installed<'_, H, R>,
        hosts: Vec<(usize, usize)>,
        at: Locator,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        for (declaration, selector) in hosts {
            meter.work(
                u64::try_from(installed.hosts.len())
                    .map_err(|_| meter.refuse(super::RunBound::Work))?,
            )?;
            let prior = installed
                .hosts
                .iter()
                .find(|(original, _)| *original == declaration);
            match prior {
                Some((_, prior)) if *prior != selector => {
                    return Err(RunError::InvalidContract { at });
                }
                Some(_) => {}
                None => {
                    meter.edges(1)?;
                    self.hosts.push((declaration, selector));
                }
            }
        }
        Ok(())
    }

    fn add_deferred<H, R>(
        &mut self,
        installed: &Installed<'_, H, R>,
        deferred: Vec<Deferred>,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        for obligation in deferred {
            meter.work(1)?;
            let known = installed.deferred.iter().any(|prior| {
                (prior.declaration, prior.place, prior.required)
                    == (
                        obligation.declaration,
                        obligation.place,
                        obligation.required,
                    )
            });
            if !known {
                meter.edges(1)?;
                self.deferred.push(obligation);
            }
        }
        Ok(())
    }

    fn add_natives<H, R>(
        &mut self,
        installed: &Installed<'_, H, R>,
        natives: Vec<usize>,
        prepared: &super::machine::PreparedProgram,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let mut selected = installed.natives.clone();
        for declaration in natives {
            meter.work(
                u64::try_from(selected.len())
                    .map_err(|_| meter.refuse(super::RunBound::Work))?,
            )?;
            if !selected.contains(&declaration) {
                meter.edges(1)?;
                selected.push(declaration);
            }
        }
        if selected.len() > installed.natives.len() {
            let table = super::machine::checked_native_table(
                &prepared.program().tables.borrow(),
                &selected,
                meter,
            )?;
            self.natives = Some((selected, table));
        }
        Ok(())
    }
}
