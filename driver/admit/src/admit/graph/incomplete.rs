//! The trace's verdict: the first live site whose walk the graph does not
//! model.
use super::sites::site_locator;
use super::Trace;
use crate::meter::{Locator, RunError, RunMeter};
use alloc::vec::Vec;

impl Trace<'_> {
    /// The first traced site whose walk the graph does not model: a call
    /// left incomplete, or, for an input run, main's result applied to the
    /// input with an unknown target. Only calls of live contexts count.
    pub(in super::super) fn first_incomplete(
        &self,
        program: &crate::mir::Program,
        meter: &RunMeter,
    ) -> Result<Option<Locator>, RunError> {
        self.first_incomplete_using(program, true, meter)
    }

    /// Staging retains code without granting entry. Selected initializers
    /// still require closed executable contexts before a machine is published.
    pub(in super::super) fn first_incomplete_staged(
        &self,
        program: &crate::mir::Program,
        meter: &RunMeter,
    ) -> Result<Option<Locator>, RunError> {
        self.first_incomplete_using(program, false, meter)
    }

    fn first_incomplete_using(
        &self,
        program: &crate::mir::Program,
        retained_roots: bool,
        meter: &RunMeter,
    ) -> Result<Option<Locator>, RunError> {
        let tables = program.tables.borrow();
        let locate = |body: usize, block: Option<usize>| {
            let node = block.and_then(|block| {
                program.bodies.get(body)?.blocks.get(block)?.nodes.last()
            });
            Locator {
                body: Some(body),
                block,
                node: node.copied(),
                span: node
                    .and_then(|node| tables.nodes.get(*node))
                    .map(|node| node.span)
                    .unwrap_or_default(),
                ..Locator::default()
            }
        };
        // Live code: what the run enters, and what a root's code reaches
        // through the same edges entry follows (traced calls, guard tests,
        // global initializers). Other contexts retain code for its bindings
        // only; whatever runs of it is entered through some traced call.
        meter.nodes(1)?;
        meter.edges(self.contexts.len())?;
        let mut live: Vec<bool> = self
            .contexts
            .iter()
            .map(|context| context.entered_by.is_some())
            .collect();
        for &root in &self.roots {
            meter.work(1)?;
            if retained_roots {
                live[root] = true;
            }
        }
        let mut progress = true;
        while progress {
            progress = false;
            for call in &self.calls {
                meter.work(1)?;
                if !live[call.context] {
                    continue;
                }
                for &target in &call.targets {
                    meter.work(1)?;
                    progress |= !core::mem::replace(&mut live[target], true);
                }
            }
            for &(owner, target) in
                self.guard_entries.iter().chain(&self.global_entries)
            {
                meter.work(1)?;
                if live[owner] {
                    progress |= !core::mem::replace(&mut live[target], true);
                }
            }
        }
        for call in &self.calls {
            meter.work(1)?;
            if live[call.context] && !call.complete {
                return Ok(Some(locate(call.site.0, Some(call.site.1))));
            }
        }
        for &(context, at) in &self.unmodeled {
            meter.work(1)?;
            if live[context] {
                return Ok(Some(at));
            }
        }
        for &(context, site, open) in &self.unadmitted {
            meter.work(1)?;
            if open && live[context] {
                return Ok(Some(site_locator(program, site)));
            }
        }
        if let Some(reader) = self.early_stored_read(retained_roots, meter)? {
            return Ok(Some(locate(self.contexts[reader].body, None)));
        }
        if !self.input_complete {
            return Ok(Some(locate(program.main, None)));
        }
        Ok(None)
    }
}
