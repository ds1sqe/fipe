//! Guards on a callable: their roots and predicates, the witnesses they read,
//! the jobs an admission runs, and resolving a guarded argument.
use super::super::machine;
use super::views::CallableView;
use super::{ArgumentSource, Trace, ValueSource};
use crate::hir;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use alloc::rc::Rc;
use alloc::vec::Vec;

type Witnesses = Rc<[(usize, Rc<crate::hir::owned::Meaning>)]>;
#[derive(Clone, Copy)]
pub(super) enum GuardRoot<'a> {
    Retained(&'a crate::value::Guard),
    Entry {
        context: usize,
        entry: usize,
    },
    Receiver {
        context: usize,
        block: usize,
        statement: usize,
        entry: usize,
    },
    Dispatched {
        view: usize,
        entry: usize,
    },
}
impl PartialEq for GuardRoot<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Dispatched {
                    view: a0,
                    entry: a1,
                },
                Self::Dispatched {
                    view: b0,
                    entry: b1,
                },
            )
            | (
                Self::Entry {
                    context: a0,
                    entry: a1,
                },
                Self::Entry {
                    context: b0,
                    entry: b1,
                },
            ) => (a0, a1) == (b0, b1),
            (Self::Retained(a), Self::Retained(b)) => core::ptr::eq(*a, *b),
            (
                Self::Receiver {
                    context: a0,
                    block: a1,
                    statement: a2,
                    entry: a3,
                },
                Self::Receiver {
                    context: b0,
                    block: b1,
                    statement: b2,
                    entry: b3,
                },
            ) => (a0, a1, a2, a3) == (b0, b1, b2, b3),
            _ => false,
        }
    }
}
pub(super) struct GuardSource<'a> {
    pub(super) root: GuardRoot<'a>,
    pub(super) path: Vec<bool>,
    pub(super) spot: usize,
}
impl GuardSource<'_> {
    pub(super) fn copied(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunBound> {
        meter.nodes(1)?;
        meter.edges(self.path.len())?;
        meter.work(
            u64::try_from(self.path.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        Ok(Self {
            root: self.root,
            path: self.path.clone(),
            spot: self.spot,
        })
    }
    pub(super) fn same(
        &self,
        other: &Self,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunBound> {
        meter.work(
            u64::try_from(self.path.len())
                .map_err(|_| meter.refuse(RunBound::Work))?
                .checked_add(1)
                .ok_or_else(|| meter.refuse(RunBound::Work))?,
        )?;
        Ok(self.root == other.root
            && self.spot == other.spot
            && self.path == other.path)
    }
}
impl<'a> Trace<'a> {
    pub(super) fn guard_predicate<'b>(
        root: GuardRoot<'a>,
        path: &[bool],
        tables: &'b hir::Tables,
        meter: &Rc<RunMeter>,
    ) -> Result<&'b hir::Predicate, RunError>
    where
        'a: 'b,
    {
        let mut predicate = match root {
            GuardRoot::Retained(guard) => &guard.predicate,
            GuardRoot::Entry { entry, .. }
            | GuardRoot::Receiver { entry, .. }
            | GuardRoot::Dispatched { entry, .. } => {
                &tables
                    .entries
                    .get(entry)
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate
            }
        };
        for result in path {
            meter.work(1)?;
            let hir::Predicate::Function {
                parameter,
                result: tail,
            } = predicate
            else {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            };
            predicate = if *result { tail } else { parameter };
        }
        Ok(predicate)
    }
    pub(super) fn guard_references(
        &self,
        root: GuardRoot<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let tables = program.tables.borrow();
        let predicate = Self::guard_predicate(root, &[], &tables, meter)?;
        let witnesses = self.guard_witnesses(root, program, meter)?;
        machine::test_contexts(
            program,
            self.shapes,
            (Self::guard_entry(root), predicate, &witnesses),
            machine::TestReach::References,
            meter,
            |_, _, _| Ok(()),
        )
    }
    pub(super) fn append_guards(
        &self,
        view: &mut CallableView<'a>,
        root: GuardRoot<'a>,
        path: &[bool],
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        self.guard_references(root, program, meter)?;
        let tables = program.tables.borrow();
        let mut predicate = Self::guard_predicate(root, path, &tables, meter)?;
        let mut depth = 0usize;
        let mut spot = view.supplied;
        while let hir::Predicate::Function { parameter, result } = predicate {
            meter.work(1)?;
            if !matches!(&**parameter,hir::Predicate::All(parts) if parts.is_empty())
            {
                let extent = path
                    .len()
                    .checked_add(depth)
                    .and_then(|n| n.checked_add(1))
                    .ok_or_else(|| meter.refuse(RunBound::Edges))?;
                meter.nodes(1)?;
                meter.edges(
                    extent
                        .checked_add(1)
                        .ok_or_else(|| meter.refuse(RunBound::Edges))?,
                )?;
                meter.work(
                    u64::try_from(extent)
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                let mut child = Vec::with_capacity(extent);
                child.extend_from_slice(path);
                child.resize(path.len() + depth, true);
                child.push(false);
                view.guards.push(GuardSource {
                    root,
                    path: child,
                    spot,
                });
            }
            depth = depth
                .checked_add(1)
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            spot = spot
                .checked_add(1)
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            predicate = result;
        }
        Ok(())
    }
    pub(super) const fn guard_entry(root: GuardRoot<'a>) -> usize {
        match root {
            GuardRoot::Retained(guard) => guard.entry,
            GuardRoot::Entry { entry, .. }
            | GuardRoot::Receiver { entry, .. }
            | GuardRoot::Dispatched { entry, .. } => entry,
        }
    }
    pub(super) fn guard_witnesses(
        &self,
        root: GuardRoot<'a>,
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Witnesses, RunError> {
        match root {
            GuardRoot::Retained(guard) => {
                meter.work(1)?;
                Ok(Rc::clone(&guard.witnesses))
            }
            GuardRoot::Dispatched { view, entry } => {
                let view = self.views.get(view).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let body = self.view_body(view, program)?;
                let tables = program.tables.borrow();
                let predicate = &tables
                    .entries
                    .get(entry)
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate;
                machine::entry_witnesses(
                    program,
                    body,
                    &view.meanings.0,
                    predicate,
                    meter,
                )
            }
            GuardRoot::Entry { context, entry } => {
                let context = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let tables = program.tables.borrow();
                let predicate = &tables
                    .entries
                    .get(entry)
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate;
                machine::entry_witnesses(
                    program,
                    context.body,
                    &context.meanings.0,
                    predicate,
                    meter,
                )
            }
            GuardRoot::Receiver {
                context,
                block,
                statement,
                entry,
            } => {
                let creator = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let (body, meanings) = machine::emitted_body_context(
                    program,
                    self.shapes,
                    (creator.body, block),
                    Some(statement),
                    &creator.meanings.0,
                    None,
                    meter,
                )?;
                let tables = program.tables.borrow();
                let predicate = &tables
                    .entries
                    .get(entry)
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate;
                machine::entry_witnesses(
                    program,
                    body,
                    &meanings.0,
                    predicate,
                    meter,
                )
            }
        }
    }
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(super) fn guard_argument(
        &mut self,
        job: &GuardSource<'a>,
        context: usize,
        mut source: Option<ArgumentSource<'a>>,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(Option<ArgumentSource<'a>>, bool), RunError> {
        let entry = Self::guard_entry(job.root);
        let tables = program.tables.borrow();
        let predicate =
            Self::guard_predicate(job.root, &job.path, &tables, meter)?;
        let mut ready = true;
        if matches!(predicate, hir::Predicate::Function { .. }) {
            if let Some(value) = source.take() {
                let (sources, complete) = match value {
                    ArgumentSource::Sources(sources) => (sources, true),
                    ArgumentSource::Operand(query) => {
                        self.sources(program, references, query, meter)?
                    }
                };
                ready = complete && !sources.is_empty();
                if !sources.is_empty() {
                    meter.nodes(1)?;
                    meter.edges(sources.len())?;
                    let mut guarded = Vec::new();
                    for source in sources {
                        if let Some(mut inner) = self.view_state(
                            source,
                            program,
                            self.shapes,
                            meter,
                        )? {
                            self.append_guards(
                                &mut inner, job.root, &job.path, program, meter,
                            )?;
                            let prototype = if complete {
                                None
                            } else {
                                Some(self.view_entry(&inner, program, meter)?)
                            };
                            let index = self.insert_view(inner, meter)?;
                            if let Some((body, meanings, arguments)) = prototype
                            {
                                self.insert(
                                    body,
                                    meanings,
                                    Some(ValueSource::View(index)),
                                    arguments,
                                    meter,
                                )?;
                            }
                            guarded.push(ValueSource::View(index));
                        } else {
                            guarded.push(source);
                        }
                    }
                    source = Some(ArgumentSource::Sources(guarded));
                }
            } else {
                ready = false;
            }
        } else {
            let witnesses = self.guard_witnesses(job.root, program, meter)?;
            let mut tests = Vec::new();
            meter.nodes(1)?;
            machine::test_contexts(
                program,
                self.shapes,
                (entry, predicate, &witnesses),
                machine::TestReach::Value,
                meter,
                |body, meanings, _| {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    tests.push((body, Rc::new(meanings)));
                    Ok(())
                },
            )?;
            for (body, meanings) in tests {
                let mut arguments = Vec::new();
                if let Some(source) = &source {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    arguments.push(Some(source.copied(meter)?));
                }
                let target =
                    self.insert(body, meanings, None, arguments, meter)?;
                self.record_guard_entry(context, target, meter)?;
            }
        }
        Ok((source, ready))
    }
    pub(super) fn admission_jobs(
        &self,
        view: &CallableView<'a>,
        spot: usize,
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<(usize, usize, Vec<GuardSource<'a>>)>, RunError> {
        let body = self.view_body(view, program)?;
        let position = spot
            .checked_add(view.supplied)
            .ok_or_else(|| meter.refuse(RunBound::Edges))?;
        if position >= program.bodies[body].arity {
            return Ok(None);
        }
        let Some(entry) = program
            .receiver_contexts
            .get(body)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract)
        else {
            return Ok(None);
        };
        meter.nodes(1)?;
        let mut jobs = Vec::new();
        for guard in &view.guards {
            meter.work(1)?;
            if Self::guard_entry(guard.root) == entry && guard.spot == position
            {
                let mut job = guard.copied(meter)?;
                job.spot = 1;
                meter.edges(1)?;
                jobs.push(job);
            }
        }
        Ok((!jobs.is_empty()).then_some((entry, position, jobs)))
    }
    /// Resolve the argument of each guard job that `selected(entry, spot)`
    /// picks.
    pub(super) fn guard_arguments(
        &mut self,
        view: &mut CallableView<'a>,
        context: usize,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        selected: impl Fn(usize, usize) -> bool,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut ready = true;
        for index in 0..view.guards.len() {
            let job = &view.guards[index];
            let selected = selected(Self::guard_entry(job.root), job.spot);
            meter.work(1)?;
            if !selected {
                continue;
            }
            let job = job.copied(meter)?;
            let source = view
                .arguments
                .get(job.spot)
                .and_then(Option::as_ref)
                .map(|source| source.copied(meter))
                .transpose()?;
            let (source, complete) = self.guard_argument(
                &job, context, source, program, references, meter,
            )?;
            ready &= complete;
            if source.is_some() || complete {
                if let Some(target) = view.arguments.get_mut(job.spot) {
                    *target = source;
                }
            }
        }
        Ok(ready)
    }
}
