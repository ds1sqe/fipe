//! Contexts: interning a context, joining a call to the running one it is
//! made in, recording what entered it and passing entry
//! along call and guard edges, and its cached outcome-copy schemas.
use super::super::machine;
use super::flow::Feasible;
use super::{invalid, ArgumentSource, Context, EnteredBy, Trace, ValueSource};
use crate::hir::owned::Forest;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::typework;
use alloc::rc::Rc;
use alloc::vec::Vec;

/// What one call, or one place that keeps code, enters a context with.
pub(super) struct Entry<'a> {
    /// The function value entered, for its captures and guards.
    pub(super) origin: Option<ValueSource<'a>>,
    pub(super) arguments: Vec<Option<ArgumentSource<'a>>>,
}

impl<'a> Entry<'a> {
    pub(super) fn argument(&self, index: usize) -> Option<&ArgumentSource<'a>> {
        self.arguments.get(index).and_then(Option::as_ref)
    }

    fn same(
        &self,
        other: &Self,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunBound> {
        meter.work(1)?;
        if self.origin != other.origin
            || self.arguments.len() != other.arguments.len()
        {
            return Ok(false);
        }
        for (a, b) in self.arguments.iter().zip(&other.arguments) {
            if !ArgumentSource::same(a.as_ref(), b.as_ref(), meter)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Every entry of a context, the one that made it and those joined to it
/// ([`Trace::join`]). A reader that took only some of them would miss code
/// the run can reach, so [`Self::all`] is the one way to read them.
pub(super) struct Entries<'a>(Vec<Entry<'a>>);

impl<'a> Entries<'a> {
    pub(super) fn new(entry: Entry<'a>) -> Self {
        Self(alloc::vec![entry])
    }

    pub(super) fn all(&self) -> &[Entry<'a>] {
        &self.0
    }

    /// Whether the context is entered with nothing: no function value and
    /// no argument.
    pub(super) fn bare(&self) -> bool {
        self.0
            .iter()
            .all(|entry| entry.origin.is_none() && entry.arguments.is_empty())
    }

    fn contain(
        &self,
        entry: &Entry<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunBound> {
        for prior in &self.0 {
            if prior.same(entry, meter)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
impl<'a> Context<'a> {
    /// The entry of a context no call joined.
    pub(super) fn only(&self) -> &Entry<'a> {
        let [entry] = self.entries.all() else {
            panic!("a call joined this context");
        };
        entry
    }

    pub(super) fn only_mut(&mut self) -> &mut Entry<'a> {
        let [entry] = self.entries.0.as_mut_slice() else {
            panic!("a call joined this context");
        };
        entry
    }
}

fn same_types(
    a: &Forest,
    b: &Forest,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunError> {
    for (a, b) in a.0.iter().zip(&b.0) {
        if !typework::types_equal(a, b, meter)? {
            return Ok(false);
        }
    }
    Ok(true)
}

impl<'a> Trace<'a> {
    /// Activation is monotone and independent of context canonicalization. An
    /// existing retained context must still progress when a real edge enters it.
    pub(super) fn enter(
        &mut self,
        context: usize,
        by: EnteredBy,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        let owner = self.contexts.get_mut(context).ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?;
        if owner.entered_by.is_some() {
            return Ok(false);
        }
        meter.edges(1)?;
        owner.entered_by = Some(by);
        Ok(true)
    }

    pub(super) fn enter_call_targets(
        &mut self,
        call: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        let owner =
            self.calls
                .get(call)
                .ok_or_else(|| RunError::InvalidReference {
                    at: Locator::default(),
                })?;
        if self.contexts[owner.context].entered_by.is_none() {
            return Ok(false);
        }
        let mut progress = false;
        for index in 0..self.calls[call].targets.len() {
            meter.work(1)?;
            let target = self.calls[call].targets[index];
            progress |= self.enter(target, EnteredBy::Call(call), meter)?;
        }
        Ok(progress)
    }

    pub(super) fn record_guard_entry(
        &mut self,
        context: usize,
        target: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        for edge in &self.guard_entries {
            meter.work(1)?;
            if *edge == (context, target) {
                return Ok(());
            }
        }
        meter.nodes(1)?;
        meter.edges(2)?;
        self.guard_entries.push((context, target));
        Ok(())
    }
    pub(super) fn enter_guard_targets(
        &mut self,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut progress = false;
        for index in 0..self.guard_entries.len() {
            meter.work(1)?;
            let (context, target) = self.guard_entries[index];
            if self.contexts[context].entered_by.is_some() {
                progress |=
                    self.enter(target, EnteredBy::Predicate(context), meter)?;
            }
        }
        Ok(progress)
    }

    /// The context of code that the visited one enters if it runs: a call, a
    /// guard test, a written row, a default or the initializer of a global.
    pub(super) fn insert(
        &mut self,
        body: usize,
        meanings: Rc<Forest>,
        origin: Option<ValueSource<'a>>,
        arguments: Vec<Option<ArgumentSource<'a>>>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        let entry = Entry { origin, arguments };
        self.place((body, meanings), entry, self.idle(), meter)
    }

    /// The context of code that a value keeps. Nothing runs it there: a call
    /// of the value has a context of its own ([`Self::insert`]).
    pub(super) fn insert_kept(
        &mut self,
        body: usize,
        meanings: Rc<Forest>,
        origin: Option<ValueSource<'a>>,
        arguments: Vec<Option<ArgumentSource<'a>>>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        let entry = Entry { origin, arguments };
        self.place((body, meanings), entry, true, meter)
    }

    /// Whether the visited context is idle; the run itself is not.
    fn idle(&self) -> bool {
        self.visiting
            .is_some_and(|visiting| self.contexts[visiting].idle)
    }

    /// The context that has `entry`, or the running one it joins, or the one
    /// its call goes on in, or a new one. A trace without joining only looks
    /// for the first, and has no idle contexts.
    ///
    /// An entry is named by the places its values were made at, and a place
    /// by its context. In a recursion that hands on a value it makes, each
    /// round would so make a new context, without end.
    fn place(
        &mut self,
        (body, meanings): (usize, Rc<Forest>),
        entry: Entry<'a>,
        idle: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        let idle = self.joining && idle;
        for (index, prior) in self.contexts.iter().enumerate() {
            if prior.body != body
                || prior.idle != idle
                || prior.meanings.0.len() != meanings.0.len()
            {
                meter.work(1)?;
            } else if prior.entries.contain(&entry, meter)?
                && same_types(&prior.meanings, &meanings, meter)?
            {
                return Ok(index);
            }
        }
        if self.joining {
            let mut known = self.running(body, &meanings, idle, meter)?;
            if known.is_none() {
                known = self.before(body, &meanings, idle, meter)?;
            }
            if let Some(known) = known {
                self.join(known, entry, meter)?;
                return Ok(known);
            }
        }
        meter.nodes(1)?;
        meter.edges(1)?;
        meter.nodes(1)?;
        let entries = Entries::new(entry);
        let feasible = Rc::new(Feasible::build(
            self.program,
            self.shapes,
            &meanings.0,
            body,
            self.facts.as_deref().filter(|_| entries.bare()),
            meter,
        )?);
        self.contexts.push(Context {
            feasible,
            entered_by: None,
            returned_complete: false,
            outcome_copies: core::cell::RefCell::default(),
            body,
            meanings,
            entries,
            makers: alloc::vec![self.visiting],
            site: self.block,
            idle,
        });
        Ok(self.contexts.len() - 1)
    }

    /// A context of `body` around the visited one that runs, or that keeps
    /// code: the visited one itself, its makers, their makers and so on.
    fn running(
        &self,
        body: usize,
        meanings: &Forest,
        idle: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let mut around = self.visiting;
        let mut pending = Vec::new();
        let mut passed = Vec::new();
        while let Some(index) = around.take().or_else(|| pending.pop()) {
            meter.work(1)?;
            let context = self.contexts.get(index).ok_or_else(invalid)?;
            if context.body == body
                && context.idle == idle
                && context.meanings.0.len() == meanings.0.len()
                && same_types(&context.meanings, meanings, meter)?
            {
                return Ok(Some(index));
            }
            match context.makers.as_slice() {
                [] => (),
                [maker] => around = *maker,
                // The first maker is older than the context it made, so the
                // way back comes here again only where a call joined.
                makers => {
                    meter.work(
                        u64::try_from(passed.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    if !passed.contains(&index) {
                        meter.edges(1 + makers.len())?;
                        passed.push(index);
                        pending.extend(makers.iter().flatten());
                    }
                }
            }
        }
        Ok(None)
    }

    /// The context of `body` that the same block of the visited context made
    /// before, if a call joined the visited one. What the block hands on grows
    /// with each entry, and would make a new context each time.
    fn before(
        &self,
        body: usize,
        meanings: &Forest,
        idle: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let Some(visiting) = self.visiting else {
            return Ok(None);
        };
        if self.contexts[visiting].entries.all().len() == 1 {
            return Ok(None);
        }
        for (index, prior) in self.contexts.iter().enumerate() {
            meter.work(1)?;
            if prior.makers.first() == Some(&self.visiting)
                && prior.site == self.block
                && prior.body == body
                && prior.idle == idle
                && prior.meanings.0.len() == meanings.0.len()
                && same_types(&prior.meanings, meanings, meter)?
            {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    /// Add `entry` to a known context, unless it has it. A read of a
    /// parameter or a capture there takes the sources of every entry.
    ///
    /// An argument that is plain data gets no source, so a read of it gives
    /// [`ValueSource::Data`]: it holds no function, whatever code made it,
    /// and each round may make it from the one before. A type without
    /// constructors keeps its source ([`Self::built_local`]).
    fn join(
        &mut self,
        known: usize,
        mut entry: Entry<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let context = &self.contexts[known];
        for (index, argument) in entry.arguments.iter_mut().enumerate() {
            if argument.is_some()
                && self.built_local(
                    self.program,
                    (context.body, index + 1),
                    &context.meanings.0,
                    meter,
                )?
            {
                *argument = None;
            }
        }
        let held = context.entries.contain(&entry, meter)?;
        let context = &mut self.contexts[known];
        meter.work(
            u64::try_from(context.makers.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if !context.makers.contains(&self.visiting) {
            meter.edges(1)?;
            context.makers.push(self.visiting);
        }
        if !held {
            meter.nodes(1)?;
            meter.edges(1)?;
            context.entries.0.push(entry);
            self.joined += 1;
        }
        Ok(())
    }

    pub(super) fn outcome_schema(
        &self,
        context: usize,
        block: usize,
        statement: usize,
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Rc<Forest>, RunError> {
        let parent = &self.contexts[context];
        let mut copies = parent.outcome_copies.borrow_mut();
        meter.work(
            u64::try_from(copies.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if let Some((_, _, schema)) =
            copies.iter().find(|(prior_block, prior_statement, _)| {
                (*prior_block, *prior_statement) == (block, statement)
            })
        {
            return Ok(Rc::clone(schema));
        }
        let schema = machine::outcome_copy_schema(
            program,
            self.shapes,
            (parent.body, block, statement),
            &parent.meanings.0,
            meter,
        )?;
        meter.nodes(1 + usize::from(copies.is_empty()))?;
        meter.edges(3)?;
        let schema = Rc::new(schema);
        copies.push((block, statement, Rc::clone(&schema)));
        Ok(schema)
    }
}
