//! Admission and Host call dispatch for runs executed by an external engine.

use super::{
    CheckedMachine, Executable, RetainedEntry, RunError, RunMeter, Value,
};
use crate::{
    admit::{AcquireError, HostCall, InputDescriptor},
    meter::Locator,
};
use alloc::{rc::Rc, vec::Vec};

/// One Host call an external engine reached while running the program of
/// [`CheckedMachine::external_program`], for
/// [`CheckedMachine::dispatch_external`].
///
/// `declaration` and `node` name the call; dispatch refuses a pair the
/// admitted program does not contain. `parameters` are the call's
/// instantiated parameter types as the engine knows them (empty when it
/// knows only the result). `result` must be the site's own result type:
/// the type of the terminator's destination local with `meanings`, the
/// calling frame's witnesses, in place of its body's hidden parameters;
/// dispatch refuses any other. The engine checks the reply against
/// `result` itself.
#[non_exhaustive]
#[derive(Clone, Copy)]
pub struct ExternalCall<'call> {
    pub declaration: usize,
    /// The IR node of the call terminator.
    pub node: usize,
    pub arguments: &'call [Value],
    pub environment: &'call [(usize, Value)],
    pub parameters: &'call [crate::hir::Type],
    pub result: &'call crate::hir::Type,
    /// The calling frame's witnesses, in the order of its body's hidden
    /// parameters (empty for a frame without any).
    pub meanings: &'call [crate::hir::Type],
}
impl<'call> ExternalCall<'call> {
    #[must_use]
    pub const fn new(
        declaration: usize,
        node: usize,
        arguments: &'call [Value],
        environment: &'call [(usize, Value)],
        parameters: &'call [crate::hir::Type],
        result: &'call crate::hir::Type,
        meanings: &'call [crate::hir::Type],
    ) -> Self {
        Self {
            declaration,
            node,
            arguments,
            environment,
            parameters,
            result,
            meanings,
        }
    }
}

impl<H, R> CheckedMachine<'_, H, R> {
    /// Admit `code` for an external engine, in the order of
    /// [`Self::begin_with_input_from`] (the pure gate, then at most one
    /// `read`, then the complete gate), and install it without running it:
    /// the engine runs [`Self::external_program`] and hands each Host call
    /// it reaches to [`Self::dispatch_external`]. Returns the input `read`
    /// supplied, for the engine to apply; `None` when the last line takes
    /// no input.
    ///
    /// # Errors
    /// As [`Self::begin_with_input_from`]; every refusal precedes any
    /// install, and no handler runs here. `InvalidCall` on a machine set by
    /// [`Self::at_call`]: the engine needs the offers a proof finds.
    pub fn begin_external<E>(
        &mut self,
        code: &Executable,
        limits: super::RunLimits,
        read: impl FnOnce(InputDescriptor) -> Result<Value, E>,
    ) -> Result<Option<Value>, AcquireError<E>> {
        if self.at_call {
            return Err(RunError::InvalidCall.into());
        }
        let input = match self.input_gate(code, limits)? {
            Some(descriptor) => {
                Some(read(descriptor).map_err(AcquireError::Reader)?)
            }
            None => None,
        };
        let mut input = input.map(RetainedEntry);
        let value = input.as_ref().map(|input| input.0.clone());
        self.enter(code, value, limits, true)?;
        Ok(input.as_mut().map(RetainedEntry::take))
    }

    /// The program [`Self::begin_external`] installed, body for body as
    /// admitted; `None` without an external run.
    #[must_use]
    pub fn external_program(&self) -> Option<&crate::mir::Program> {
        self.installed.as_ref()?.external.as_ref()?;
        self.machine.program()
    }

    /// Invoke the admitted handler for one Host call of the external run,
    /// once per call the engine reaches: `call` must name a direct call
    /// node of an admitted Host declaration in [`Self::external_program`],
    /// and its deferred generic transports must fit the actual arguments.
    /// Resource witnesses are projected from `call.result` on this call's
    /// meter, charged per projection. Grants stay the handler's policy.
    ///
    /// # Errors
    /// `InvalidCall` without an external run, for a declaration or node
    /// the admitted program does not pair, or for a `result` other than
    /// the site's own under `meanings`; `UnsupportedTransport` for an
    /// actual non-scalar deferred transport; a limit refusal. No handler
    /// runs on any refusal.
    pub fn dispatch_external(
        &self,
        host: &mut H,
        call: ExternalCall<'_>,
        limits: super::RunLimits,
    ) -> Result<R, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        let sites = installed.external.as_ref().ok_or(RunError::InvalidCall)?;
        let program = self.machine.program().ok_or(RunError::InvalidCall)?;
        meter.work(
            u64::try_from(sites.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        let site = sites
            .iter()
            .find(|site| {
                (site.node, site.declaration) == (call.node, call.declaration)
            })
            .ok_or(RunError::InvalidCall)?;
        let selector = site.selector;
        // The engine cannot choose the result type a handler issues or a
        // projection prices: it must be the site's own.
        let result = super::machine::external_site_result(
            program,
            (site.body, site.dest),
            call.meanings,
            &meter,
        )
        .map_err(|_| {
            meter
                .exhausted()
                .map_or(RunError::InvalidCall, RunError::from)
        })?;
        let result = crate::hir::owned::Forest(result.into_iter().collect());
        if !result.0.first().is_some_and(|result| {
            crate::hir::owned::type_equal(result, call.result)
        }) {
            return Err(RunError::InvalidCall);
        }
        let tables = program.tables.borrow();
        let (namespace, site) = tables
            .nodes
            .get(call.node)
            .map(|node| (node.namespace, node.span))
            .ok_or(RunError::InvalidCall)?;
        let at = Locator {
            span: site,
            ..Locator::default()
        };
        for obligation in &installed.deferred {
            meter.work(1)?;
            if obligation.declaration != call.declaration {
                continue;
            }
            if !super::machine::scalar_transport(
                &self.machine,
                call.arguments,
                call.parameters,
                call.result,
                obligation.place.parameter(),
            ) {
                return Err(RunError::UnsupportedTransport {
                    required: obligation.required,
                    at,
                });
            }
        }
        let offer = installed
            .offers
            .offer(selector, &meter)?
            .ok_or(RunError::InvalidContract { at })?;
        let machine = &self.machine;
        let mut project = |path: &[crate::value::resource::ResourceStep]| {
            super::machine::external_projection(
                machine,
                call.result,
                path,
                &meter,
            )
        };
        let reply = offer.invoke(
            host,
            HostCall {
                declaration: call.declaration,
                selector,
                site,
                namespace,
                tables: &tables,
                arguments: call.arguments,
                environment: call.environment,
                parameters: call.parameters,
                result: call.result,
                // The callee's selected witnesses, which the VM's checked
                // call shape carries, are not the engine's to name.
                meanings: &[],
                project: &mut project,
            },
        );
        drop(tables);
        self.spent(&meter);
        Ok(reply)
    }
}

/// One direct call site of an admitted Host declaration in an external run.
pub(super) struct ExternalSite {
    /// The IR node of the call terminator.
    node: usize,
    declaration: usize,
    selector: usize,
    /// The body of the block and the terminator's destination local, whose
    /// type is the call's result type.
    body: usize,
    dest: usize,
}

/// Each block of `program` whose terminator calls an admitted Host
/// declaration directly.
pub(super) fn external_sites(
    program: &crate::mir::Program,
    hosts: &[(usize, usize)],
    meter: &RunMeter,
) -> Result<Vec<ExternalSite>, RunError> {
    let mut sites = Vec::new();
    let blocks = program.bodies.iter().enumerate().flat_map(|(body, code)| {
        code.blocks.iter().map(move |block| (body, block))
    });
    for (body, block) in blocks {
        meter.work(1)?;
        let crate::mir::Terminator::Call {
            callee:
                crate::mir::Callee::Host(declaration)
                | crate::mir::Callee::Native(declaration),
            dest,
            ..
        } = &block.terminator
        else {
            continue;
        };
        let Some(node) = block.nodes.last() else {
            continue;
        };
        meter.work(
            u64::try_from(hosts.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        if let Some((_, selector)) =
            hosts.iter().find(|(admitted, _)| admitted == declaration)
        {
            meter.edges(1)?;
            sites.push(ExternalSite {
                node: *node,
                declaration: *declaration,
                selector: *selector,
                body,
                dest: *dest,
            });
        }
    }
    Ok(sites)
}
