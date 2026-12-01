mod convert;
mod retained;
mod validate;

use super::{Rc, RunBound, RunMeter};
use crate::vm::resource;

/// Scoped scratch equations for retained callable prototypes. A solution is
/// consistency evidence only; invocation and creator authority stay separate.
#[derive(Clone, Copy)]
pub(super) enum PrototypeNamespace {
    Formal(usize),
    Image(usize),
    Solved,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProofStep {
    Choice(usize),
    Discovering,
    NumericPending,
    Compatible,
    Contradiction,
}
pub struct Prototype<'a> {
    pub(super) subst: crate::types::Subst,
    pub(super) variables:
        alloc::vec::Vec<(usize, bool, usize, bool, crate::types::Var)>,
    pub(super) next_scope: usize,
    pub(super) sessions: alloc::vec::Vec<(usize, bool)>,
    pub(super) retained: alloc::vec::Vec<(*const crate::value::Closure, usize)>,
    pub(super) images: alloc::vec::Vec<(usize, usize, usize)>,
    pub(super) obligations: alloc::vec::Vec<(
        &'a crate::value::Value,
        crate::types::SourceTypes,
        usize,
    )>,
    pub(super) meter: Rc<RunMeter>,
}
impl Prototype<'_> {
    pub(crate) fn new(meter: Rc<RunMeter>) -> Result<Self, RunBound> {
        meter.nodes(7)?;
        Ok(Self {
            subst: crate::types::Subst::default(),
            variables: alloc::vec::Vec::new(),
            next_scope: 1,
            sessions: alloc::vec::Vec::new(),
            retained: alloc::vec::Vec::new(),
            images: alloc::vec::Vec::new(),
            obligations: alloc::vec::Vec::new(),
            meter,
        })
    }
    pub(super) fn replay(
        &mut self,
        operation: impl FnOnce(
            &mut Self,
        )
            -> Result<ProofStep, crate::admission::RunError>,
    ) -> Result<ProofStep, crate::admission::RunError> {
        self.meter.work(6)?;
        let lengths = (
            self.variables.len(),
            self.sessions.len(),
            self.retained.len(),
            self.images.len(),
            self.obligations.len(),
            self.next_scope,
        );
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        let copied = self
            .subst
            .copied_using(&mut crate::types::TypeWork::bounded(&mut charge))
            .map_err(|_| self.limit())?;
        let baseline = core::mem::replace(&mut self.subst, copied);
        let result = operation(self);
        // No early return after entering replay: even exhausted quotas restore
        // the sole baseline and retire all appended owners before the trial.
        let trial = core::mem::replace(&mut self.subst, baseline);
        self.obligations.truncate(lengths.4);
        self.images.truncate(lengths.3);
        self.retained.truncate(lengths.2);
        self.sessions.truncate(lengths.1);
        self.variables.truncate(lengths.0);
        self.next_scope = lengths.5;
        drop(trial);
        result
    }
    pub(super) fn search(
        &mut self,
        mut branch: impl FnMut(
            &mut Self,
            &[usize],
            u64,
            u64,
        )
            -> Result<ProofStep, crate::admission::RunError>,
    ) -> Result<bool, crate::admission::RunError> {
        self.charge(2, 1, 1)?;
        let mut pending = alloc::collections::VecDeque::new();
        pending.push_back((alloc::vec::Vec::new(), 0u64));
        let mut allowance = 1u64;
        while !pending.is_empty() {
            let count = pending.len();
            for _ in 0..count {
                self.meter.work(1)?;
                let (prefix, position) =
                    pending.pop_front().expect("round entry");
                match self.replay(|proof| {
                    branch(proof, &prefix, position, allowance)
                })? {
                    ProofStep::Compatible => return Ok(true),
                    ProofStep::Contradiction => {}
                    ProofStep::Choice(count) => {
                        for choice in 0..count {
                            let extent = prefix
                                .len()
                                .checked_add(1)
                                .ok_or_else(|| self.limit())?;
                            self.charge(
                                1,
                                extent
                                    .checked_add(1)
                                    .ok_or_else(|| self.limit())?,
                                u64::try_from(extent)
                                    .map_err(|_| self.limit())?,
                            )?;
                            let mut child =
                                alloc::vec::Vec::with_capacity(extent);
                            child.extend_from_slice(&prefix);
                            child.push(choice);
                            pending.push_back((child, 0));
                        }
                    }
                    step @ (ProofStep::Discovering
                    | ProofStep::NumericPending) => {
                        let next = if step == ProofStep::NumericPending {
                            position
                                .checked_add(1)
                                .ok_or_else(|| self.limit())?
                        } else {
                            position
                        };
                        // Replayed structural work and numeric prefix scans are paid
                        // again. New choices cannot starve siblings in this round.
                        self.meter.edges(1)?;
                        pending.push_back((prefix, next));
                    }
                }
            }
            allowance = allowance.saturating_mul(2);
        }
        Ok(false)
    }
    pub(super) fn invalid() -> crate::admission::RunError {
        crate::admission::RunError::InvalidInputReference {
            at: crate::admission::Locator::default(),
        }
    }
    pub(super) fn limit(&self) -> crate::admission::RunError {
        self.meter
            .exhausted()
            .unwrap_or_else(|| self.meter.refuse(RunBound::Work))
            .into()
    }
    pub(super) fn charge(
        &self,
        nodes: usize,
        edges: usize,
        work: u64,
    ) -> Result<(), crate::admission::RunError> {
        self.meter
            .reserve(crate::admission::Charges {
                nodes,
                edges,
                work,
                ..Default::default()
            })
            .map_err(Into::into)
    }
    pub(super) fn variable(
        &mut self,
        scope: usize,
        formal: bool,
        id: usize,
        number: bool,
    ) -> Result<crate::types::Var, crate::admission::RunError> {
        let mut scope = scope;
        if !formal {
            for &(source, parameter, retained) in &self.images {
                self.meter.work(1)?;
                if source == scope && parameter == id {
                    scope = retained;
                    break;
                }
            }
        }
        for &(known, namespace, parameter, kind, var) in &self.variables {
            self.meter.work(1)?;
            if (known, namespace, parameter) == (scope, formal, id) {
                if kind != number {
                    return Err(Self::invalid());
                }
                return Ok(var);
            }
        }
        self.meter.edges(1)?;
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        let var = self
            .subst
            .fresh_using(&mut crate::types::TypeWork::bounded(&mut charge))
            .map_err(|_| self.limit())?;
        self.variables.push((scope, formal, id, number, var));
        Ok(var)
    }
    pub(super) fn nominal(
        &self,
        tag: &str,
        index: Option<usize>,
        arguments: &mut crate::types::SourceTypes,
    ) -> Result<crate::types::Type, crate::admission::RunError> {
        // These private symbols encode physical table identity, never labels.
        self.charge(
            1,
            tag.len(),
            u64::try_from(tag.len()).map_err(|_| self.limit())?,
        )?;
        let origin = index
            .map_or(crate::resolve::Origin::This, crate::resolve::Origin::Line);
        Ok(crate::types::Type::Named {
            name: crate::types::TypeName {
                origin,
                name: tag.into(),
            },
            arguments: core::mem::take(&mut arguments.0),
        })
    }
    pub(super) fn equation(
        &mut self,
        left: &crate::types::Type,
        right: &crate::types::Type,
    ) -> Result<bool, crate::admission::RunError> {
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        self.subst
            .unify_using(
                left,
                right,
                &mut crate::types::TypeWork::bounded(&mut charge),
            )
            .map_err(|_| self.limit())
    }
}
