//! Callable views: a callable's changed supply, captures and guards; interning
//! a view, the body it runs and the context it enters.
use super::super::machine;
use super::guards::{GuardRoot, GuardSource};
use super::roots::InputRoots;
use super::{ArgumentSource, Trace, ValueSource};
use crate::hir::owned::Forest;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::{typework, Value};
use alloc::rc::Rc;
use alloc::vec::Vec;

/// A context's body, meanings and argument sources, before insertion.
type ContextEntry<'a> = (usize, Rc<Forest>, Vec<Option<ArgumentSource<'a>>>);

/// A private callable's changed supply/guard state. Its code, captures and
/// witnesses still belong to the original source and body Context.
pub(super) struct CallableView<'a> {
    pub(super) source: ValueSource<'a>,
    pub(super) meanings: Rc<Forest>,
    pub(super) supplied: usize,
    pub(super) arguments: Vec<Option<ArgumentSource<'a>>>,
    pub(super) guards: Vec<GuardSource<'a>>,
    pub(super) captures: Vec<(usize, ValueSource<'a>)>,
}
impl<'a> CallableView<'a> {
    pub(super) fn copied(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunBound> {
        meter.nodes(1)?;
        meter.edges(
            self.arguments
                .len()
                .checked_add(self.guards.len())
                .and_then(|count| count.checked_add(self.captures.len()))
                .ok_or_else(|| meter.refuse(RunBound::Edges))?,
        )?;
        let mut arguments = Vec::new();
        for source in &self.arguments {
            meter.work(1)?;
            arguments.push(
                source
                    .as_ref()
                    .map(|source| source.copied(meter))
                    .transpose()?,
            );
        }
        let mut guards = Vec::new();
        for guard in &self.guards {
            guards.push(guard.copied(meter)?);
        }
        meter.work(
            u64::try_from(self.captures.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        Ok(Self {
            source: self.source,
            meanings: Rc::clone(&self.meanings),
            supplied: self.supplied,
            arguments,
            guards,
            captures: self.captures.clone(),
        })
    }
    /// A view with meanings only: nothing supplied, and no arguments,
    /// guards or captures.
    pub(super) const fn bare(
        source: ValueSource<'a>,
        meanings: Rc<Forest>,
    ) -> Self {
        Self {
            source,
            meanings,
            supplied: 0,
            arguments: Vec::new(),
            guards: Vec::new(),
            captures: Vec::new(),
        }
    }
}

impl<'a> Trace<'a> {
    pub(super) fn view_body(
        &self,
        view: &CallableView<'a>,
        program: &crate::mir::Program,
    ) -> Result<usize, RunError> {
        match view.source {
            ValueSource::DefaultPart(index) => self
                .defaults
                .get(index)
                .and_then(|part| part.function.as_ref())
                .map(|(body, _)| *body)
                .ok_or_else(|| RunError::InvalidReference {
                    at: Locator::default(),
                }),
            ValueSource::Value(Value::Function(closure)) => Ok(closure.body),
            ValueSource::Dispatch { body, .. } => Ok(body),
            ValueSource::Closure {
                context,
                block,
                statement,
            } => {
                let creator = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let Some(crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { body, .. },
                )) = program
                    .bodies
                    .get(creator.body)
                    .and_then(|body| body.blocks.get(block))
                    .and_then(|block| block.statements.get(statement))
                else {
                    return Err(RunError::InvalidReference {
                        at: Locator::default(),
                    });
                };
                Ok(*body)
            }
            _ => Err(RunError::InvalidReference {
                at: Locator::default(),
            }),
        }
    }
    pub(super) fn replace_capture(
        view: &mut CallableView<'a>,
        slot: usize,
        source: ValueSource<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunBound> {
        let mut at = 0;
        while at < view.captures.len() {
            meter.work(1)?;
            if view.captures[at].0 >= slot {
                break;
            }
            at += 1;
        }
        if view
            .captures
            .get(at)
            .is_some_and(|(index, _)| *index == slot)
        {
            view.captures[at].1 = source;
        } else {
            meter.edges(1)?;
            meter.work(
                u64::try_from(view.captures.len() - at)
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            view.captures.insert(at, (slot, source));
        }
        Ok(())
    }
    pub(super) fn view_state(
        &self,
        source: ValueSource<'a>,
        program: &'a crate::mir::Program,
        shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
        meter: &Rc<RunMeter>,
    ) -> Result<Option<CallableView<'a>>, RunError> {
        meter.nodes(3)?;
        let mut view = match source {
            ValueSource::View(index) => {
                return Ok(Some(
                    self.views
                        .get(index)
                        .ok_or_else(|| RunError::InvalidReference {
                            at: Locator::default(),
                        })?
                        .copied(meter)?,
                ))
            }
            ValueSource::Value(Value::Function(closure)) => {
                self.function_view(source, closure, program, shapes, meter)?
            }
            ValueSource::DefaultPart(index) => {
                let part = self.defaults.get(index).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let Some((_, meanings)) = &part.function else {
                    return Ok(None);
                };
                meter.edges(1)?;
                CallableView::bare(source, Rc::clone(meanings))
            }
            ValueSource::Closure {
                context,
                block,
                statement,
            } => {
                let creator = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let (_, meanings) = machine::emitted_body_context(
                    program,
                    shapes,
                    (creator.body, block),
                    Some(statement),
                    &creator.meanings.0,
                    None,
                    meter,
                )?;
                meter.nodes(1)?;
                CallableView::bare(source, Rc::new(meanings))
            }
            _ => return Ok(None),
        };
        let body = self.view_body(&view, program)?;
        if let ValueSource::Closure {
            context,
            block,
            statement,
        } = source
        {
            if let Some(entry) = program
                .receiver_contexts
                .get(body)
                .and_then(Option::as_ref)
                .and_then(|context| context.input_contract)
            {
                self.append_guards(
                    &mut view,
                    GuardRoot::Receiver {
                        context,
                        block,
                        statement,
                        entry,
                    },
                    &[],
                    program,
                    meter,
                )?;
            }
        }
        Ok(Some(view))
    }
    /// The view of a function value: its meanings, its filled arguments and
    /// its retained guards.
    fn function_view(
        &self,
        source: ValueSource<'a>,
        closure: &'a Rc<crate::value::Closure>,
        program: &'a crate::mir::Program,
        shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
        meter: &Rc<RunMeter>,
    ) -> Result<CallableView<'a>, RunError> {
        let meanings =
            machine::closure_context(program, shapes, closure, None, meter)?;
        meter.nodes(1)?;
        meter.edges(
            closure
                .filled
                .len()
                .checked_add(closure.guards.len())
                .ok_or_else(|| meter.refuse(RunBound::Edges))?,
        )?;
        let mut arguments = Vec::new();
        for value in &closure.filled {
            meter.nodes(1)?;
            meter.edges(1)?;
            arguments.push(Some(ArgumentSource::Sources(alloc::vec![
                ValueSource::Value(value)
            ])));
        }
        let mut guards = Vec::new();
        for guard in &closure.guards {
            self.guard_references(GuardRoot::Retained(guard), program, meter)?;
            meter.nodes(1)?;
            guards.push(GuardSource {
                root: GuardRoot::Retained(guard),
                path: Vec::new(),
                spot: guard.spot,
            });
        }
        Ok(CallableView {
            source,
            meanings: Rc::new(meanings),
            supplied: closure.filled.len(),
            arguments,
            guards,
            captures: Vec::new(),
        })
    }
    pub(super) fn prepare_view(
        &mut self,
        source: ValueSource<'a>,
        program: &'a crate::mir::Program,
        shape: &crate::vm::shape::InvocationShape,
        meter: &Rc<RunMeter>,
    ) -> Result<CallableView<'a>, RunError> {
        let mut view = self
            .view_state(source, program, self.shapes, meter)?
            .ok_or_else(|| RunError::InvalidInputReference {
                at: Locator::default(),
            })?;
        match view.source {
            ValueSource::Value(value @ Value::Function(closure))
                if view.supplied == closure.filled.len() =>
            {
                let expected = machine::invocation_callable(
                    shape,
                    &program.tables.borrow(),
                    meter,
                )?;
                let prelude = Rc::clone(&self.prelude);
                let mut admitted = InputRoots::typed(
                    value,
                    (&expected.0[0], false),
                    &program.tables.borrow(),
                    &prelude,
                    meter,
                )
                .map_err(|error| closure_error(error, closure.body))?;
                admitted.closure_parts(
                    program,
                    self.shapes,
                    &prelude,
                    meter,
                )?;
                for root in admitted.callables {
                    meter.work(1)?;
                    let meanings = root.meanings.expect("validated projection");
                    if core::ptr::eq(root.value, value) {
                        view.meanings = meanings;
                        continue;
                    }
                    // Nested retained code remains a root; it is not this call's
                    // entered target or completed result.
                    let Value::Function(inner) = root.value else {
                        unreachable!("validated callable")
                    };
                    meter.nodes(1)?;
                    meter.edges(inner.filled.len())?;
                    let mut arguments = Vec::new();
                    for value in &inner.filled {
                        meter.nodes(1)?;
                        meter.edges(1)?;
                        arguments.push(Some(ArgumentSource::Sources(
                            alloc::vec![ValueSource::Value(value)],
                        )));
                    }
                    let origin = (!inner.captures.is_empty()
                        || !inner.guards.is_empty())
                    .then_some(ValueSource::Value(root.value));
                    self.insert(
                        inner.body, meanings, origin, arguments, meter,
                    )?;
                }
            }
            ValueSource::Closure {
                context,
                block,
                statement,
            } if view.supplied == 0 => {
                let creator = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let (_, meanings) = machine::emitted_body_context(
                    program,
                    self.shapes,
                    (creator.body, block),
                    Some(statement),
                    &creator.meanings.0,
                    Some(shape),
                    meter,
                )?;
                meter.nodes(1)?;
                view.meanings = Rc::new(meanings);
            }
            _ => (),
        }
        Ok(view)
    }
    /// The body, meanings and copied arguments that enter a guarded view.
    pub(super) fn view_entry(
        &self,
        view: &CallableView<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<ContextEntry<'a>, RunError> {
        let body = self.view_body(view, program)?;
        meter.nodes(1)?;
        meter.edges(view.arguments.len())?;
        let mut arguments = Vec::new();
        for source in &view.arguments {
            arguments.push(
                source
                    .as_ref()
                    .map(|source| source.copied(meter))
                    .transpose()?,
            );
        }
        Ok((body, Rc::clone(&view.meanings), arguments))
    }
    pub(super) fn insert_view(
        &mut self,
        view: CallableView<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunBound> {
        for (index, prior) in self.views.iter().enumerate() {
            meter.work(1)?;
            if prior.source != view.source
                || prior.meanings.0.len() != view.meanings.0.len()
                || prior.supplied != view.supplied
                || prior.arguments.len() != view.arguments.len()
                || prior.guards.len() != view.guards.len()
                || prior.captures.len() != view.captures.len()
            {
                continue;
            }
            let mut same = true;
            for (a, b) in prior.meanings.0.iter().zip(&view.meanings.0) {
                if !typework::types_equal(a, b, meter)? {
                    same = false;
                    break;
                }
            }
            if !same {
                continue;
            }
            for (a, b) in prior.arguments.iter().zip(&view.arguments) {
                if !ArgumentSource::same(a.as_ref(), b.as_ref(), meter)? {
                    same = false;
                    break;
                }
            }
            if !same {
                continue;
            }
            for (a, b) in prior.guards.iter().zip(&view.guards) {
                if !a.same(b, meter)? {
                    same = false;
                    break;
                }
            }
            if !same {
                continue;
            }
            for (a, b) in prior.captures.iter().zip(&view.captures) {
                meter.work(1)?;
                if a != b {
                    same = false;
                    break;
                }
            }
            if same {
                return Ok(index);
            }
        }
        meter.nodes(1)?;
        meter.edges(1)?;
        let index = self.views.len();
        self.views.push(view);
        Ok(index)
    }
}

/// A mismatch here concerns the function selected for this call.
#[deny(clippy::wildcard_enum_match_arm)]
fn closure_error(error: RunError, body: usize) -> RunError {
    match error {
        RunError::InputMismatch { .. } => RunError::InvalidInputReference {
            at: Locator {
                body: Some(body),
                ..Locator::default()
            },
        },
        RunError::MissingProducer
        | RunError::StaleContext { .. }
        | RunError::InvalidContract { .. }
        | RunError::InvalidReference { .. }
        | RunError::InputArity { .. }
        | RunError::InvalidInputReference { .. }
        | RunError::ValueProof { .. }
        | RunError::MissingMember { .. }
        | RunError::IncompatibleDeclaration { .. }
        | RunError::MissingIntrinsic { .. }
        | RunError::IncompatibleIntrinsic { .. }
        | RunError::UnsupportedTransport { .. }
        | RunError::Incomplete { .. }
        | RunError::InvalidOffer { .. }
        | RunError::DuplicateOffer { .. }
        | RunError::InvalidCall
        | RunError::AlreadyDispatched
        | RunError::InvalidReply
        | RunError::InvalidWithdrawal
        | RunError::RunPaused
        | RunError::LimitExceeded { .. } => error,
    }
}
