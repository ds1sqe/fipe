//! Immutable binding of source selectors to the actual dispatch closures.
use super::{runtime::RunError, Interface, ProfileLimits, RunMeter};
use crate::{
    ir,
    token::Span,
    value::{
        resource::{ResourceError, ResourceStep, ResourceType},
        Value,
    },
};
use alloc::{boxed::Box, rc::Rc, vec::Vec};

/// A closed Core transport policy, independent of grants and service availability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Value,
    Scalar,
}

type Handler<'binding, H, R> =
    dyn for<'call> Fn(&mut H, Invocation<'call>) -> R + 'binding;
type Projection<'call> =
    dyn FnMut(&[ResourceStep]) -> Result<ResourceType, ResourceError> + 'call;

/// The actual call's private, current argument/result/witness projection.
/// A declaration number alone cannot construct an invocation.
pub struct Invocation<'call> {
    pub(crate) declaration: usize,
    pub(crate) selector: usize,
    pub(crate) site: Span,
    pub(crate) namespace: usize,
    pub(crate) tables: &'call ir::Tables,
    pub(crate) arguments: &'call [Value],
    pub(crate) environment: &'call [(usize, Value)],
    pub(crate) parameters: &'call [ir::Type],
    pub(crate) result: &'call ir::Type,
    pub(crate) meanings: &'call [ir::Type],
    pub(crate) project: &'call mut Projection<'call>,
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
    pub const fn tables(&self) -> &ir::Tables {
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
    pub const fn parameters(&self) -> &[ir::Type] {
        self.parameters
    }
    #[must_use]
    pub const fn result(&self) -> &ir::Type {
        self.result
    }
    #[must_use]
    pub const fn meanings(&self) -> &[ir::Type] {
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

pub struct Entry<'binding, H, R> {
    selector: usize,
    transport: Transport,
    handler: Box<Handler<'binding, H, R>>,
}
impl<'binding, H, R> Entry<'binding, H, R> {
    pub fn new(
        selector: usize,
        transport: Transport,
        handler: impl for<'call> Fn(&mut H, Invocation<'call>) -> R + 'binding,
    ) -> Self {
        Self {
            selector,
            transport,
            handler: Box::new(handler),
        }
    }
    #[must_use]
    pub const fn selector(&self) -> usize {
        self.selector
    }
    #[must_use]
    pub const fn transport(&self) -> Transport {
        self.transport
    }
    pub(crate) fn invoke(&self, host: &mut H, invocation: Invocation<'_>) -> R {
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
    /// A profile binding each entry to a provider member of `interface`.
    ///
    /// # Errors
    ///
    /// `InvalidProfile` when an entry's selector is not a host provider
    /// member, `DuplicateEntry` when two entries share a selector, or a
    /// limit error when the entries exceed `limits`.
    pub fn new(
        interface: Interface,
        entries: Vec<Entry<'binding, H, R>>,
        limits: ProfileLimits,
    ) -> Result<Self, RunError> {
        let meter = RunMeter::new(limits);
        meter.nodes(entries.len())?;
        meter.edges(entries.len())?;
        for (position, entry) in entries.iter().enumerate() {
            meter.members(1)?;
            let member = interface
                .members()
                .get(entry.selector)
                .filter(|source| source.member.provider)
                .ok_or(RunError::InvalidProfile {
                    selector: entry.selector,
                })?;
            if !matches!(
                member.member.origin,
                crate::resolve::Origin::Host(_)
                    | crate::resolve::Origin::Commands
            ) {
                return Err(RunError::InvalidProfile {
                    selector: entry.selector,
                });
            }
            for prior in &entries[..position] {
                meter.work(1)?;
                if prior.selector == entry.selector {
                    return Err(RunError::DuplicateEntry {
                        selector: entry.selector,
                    });
                }
            }
        }
        Ok(Self { interface, entries })
    }
    pub(crate) fn entry(
        &self,
        selector: usize,
        meter: &RunMeter,
    ) -> Result<Option<&Entry<'binding, H, R>>, RunError> {
        for entry in &self.entries {
            meter.work(1)?;
            if entry.selector == selector {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }
    #[must_use]
    pub const fn interface(&self) -> &Interface {
        &self.interface
    }
}

/// Actual native results stay owned and are paired with their current call token.
pub struct Dispatched<R> {
    pub(crate) call: CallId,
    pub(crate) result: R,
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

/// An owner-bound run/request/profile epoch, never a public integer permit.
#[derive(Clone, Debug)]
pub struct CallId {
    pub(crate) machine: Rc<()>,
    pub(crate) run: u64,
    pub(crate) request: u64,
    pub(crate) profile: u64,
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
