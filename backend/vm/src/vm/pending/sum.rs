//! Summing a sequence by arithmetic or a written addition and zero.
use super::{
    invoke::{invoke_step, member_invoke, supplied_target},
    Ctx, Pending, Step,
};
use crate::{
    hir,
    value::{arith, float, Reason, Value},
    vm::{
        immediate::{is_float, seq},
        natives::{of_type, Of},
    },
};
use alloc::{rc::Rc, vec::Vec};

#[derive(Debug)]
pub struct Sum {
    items: Rc<Vec<Value>>,
    index: usize,
    acc: Option<Value>,
}

impl Drop for Sum {
    fn drop(&mut self) {
        crate::value::resource::Values::shared(&mut self.items);
        if let Some(value) = self.acc.take() {
            crate::value::resource::Values::drain(value);
        }
    }
}

impl Pending {
    pub(in crate::vm) fn sum(over: &Value) -> Result<Step, Reason> {
        let items = Rc::clone(seq(over)?);
        Ok(Step::Start(Self::Sum(Sum {
            items,
            index: 0,
            acc: None,
        })))
    }
}

impl Sum {
    /// Add the next item to the accumulator: at once for numbers, by
    /// the written `add` row for a record; the empty sum is the zero of
    /// the call's result meaning.
    pub(super) fn step(
        &mut self,
        ctx: &Ctx<'_>,
        returned: Option<Value>,
    ) -> Step {
        if let Some(value) = returned {
            self.acc = Some(value);
        }
        if self.acc.is_none() && self.items.is_empty() {
            return match ctx.result.as_ref().map(|ty| of_type(ty, ctx.tables)) {
                Some(Of::F32) => Step::Done(Value::F32(0.0)),
                Some(Of::F64) => Step::Done(Value::F64(0.0)),
                Some(Of::Integer) | None => Step::Done(arith::zero()),
                Some(_) => {
                    let Some(hir::Type::Meaning { index, .. }) = &ctx.result
                    else {
                        unreachable!()
                    };
                    zero_of(*index, ctx)
                }
            };
        }
        while self.index < self.items.len() {
            if let Err(reason) = ctx.work.allocation(0, 1, 1) {
                return Step::Fault(reason);
            }
            if let Some(acc) = &self.acc {
                if super::step::leaf(acc) {
                    if let Err(reason) = super::immediate::arithmetic(
                        super::natives::Native::Add,
                        acc,
                        &self.items[self.index],
                        ctx,
                    ) {
                        return Step::Fault(reason);
                    }
                }
                if let Err(reason) = ctx.work.allocation(2, 3, 3) {
                    return Step::Fault(reason);
                }
            }
            let item = self.items[self.index].clone();
            self.index += 1;
            let Some(acc) = self.acc.take() else {
                self.acc = Some(item);
                continue;
            };
            let mut pair =
                crate::value::resource::Values(alloc::vec![acc, item]);
            if is_float(&pair.0[0]) {
                match float::add(&pair.0[0], &pair.0[1]) {
                    Ok(value) => self.acc = Some(value),
                    Err(reason) => return Step::Fault(reason),
                }
            } else if super::step::leaf(&pair.0[0]) {
                self.acc = Some(arith::add(&pair.0[0], &pair.0[1]));
            } else {
                let item = pair.take(1);
                // Both machines select `add` by the sum's result type.
                return invoke_step(member_invoke(
                    ctx,
                    ctx.natives.members.add,
                    &pair.0[0],
                    alloc::vec![item],
                    (ctx.result, None),
                ));
            }
        }
        Step::Done(self.acc.take().expect("a sum"))
    }
}

/// The written `zero` of a meaning, for an empty sum of its values.
fn zero_of(meaning: usize, ctx: &Ctx<'_>) -> Step {
    let Some(member) = ctx.natives.members.zero else {
        return Step::Fault(Reason::Message("no zero".into()));
    };
    let fallback = hir::Type::Meaning {
        index: meaning,
        arguments: Vec::new(),
    };
    let ty = ctx.result.unwrap_or(&fallback);
    let selected = match super::dispatch::select_for(
        ctx.tables,
        ctx.prelude,
        member,
        Some(ty),
        None,
        ctx.work,
    ) {
        Ok(Some(selected)) => selected,
        Ok(None) => return Step::Fault(Reason::Message("no zero".into())),
        Err(reason) => return Step::Fault(reason),
    };
    match supplied_target(
        ctx,
        &ctx.tables.dispatch[member].rows[selected.row],
        &selected.bindings,
        Vec::new(),
        ctx.result,
        (member, selected.row),
    ) {
        Ok(Some(invoke)) => Step::Call(invoke),
        Ok(None) => Step::Fault(Reason::Message("no zero".into())),
        Err(reason) => Step::Fault(reason),
    }
}
