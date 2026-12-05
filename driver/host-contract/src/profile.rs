//! Immutable binding of source selectors to the actual dispatch closures.
use super::{ProfileLimits, RunError};
use crate::infer::catalog::{Interface, ProviderMember};
use crate::meter::RunMeter;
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
    /// The handler returns only scalar, record and container data. The reply
    /// gate checks this policy before committing a reply to a standalone run.
    Data,
}

type Handler<'binding, H, R> =
    dyn for<'call> Fn(&mut H, Invocation<'call>) -> R + 'binding;
type Projection<'call> =
    dyn FnMut(&[ResourceStep]) -> Result<ResourceType, ResourceError> + 'call;

/// The actual call's current argument/result/witness projection.
///
/// Its fields are hidden from the documentation and are outside the supported
/// API. They are public only so that `fipe-admit` can build an invocation
/// across the package boundary. Their visibility is to be narrowed in 0.2.6.
/// In supported code, a handler receives an invocation only from the checked
/// machine's dispatch.
pub struct Invocation<'call> {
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
impl Invocation<'_> {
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

/// One handler, built for exactly one [`ProviderMember`].
///
/// It records that member's full declared contract, so [`Profile::new`]
/// places it only where the profile's interface has the same member with
/// the same contract.
pub struct Entry<'binding, H, R> {
    member: ProviderMember,
    transport: Transport,
    handler: Box<Handler<'binding, H, R>>,
}
impl<'binding, H, R> Entry<'binding, H, R> {
    pub fn new(
        member: ProviderMember,
        transport: Transport,
        handler: impl for<'call> Fn(&mut H, Invocation<'call>) -> R + 'binding,
    ) -> Self {
        Self {
            member,
            transport,
            handler: Box::new(handler),
        }
    }
    /// The member's selector in the interface it was built for.
    #[must_use]
    pub const fn selector(&self) -> usize {
        self.member.selector()
    }
    #[must_use]
    pub const fn transport(&self) -> Transport {
        self.transport
    }
    #[doc(hidden)]
    pub fn invoke(&self, host: &mut H, invocation: Invocation<'_>) -> R {
        (self.handler)(host, invocation)
    }
}

/// Membership proof and dispatch use the same immutable entry table.
/// A binding may borrow a specific native Provider and its code owner.
pub struct Profile<'binding, H, R> {
    pub(crate) interface: Interface,
    entries: Vec<Entry<'binding, H, R>>,
}
impl<'binding, H, R> Profile<'binding, H, R> {
    /// A profile binding each entry to the provider member of `interface`
    /// it was built for.
    ///
    /// # Errors
    ///
    /// `InvalidProfile` when the member at an entry's selector in
    /// `interface` is not a host provider, or is not the member the entry
    /// was built for with the same declared contract, ranges and `where`
    /// refinements included; `DuplicateEntry` when two entries share a
    /// selector; or a limit error when the entries exceed `limits`.
    pub fn new(
        interface: Interface,
        entries: Vec<Entry<'binding, H, R>>,
        limits: ProfileLimits,
    ) -> Result<Self, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        meter.nodes(entries.len())?;
        meter.edges(entries.len())?;
        for (position, entry) in entries.iter().enumerate() {
            meter.members(1)?;
            let selector = entry.selector();
            let invalid = || RunError::InvalidProfile { selector };
            let member = interface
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
            // required member to its profile selector.
            match crate::infer::interface::corresponding(
                &interface,
                &entry.member.contract,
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
                _ => {
                    return Err(meter
                        .exhausted()
                        .map_or_else(invalid, Into::into))
                }
            }
            for prior in &entries[..position] {
                meter.work(1)?;
                if prior.selector() == selector {
                    return Err(RunError::DuplicateEntry { selector });
                }
            }
        }
        Ok(Self { interface, entries })
    }
    #[doc(hidden)]
    pub fn entry(
        &self,
        selector: usize,
        meter: &RunMeter,
    ) -> Result<Option<&Entry<'binding, H, R>>, RunError> {
        for entry in &self.entries {
            meter.work(1)?;
            if entry.selector() == selector {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }
    #[doc(hidden)]
    pub fn data_bindings(
        &self,
        hosts: &[(usize, usize)],
        meter: &RunMeter,
    ) -> Result<bool, RunError> {
        for (_, selector) in hosts {
            if self
                .entry(*selector, meter)?
                .is_none_or(|entry| entry.transport() == Transport::Value)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    #[must_use]
    pub const fn interface(&self) -> &Interface {
        &self.interface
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

/// An owner-bound run/request/profile epoch.
///
/// Its fields are hidden from the documentation and are outside the supported
/// API. They are public only so that `fipe-admit` can issue ids across the
/// package boundary. Their visibility is to be narrowed in 0.2.6.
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
    pub profile: u64,
}
impl PartialEq for CallId {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.machine, &other.machine)
            && self.run == other.run
            && self.request == other.request
            && self.profile == other.profile
    }
}
impl Eq for CallId {}
