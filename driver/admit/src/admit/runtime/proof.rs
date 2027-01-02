#![deny(clippy::wildcard_enum_match_arm)]

//! Proving join coverage, retained roots and the Host and native calls reachable from a run.

use super::{
    graph::{Call, Trace},
    machine::PreparedProgram,
};
use super::{
    Catalog, CheckedMachine, Deferred, Offers, RunError, RunMeter,
    TransportPlace, Value,
};
use crate::{
    hir::Tables, meter::Locator, typed::contract::host::HostTables,
    vm::shape::InvocationShape,
};
use alloc::{rc::Rc, vec::Vec};

mod packed_rows;

/// Admitted host selectors, reachable natives and deferred transport checks.
pub(super) type Proved = (Vec<(usize, usize)>, Vec<usize>, Vec<Deferred>);
#[derive(Clone, Copy)]
pub(super) struct RetainedProof<'a> {
    pub(super) coverage: Option<&'a super::super::transfer::source::Coverage>,
    pub(super) target: &'a Catalog,
}

/// Trace and check with the calls of a recursion joined; if that refuses,
/// once more without joining, charged as if the first had not been made.
///
/// Joining ends the trace of a recursion, but it no longer tells which values
/// came together in one round. It can so refuse a run that a trace of each
/// call apart admits. Each of the two is a whole proof, and nothing of the
/// first is used by the second.
///
/// # Errors
/// The second refusal if it names a member nobody offers, else the first.
pub(super) fn joined_or_apart<T>(
    meter: &RunMeter,
    mut proof: impl FnMut(bool) -> Result<T, RunError>,
) -> Result<T, RunError> {
    #[cfg(test)]
    if let Some(joining) = super::test_host::ONLY.with(core::cell::Cell::get) {
        return proof(joining);
    }
    meter.attempt(|| proof(true)).or_else(|first| {
        // A limit that only the second one reached is not the refusal shown,
        // so it must not stay on the meter: a transfer reports that first.
        let apart = if matches!(first, RunError::LimitExceeded { .. }) {
            proof(false)
        } else {
            meter.attempt(|| proof(false))
        };
        apart.map_err(|second| {
            if matches!(second, RunError::MissingMember { .. }) {
                second
            } else {
                first
            }
        })
    })
}

impl<'handler, H, R> CheckedMachine<'handler, H, R> {
    /// Same-producer joins cannot widen a frozen imported environment.
    fn check_join_coverage(
        &self,
        prepared: &super::machine::PreparedProgram,
        trace: &super::graph::Trace<'_>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let Some(coverage) = self
            .installed
            .as_ref()
            .filter(|installed| prepared.same_producer(&installed.code))
            .and_then(|installed| installed.coverage.as_ref())
        else {
            return Ok(());
        };
        let program = prepared.program();
        let mut bodies = Vec::new();
        meter.edges(trace.contexts.len())?;
        bodies.extend(trace.contexts.iter().map(|context| context.body));
        let references = super::machine::program_generation_references(
            program,
            prepared.shapes(),
            &bodies,
            super::machine::ReferenceOrigins::Bodies(prepared.owners()),
            prepared.target_catalog(),
            meter,
        )?;
        super::machine::transfer_check_coverage(
            program,
            &references,
            coverage,
            meter,
        )
    }

    /// The checks of a run from main that need no trace: the parts of the
    /// callable `roots`, and the generations of what main refers to, which
    /// are returned for the trace.
    fn check_entry(
        prepared: &PreparedProgram,
        roots: &mut super::graph::InputRoots<'_>,
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<(usize, usize)>, RunError> {
        let program = prepared.program();
        roots.closure_parts(
            program,
            prepared.shapes(),
            prepared.prelude(),
            meter,
        )?;
        super::machine::program_generation_references(
            program,
            prepared.shapes(),
            &[program.main],
            super::machine::ReferenceOrigins::Bodies(prepared.owners()),
            prepared.target_catalog(),
            meter,
        )
        .map_err(internal_value)
    }

    /// The checks of [`Self::check_entry`] for a retained run, which has no
    /// main: the generations are of what the `roots` and the pending module
    /// inits refer to. Those bodies are added to `bodies`.
    fn check_retained(
        &self,
        prepared: &PreparedProgram,
        roots: &mut super::graph::InputRoots<'_>,
        target: &Catalog,
        bodies: &mut Vec<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<(usize, usize)>, RunError> {
        let program = prepared.program();
        roots.closure_parts(
            program,
            prepared.shapes(),
            prepared.prelude(),
            meter,
        )?;
        for root in &roots.callables {
            meter.work(1)?;
            if let Value::Function(function) = root.value {
                meter.edges(1)?;
                bodies.push(function.body);
            }
        }
        prepared.visit_entries(&self.machine, meter, |body, _| {
            meter.edges(1)?;
            bodies.push(body);
            Ok(())
        })?;
        super::machine::program_generation_references(
            program,
            prepared.shapes(),
            bodies,
            super::machine::ReferenceOrigins::Bodies(prepared.owners()),
            target,
            meter,
        )
    }

    /// What a run starts with whose host calls are looked up as it reaches
    /// them: the Prelude natives, and no host member yet.
    fn unproved(
        prepared: &PreparedProgram,
        meter: &Rc<RunMeter>,
    ) -> Result<Proved, RunError> {
        let mut natives = Vec::new();
        let tables = prepared.program().tables.borrow();
        Self::collect_natives(prepared, &tables, &mut natives, meter)?;
        Ok((Vec::new(), natives, Vec::new()))
    }

    /// Make the checks that need no trace, then trace the complete graph from
    /// the prepared entries and the roots, and bind every reached requirement.
    /// A machine set by [`Self::at_call`] makes the checks only.
    pub(super) fn prove<'a>(
        &'a self,
        offers: &Offers<'handler, H, R>,
        prepared: &'a super::machine::PreparedProgram,
        mut roots: super::graph::InputRoots<'a>,
        input: Option<&'a Value>,
        facts: Option<&Rc<super::graph::EntryFacts>>,
        meter: &Rc<RunMeter>,
    ) -> Result<Proved, RunError> {
        #[cfg(test)]
        super::test_host::PROOFS.with(|proofs| proofs.set(proofs.get() + 1));
        if let Some(installed) = self
            .installed
            .as_ref()
            .filter(|installed| prepared.retained() && installed.root.is_some())
        {
            let root = &installed.root.as_ref().expect("retained entry").0;
            roots.callables.extend(
                super::graph::InputRoots::retained(
                    root,
                    &prepared.program().tables.borrow(),
                    meter,
                )?
                .callables,
            );
            return self.prove_retained(
                offers,
                prepared,
                roots,
                Some((root, input)),
                RetainedProof {
                    coverage: installed.coverage.as_deref(),
                    target: prepared.target_catalog(),
                },
                meter,
            );
        }
        let program = prepared.program();
        let references = Self::check_entry(prepared, &mut roots, meter)?;
        if self.at_call {
            return Self::unproved(prepared, meter);
        }
        joined_or_apart(meter, |joining| {
            let trace = roots.calls_applied(
                prepared,
                &references,
                &self.machine,
                (input, facts),
                joining,
                meter,
            )?;
            self.check_join_coverage(prepared, &trace, meter)?;
            let proved_calls =
                Self::prove_calls(offers, prepared, &trace, meter)?;
            // A definite refusal above wins; otherwise an unmodeled walk refuses
            // here, before any caller can install or run the plan.
            if let Some(at) = trace.first_incomplete(program, meter)? {
                return Err(RunError::Incomplete { at });
            }
            Self::prove_rows(
                offers,
                prepared,
                &trace,
                &self.machine,
                proved_calls,
                meter,
            )
        })
        .map_err(internal_value)
    }

    pub(super) fn prove_retained<'a>(
        &'a self,
        offers: &Offers<'handler, H, R>,
        prepared: &'a super::machine::PreparedProgram,
        mut roots: super::graph::InputRoots<'a>,
        entry: Option<(&'a Value, Option<&'a Value>)>,
        proof: RetainedProof<'_>,
        meter: &Rc<RunMeter>,
    ) -> Result<Proved, RunError> {
        use super::machine::{
            program_generation_references, transfer_check_coverage,
            ReferenceOrigins,
        };
        let program = prepared.program();
        let mut bodies = Vec::new();
        let references = self.check_retained(
            prepared,
            &mut roots,
            proof.target,
            &mut bodies,
            meter,
        )?;
        if self.at_call {
            return Self::unproved(prepared, meter);
        }
        joined_or_apart(meter, |joining| {
            let mut bodies = bodies.clone();
            let trace = roots.calls_root(
                prepared,
                &references,
                &self.machine,
                entry,
                joining,
                meter,
            )?;
            for context in &trace.contexts {
                meter.edges(1)?;
                bodies.push(context.body);
            }
            let references = program_generation_references(
                program,
                prepared.shapes(),
                &bodies,
                ReferenceOrigins::Bodies(prepared.owners()),
                proof.target,
                meter,
            )?;
            if let Some(coverage) = proof.coverage {
                transfer_check_coverage(program, &references, coverage, meter)?;
            }
            let proved_calls =
                Self::prove_calls(offers, prepared, &trace, meter)?;
            let incomplete = if entry.is_some() {
                trace.first_incomplete(program, meter)?
            } else {
                trace.first_incomplete_staged(program, meter)?
            };
            if let Some(at) = incomplete {
                return Err(RunError::Incomplete { at });
            }
            Self::prove_rows(
                offers,
                prepared,
                &trace,
                &self.machine,
                proved_calls,
                meter,
            )
        })
    }
}

/// A value of the program itself that does not fit is no fault of the input.
const fn internal_value(error: RunError) -> RunError {
    match error {
        RunError::InputMismatch { at }
        | RunError::InvalidInputReference { at } => RunError::ValueProof { at },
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

pub(super) struct DeferredTransport<'trace> {
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "only tests read which trace call an obligation borrows"
        )
    )]
    pub(super) call: &'trace super::graph::Call,
    pub(super) place: TransportPlace,
    declaration: usize,
    required: usize,
}
pub(super) struct ProvedCalls<'trace> {
    pub(super) hosts: Vec<(usize, usize)>,
    pub(super) natives: Vec<usize>,
    // These borrow the actual proof owner; they are not a run permission.
    pub(super) deferred: Vec<DeferredTransport<'trace>>,
}

impl<'handler, H, R> CheckedMachine<'handler, H, R> {
    pub(super) fn prove_calls<'trace>(
        offers: &Offers<'handler, H, R>,
        prepared: &super::machine::PreparedProgram,
        trace: &'trace super::graph::Trace<'_>,
        meter: &Rc<RunMeter>,
    ) -> Result<ProvedCalls<'trace>, RunError> {
        let program = prepared.program();
        let tables = program.tables.borrow();
        meter.nodes(3)?;
        let mut result = ProvedCalls {
            hosts: Vec::new(),
            natives: Vec::new(),
            deferred: Vec::new(),
        };
        let count = trace
            .calls
            .len()
            .checked_add(trace.default_operations())
            .ok_or_else(|| meter.refuse(super::RunBound::Work))?;
        for operation in 0..count {
            meter.work(1)?;
            let (call_index, selected) = if operation < trace.calls.len() {
                (operation, None)
            } else {
                let Some((call, declaration, shape)) = trace
                    .default_operation(operation - trace.calls.len(), meter)?
                else {
                    continue;
                };
                (call, Some((declaration, shape)))
            };
            let call = &trace.calls[call_index];
            let shape = selected
                .map_or_else(|| call.shape.as_ref(), |(_, shape)| shape);
            let at = Locator {
                body: Some(call.site.0),
                block: Some(call.site.1),
                ..Locator::default()
            };

            let Some((declaration, catalog)) = call_target(
                prepared,
                trace,
                call_index,
                selected.map(|(decl, _)| decl),
                at,
                meter,
            )?
            else {
                continue;
            };
            let invalid = || RunError::InvalidContract { at };
            let original =
                tables.declarations.get(declaration).ok_or_else(invalid)?;
            let intrinsic =
                Some(original.namespace) == tables.prelude_namespace;
            if intrinsic {
                result.add_intrinsic(
                    catalog,
                    declaration,
                    prepared,
                    at,
                    meter,
                )?;
                continue;
            }
            let required = if selected.is_some() {
                default_selector(&tables, catalog, declaration, at, meter)?
            } else {
                direct_selector(
                    program,
                    &tables,
                    catalog,
                    call.site,
                    declaration,
                    at,
                    meter,
                )?
            };
            let (selector, scalar) =
                Self::offered_selector(offers, catalog, required, at, meter)?;
            if scalar {
                result.check_scalar(
                    call,
                    shape,
                    prepared,
                    (declaration, required),
                    at,
                    meter,
                )?;
            }
            result.add_host(declaration, selector, at, meter)?;
        }
        Self::valid_natives(
            prepared,
            trace,
            &tables,
            &mut result.natives,
            meter,
        )?;
        Ok(result)
    }

    /// The member that a call of `declaration` requires, the selector of its
    /// offer and whether that offer carries scalars only.
    pub(super) fn selector_at_call(
        offers: &Offers<'handler, H, R>,
        catalog: &Catalog,
        declaration: usize,
        at: Locator,
        meter: &Rc<RunMeter>,
    ) -> Result<(usize, usize, bool), RunError> {
        let tables = catalog.tables.borrow();
        let required =
            default_selector(&tables, catalog, declaration, at, meter)?;
        let (selector, scalar) =
            Self::offered_selector(offers, catalog, required, at, meter)?;
        Ok((required, selector, scalar))
    }

    fn offered_selector(
        offers: &Offers<'handler, H, R>,
        catalog: &Catalog,
        required: usize,
        at: Locator,
        meter: &Rc<RunMeter>,
    ) -> Result<(usize, bool), RunError> {
        let invalid = || RunError::InvalidContract { at };
        let target = offers.checked_declarations();
        let selector =
            catalog.offered(target, required, meter).map_err(|error| {
                if let Some(bound) = meter.exhausted() {
                    return RunError::LimitExceeded { bound, at };
                }
                match error {
                    super::Error::MissingMember { .. } => {
                        RunError::MissingMember { required, at }
                    }
                    super::Error::IncompatibleDeclaration { .. } => {
                        RunError::IncompatibleDeclaration { required, at }
                    }
                    super::Error::InvalidContract { .. }
                    | super::Error::InvalidMember { .. }
                    | super::Error::LimitExceeded { .. } => invalid(),
                }
            })?;
        let offer = offers
            .offer(selector, meter)?
            .ok_or(RunError::MissingMember { required, at })?;
        Ok((
            selector,
            offer.transport() == super::offers::Transport::Scalar,
        ))
    }

    /// Add every other valid Prelude native to the traced ones. A walk by
    /// tag (a packed payload's `show`, `eq` or `cmp`) selects a primitive
    /// row at run time by whether its native is installed, so the install
    /// cannot depend on which calls the trace saw. A declaration that fails
    /// correspondence or names no native stays uninstalled; a traced use of
    /// one was already refused above. When it is a row of a member some
    /// traced call walks by tag, that walk would route to it and fault, so
    /// the run is refused here, at that call, with its typed error.
    pub(super) fn valid_natives(
        prepared: &super::machine::PreparedProgram,
        trace: &super::graph::Trace<'_>,
        tables: &crate::hir::Tables,
        natives: &mut Vec<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let skipped = Self::collect_natives(prepared, tables, natives, meter)?;
        if skipped.is_empty() {
            return Ok(());
        }
        for (declaration, at) in
            Self::routed_rows(prepared.program(), trace, tables, meter)?
        {
            meter.work(
                u64::try_from(skipped.len())
                    .map_err(|_| meter.refuse(super::RunBound::Work))?,
            )?;
            if skipped.contains(&declaration) {
                prepared.target_catalog().prove_intrinsic(
                    declaration,
                    prepared.intrinsics(),
                    meter,
                    at,
                )?;
                return Err(RunError::MissingIntrinsic { declaration, at });
            }
        }
        Ok(())
    }

    /// Add to `natives` every valid Prelude native it lacks, and return the
    /// Prelude declarations that stay uninstalled.
    fn collect_natives(
        prepared: &super::machine::PreparedProgram,
        tables: &crate::hir::Tables,
        natives: &mut Vec<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<usize>, RunError> {
        meter.nodes(tables.declarations.len())?;
        let mut installed = alloc::vec![false; tables.declarations.len()];
        for &declaration in natives.iter() {
            meter.work(1)?;
            if let Some(seen) = installed.get_mut(declaration) {
                *seen = true;
            }
        }
        let mut skipped = Vec::new();
        for (declaration, original) in tables.declarations.iter().enumerate() {
            meter.work(1)?;
            if installed[declaration]
                || Some(original.namespace) != tables.prelude_namespace
            {
                continue;
            }
            let proved = prepared.target_catalog().prove_intrinsic(
                declaration,
                prepared.intrinsics(),
                meter,
                Locator::default(),
            );
            if let Err(error) = proved {
                if meter.exhausted().is_some() {
                    return Err(error);
                }
                meter.edges(1)?;
                skipped.push(declaration);
                continue;
            }
            let valid =
                super::machine::has_checked_native(tables, declaration, meter)?;
            meter.edges(1)?;
            if valid {
                natives.push(declaration);
            } else {
                skipped.push(declaration);
            }
        }
        Ok(skipped)
    }

    /// The declared rows of the members the traced calls walk by tag, each
    /// with the first such call: per member, not per walked type.
    fn routed_rows(
        program: &crate::mir::Program,
        trace: &super::graph::Trace<'_>,
        tables: &crate::hir::Tables,
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<(usize, Locator)>, RunError> {
        let members = super::machine::routed_members(tables, meter)?;
        let mut reached = [None; 8];
        for call in &trace.calls {
            meter.work(1)?;
            let at = Locator {
                body: Some(call.site.0),
                block: Some(call.site.1),
                ..Locator::default()
            };
            let Some(crate::mir::Terminator::Call { callee, .. }) = program
                .bodies
                .get(call.site.0)
                .and_then(|body| body.blocks.get(call.site.1))
                .map(|block| &block.terminator)
            else {
                return Err(RunError::InvalidContract { at });
            };
            let labels = super::machine::walked_labels(
                program,
                callee,
                &call.shape,
                meter,
            )?;
            for (slot, member) in reached.iter_mut().zip(members) {
                meter.work(1)?;
                let Some(member) = member else { continue };
                let dispatch = tables
                    .dispatch
                    .get(member)
                    .ok_or(RunError::InvalidContract { at })?;
                if slot.is_none()
                    && (matches!(callee, crate::mir::Callee::Dispatch { member: own, .. } if *own == member)
                        || labels.contains(&dispatch.label.as_str()))
                {
                    *slot = Some(at);
                }
            }
        }
        let mut rows = Vec::new();
        for (at, member) in reached.into_iter().zip(members) {
            let (Some(at), Some(member)) = (at, member) else {
                continue;
            };
            for row in &tables.dispatch[member].rows {
                meter.work(1)?;
                if let crate::hir::Implementation::Declared(declaration) =
                    row.target
                {
                    meter.edges(1)?;
                    rows.push((declaration, at));
                }
            }
        }
        Ok(rows)
    }
}

fn call_target<'a>(
    prepared: &'a PreparedProgram,
    trace: &Trace<'_>,
    call_index: usize,
    selected: Option<usize>,
    at: Locator,
    meter: &Rc<RunMeter>,
) -> Result<Option<(usize, &'a Catalog)>, RunError> {
    let call = &trace.calls[call_index];
    let program = prepared.program();
    let invalid = || RunError::InvalidContract { at };
    let block = program
        .bodies
        .get(call.site.0)
        .and_then(|body| body.blocks.get(call.site.1))
        .ok_or_else(invalid)?;
    let crate::mir::Terminator::Call { callee, .. } = &block.terminator else {
        return Err(invalid());
    };
    let (declaration, catalog) = match callee {
        crate::mir::Callee::Host(declaration)
        | crate::mir::Callee::Native(declaration)
            if selected.is_none() =>
        {
            (
                *declaration,
                prepared
                    .owners()
                    .get(call.site.0)
                    .ok_or_else(invalid)?
                    .as_ref(),
            )
        }
        crate::mir::Callee::Derived {
            kind: crate::hir::Derived::Default,
            ..
        } => {
            let Some(declaration) = selected else {
                return Ok(None);
            };
            (declaration, prepared.target_catalog())
        }
        // A `Self.x` row the VM selects by its witness meaning runs
        // its native; install it like a direct native call.
        crate::mir::Callee::Dispatch { .. } if selected.is_none() => {
            let Some(declaration) =
                trace.meaning_intrinsic(program, call_index, meter)?
            else {
                return Ok(None);
            };
            (declaration, prepared.target_catalog())
        }
        crate::mir::Callee::Body(_)
        | crate::mir::Callee::Native(_)
        | crate::mir::Callee::Host(_)
        | crate::mir::Callee::Derived { .. }
        | crate::mir::Callee::Dispatch { .. }
        | crate::mir::Callee::Value(_) => return Ok(None),
    };
    Ok(Some((declaration, catalog)))
}

fn default_selector(
    tables: &Tables,
    catalog: &Catalog,
    declaration: usize,
    at: Locator,
    meter: &Rc<RunMeter>,
) -> Result<usize, RunError> {
    let invalid = || RunError::InvalidContract { at };
    let mut selector = None;
    for target in &HostTables::read(&tables.host).targets {
        meter.work(1)?;
        if !matches!(target.target, crate::hir::Implementation::Declared(index) if index == declaration)
        {
            continue;
        }
        for (index, candidate) in
            catalog.checked_declarations.members().iter().enumerate()
        {
            meter.work(1)?;
            if candidate.member.declaration == target.site
                && same_origin(&candidate.member.origin, &target.origin, meter)?
            {
                if selector.is_some_and(|prior| prior != index) {
                    return Err(invalid());
                }
                selector = Some(index);
            }
        }
    }
    selector.ok_or_else(invalid)
}

fn direct_selector(
    program: &crate::mir::Program,
    tables: &Tables,
    catalog: &Catalog,
    site: (usize, usize),
    declaration: usize,
    at: Locator,
    meter: &Rc<RunMeter>,
) -> Result<usize, RunError> {
    let invalid = || RunError::InvalidContract { at };
    let (_, source) = super::machine::call_contract(program, site, meter)?
        .ok_or_else(invalid)?;
    let mut authentic = false;
    for target in &HostTables::read(&tables.host).targets {
        meter.work(1)?;
        if target.site == source.member.declaration
            && same_origin(&target.origin, &source.member.origin, meter)?
        {
            if !matches!(target.target, crate::hir::Implementation::Declared(index) if index == declaration)
            {
                return Err(invalid());
            }
            authentic = true;
        }
    }
    if !authentic {
        return Err(invalid());
    }
    source_selector(&catalog.checked_declarations, source, meter, at)
}

impl<'trace> ProvedCalls<'trace> {
    fn add_intrinsic(
        &mut self,
        catalog: &Catalog,
        declaration: usize,
        prepared: &PreparedProgram,
        at: Locator,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        catalog.prove_intrinsic(
            declaration,
            prepared.intrinsics(),
            meter,
            at,
        )?;
        meter.work(
            u64::try_from(self.natives.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        if !self.natives.contains(&declaration) {
            meter.edges(1)?;
            self.natives.push(declaration);
        }
        Ok(())
    }

    fn check_scalar(
        &mut self,
        call: &'trace Call,
        shape: &InvocationShape,
        prepared: &PreparedProgram,
        (declaration, required): (usize, usize),
        at: Locator,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        for (position, ty) in shape
            .parameters()
            .iter()
            .chain(core::iter::once(shape.result()))
            .enumerate()
        {
            meter.nodes(1)?;
            meter.work(1)?;
            if open_type(ty) {
                meter.nodes(1)?;
                meter.edges(1)?;
                let place = if position == shape.parameters().len() {
                    TransportPlace::Result
                } else {
                    TransportPlace::Parameter(position)
                };
                self.deferred.push(DeferredTransport {
                    call,
                    place,
                    declaration,
                    required,
                });
            } else if !scalar_type(ty, prepared.prelude()) {
                return Err(RunError::UnsupportedTransport { required, at });
            }
        }
        Ok(())
    }

    fn add_host(
        &mut self,
        declaration: usize,
        selector: usize,
        at: Locator,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        meter.work(
            u64::try_from(self.hosts.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        if let Some((_, prior)) = self
            .hosts
            .iter()
            .find(|(original, _)| *original == declaration)
        {
            if *prior != selector {
                return Err(RunError::InvalidContract { at });
            }
        } else {
            meter.edges(1)?;
            self.hosts.push((declaration, selector));
        }
        Ok(())
    }
}

/// Whether the call's own types decide the transport of a place of type
/// `ty`, when it is made.
const fn open_type(ty: &crate::hir::Type) -> bool {
    matches!(
        ty,
        crate::hir::Type::Parameter(_) | crate::hir::Type::Session(_)
    )
}

fn scalar_type(ty: &crate::hir::Type, prelude: &crate::value::Prelude) -> bool {
    matches!(ty, crate::hir::Type::Unit)
        || matches!(ty, crate::hir::Type::Meaning {index, arguments}
            if arguments.is_empty() && [prelude.bool, prelude.integer, prelude.f32, prelude.f64, prelude.string].contains(&Some(*index)))
}

fn same_origin(
    left: &crate::resolve::Origin,
    right: &crate::resolve::Origin,
    meter: &RunMeter,
) -> Result<bool, RunError> {
    const fn bytes(origin: &crate::resolve::Origin) -> usize {
        match origin {
            crate::resolve::Origin::Host(name)
            | crate::resolve::Origin::File(name) => name.len(),
            crate::resolve::Origin::This
            | crate::resolve::Origin::Prelude
            | crate::resolve::Origin::Commands
            | crate::resolve::Origin::Line(_) => 0,
        }
    }
    let length = bytes(left)
        .checked_add(bytes(right))
        .ok_or_else(|| meter.refuse(super::RunBound::Work))?;
    meter.work(
        u64::try_from(length)
            .map_err(|_| meter.refuse(super::RunBound::Work))?,
    )?;
    Ok(left == right)
}

pub(super) fn source_selector(
    checked_declarations: &crate::infer::catalog::CheckedDeclarations,
    source: &super::SourceContract,
    meter: &RunMeter,
    at: Locator,
) -> Result<usize, RunError> {
    let mut selected = None;
    for (index, candidate) in checked_declarations.members().iter().enumerate()
    {
        meter.work(1)?;
        if candidate.member.declaration == source.member.declaration
            && same_origin(
                &candidate.member.origin,
                &source.member.origin,
                meter,
            )?
            && selected.replace(index).is_some()
        {
            return Err(RunError::InvalidContract { at });
        }
    }
    selected.ok_or(RunError::InvalidContract { at })
}
