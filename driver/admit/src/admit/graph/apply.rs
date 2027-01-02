//! Applying a call: the argument sources at its site, the callee views applied
//! to them, and main's result applied to the input.
use super::super::machine;
use super::data_only::primitive_type;
use super::views::CallableView;
use super::{
    ArgumentSource, CallResult, EnteredBy, OperandUse, Trace, ValueSource,
};
use crate::hir;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use alloc::rc::Rc;
use alloc::vec::Vec;

/// A callee shape with the argument sources supplied to it.
#[derive(Clone, Copy)]
pub(super) struct Application<'s, 'a> {
    pub(super) shape: &'s Rc<crate::vm::shape::InvocationShape>,
    pub(super) supplied: &'s [Option<ArgumentSource<'a>>],
}

/// One call terminator as its trace context reaches it.
#[derive(Clone, Copy)]
pub(super) struct CallSite<'s> {
    pub(super) context: usize,
    /// The call's block and the position of its terminator.
    pub(super) site: (usize, usize),
    pub(super) args: &'s [crate::mir::Operand],
    pub(super) shape: &'s Rc<crate::vm::shape::InvocationShape>,
}

/// One view's application to this call: the body it runs and the
/// arguments before and after this call supplies its own.
struct Supplied {
    body: usize,
    arity: usize,
    /// The arguments the view held before this call.
    before: usize,
    /// The arguments this call supplies.
    count: usize,
    /// The arguments the view holds after this call.
    after: usize,
    meanings: Rc<hir::owned::Forest>,
}

impl Supplied {
    /// Whether the body still waits for arguments.
    const fn partial(&self) -> bool {
        self.after < self.arity
    }
}

pub(super) fn call_sources<'a>(
    trace: &mut Trace<'a>,
    program: &'a crate::mir::Program,
    references: &[(usize, usize)],
    at: CallSite<'_>,
    meter: &Rc<RunMeter>,
) -> Result<Vec<Option<ArgumentSource<'a>>>, RunError> {
    let CallSite {
        context,
        site,
        args,
        shape,
    } = at;
    let types = shape.parameters();
    if args.len() != types.len() {
        return Err(RunError::InvalidReference {
            at: Locator::default(),
        });
    }
    let prelude = Rc::clone(&trace.prelude);
    let count = args.len();
    meter.nodes(1)?;
    meter.edges(count)?;
    meter.work(
        u64::try_from(count)
            .map_err(|_| meter.refuse(super::RunBound::Work))?,
    )?;
    let mut result = Vec::new();
    for (operand, ty) in args.iter().zip(types) {
        if primitive_type(ty, &prelude) {
            result.push(None);
        } else {
            let query = OperandUse {
                default: None,
                context,
                block: site.0,
                before: site.1,
                operand: *operand,
                fields: Vec::new(),
            };
            let (sources, complete) =
                trace.sources(program, references, query.clone(), meter)?;
            if complete && !sources.is_empty() {
                result.push(Some(ArgumentSource::Sources(sources)));
            } else {
                result.push(Some(ArgumentSource::Operand(query)));
            }
        }
    }
    while result.last().is_some_and(Option::is_none) {
        result.pop();
    }
    Ok(result)
}

/// The callee shape after `applied` arguments.
fn remaining_shape(
    shape: &Rc<crate::vm::shape::InvocationShape>,
    applied: usize,
    program: &crate::mir::Program,
    meter: &Rc<RunMeter>,
) -> Result<Rc<crate::vm::shape::InvocationShape>, RunError> {
    Ok(if applied == 0 {
        Rc::clone(shape)
    } else {
        meter.nodes(1)?;
        Rc::new(machine::remaining_invocation(
            shape,
            applied,
            &program.tables.borrow(),
            meter,
        )?)
    })
}

impl<'a> Trace<'a> {
    /// For the run's main context, apply its result to the input: the
    /// VM's own call once main returns. Its targets are entered by the run;
    /// whether every one is known is the result.
    pub(super) fn apply_input(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let Some(input) = self.input else {
            return Ok(true);
        };
        let owner = &self.contexts[context];
        if owner.body != program.main
            || owner.entered_by != Some(EnteredBy::Run)
        {
            return Ok(self.input_complete);
        }
        // The VM tests the input against its spot's own limit before the
        // call (`Machine::apply_input`); those test bodies run here.
        if let Some(entry) = program.input {
            let tables = program.tables.borrow();
            let Some(hir::Predicate::Function { parameter, .. }) =
                tables.entries.get(entry).map(|entry| &entry.predicate)
            else {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            };
            self.enter_tests(
                program,
                context,
                (0, 0),
                (Some(entry), parameter, None),
                meter,
            )?;
        }
        let owner = &self.contexts[context];
        let ty = machine::local_context(
            program,
            self.shapes,
            owner.body,
            0,
            &owner.meanings.0,
            meter,
        )?;
        let shape = Rc::new(machine::input_application(
            ty.0.first().ok_or_else(|| RunError::InvalidReference {
                at: Locator::default(),
            })?,
            &program.tables.borrow(),
            meter,
        )?);
        let (sources, ready) =
            self.return_fields(program, references, context, &[], meter)?;
        meter.nodes(1)?;
        meter.edges(1)?;
        let supplied = [Some(ArgumentSource::Sources(alloc::vec![
            ValueSource::Value(input)
        ]))];
        let (targets, _, applied) = self.apply_sources(
            program,
            references,
            context,
            Application {
                shape: &shape,
                supplied: &supplied,
            },
            sources,
            meter,
        )?;
        // Main's result is always applied: no known target is not complete.
        let known = !targets.is_empty();
        for target in targets {
            self.enter(target, EnteredBy::Run, meter)?;
            meter.work(
                u64::try_from(self.applied.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if !self.applied.contains(&target) {
                meter.edges(1)?;
                self.applied.push(target);
            }
        }
        Ok(ready && applied && known)
    }

    /// A selected field row's value: the field itself for a receiver-only
    /// call, otherwise the field applied to the arguments after the receiver.
    pub(super) fn field_results(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        applied: Application<'_, 'a>,
        fields: Vec<ValueSource<'a>>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        let Application { shape, supplied } = applied;
        if shape.parameters().len() > 1 {
            let rest = remaining_shape(shape, 1, program, meter)?;
            return self.apply_sources(
                program,
                references,
                context,
                Application {
                    shape: &rest,
                    supplied: supplied.get(1..).unwrap_or(&[]),
                },
                fields,
                meter,
            );
        }
        let mut results = Vec::new();
        for source in fields {
            meter.work(1)?;
            if let Some(view) =
                self.view_state(source, program, self.shapes, meter)?
            {
                meter.edges(1)?;
                results.push(CallResult::View(self.insert_view(view, meter)?));
            }
        }
        Ok((Vec::new(), results, true))
    }
    pub(super) fn apply_sources(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        call: Application<'_, 'a>,
        sources: Vec<ValueSource<'a>>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        let Application {
            shape,
            supplied: supplied_arguments,
        } = call;
        let argument_count = shape.parameters().len();
        if supplied_arguments.len() > argument_count {
            return Err(RunError::InvalidReference {
                at: Locator::default(),
            });
        }
        let mut targets = Vec::new();
        let mut completed = Vec::new();
        let mut complete = true;
        meter.nodes(2)?;
        meter.edges(sources.len())?;
        let mut pending = Vec::new();
        for source in sources {
            pending.push((source, 0usize));
        }
        let mut visited = Vec::new();
        while let Some((source, applied)) = pending.pop() {
            meter.work(1)?;
            let shape = remaining_shape(shape, applied, program, meter)?;
            let view = self.prepare_view(source, program, &shape, meter)?;
            let canonical = self.insert_view(view, meter)?;
            meter.work(
                u64::try_from(visited.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if visited.contains(&(canonical, applied)) {
                continue;
            }
            meter.edges(1)?;
            visited.push((canonical, applied));
            let source = ValueSource::View(canonical);
            let mut view = self
                .view_state(source, program, self.shapes, meter)?
                .ok_or_else(|| RunError::InvalidInputReference {
                    at: Locator::default(),
                })?;
            let supplied =
                self.supply(&mut view, call, applied, &shape, program, meter)?;
            match self.admit_supplied(
                &mut view, &supplied, context, program, references, meter,
            )? {
                Some(true) => (),
                Some(false) => continue,
                None => {
                    complete = false;
                    continue;
                }
            }
            if supplied.partial() {
                let index =
                    self.retain_partial(view, &supplied, program, meter)?;
                meter.edges(1)?;
                completed.push(CallResult::View(index));
                continue;
            }
            meter.work(
                u64::try_from(view.guards.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            let arity = supplied.arity;
            let beyond = view.guards.iter().any(|guard| guard.spot >= arity);
            let applied = applied + supplied.count;
            let excess = applied < argument_count;
            let (owner, target) = self.enter_applied(
                source,
                view.arguments,
                &supplied,
                program,
                meter,
            )?;
            meter.edges(1)?;
            targets.push(target);
            if !beyond && !excess {
                meter.edges(1)?;
                completed.push(CallResult::Body(target));
            } else {
                let (returned, ready) = self.returned_views(
                    owner, target, arity, program, references, meter,
                )?;
                complete &= ready;
                for returned in returned {
                    if excess {
                        pending.push((ValueSource::View(returned), applied));
                    } else {
                        completed.push(CallResult::View(returned));
                    }
                }
            }
        }
        Ok((targets, completed, complete))
    }

    /// The view with this call's arguments placed after its own, under
    /// `shape`, the callee shape after `applied` arguments.
    fn supply(
        &self,
        view: &mut CallableView<'a>,
        call: Application<'_, 'a>,
        applied: usize,
        shape: &Rc<crate::vm::shape::InvocationShape>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Supplied, RunError> {
        let Application {
            shape: call_shape,
            supplied: supplied_arguments,
        } = call;
        let argument_count = call_shape.parameters().len();
        let target = self.view_body(view, program)?;
        let arity = program.bodies[target].arity;
        let remaining = arity.checked_sub(view.supplied).ok_or_else(|| {
            RunError::InvalidInputReference {
                at: Locator::default(),
            }
        })?;
        let count = remaining.min(argument_count - applied);
        let supplied = view
            .supplied
            .checked_add(count)
            .ok_or_else(|| meter.refuse(RunBound::Edges))?;
        meter.nodes(1)?;
        let meanings = Rc::new(machine::supplied_context(
            program,
            self.shapes,
            target,
            &view.meanings.0,
            view.supplied,
            shape,
            meter,
        )?);
        meter.nodes(1)?;
        meter.edges(supplied)?;
        let mut arguments = Vec::with_capacity(supplied);
        arguments.resize_with(supplied, || None);
        for offset in 0..count {
            meter.work(1)?;
            arguments[view.supplied + offset] = supplied_arguments
                .get(applied + offset)
                .and_then(Option::as_ref)
                .map(|source| source.copied(meter))
                .transpose()?;
        }
        for (target, source) in arguments.iter_mut().zip(&view.arguments) {
            *target = source
                .as_ref()
                .map(|source| source.copied(meter))
                .transpose()?;
        }
        view.arguments = arguments;
        view.meanings = Rc::clone(&meanings);
        Ok(Supplied {
            body: target,
            arity,
            before: view.supplied,
            count,
            after: supplied,
            meanings,
        })
    }

    /// Open a full call's receiver, then resolve the guarded arguments this
    /// application supplies: `Some(true)` goes on, `Some(false)` skips the
    /// view and `None` leaves the call incomplete.
    fn admit_supplied(
        &mut self,
        view: &mut CallableView<'a>,
        supplied: &Supplied,
        context: usize,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<Option<bool>, RunError> {
        let input = program
            .receiver_contexts
            .get(supplied.body)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract);
        let partial = supplied.partial();
        let Supplied {
            arity,
            before: old,
            after: supplied,
            ..
        } = *supplied;
        if !partial {
            match self.open_receiver(view, arity, program, references, meter)? {
                Some(true) => (),
                Some(false) => return Ok(Some(false)),
                None => return Ok(None),
            }
        }
        let selected = |entry, spot| {
            if partial {
                input == Some(entry) && old <= spot && spot < supplied
            } else {
                spot < supplied && (input != Some(entry) || spot >= old)
            }
        };
        if !self.guard_arguments(
            view, context, program, references, selected, meter,
        )? {
            return Ok(None);
        }
        Ok(Some(true))
    }

    /// A partial application interned as a view, with a context that keeps
    /// its raw body's reach.
    fn retain_partial(
        &mut self,
        mut view: CallableView<'a>,
        supplied: &Supplied,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        view.supplied = supplied.after;
        // The retained raw body sees the receiver as the full call
        // opens it, never a package in place of its payload.
        let mut opened = view.copied(meter)?;
        if supplied.before == 0
            && self.open_resolved_receiver(&mut opened, 1, program, meter)?
                != Some(true)
        {
            opened = view.copied(meter)?;
        }
        meter.nodes(1)?;
        meter.edges(view.arguments.len())?;
        let mut retained = Vec::new();
        for source in &opened.arguments {
            retained.push(
                source
                    .as_ref()
                    .map(|source| source.copied(meter))
                    .transpose()?,
            );
        }
        let projection = Rc::clone(&view.meanings);
        let index = self.insert_view(view, meter)?;
        // Preserve retained code reach without calling the raw body.
        self.insert_kept(
            supplied.body,
            projection,
            Some(ValueSource::View(index)),
            retained,
            meter,
        )?;
        Ok(index)
    }

    /// The owner view of a full call, with the call's meanings, and the body
    /// context it enters: `(owner, target)`.
    fn enter_applied(
        &mut self,
        source: ValueSource<'a>,
        arguments: Vec<Option<ArgumentSource<'a>>>,
        supplied: &Supplied,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(usize, usize), RunError> {
        let mut owner = self
            .view_state(source, program, self.shapes, meter)?
            .ok_or_else(|| RunError::InvalidReference {
            at: Locator::default(),
        })?;
        owner.meanings = Rc::clone(&supplied.meanings);
        let projection = Rc::clone(&owner.meanings);
        let owner = self.insert_view(owner, meter)?;
        let target = self.insert(
            supplied.body,
            projection,
            Some(ValueSource::View(owner)),
            arguments,
            meter,
        )?;
        Ok((owner, target))
    }

    /// The functions the body of `target` returns, each with the owner's
    /// guards past its arity, and whether they are ready and not empty.
    fn returned_views(
        &mut self,
        owner: usize,
        target: usize,
        arity: usize,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        let (returned, ready) =
            self.return_sources(program, references, target, meter)?;
        let ready = ready && !returned.is_empty();
        let mut views = Vec::new();
        for returned in returned {
            let mut returned = self
                .view_state(returned, program, self.shapes, meter)?
                .ok_or_else(|| RunError::InvalidInputReference {
                    at: Locator::default(),
                })?;
            self.transfer_guards(owner, arity, &mut returned, meter)?;
            let returned = self.insert_view(returned, meter)?;
            meter.edges(1)?;
            views.push(returned);
        }
        Ok((views, ready))
    }

    /// Move each guard past the owner's arity to the returned function,
    /// its spot shifted by the arguments the function already holds.
    fn transfer_guards(
        &self,
        owner: usize,
        arity: usize,
        returned: &mut CallableView<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        for guard in &self.views[owner].guards {
            meter.work(1)?;
            if guard.spot < arity {
                continue;
            }
            let mut transferred = guard.copied(meter)?;
            transferred.spot = guard
                .spot
                .checked_sub(arity)
                .and_then(|spot| spot.checked_add(returned.supplied))
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            meter.edges(1)?;
            returned.guards.push(transferred);
        }
        Ok(())
    }
}
