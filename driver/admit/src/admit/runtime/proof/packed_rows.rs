#![deny(clippy::wildcard_enum_match_arm)]

//! Proving the declared members that written rows call at packed values.
use super::super::{
    machine, offers::Transport, Catalog, CheckedMachine, Deferred, Offers,
    RunBound, RunError, RunMeter, TransportPlace,
};
use super::{
    default_selector, direct_selector, open_type, scalar_type, PreparedProgram,
    Proved, ProvedCalls, Trace,
};
use crate::{hir::Tables, meter::Locator};
use alloc::{collections::BTreeSet, rc::Rc, vec::Vec};

impl<'handler, H, R> CheckedMachine<'handler, H, R> {
    /// The complete proof: the traced calls, and every declared member a
    /// written row may call where the trace met a packed value.
    pub(super) fn prove_rows(
        offers: &Offers<'handler, H, R>,
        prepared: &PreparedProgram,
        trace: &Trace<'_>,
        state: &crate::vm::Machine,
        mut proved: ProvedCalls<'_>,
        meter: &Rc<RunMeter>,
    ) -> Result<Proved, RunError> {
        let mut deferred: Vec<Deferred> = proved
            .deferred
            .iter()
            .map(|obligation| Deferred {
                declaration: obligation.declaration,
                place: obligation.place,
                required: obligation.required,
            })
            .collect();
        if trace.packed().is_empty() {
            return Ok((proved.hosts, proved.natives, deferred));
        }
        let program = prepared.program();
        let tables = program.tables.borrow();
        meter.edges(trace.contexts.len())?;
        let run: Vec<usize> =
            trace.contexts.iter().map(|context| context.body).collect();
        let calls =
            machine::row_calls(prepared, state, &run, trace.packed(), meter)?;
        meter.edges(trace.calls.len())?;
        let traced: BTreeSet<(usize, usize)> =
            trace.calls.iter().map(|call| call.site).collect();
        // The offers found, by owner catalog and required member: nothing
        // else decides which offer that is.
        let mut found: Vec<FoundOffer<'_>> = Vec::new();
        for call in &calls {
            let declaration = call.declaration;
            let at = Locator {
                body: call.site.map(|site| site.0),
                block: call.site.map(|site| site.1),
                ..Locator::default()
            };
            let invalid = || RunError::InvalidContract { at };
            let original =
                tables.declarations.get(declaration).ok_or_else(invalid)?;
            if Some(original.namespace) == tables.prelude_namespace {
                meter.work(
                    u64::try_from(proved.natives.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                // Every valid prelude native is installed by now.
                if !proved.natives.contains(&declaration) {
                    prepared.target_catalog().prove_intrinsic(
                        declaration,
                        prepared.intrinsics(),
                        meter,
                        at,
                    )?;
                    return Err(RunError::MissingIntrinsic { declaration, at });
                }
                continue;
            }
            // `prove_calls` has proved the contract and the offer of a site the
            // trace calls. What a scalar offer may carry it has checked only
            // for the types of the traced calls, so that check is made below.
            if call.site.is_some_and(|site| traced.contains(&site))
                && !proved.scalar(offers, declaration, at, meter)?
            {
                continue;
            }
            let (required, (selector, scalar)) = Self::call_offer(
                offers, prepared, &tables, call, at, &mut found, meter,
            )?;
            if scalar {
                scalar_types(
                    prepared,
                    &tables,
                    call,
                    (required, at),
                    &mut deferred,
                    meter,
                )?;
            }
            proved.add_host(declaration, selector, at, meter)?;
        }
        Ok((proved.hosts, proved.natives, deferred))
    }

    /// The member that `call` requires and the offer for it, from `found` or
    /// else looked up and added there.
    fn call_offer<'a>(
        offers: &Offers<'handler, H, R>,
        prepared: &'a PreparedProgram,
        tables: &Tables,
        call: &machine::RowCall,
        at: Locator,
        found: &mut Vec<FoundOffer<'a>>,
        meter: &Rc<RunMeter>,
    ) -> Result<(usize, (usize, bool)), RunError> {
        let declaration = call.declaration;
        let (catalog, required) = if let Some(site) = call.site {
            let catalog = prepared
                .owners()
                .get(site.0)
                .ok_or(RunError::InvalidContract { at })?
                .as_ref();
            let required = direct_selector(
                prepared.program(),
                tables,
                catalog,
                site,
                declaration,
                at,
                meter,
            )?;
            (catalog, required)
        } else {
            let catalog = prepared.target_catalog();
            let required =
                default_selector(tables, catalog, declaration, at, meter)?;
            (catalog, required)
        };
        meter.work(
            u64::try_from(found.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        let known = found.iter().find(|(owner, member, _)| {
            core::ptr::eq(*owner, catalog) && *member == required
        });
        if let Some(&(_, _, offer)) = known {
            return Ok((required, offer));
        }
        let offer =
            Self::offered_selector(offers, catalog, required, at, meter)?;
        meter.edges(1)?;
        found.push((catalog, required, offer));
        Ok((required, offer))
    }
}

/// An offer already found: the catalog that owns the call, the member it
/// requires, and the offer's selector and whether it carries scalars only.
type FoundOffer<'a> = (&'a Catalog, usize, (usize, bool));

/// Check that `call` passes and returns only scalars, as the offer for the
/// required member at `at` carries no more. An open type is deferred.
fn scalar_types(
    prepared: &PreparedProgram,
    tables: &Tables,
    call: &machine::RowCall,
    (required, at): (usize, Locator),
    deferred: &mut Vec<Deferred>,
    meter: &RunMeter,
) -> Result<(), RunError> {
    let types = row_call_types(prepared, tables, call, meter)?
        .ok_or(RunError::InvalidContract { at })?;
    let count = types.len();
    for (position, ty) in types.into_iter().enumerate() {
        meter.work(1)?;
        if open_type(ty) {
            meter.edges(1)?;
            let place = if position + 1 == count {
                TransportPlace::Result
            } else {
                TransportPlace::Parameter(position)
            };
            deferred.push(Deferred {
                declaration: call.declaration,
                place,
                required,
            });
        } else if !scalar_type(ty, prepared.prelude()) {
            return Err(RunError::UnsupportedTransport { required, at });
        }
    }
    Ok(())
}

impl ProvedCalls<'_> {
    /// Whether the offer proved for `declaration` carries scalars only.
    fn scalar<H, R>(
        &self,
        offers: &Offers<'_, H, R>,
        declaration: usize,
        at: Locator,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(
            u64::try_from(self.hosts.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        let offer = match self.hosts.iter().find(|host| host.0 == declaration) {
            Some(&(_, selector)) => offers.offer(selector, meter)?,
            None => None,
        };
        let offer = offer.ok_or(RunError::InvalidContract { at })?;
        Ok(offer.transport() == Transport::Scalar)
    }
}

/// The parameter types of a [`machine::RowCall`], then its result, as
/// its code or its row writes them; `None` where the program holds no such
/// call.
fn row_call_types<'a>(
    prepared: &'a PreparedProgram,
    tables: &'a Tables,
    call: &machine::RowCall,
    meter: &RunMeter,
) -> Result<Option<Vec<&'a crate::hir::Type>>, RunError> {
    let program = prepared.program();
    let mut types = Vec::new();
    let Some((body, block)) = call.site else {
        let Some(declared) = tables.declarations.get(call.declaration) else {
            return Ok(None);
        };
        let mut ty = &declared.ty;
        for _ in 0..call.arity {
            let crate::hir::Type::Function { parameter, result } = ty else {
                return Ok(None);
            };
            meter.edges(1)?;
            types.push(parameter.as_ref());
            ty = result;
        }
        meter.edges(1)?;
        types.push(ty);
        return Ok(Some(types));
    };
    let shape = prepared.shapes().get(body).and_then(Option::as_ref);
    let Some(shape) = shape else {
        return Ok(None);
    };
    meter.work(
        u64::try_from(shape.calls.len())
            .map_err(|_| meter.refuse(RunBound::Work))?,
    )?;
    let recorded = shape.calls.iter().find(|call| call.block == block);
    let code = &program.bodies[body];
    let crate::mir::Terminator::Call { dest, .. } =
        &code.blocks[block].terminator
    else {
        return Ok(None);
    };
    let (Some(recorded), Some(result)) = (recorded, code.locals.get(*dest))
    else {
        return Ok(None);
    };
    meter.edges(recorded.parameters.0.len() + 1)?;
    types.extend(&recorded.parameters.0);
    types.push(&result.ty);
    Ok(Some(types))
}
