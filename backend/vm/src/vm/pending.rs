//! Natives in progress: the states of native frames, moved one call
//! at a time.
use super::{
    calls::{self, Invoke},
    dispatch,
    immediate::{self, seq},
    natives::{self, Callback, Ctx, Step},
    predicates::Run,
    shape, step,
    walk::Walk,
};
use crate::{
    hir,
    value::{typework, Reason, Value},
};
use alloc::{rc::Rc, vec::Vec};

mod invoke;
mod sum;

pub(super) use invoke::{member_call, supplied_target, written_presence};
pub use invoke::{supplied_route, SuppliedRoute};
pub use sum::Sum;

/// A lazy immutable reference to one creator-owned guard.
#[derive(Clone, Debug)]
pub(super) struct GuardJob {
    pub(super) owner: Rc<crate::value::Closure>,
    pub(super) index: usize,
    pub(super) spot: usize,
}
impl GuardJob {
    pub(super) fn guard(&self) -> &crate::value::Guard {
        &self.owner.guards[self.index]
    }
}
#[derive(Clone, Default, Debug)]
pub struct GuardJobs {
    owner: Option<Rc<crate::value::Closure>>,
    indices: alloc::vec::IntoIter<(usize, usize)>,
}
impl GuardJobs {
    pub(super) fn select(
        owner: &Rc<crate::value::Closure>,
        work: &typework::Work,
        mut select: impl FnMut(&crate::value::Guard) -> Option<usize>,
    ) -> Result<Self, Reason> {
        work.allocation(1, owner.guards.len(), 0)?;
        work.pay(u64::try_from(owner.guards.len()).unwrap_or(u64::MAX))?;
        let mut indices = Vec::new();
        for (index, guard) in owner.guards.iter().enumerate() {
            if let Some(spot) = select(guard) {
                work.pay(1)?;
                indices.push((index, spot));
            }
        }
        let retained = if indices.is_empty() {
            None
        } else {
            work.pay(1)?;
            Some(owner.clone())
        };
        Ok(Self {
            owner: retained,
            indices: indices.into_iter(),
        })
    }
    pub(super) fn is_empty(&self) -> bool {
        self.indices.len() == 0
    }
    pub(super) fn next(&mut self) -> Option<GuardJob> {
        self.indices.next().map(|(index, spot)| GuardJob {
            owner: self.owner.as_ref().expect("guard owner").clone(),
            index,
            spot,
        })
    }
}

/// A native in progress, waiting on a call.
#[derive(Debug)]
pub enum Pending {
    /// Eval/apply: the arguments left after the body returned a function,
    /// until they are applied; then the result passes through. The guards
    /// past the body's own parameters move to the function it returned.
    Apply {
        rest: Option<Vec<Value>>,
        guards: GuardJobs,
    },
    Map(Map),
    Fold(Fold),
    Filter(Filter),
    /// `then`: the function and the payload until called; then the
    /// function's result is the answer.
    Then(Option<(Value, Value)>),
    Sum(Sum),
    Walk(Walk),
    Predicate(Run),
    Arguments(Arguments),
    Sort(super::order::Sort),
    Count(super::order::Count),
    /// A native that hands its arguments to one written member: the
    /// call until made, then its answer passes through.
    Once(Option<Invoke>),
    /// Deliver a global after its computation returned through `Return::Store`.
    Global(usize),
}

impl Clone for Pending {
    /// The same state for the frame of a copied machine, which stands
    /// between two steps.
    fn clone(&self) -> Self {
        match self {
            Self::Apply { rest, guards } => Self::Apply {
                rest: rest.clone(),
                guards: guards.clone(),
            },
            Self::Map(map) => Self::Map(map.clone()),
            Self::Fold(fold) => Self::Fold(fold.clone()),
            Self::Filter(filter) => Self::Filter(filter.clone()),
            Self::Then(call) => Self::Then(call.clone()),
            Self::Sum(sum) => Self::Sum(sum.clone()),
            Self::Walk(walk) => Self::Walk(walk.clone()),
            Self::Predicate(run) => Self::Predicate(run.clone()),
            Self::Arguments(arguments) => Self::Arguments(arguments.clone()),
            Self::Sort(sort) => Self::Sort(sort.clone()),
            Self::Count(count) => Self::Count(count.clone()),
            Self::Once(None) => Self::Once(None),
            Self::Once(Some(_)) => {
                unreachable!("the step that starts the frame makes the call")
            }
            Self::Global(definition) => Self::Global(*definition),
        }
    }
}

/// Ordered guards retain the current value of every spot between tests.
#[derive(Clone, Debug)]
pub struct Arguments {
    values: Vec<Value>,
    guards: GuardJobs,
    waiting: Option<(usize, bool)>,
    completed: Option<Value>,
    finish: Option<ArgumentsFinish>,
}

#[derive(Debug)]
enum ArgumentsFinish {
    Tuple,
    Partial(Rc<crate::value::Closure>),
}

impl Clone for ArgumentsFinish {
    /// The last step writes into the closure, so each copy owns one.
    fn clone(&self) -> Self {
        match self {
            Self::Tuple => Self::Tuple,
            Self::Partial(closure) => {
                Self::Partial(Rc::new(super::resource::copy_closure(closure)))
            }
        }
    }
}

impl Arguments {
    pub(super) const fn new(values: Vec<Value>, guards: GuardJobs) -> Self {
        Self {
            values,
            guards,
            waiting: None,
            completed: None,
            finish: Some(ArgumentsFinish::Tuple),
        }
    }

    pub(super) fn partial(
        mut closure: Rc<crate::value::Closure>,
        guards: GuardJobs,
    ) -> Result<Self, Reason> {
        let private = Rc::get_mut(&mut closure)
            .ok_or_else(|| Reason::Defect("shared private partial".into()))?;
        let values = core::mem::take(&mut private.filled);
        Ok(Self {
            values,
            guards,
            waiting: None,
            completed: None,
            finish: Some(ArgumentsFinish::Partial(closure)),
        })
    }

    fn step(
        &mut self,
        ctx: &Ctx<'_>,
        returned: &mut crate::value::resource::Values,
    ) -> Step {
        if returned.0.is_empty() && self.completed.is_some() {
            if let Err(reason) = ctx.work.allocation(1, 1, 1) {
                return Step::Fault(reason);
            }
            returned
                .0
                .push(self.completed.take().expect("completed fallback"));
        }
        if let Some((spot, function)) = self.waiting.take() {
            if returned.0.is_empty() {
                return Step::Fault(Reason::Defect(
                    "missing argument completion".into(),
                ));
            }
            if function {
                let Some(current) = self.values.get_mut(spot) else {
                    return Step::Fault(Reason::Defect(
                        "missing guarded argument".into(),
                    ));
                };
                crate::value::resource::Values::drain(core::mem::replace(
                    current,
                    returned.take(0),
                ));
            } else if !matches!(returned.0[0], Value::Unit) {
                return Step::Fault(Reason::Defect(
                    "invalid predicate completion".into(),
                ));
            }
        } else if !returned.0.is_empty() {
            return Step::Fault(Reason::Defect(
                "unexpected argument completion".into(),
            ));
        }
        if let Some(job) = self.guards.next() {
            let spot = job.spot;
            let guard = job.guard();
            let Some(value) = self.values.get(spot) else {
                return Step::Fault(Reason::Defect(
                    "missing guarded argument".into(),
                ));
            };
            let function =
                matches!(&guard.predicate, hir::Predicate::Function { .. })
                    && matches!(value, Value::Function(_));
            self.waiting = Some((spot, function));
            return Step::AdmitArgument {
                value: value.clone(),
                guard: job,
            };
        }
        match self.finish.take() {
            Some(ArgumentsFinish::Tuple) => Step::Done(Value::Tuple(Rc::new(
                core::mem::take(&mut self.values),
            ))),
            Some(ArgumentsFinish::Partial(mut closure)) => {
                let Some(private) = Rc::get_mut(&mut closure) else {
                    return Step::Fault(Reason::Defect(
                        "shared private partial".into(),
                    ));
                };
                private.filled = core::mem::take(&mut self.values);
                Step::Done(Value::Function(closure))
            }
            None => {
                Step::Fault(Reason::Defect("finished argument sequence".into()))
            }
        }
    }
}

impl Pending {
    pub(super) fn argument_returned(
        &mut self,
        value: Value,
    ) -> Result<(), Reason> {
        let Self::Arguments(arguments) = self else {
            crate::value::resource::Values::drain(value);
            return Err(Reason::Defect("missing argument sequence".into()));
        };
        if !matches!(arguments.waiting, Some((_, true)))
            || arguments.completed.is_some()
        {
            crate::value::resource::Values::drain(value);
            return Err(Reason::Defect(
                "unexpected function argument completion".into(),
            ));
        }
        arguments.completed = Some(value);
        Ok(())
    }
}

impl Pending {
    /// A native's step as the frame it becomes: a call starts one.
    pub(super) fn started(step: Step) -> Step {
        match step {
            Step::Call(invoke) => Step::Start(Self::Once(Some(invoke))),
            Step::AdmitArgument { .. } => unreachable!(
                "argument guards start only in their private queue"
            ),
            other => other,
        }
    }
}

/// `map` over a sequence, a `Maybe` or a `Result`.
#[derive(Clone, Debug)]
pub struct Map {
    function: Value,
    items: Rc<Vec<Value>>,
    index: usize,
    out: Vec<Value>,
    /// Rebuild the outcome around the result, by meaning and constructor.
    wrap: Option<(usize, usize)>,
}

#[derive(Clone, Debug)]
pub struct Fold {
    function: Value,
    items: Rc<Vec<Value>>,
    index: usize,
    acc: Value,
}

#[derive(Clone, Debug)]
pub struct Filter {
    function: Value,
    items: Rc<Vec<Value>>,
    index: usize,
    current: Option<Value>,
    out: Vec<Value>,
}

impl Drop for Map {
    fn drop(&mut self) {
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.function,
            Value::Unit,
        ));
        crate::value::resource::Values::shared(&mut self.items);
        drop(crate::value::resource::Values(core::mem::take(
            &mut self.out,
        )));
    }
}
impl Drop for Fold {
    fn drop(&mut self) {
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.function,
            Value::Unit,
        ));
        crate::value::resource::Values::shared(&mut self.items);
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.acc,
            Value::Unit,
        ));
    }
}
impl Drop for Filter {
    fn drop(&mut self) {
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.function,
            Value::Unit,
        ));
        crate::value::resource::Values::shared(&mut self.items);
        if let Some(value) = self.current.take() {
            crate::value::resource::Values::drain(value);
        }
        drop(crate::value::resource::Values(core::mem::take(
            &mut self.out,
        )));
    }
}
impl Drop for Arguments {
    fn drop(&mut self) {
        drop(crate::value::resource::Values(core::mem::take(
            &mut self.values,
        )));
        drop(self.guards.owner.take());
        if let Some(value) = self.completed.take() {
            crate::value::resource::Values::drain(value);
        }
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        match self {
            Self::Apply { rest, .. } => {
                if let Some(rest) = rest.take() {
                    drop(crate::value::resource::Values(rest));
                }
            }
            Self::Then(call) => {
                if let Some((function, payload)) = call.take() {
                    drop(crate::value::resource::Values(alloc::vec![
                        payload, function
                    ]));
                }
            }
            Self::Once(call) => {
                let mut call = call.take();
                while let Some(invoke) = call.take() {
                    match invoke {
                        Invoke::Function(function, args, _) => {
                            crate::value::resource::Values::drain(function);
                            drop(crate::value::resource::Values(args));
                        }
                        Invoke::Body { args, meanings, .. } => {
                            drop(crate::value::resource::Values(args));
                            drop(crate::hir::owned::Forest(meanings));
                        }
                        Invoke::Declared { args, .. } => {
                            drop(crate::value::resource::Values(args));
                        }
                        Invoke::Value(value) => {
                            crate::value::resource::Values::drain(value);
                        }
                        Invoke::Global { .. } => (),
                        Invoke::Native(mut pending) => {
                            if let Self::Once(next) = &mut *pending {
                                call = next.take();
                            }
                            drop(pending);
                        }
                    }
                }
            }
            _ => (),
        }
    }
}

impl Pending {
    pub(super) fn map(function: Value, over: Value) -> Step {
        match &over {
            Value::Seq(parts) => Step::Start(Self::Map(Map {
                function,
                items: Rc::clone(parts),
                index: 0,
                out: Vec::with_capacity(parts.len()),
                wrap: None,
            })),
            Value::Record(record) if record.constructor == 0 => {
                Step::Start(Self::Map(Map {
                    function,
                    items: Rc::new(alloc::vec![record.fields[0].clone()]),
                    index: 0,
                    out: Vec::with_capacity(1),
                    wrap: Some((record.meaning, 0)),
                }))
            }
            _ => Step::Done(over),
        }
    }

    pub(super) fn fold(
        init: Value,
        function: Value,
        over: &Value,
    ) -> Result<Step, Reason> {
        Ok(Step::Start(Self::Fold(Fold {
            function,
            items: Rc::clone(seq(over)?),
            index: 0,
            acc: init,
        })))
    }

    pub(super) fn filter(
        function: Value,
        over: &Value,
    ) -> Result<Step, Reason> {
        let items = Rc::clone(seq(over)?);
        Ok(Step::Start(Self::Filter(Filter {
            function,
            out: Vec::with_capacity(items.len()),
            items,
            index: 0,
            current: None,
        })))
    }

    /// One move: with the value a call returned, or none to begin.
    pub(super) fn step(
        &mut self,
        ctx: &Ctx<'_>,
        returned: Option<Value>,
    ) -> Step {
        let mut returned = match returned {
            Some(value) => {
                if let Err(reason) = ctx.work.allocation(1, 1, 1) {
                    crate::value::resource::Values::drain(value);
                    return Step::Fault(reason);
                }
                crate::value::resource::Values(alloc::vec![value])
            }
            None => crate::value::resource::Values::default(),
        };
        if let Err(reason) = ctx.work.allocation(1, 0, 1) {
            return Step::Fault(reason);
        }
        match self {
            Self::Apply { rest, guards } => {
                apply_step(rest, guards, ctx, returned.0.pop())
            }
            Self::Once(call) => match (call.take(), returned.0.pop()) {
                (Some(invoke), None) => Step::Call(invoke),
                (None, Some(value)) => Step::Done(value),
                _ => unreachable!("a once calls once"),
            },
            Self::Global(definition) => Step::Done(
                ctx.globals[*definition]
                    .clone()
                    .expect("the global's body stored its completed value"),
            ),
            Self::Then(call) => then_step(call, ctx, &mut returned),
            Self::Map(map) => map.step(ctx, &mut returned),
            Self::Fold(fold) => fold.step(ctx, &mut returned),
            Self::Filter(filter) => filter.step(ctx, &mut returned),
            Self::Sum(sum) => sum.step(ctx, returned.0.pop()),
            Self::Walk(walk) => walk.step(ctx, returned.0.pop()),
            Self::Predicate(run) => run.step(ctx, returned.0.pop()),
            Self::Arguments(arguments) => arguments.step(ctx, &mut returned),
            Self::Sort(sort) => sort.step(ctx, returned.0.pop()),
            Self::Count(count) => count.step(ctx, returned.0.pop()),
        }
    }
}

fn apply_step(
    rest: &mut Option<Vec<Value>>,
    guards: &mut GuardJobs,
    ctx: &Ctx<'_>,
    returned: Option<Value>,
) -> Step {
    let returned = match returned {
        Some(Value::Function(closure)) if !guards.is_empty() => {
            let mut closure = match super::resource::copy_guarded_closure(
                &closure,
                ctx.program,
                ctx.tables,
                ctx.work,
            ) {
                Ok(closure) => closure,
                Err(reason) => return Step::Fault(reason),
            };
            let filled = closure.filled.len();
            let mut copied = Vec::new();
            while let Some(job) = guards.next() {
                let mut guard = match super::resource::copy_guard(
                    job.guard(),
                    ctx.tables,
                    ctx.work,
                ) {
                    Ok(guard) => guard,
                    Err(reason) => return Step::Fault(reason),
                };
                guard.spot = match job.spot.checked_add(filled) {
                    Some(spot) => spot,
                    None => {
                        return Step::Fault(Reason::Host(
                            "guard spot overflow".into(),
                        ))
                    }
                };
                copied.push(guard);
            }
            closure.guards.extend(copied);
            Some(Value::Function(Rc::new(closure)))
        }
        other => other,
    };
    match (rest.take(), returned) {
        (Some(rest), Some(function)) => {
            let mut rest = crate::value::resource::Values(rest);
            let shape = if ctx.has_checked_context() {
                let Some(shape) = ctx.shape else {
                    return Step::Fault(Reason::Defect(
                        "missing overapplication shape".into(),
                    ));
                };
                match shape.remainder(0, ctx.tables, &ctx.work.independent()) {
                    Ok(shape) => Some(shape),
                    Err(reason) => return Step::Fault(reason),
                }
            } else {
                None
            };
            Step::Call(Invoke::Function(
                function,
                core::mem::take(&mut rest.0),
                shape,
            ))
        }
        (None, Some(value)) => Step::Done(value),
        (_, None) => unreachable!("an apply waits on the body"),
    }
}

fn then_step(
    call: &mut Option<(Value, Value)>,
    ctx: &Ctx<'_>,
    returned: &mut crate::value::resource::Values,
) -> Step {
    if call.is_some() {
        if let Err(reason) = ctx.work.allocation(1, 1, 1) {
            return Step::Fault(reason);
        }
    }
    match (call.take(), returned.0.pop()) {
        (Some((function, payload)), None) => {
            ctx.call_function(function, alloc::vec![payload], Callback::Then)
        }
        (None, Some(value)) => Step::Done(value),
        _ => unreachable!("a then calls once"),
    }
}

impl Map {
    fn step(
        &mut self,
        ctx: &Ctx<'_>,
        returned: &mut crate::value::resource::Values,
    ) -> Step {
        if self.index < self.items.len() {
            if let Err(reason) = ctx.work.allocation(1, 1, 2) {
                return Step::Fault(reason);
            }
        }
        if let Some(value) = returned.0.pop() {
            self.out.push(value);
        }
        if self.index < self.items.len() {
            let item = self.items[self.index].clone();
            self.index += 1;
            return ctx.call_function(
                self.function.clone(),
                alloc::vec![item],
                Callback::Map,
            );
        }
        let out = core::mem::take(&mut self.out);
        Step::Done(match self.wrap {
            None => Value::seq(out),
            Some((meaning, constructor)) => {
                Value::Record(Rc::new(crate::value::Record {
                    meaning,
                    constructor,
                    fields: out,
                }))
            }
        })
    }
}

impl Fold {
    fn step(
        &mut self,
        ctx: &Ctx<'_>,
        returned: &mut crate::value::resource::Values,
    ) -> Step {
        if !returned.0.is_empty() {
            if let Err(reason) = ctx.work.allocation(1, 1, 1) {
                return Step::Fault(reason);
            }
        }
        if self.index < self.items.len() {
            if let Err(reason) = ctx.work.allocation(1, 2, 3) {
                return Step::Fault(reason);
            }
        }
        if let Some(value) = returned.0.pop() {
            crate::value::resource::Values::drain(core::mem::replace(
                &mut self.acc,
                value,
            ));
        }
        if self.index < self.items.len() {
            let item = self.items[self.index].clone();
            self.index += 1;
            return ctx.call_function(
                self.function.clone(),
                alloc::vec![self.acc.clone(), item],
                Callback::Fold,
            );
        }
        Step::Done(core::mem::replace(&mut self.acc, Value::Unit))
    }
}

impl Filter {
    fn step(
        &mut self,
        ctx: &Ctx<'_>,
        returned: &mut crate::value::resource::Values,
    ) -> Step {
        if self.index < self.items.len() {
            if let Err(reason) = ctx.work.allocation(1, 1, 3) {
                return Step::Fault(reason);
            }
        }
        if let Some(value) = returned.0.pop() {
            let kept = self.current.take().expect("the tested item");
            if ctx.prelude.is_true(&value) {
                self.out.push(kept);
            }
        }
        if self.index < self.items.len() {
            let item = self.items[self.index].clone();
            self.index += 1;
            self.current = Some(item.clone());
            return ctx.call_function(
                self.function.clone(),
                alloc::vec![item],
                Callback::Filter,
            );
        }
        Step::Done(Value::seq(core::mem::take(&mut self.out)))
    }
}

#[cfg(test)]
#[path = "pending_tests.rs"]
mod native_owner_tests;
