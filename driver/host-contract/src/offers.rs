#![deny(clippy::wildcard_enum_match_arm)]

//! Offers associate source selectors with the handlers used at dispatch.
use super::{OfferLimits, RunError};
use crate::infer::catalog::{CheckedDeclaration, CheckedDeclarations};
use crate::meter::{declarations::Error, RunMeter};
use crate::{
    hir,
    token::Span,
    value::{
        resource::{ResourceError, ResourceStep, ResourceType},
        Value,
    },
};
use alloc::{boxed::Box, rc::Rc, vec::Vec};

/// A closed Core transport policy, independent of grants and service availability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Transport {
    Value,
    Scalar,
    /// The handler returns only scalar, record and container data. With a
    /// proof, a reply is checked for this only in a run that gets the lower
    /// resource price; on a machine set by `CheckedMachine::at_call`, always.
    Data,
}

type Handler<'handler, H, R> =
    dyn for<'call> Fn(&mut H, HostCall<'call>) -> R + 'handler;
type Projection<'call> =
    dyn FnMut(&[ResourceStep]) -> Result<ResourceType, ResourceError> + 'call;

/// A handler's view of a host call, including its arguments, result type
/// and the resource types it can project from the pending result.
///
/// A handler receives this value when the checked machine dispatches
/// the call. The fields are public so that `fipe-admit` can construct it
/// across the crate boundary. They are hidden from the documentation and
/// outside the supported API. Their visibility will narrow in 0.2.7.
pub struct HostCall<'call> {
    #[doc(hidden)]
    pub declaration: usize,
    #[doc(hidden)]
    pub selector: usize,
    #[doc(hidden)]
    pub site: Span,
    #[doc(hidden)]
    pub namespace: usize,
    #[doc(hidden)]
    pub tables: &'call hir::Tables,
    #[doc(hidden)]
    pub arguments: &'call [Value],
    #[doc(hidden)]
    pub environment: &'call [(usize, Value)],
    #[doc(hidden)]
    pub parameters: &'call [hir::Type],
    #[doc(hidden)]
    pub result: &'call hir::Type,
    #[doc(hidden)]
    pub meanings: &'call [hir::Type],
    #[doc(hidden)]
    pub project: &'call mut Projection<'call>,
}
impl HostCall<'_> {
    #[must_use]
    pub const fn declaration(&self) -> usize {
        self.declaration
    }
    #[must_use]
    pub const fn selector(&self) -> usize {
        self.selector
    }
    #[must_use]
    pub const fn site(&self) -> Span {
        self.site
    }
    /// The namespace of the call site, by index into the tables'
    /// namespaces: `main`, a file module's stem, or a session line.
    #[must_use]
    pub const fn namespace(&self) -> usize {
        self.namespace
    }
    /// The run's tables, borrowed for this call only: Prelude meanings,
    /// declarations, keys and records a reply is built from.
    #[must_use]
    pub const fn tables(&self) -> &hir::Tables {
        self.tables
    }
    #[must_use]
    pub const fn arguments(&self) -> &[Value] {
        self.arguments
    }
    #[must_use]
    pub const fn environment(&self) -> &[(usize, Value)] {
        self.environment
    }
    #[must_use]
    pub const fn parameters(&self) -> &[hir::Type] {
        self.parameters
    }
    #[must_use]
    pub const fn result(&self) -> &hir::Type {
        self.result
    }
    #[must_use]
    pub const fn meanings(&self) -> &[hir::Type] {
        self.meanings
    }
    /// The resource type the pending call's result owes.
    ///
    /// # Errors
    ///
    /// A [`ResourceError`] when the result holds no single concrete resource
    /// or projecting it exceeds its budget.
    pub fn pending_resource_type(
        &mut self,
    ) -> Result<ResourceType, ResourceError> {
        (self.project)(&[])
    }
    /// The resource type at `path` inside the pending call's result.
    ///
    /// # Errors
    ///
    /// A [`ResourceError`] when `path` is invalid, names no single concrete
    /// resource, or projecting it exceeds its budget.
    pub fn pending_resource_type_at(
        &mut self,
        path: &[ResourceStep],
    ) -> Result<ResourceType, ResourceError> {
        (self.project)(path)
    }
}

/// A handler and the [`CheckedDeclaration`] it serves.
///
/// [`Offers::new`] uses the full declared contract to check that the
/// same member occupies this selector in the checked declarations.
pub struct Offer<'handler, H, R> {
    member: CheckedDeclaration,
    transport: Transport,
    handler: Box<Handler<'handler, H, R>>,
}
impl<'handler, H, R> Offer<'handler, H, R> {
    pub fn new(
        member: CheckedDeclaration,
        transport: Transport,
        handler: impl for<'call> Fn(&mut H, HostCall<'call>) -> R + 'handler,
    ) -> Self {
        Self {
            member,
            transport,
            handler: Box::new(handler),
        }
    }
    /// The member's selector in the original checked declarations.
    #[must_use]
    pub const fn selector(&self) -> usize {
        self.member.selector()
    }
    #[must_use]
    pub const fn transport(&self) -> Transport {
        self.transport
    }
    #[doc(hidden)]
    pub fn invoke(&self, host: &mut H, host_call: HostCall<'_>) -> R {
        (self.handler)(host, host_call)
    }
}

/// Admission and dispatch use the same immutable set of offers.
/// A handler may borrow a specific native provider and its code owner.
pub struct Offers<'handler, H, R> {
    pub(crate) checked_declarations: CheckedDeclarations,
    offer_rows: Vec<Offer<'handler, H, R>>,
    /// For each selector of `checked_declarations`, the row of its offer.
    rows: Vec<Option<usize>>,
}
impl<'handler, H, R> Offers<'handler, H, R> {
    /// Build the host's offers. Each selector and full declared contract in
    /// `offer_rows` must match `checked_declarations`.
    ///
    /// # Errors
    ///
    /// `InvalidOffer` if a selector fails to identify the same external
    /// declaration of a host or `commands` module, including its ranges and
    /// `where` refinements. Two offers with the same selector give
    /// `DuplicateOffer`. Exceeding `limits` gives a limit error.
    pub fn new(
        checked_declarations: CheckedDeclarations,
        offer_rows: Vec<Offer<'handler, H, R>>,
        limits: OfferLimits,
    ) -> Result<Self, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        meter.nodes(offer_rows.len())?;
        meter.edges(offer_rows.len())?;
        let mut rows = alloc::vec![None; checked_declarations.members().len()];
        for (position, offer) in offer_rows.iter().enumerate() {
            meter.members(1)?;
            let selector = offer.selector();
            let invalid = || RunError::InvalidOffer { selector };
            let member = checked_declarations
                .members()
                .get(selector)
                .filter(|source| source.member.provider)
                .ok_or_else(invalid)?;
            if !matches!(
                member.member.origin,
                crate::resolve::Origin::Host(_)
                    | crate::resolve::Origin::Commands
            ) {
                return Err(invalid());
            }
            // The same complete source comparison dispatch uses to map a
            // required member to its offer selector.
            match crate::infer::declarations::corresponding(
                &checked_declarations,
                &offer.member.contract,
                0,
                super::Limits {
                    modules: usize::MAX,
                    members: usize::MAX,
                    nodes: usize::MAX,
                    work: u64::MAX,
                },
                Rc::clone(&meter),
            ) {
                Ok(found) if found == selector => {}
                Ok(_)
                | Err(
                    Error::MissingMember { .. }
                    | Error::IncompatibleDeclaration { .. }
                    | Error::InvalidContract { .. }
                    | Error::InvalidMember { .. }
                    | Error::LimitExceeded { .. },
                ) => {
                    return Err(meter
                        .exhausted()
                        .map_or_else(invalid, Into::into))
                }
            }
            // One unit for each offer before this one, up to one for the
            // same member.
            let prior = rows[selector].replace(position);
            meter.work(prior.map_or(position, |prior| prior + 1) as u64)?;
            if prior.is_some() {
                return Err(RunError::DuplicateOffer { selector });
            }
        }
        Ok(Self {
            checked_declarations,
            offer_rows,
            rows,
        })
    }
    /// The offer of the member at `selector`, for one unit of work; none is
    /// charged when nothing is offered.
    #[doc(hidden)]
    pub fn offer(
        &self,
        selector: usize,
        meter: &RunMeter,
    ) -> Result<Option<&Offer<'handler, H, R>>, RunError> {
        if self.offer_rows.is_empty() {
            return Ok(None);
        }
        meter.work(1)?;
        let row = self.rows.get(selector).copied().flatten();
        Ok(row.map(|row| &self.offer_rows[row]))
    }
    #[doc(hidden)]
    pub fn data_handlers(
        &self,
        hosts: &[(usize, usize)],
        meter: &RunMeter,
    ) -> Result<bool, RunError> {
        for (_, selector) in hosts {
            if self
                .offer(*selector, meter)?
                .is_none_or(|offer| offer.transport() == Transport::Value)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    #[must_use]
    pub const fn checked_declarations(&self) -> &CheckedDeclarations {
        &self.checked_declarations
    }
}

/// Actual native results stay owned and are paired with their current call token.
pub struct Dispatched<R> {
    #[doc(hidden)]
    pub call: CallId,
    #[doc(hidden)]
    pub result: R,
}
impl<R> Dispatched<R> {
    #[must_use]
    pub const fn call_id(&self) -> &CallId {
        &self.call
    }
    #[must_use]
    pub const fn result(&self) -> &R {
        &self.result
    }
    #[must_use]
    pub fn into_parts(self) -> (CallId, R) {
        (self.call, self.result)
    }
}

/// Identifies the owner, run, request and epoch of the installed offers.
///
/// Its fields are hidden from the documentation and are outside the supported
/// API. They are public only so that `fipe-admit` can issue ids across the
/// package boundary. Their visibility is to be narrowed in 0.2.7.
/// Supported code obtains a `CallId` only from an issued call.
#[derive(Clone, Debug)]
pub struct CallId {
    #[doc(hidden)]
    pub machine: Rc<()>,
    #[doc(hidden)]
    pub run: u64,
    #[doc(hidden)]
    pub request: u64,
    #[doc(hidden)]
    pub offers: u64,
}
impl PartialEq for CallId {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.machine, &other.machine)
            && self.run == other.run
            && self.request == other.request
            && self.offers == other.offers
    }
}
impl Eq for CallId {}
