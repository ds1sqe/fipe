//! Owned children have one parent and a greater ordinal. Registry references
//! inside a node remain the responsibility of its product.
use super::{Export, Import, Owner, Product, Result};
use crate::meter::transfer::{invalid, TransferBound};
use alloc::vec::Vec;

pub(super) fn freeze<'a, T, N>(
    root: &'a T,
    out: &mut Export<'_>,
    charge_ordinal: bool,
    mut encode: impl FnMut(
        &'a T,
        &mut dyn FnMut(&'a T, &mut Export<'_>) -> Result<usize>,
        &mut Export<'_>,
    ) -> Result<N>,
) -> Result<Vec<N>> {
    let mut nodes = Vec::new();
    let mut pending = Vec::new();
    let enqueue = |value,
                   depth,
                   nodes: &mut Vec<Option<N>>,
                   pending: &mut Vec<_>,
                   out: &mut Export<'_>| {
        out.meter.depth(depth)?;
        if charge_ordinal {
            out.meter.edges(1)?;
            out.meter.add(TransferBound::Bytes, 8)?;
        }
        out.meter.grow(nodes, 1)?;
        out.meter.grow(pending, 1)?;
        let index = nodes.len();
        nodes.push(None);
        pending.push((value, index, depth));
        Ok(index)
    };
    enqueue(root, 1_usize, &mut nodes, &mut pending, out)?;
    while let Some((value, index, depth)) = pending.pop() {
        out.meter.node()?;
        let next = depth.checked_add(1).ok_or_else(invalid)?;
        let node = encode(
            value,
            &mut |v, out| enqueue(v, next, &mut nodes, &mut pending, out),
            out,
        )?;
        nodes[index] = Some(node);
    }
    let mut frozen = Vec::new();
    out.meter.grow(&mut frozen, nodes.len())?;
    out.meter.work(nodes.len())?;
    for node in nodes {
        frozen.push(node.ok_or_else(invalid)?);
    }
    Ok(frozen)
}

struct Locals<T: Product>(Vec<Option<T>>);
impl<T: Product> Drop for Locals<T> {
    fn drop(&mut self) {
        for value in self.0.iter_mut().filter_map(Option::take) {
            value.release();
        }
    }
}

pub(super) fn thaw<N, T: Product>(
    nodes: &mut [N],
    input: &mut Import<'_>,
    mut decode: impl FnMut(
        &mut N,
        &mut dyn FnMut(usize, &mut Import<'_>) -> Result<T>,
        &mut Import<'_>,
    ) -> Result<T>,
) -> Result<T> {
    input.meter.add(TransferBound::Bytes, 8)?;
    let mut locals = Locals(Vec::new());
    input.meter.grow(&mut locals.0, nodes.len())?;
    input.meter.work(nodes.len())?;
    locals.0.resize_with(nodes.len(), || None);
    let mut heights = Vec::new();
    input.meter.grow(&mut heights, nodes.len())?;
    input.meter.work(nodes.len())?;
    heights.resize(nodes.len(), 0_usize);
    for (index, node) in nodes.iter_mut().enumerate().rev() {
        input.meter.allocation::<T>(4)?;
        input.meter.node()?;
        let mut height = 1;
        let mut child = |child: usize, input: &mut Import<'_>| {
            input.meter.edges(1)?;
            if child <= index {
                return Err(invalid());
            }
            let depth = *heights.get(child).ok_or_else(invalid)?;
            height = height.max(depth.checked_add(1).ok_or_else(invalid)?);
            locals.0[child].take().ok_or_else(invalid)
        };
        let mut value = Owner::new(decode(node, &mut child, input)?);
        input.meter.depth(height)?;
        heights[index] = height;
        locals.0[index] = Some(value.take());
    }
    let root = locals
        .0
        .first_mut()
        .and_then(Option::take)
        .ok_or_else(invalid)?;
    let mut root = Owner::new(root);
    if locals.0.iter().any(Option::is_some) {
        return Err(invalid());
    }
    Ok(root.take())
}
