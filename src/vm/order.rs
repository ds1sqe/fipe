//! `sort` and `count`: natives that compare the values they walk. A
//! comparison of two leaves, or with no written member in the unit, is
//! answered at once; any other is a structural walk in its own native
//! frame, which calls a written `cmp` or `eq` where it meets one.
use super::{
    calls::Invoke,
    immediate::seq,
    natives::{Callback, Ctx, Step},
    pending::Pending,
    walk::Walk,
};
use crate::value::{structural, Reason, Value};
use alloc::{boxed::Box, rc::Rc, vec::Vec};
use core::cmp::Ordering;

/// An `Ordering` value's order.
fn ordering_of(value: &Value) -> Ordering {
    match value {
        Value::Record(record) => match record.constructor {
            0 => Ordering::Less,
            1 => Ordering::Equal,
            _ => Ordering::Greater,
        },
        other => unreachable!("an Ordering, not {other:?}"),
    }
}

/// Whether two values compare without a call: both leaves, or no
/// written member of this name in the unit.
const fn plain(member: Option<usize>, a: &Value, b: &Value) -> bool {
    member.is_none() || (super::step::leaf(a) && super::step::leaf(b))
}

/// A walk in its own native frame, answering to the frame that asked.
fn walk(walk: Walk) -> Step {
    Step::Call(Invoke::Native(Box::new(Pending::Walk(walk))))
}

/// `sort`: the keys first, by the `by` function, then a stable bottom-up
/// merge of the positions, each comparison of two keys a move.
#[derive(Debug)]
pub(super) struct Sort {
    items: Rc<Vec<Value>>,
    by: Value,
    desc: bool,
    keys: Vec<Value>,
    /// The positions in their current order, and the merge's output.
    order: Vec<usize>,
    out: Vec<usize>,
    width: usize,
    /// The merge in progress: left `[i, mid)`, right `[j, end)`, the
    /// output at `k`, the pair `start..end` it covers.
    start: usize,
    i: usize,
    mid: usize,
    j: usize,
    end: usize,
    k: usize,
}

impl Drop for Sort {
    fn drop(&mut self) {
        crate::value::resource::Values::shared(&mut self.items);
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.by,
            Value::Unit,
        ));
        drop(crate::value::resource::Values(core::mem::take(
            &mut self.keys,
        )));
    }
}

impl Sort {
    pub(super) fn start(
        by: Value,
        desc: bool,
        over: &Value,
    ) -> Result<Step, Reason> {
        let items = Rc::clone(seq(over)?);
        let count = items.len();
        Ok(Step::Start(Pending::Sort(Self {
            items,
            by,
            desc,
            keys: Vec::with_capacity(count),
            order: (0..count).collect(),
            out: alloc::vec![0; count],
            width: 1,
            start: 0,
            i: 0,
            mid: 0,
            j: 0,
            end: 0,
            k: 0,
        })))
    }

    /// One move: a key or a comparison returned, or none to begin.
    pub(super) fn step(
        &mut self,
        ctx: &Ctx<'_>,
        returned: Option<Value>,
    ) -> Step {
        let count = self.items.len();
        if let Err(reason) = ctx.work.allocation(0, 0, 1) {
            if let Some(value) = returned {
                crate::value::resource::Values::drain(value);
            }
            return Step::Fault(reason);
        }
        if self.keys.len() < count {
            if self.keys.len() + usize::from(returned.is_some()) < count {
                if let Err(reason) = ctx.work.allocation(1, 1, 2) {
                    if let Some(value) = returned {
                        crate::value::resource::Values::drain(value);
                    }
                    return Step::Fault(reason);
                }
            }
            if let Some(key) = returned {
                self.keys.push(key);
            }
            if self.keys.len() < count {
                let item = self.items[self.keys.len()].clone();
                return ctx.call_function(
                    self.by.clone(),
                    alloc::vec![item],
                    Callback::Sort,
                );
            }
            self.open(0);
        } else if let Some(answer) = returned {
            self.decide(ordering_of(&answer));
        }
        let member = ctx.natives.members.cmp;
        while self.width < count {
            if let Err(reason) = ctx.work.proof(1) {
                return Step::Fault(reason);
            }
            if self.k == self.end {
                self.open(self.end);
                continue;
            }
            if self.i < self.mid && self.j < self.end {
                let right = &self.keys[self.order[self.j]];
                let left = &self.keys[self.order[self.i]];
                if plain(member, right, left)
                    && (!ctx.work.is_bounded()
                        || (super::step::leaf(right)
                            && super::step::leaf(left)))
                {
                    let ordering = if ctx.work.is_bounded() {
                        match super::immediate::order_leaf(right, left, ctx) {
                            Ok(ordering) => ordering,
                            Err(reason) => return Step::Fault(reason),
                        }
                    } else {
                        structural::cmp(right, left)
                    };
                    self.decide(ordering);
                    continue;
                }
                let projected = match key_type(ctx) {
                    Ok(ty) => ty,
                    Err(reason) => return Step::Fault(reason),
                };
                if let Err(reason) = ctx.work.allocation(2, 1, 2) {
                    return Step::Fault(reason);
                }
                return walk(
                    Walk::cmp(right.clone(), left.clone()).with_type(projected),
                );
            }
            let from = if self.i < self.mid {
                &mut self.i
            } else {
                &mut self.j
            };
            self.out[self.k] = self.order[*from];
            *from += 1;
            self.k += 1;
        }
        if let Err(reason) = ctx.work.allocation(1, count, count) {
            return Step::Fault(reason);
        }
        let sorted = self
            .order
            .iter()
            .map(|index| self.items[*index].clone())
            .collect();
        Step::Done(Value::seq(sorted))
    }

    /// The right key against the left: the right goes first only when it
    /// strictly precedes, so equal keys keep their order.
    fn decide(&mut self, right_to_left: Ordering) {
        let wanted = if self.desc {
            Ordering::Greater
        } else {
            Ordering::Less
        };
        let from = if right_to_left == wanted {
            &mut self.j
        } else {
            &mut self.i
        };
        self.out[self.k] = self.order[*from];
        *from += 1;
        self.k += 1;
    }

    /// Open the merge at `start`, or the next width when this pass ends.
    fn open(&mut self, start: usize) {
        let count = self.items.len();
        let mut start = start;
        if start >= count {
            core::mem::swap(&mut self.order, &mut self.out);
            self.width *= 2;
            start = 0;
        }
        self.start = start;
        self.i = start;
        self.mid = (start + self.width).min(count);
        self.j = self.mid;
        self.end = (start + 2 * self.width).min(count);
        self.k = start;
    }
}

/// `count`: each distinct item in its first order with how often it
/// occurs, items compared by `eq`.
#[derive(Debug)]
pub(super) struct Count {
    items: Rc<Vec<Value>>,
    index: usize,
    distinct: Vec<(Value, usize)>,
    /// The item being placed and the distinct one it is compared with.
    current: Option<Value>,
    probe: usize,
}

impl Drop for Count {
    fn drop(&mut self) {
        crate::value::resource::Values::shared(&mut self.items);
        for (value, _) in self.distinct.drain(..) {
            crate::value::resource::Values::drain(value);
        }
        if let Some(value) = self.current.take() {
            crate::value::resource::Values::drain(value);
        }
    }
}

impl Count {
    pub(super) fn start(over: &Value) -> Result<Step, Reason> {
        Ok(Step::Start(Pending::Count(Self {
            items: Rc::clone(seq(over)?),
            index: 0,
            distinct: Vec::new(),
            current: None,
            probe: 0,
        })))
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(super) fn step(
        &mut self,
        ctx: &Ctx<'_>,
        returned: Option<Value>,
    ) -> Step {
        if let Some(answer) = returned {
            self.answer(ctx.prelude.is_true(&answer));
        }
        let member = ctx.natives.members.eq;
        loop {
            if let Err(reason) = ctx.work.proof(1) {
                return Step::Fault(reason);
            }
            let Some(item) = self.current.clone() else {
                if self.index == self.items.len() {
                    if ctx.work.is_bounded() {
                        let count = self.distinct.len();
                        let allocation =
                            ctx.work.sum(count, 1).and_then(|nodes| {
                                ctx.work.product(count, 3).and_then(|edges| {
                                    ctx.work.allocation(nodes, edges, count)
                                })
                            });
                        if let Err(reason) = allocation {
                            return Step::Fault(reason);
                        }
                    }
                    let counts = core::mem::take(&mut self.distinct)
                        .into_iter()
                        .map(|(item, n)| ctx.prelude.count(item, n))
                        .collect();
                    return Step::Done(Value::seq(counts));
                }
                if let Err(reason) = ctx.work.allocation(0, 1, 1) {
                    return Step::Fault(reason);
                }
                self.current = Some(self.items[self.index].clone());
                self.index += 1;
                self.probe = 0;
                continue;
            };
            if self.probe == self.distinct.len() {
                if let Err(reason) = ctx.work.allocation(1, 1, 2) {
                    return Step::Fault(reason);
                }
                self.distinct.push((item, 1));
                self.current = None;
                continue;
            }
            let known = &self.distinct[self.probe].0;
            if plain(member, &item, known)
                && (!ctx.work.is_bounded()
                    || (super::step::leaf(&item) && super::step::leaf(known)))
            {
                let equal = if ctx.work.is_bounded() {
                    match super::immediate::equal_leaf(&item, known, ctx) {
                        Ok(equal) => equal,
                        Err(reason) => return Step::Fault(reason),
                    }
                } else {
                    structural::eq(&item, known)
                };
                self.answer(equal);
                continue;
            }
            let projected = match item_type(ctx) {
                Ok(ty) => ty,
                Err(reason) => return Step::Fault(reason),
            };
            if let Err(reason) = ctx.work.allocation(2, 1, 2) {
                return Step::Fault(reason);
            }
            return walk(Walk::eq(item, known.clone()).with_type(projected));
        }
    }

    /// The current item against the probed distinct one.
    fn answer(&mut self, equal: bool) {
        if equal {
            self.distinct[self.probe].1 += 1;
            self.current = None;
        } else {
            self.probe += 1;
        }
    }
}

fn key_type(
    ctx: &Ctx<'_>,
) -> Result<Option<crate::value::resource::Forest>, crate::value::Reason> {
    if !ctx.has_checked_context() {
        return Ok(None);
    }
    let Some(crate::ir::Type::Function { result, .. }) =
        ctx.shape.and_then(|shape| shape.parameters().first())
    else {
        return Err(crate::value::Reason::Host(
            "missing sort key result shape".into(),
        ));
    };
    super::resource::materialize(
        result,
        &[],
        &[],
        ctx.tables,
        &ctx.work.independent(),
        &mut Ok,
    )
    .map(Some)
}
fn item_type(
    ctx: &Ctx<'_>,
) -> Result<Option<crate::value::resource::Forest>, crate::value::Reason> {
    if !ctx.has_checked_context() {
        return Ok(None);
    }
    let original = match ctx.shape.and_then(|shape| shape.parameters().first())
    {
        Some(crate::ir::Type::Array { element, .. }) => Some(element.as_ref()),
        Some(crate::ir::Type::Meaning { index, arguments })
            if Some(*index) == ctx.prelude.vec =>
        {
            arguments.first()
        }
        _ => None,
    }
    .ok_or_else(|| {
        crate::value::Reason::Host("missing count element shape".into())
    })?;
    super::resource::materialize(
        original,
        &[],
        &[],
        ctx.tables,
        &ctx.work.independent(),
        &mut Ok,
    )
    .map(Some)
}

#[cfg(test)]
mod native_owner_tests {
    extern crate std;
    use super::*;
    use crate::value::resource::Values;

    #[test]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn sort_cross_field_aliases_and_weak_final_owners_drop_iteratively() {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                for alias_first in [false, true] {
                    let mut value = Value::Int(7);
                    for _ in 0..20_000 {
                        value = Value::Tuple(Rc::new(alloc::vec![value]));
                    }
                    let items = Rc::new(alloc::vec![value]);
                    let weak = Rc::downgrade(&items);
                    let alias = Value::Seq(Rc::clone(&items));
                    let by = Value::Function(Rc::new(crate::value::Closure {
                        body: 0,
                        captures: alloc::vec![Value::Seq(Rc::clone(&items))],
                        filled: Vec::new(),
                        meanings: Vec::new(),
                        guards: Vec::new(),
                    }));
                    let over = Value::Seq(items);
                    // Mechanical ownership stress: this state is never admitted or executed.
                    let step = Sort::start(by, false, &over).unwrap();
                    drop(Values(alloc::vec![over]));
                    if alias_first {
                        drop(Values(alloc::vec![alias]));
                        assert!(weak.upgrade().is_some());
                        drop(step);
                    } else {
                        drop(step);
                        let Value::Seq(items) = &alias else {
                            panic!("alias")
                        };
                        let mut value = &items[0];
                        for _ in 0..20_000 {
                            let Value::Tuple(parts) = value else {
                                panic!("retained tuple")
                            };
                            value = &parts[0];
                        }
                        assert!(matches!(value, Value::Int(7)));
                        drop(Values(alloc::vec![alias]));
                    }
                    assert!(weak.upgrade().is_none());
                }
                // No other strong reference: Weak must not prevent final-owner cleanup.
                let mut value = Value::Int(42);
                for _ in 0..20_000 {
                    value = Value::Seq(Rc::new(alloc::vec![value]));
                }
                let items = Rc::new(alloc::vec![value]);
                let weak = Rc::downgrade(&items);
                let over = Value::Seq(items);
                let step = Sort::start(Value::Unit, false, &over).unwrap();
                drop(Values(alloc::vec![over]));
                drop(step);
                assert!(weak.upgrade().is_none());
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
