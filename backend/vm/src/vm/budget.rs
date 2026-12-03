//! The budget: a block pays for its nodes when it opens, a native for
//! its size before it acts; what cannot be paid Faults `Budget` at the
//! first node that cannot be paid.
use super::{natives::Native, Fault, Machine};
use crate::{
    mir,
    value::{typework, Reason, Value},
};
use alloc::vec::Vec;

impl Machine {
    /// Pay one unit per node, in order; the Fault is at the first node
    /// the budget left cannot pay, before anything of the block runs.
    pub(super) fn pay_nodes(
        &mut self,
        program: &mir::Program,
        nodes: &[usize],
    ) -> Result<(), Fault> {
        let left = self.left();
        let count = nodes.len() as u64;
        if count <= left {
            self.charged = self.charged.saturating_add(count);
            return Ok(());
        }
        self.charged = self.charged.saturating_add(left);
        let unpaid = usize::try_from(left).expect("below the node count");
        Err(Self::fault(program, nodes[unpaid], Reason::Budget))
    }

    /// Pay `units`, or Fault `Budget` (at the caller's node).
    #[doc(hidden)]
    pub const fn pay(&mut self, units: u64) -> Result<(), Reason> {
        let left = self.left();
        if units <= left {
            self.charged = self.charged.saturating_add(units);
            return Ok(());
        }
        self.charged = self.charged.saturating_add(left);
        Err(Reason::Budget)
    }

    /// Pay the unchanged logical price, bounding preflight by what remains.
    pub(super) fn pay_native(
        &mut self,
        native: Native,
        args: &[Value],
    ) -> Result<(), Reason> {
        let remaining = self.left();
        let proof = self
            .admission_meter
            .as_ref()
            .map(|meter| typework::Work::bounded(alloc::rc::Rc::clone(meter)));
        let units = size_with(native, args, remaining, proof.as_ref());
        if self
            .admission_meter
            .as_ref()
            .is_some_and(|meter| meter.exhausted().is_some())
        {
            return Err(Reason::Budget);
        }
        if let Some(units) = units {
            self.pay(units)
        } else {
            self.pay(remaining)?;
            Err(Reason::Budget)
        }
    }

    /// The units the run may still spend; without a budget, all.
    const fn left(&self) -> u64 {
        match self.budget {
            Some(budget) => budget.saturating_sub(self.charged),
            None => u64::MAX,
        }
    }
}

/// A representable price within the exact allowance; overflow is not MAX.
fn capped(price: Option<u64>, allowance: u64) -> Option<u64> {
    price.filter(|price| *price <= allowance)
}

/// The 64-bit limbs of an integer; an `Int` is one.
fn limbs(value: &Value) -> Option<u64> {
    match value {
        Value::Big(big) => {
            Some(u64::try_from(big.magnitude.bit_length()).ok()?.div_ceil(64))
        }
        _ => Some(1),
    }
}

fn length(value: &Value) -> Option<u64> {
    match value {
        Value::Seq(items) => u64::try_from(items.len()).ok(),
        _ => Some(0),
    }
}

/// Root costs zero; every queued child is an already-counted occurrence.
#[cfg(test)]
fn visited(value: &Value, allowance: u64) -> Option<u64> {
    visited_with(value, allowance, None)
}
fn visited_with(
    value: &Value,
    allowance: u64,
    proof: Option<&typework::Work>,
) -> Option<u64> {
    if let Some(proof) = proof {
        proof.edges(1).ok()?;
    }
    let mut count = 0_u64;
    let mut work: Vec<&Value> = alloc::vec![value];
    while let Some(value) = work.pop() {
        if let Some(proof) = proof {
            proof.nodes(1).ok()?;
            proof.proof(1).ok()?;
        }
        let below: &[Value] = match value {
            Value::Seq(parts) | Value::Tuple(parts) => parts,
            Value::Record(record) => &record.fields,
            Value::Packed(packed) => core::slice::from_ref(packed.value()),
            _ => &[],
        };
        let children = u64::try_from(below.len()).ok()?;
        count = capped(count.checked_add(children), allowance)?;
        // A wide node is rejected before growing the worklist.
        if let Some(proof) = proof {
            proof.edges(below.len()).ok()?;
            proof.proof(children).ok()?;
        }
        work.extend(below);
    }
    Some(count)
}

/// The original logical size term, or None before work exceeds its allowance.
#[cfg(test)]
fn size(native: Native, args: &[Value], allowance: u64) -> Option<u64> {
    size_with(native, args, allowance, None)
}
fn size_with(
    native: Native,
    args: &[Value],
    allowance: u64,
    proof: Option<&typework::Work>,
) -> Option<u64> {
    if let Some(proof) = proof {
        proof.nodes(args.len()).ok()?;
        proof.proof(u64::try_from(args.len()).ok()?).ok()?;
    }
    let integers = matches!(
        args,
        [Value::Int(_) | Value::Big(_), Value::Int(_) | Value::Big(_)]
    );
    let price = match native {
        Native::Add | Native::Sub | Native::Eq | Native::Cmp if integers => {
            limbs(&args[0])?.max(limbs(&args[1])?)
        }
        Native::Mul | Native::Div | Native::Rem if integers => {
            limbs(&args[0])?.checked_mul(limbs(&args[1])?)?
        }
        Native::Eq | Native::Cmp => {
            return args
                .get(1)
                .map_or(Some(0), |value| visited_with(value, allowance, proof))
        }
        Native::Show | Native::Default(_) => {
            return args
                .first()
                .map_or(Some(0), |value| visited_with(value, allowance, proof))
        }
        Native::Map
        | Native::Fold
        | Native::Filter
        | Native::Sum
        | Native::Count
        | Native::Sort
        | Native::Collect
        | Native::Concat
        | Native::Join
        | Native::Reverse
        | Native::Enumerate
        | Native::Zip
        | Native::Contains
        | Native::StartsWith
        | Native::EndsWith
        | Native::Replace => {
            return args.iter().try_fold(0_u64, |total, value| {
                capped(total.checked_add(length(value)?), allowance)
            });
        }
        Native::Flatten => {
            let Some(Value::Seq(items)) = args.first() else {
                return Some(0);
            };
            let outer =
                capped(Some(u64::try_from(items.len()).ok()?), allowance)?;
            // Reject the outer length before inspecting any inner item.
            if let Some(proof) = proof {
                proof.nodes(items.len()).ok()?;
                proof.proof(outer).ok()?;
            }
            return items.iter().try_fold(outer, |total, value| {
                capped(total.checked_add(length(value)?), allowance)
            });
        }
        Native::Drop | Native::Nth | Native::Take => match args {
            [Value::Int(count), over] => {
                u64::try_from(*count).unwrap_or(0).min(length(over)?)
            }
            [_, over] => length(over)?,
            _ => 0,
        },
        Native::First | Native::Head => match args.first() {
            Some(Value::Seq(items)) => u64::from(!items.is_empty()),
            _ => 0,
        },
        _ => 0,
    };
    capped(Some(price), allowance)
}

#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "budget_proof_tests.rs"]
mod proof_tests;
