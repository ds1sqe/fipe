//! Freezing a product into a graph: the export walk's nodes ordered
//! child-first, for a snapshot or for a cache entry over its base.
use super::{Base, Export, FrozenNode, Graph, Kind, Local, Product, Result};
use crate::meter::transfer::{invalid, TransferMeter};
use alloc::{collections::BTreeMap, vec::Vec};

pub(super) fn freeze_graph<T: Product>(
    value: &T,
    meter: &mut TransferMeter,
) -> Result<Graph<T::Owned>> {
    let mut export = Export::new(meter);
    let root = value.freeze(&mut export)?;
    let nodes = export.finish()?;
    order_graph::<T>(root, nodes, 0, None, meter)
}

// A cache entry's identity keys and retained owners follow its nodes into
// their final ordinals.
type Retained<'a> = (
    &'a mut BTreeMap<(Kind, usize), usize>,
    &'a mut Vec<Option<Local>>,
);

fn order_graph<T: Product>(
    mut root: T::Owned,
    mut nodes: Vec<FrozenNode>,
    base: usize,
    mut cache: Option<Retained<'_>>,
    meter: &mut TransferMeter,
) -> Result<Graph<T::Owned>> {
    if base == 0 && nodes.len() <= 1 {
        if let Some(node) = nodes.first() {
            node.refs(&mut |child| {
                meter.work(1)?;
                if child.is_some() {
                    Err(invalid())
                } else {
                    Ok(())
                }
            })?;
        }
        return Ok(Graph { root, nodes });
    }
    let mut indexes = node_order(&nodes, base, meter)?;
    for node in &mut nodes {
        let mut work = 0_usize;
        node.refs(&mut |_| {
            meter.work(1)?;
            work = work.checked_add(1).ok_or_else(invalid)?;
            Ok(())
        })?;
        meter.work(work)?;
        node.remap(&indexes)?;
    }
    let mut work = 0_usize;
    T::refs(&root, &mut |_| {
        meter.work(1)?;
        work = work.checked_add(1).ok_or_else(invalid)?;
        Ok(())
    })?;
    meter.work(work)?;
    T::remap(&mut root, &indexes)?;
    if let Some((keys, _)) = &mut cache {
        for index in keys.values_mut() {
            *index = indexes[*index];
        }
    }
    // Each swap installs one node at its final ordinal. Keep the permutation
    // aligned with the nodes until its remaining cycles are empty.
    meter.work(nodes.len())?;
    for start in 0..nodes.len() {
        while indexes[base + start] != base + start {
            meter.work(1)?;
            let destination = indexes[base + start] - base;
            indexes.swap(base + start, base + destination);
            nodes.swap(start, destination);
            if let Some((_, retained)) = &mut cache {
                retained.swap(start, destination);
            }
        }
    }
    Ok(Graph { root, nodes })
}

// A registry built parent-first often already provides reverse topological
// order. In that case every edge is acyclic by its ordinal alone. Ordinals
// below `base` are already placed nodes of an earlier cache entry.
fn node_order(
    nodes: &[FrozenNode],
    base: usize,
    meter: &mut TransferMeter,
) -> Result<Vec<usize>> {
    let end = base.checked_add(nodes.len()).ok_or_else(invalid)?;
    let mut indexes = Vec::new();
    meter.grow(&mut indexes, end)?;
    meter.work(nodes.len())?;
    let mut forward = true;
    for (index, node) in nodes.iter().enumerate() {
        node.refs(&mut |child| {
            meter.work(1)?;
            if let Some(child) = child {
                if child >= end {
                    return Err(invalid());
                }
                forward &= child < base || base + index < child;
            }
            Ok(())
        })?;
        if !forward {
            break;
        }
    }
    if forward {
        indexes.extend(0..base);
        indexes.extend((base..end).rev());
        return Ok(indexes);
    }
    let mut colors = Vec::new();
    meter.grow(&mut colors, nodes.len())?;
    meter.work(nodes.len())?;
    colors.resize(nodes.len(), 0_u8);
    let mut order = Vec::new();
    meter.grow(&mut order, nodes.len())?;
    let mut pending = Vec::new();
    for start in 0..nodes.len() {
        meter.work(1)?;
        if colors[start] != 0 {
            continue;
        }
        meter.grow(&mut pending, 1)?;
        pending.push((start, false));
        while let Some((index, leave)) = pending.pop() {
            meter.work(1)?;
            let color = colors.get_mut(index).ok_or_else(invalid)?;
            if leave {
                *color = 2;
                order.push(index);
                continue;
            }
            if *color == 2 {
                continue;
            }
            if *color == 1 {
                return Err(invalid());
            }
            *color = 1;
            meter.grow(&mut pending, 1)?;
            pending.push((index, true));
            nodes[index].refs(&mut |child| {
                meter.work(1)?;
                let Some(child) = child else {
                    return Ok(());
                };
                meter.edges(1)?;
                if child >= end {
                    return Err(invalid());
                }
                if child < base {
                    return Ok(());
                }
                meter.grow(&mut pending, 1)?;
                pending.push((child - base, false));
                Ok(())
            })?;
        }
    }

    indexes.extend(0..end);
    meter.work(order.len())?;
    for (destination, source) in order.iter().copied().enumerate() {
        indexes[base + source] = base + destination;
    }
    Ok(indexes)
}

/// Freeze a cache entry. Allocations already in `base` become base ordinals;
/// the returned base adds this entry's nodes after them.
pub fn freeze_entry<T: Product>(
    value: &T,
    base: Option<&Base>,
    meter: &mut TransferMeter,
) -> Result<(Graph<T::Owned>, Base)> {
    let mut export = Export::seeded(meter, base);
    let root = value.freeze(&mut export)?;
    export.drain()?;
    let Export {
        mut keys,
        nodes,
        retained,
        base: offset,
        ..
    } = export;
    let mut retained = retained.unwrap_or_default();
    let graph = order_graph::<T>(
        root,
        nodes,
        offset,
        Some((&mut keys, &mut retained)),
        meter,
    )?;
    let mut locals = Vec::with_capacity(offset + retained.len());
    locals.extend(
        base.iter()
            .flat_map(|base| &base.locals)
            .map(|local| local.as_ref().map(Local::share)),
    );
    locals.append(&mut retained);
    Ok((graph, Base { keys, locals }))
}
