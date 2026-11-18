//! Prepared constants keep their nominal roots in the shared registry, while
//! their owned children use a separate flat arena.
use super::{invalid, Export, Import, Owner, Product, Ref, Result};
use crate::{ir::Constant, token::Magnitude, value::Meaning};
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};

pub struct Frozen(Vec<Node>);
enum Node {
    Unit,
    Integer {
        negative: bool,
        magnitude: Magnitude,
    },
    F32(u32),
    F64(u64),
    Text(String),
    Sequence(Vec<usize>),
    Tuple(Vec<usize>),
    Record {
        meaning: usize,
        constructor: usize,
        fields: Vec<usize>,
    },
    Packed {
        source: Ref<Meaning>,
        target: Ref<Meaning>,
        value: usize,
    },
}

fn enqueue<'a>(
    value: &'a Constant,
    depth: usize,
    nodes: &mut Vec<Option<Node>>,
    pending: &mut Vec<(&'a Constant, usize, usize)>,
    out: &mut Export<'_>,
) -> Result<usize> {
    out.meter.depth(depth)?;
    out.meter.edges(1)?;
    out.meter.add(super::super::TransferBound::Bytes, 8)?;
    out.meter.grow(nodes, 1)?;
    out.meter.grow(pending, 1)?;
    let index = nodes.len();
    nodes.push(None);
    pending.push((value, index, depth));
    Ok(index)
}

#[derive(Default)]
struct Locals(Vec<Option<Constant>>);
impl Drop for Locals {
    fn drop(&mut self) {
        for value in self.0.iter_mut().filter_map(Option::take) {
            value.release();
        }
    }
}
fn take(locals: &mut Locals, child: usize, parent: usize) -> Result<Constant> {
    if child <= parent {
        return Err(invalid());
    }
    locals
        .0
        .get_mut(child)
        .and_then(Option::take)
        .ok_or_else(invalid)
}

fn children(
    indices: &[usize],
    parent: usize,
    locals: &mut Locals,
    input: &mut Import<'_>,
) -> Result<crate::admission::producer::Constants> {
    let mut values = crate::admission::producer::Constants(Vec::new());
    input.meter.payload::<Constant>(indices.len())?;
    input.meter.add(
        super::super::TransferBound::Bytes,
        indices.len().checked_mul(8).ok_or_else(invalid)?,
    )?;
    input.meter.grow(&mut values.0, indices.len())?;
    for child in indices {
        input.meter.edges(1)?;
        values.0.push(take(locals, *child, parent)?);
    }
    Ok(values)
}

impl Product for Constant {
    type Owned = Frozen;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Frozen> {
        let mut nodes = Vec::new();
        let mut pending = Vec::new();
        enqueue(self, 1, &mut nodes, &mut pending, out)?;
        while let Some((value, index, depth)) = pending.pop() {
            out.meter.node()?;
            out.meter.add(super::super::TransferBound::Bytes, 1)?;
            let depth = depth.checked_add(1).ok_or_else(invalid)?;
            let node = match value {
                Self::Unit => Node::Unit,
                Self::Integer {
                    negative,
                    magnitude,
                } => Node::Integer {
                    negative: negative.freeze(out)?,
                    magnitude: magnitude.freeze(out)?,
                },
                Self::F32(bits) => Node::F32(bits.freeze(out)?),
                Self::F64(bits) => Node::F64(bits.freeze(out)?),
                Self::Text(text) => Node::Text(text.freeze(out)?),
                Self::Sequence(parts)
                | Self::Tuple(parts)
                | Self::Record { fields: parts, .. } => {
                    out.meter.payload::<Self>(parts.len())?;
                    out.meter.add(super::super::TransferBound::Bytes, 8)?;
                    let mut children = Vec::new();
                    out.meter.grow(&mut children, parts.len())?;
                    for child in parts {
                        children.push(enqueue(
                            child,
                            depth,
                            &mut nodes,
                            &mut pending,
                            out,
                        )?);
                    }
                    match value {
                        Self::Sequence(_) => Node::Sequence(children),
                        Self::Tuple(_) => Node::Tuple(children),
                        Self::Record {
                            meaning,
                            constructor,
                            ..
                        } => Node::Record {
                            meaning: meaning.freeze(out)?,
                            constructor: constructor.freeze(out)?,
                            fields: children,
                        },
                        _ => unreachable!("owned constant children"),
                    }
                }
                Self::Packed {
                    source,
                    target,
                    value,
                } => {
                    out.meter.payload::<Self>(1)?;
                    Node::Packed {
                        source: source.freeze(out)?,
                        target: target.freeze(out)?,
                        value: enqueue(
                            value,
                            depth,
                            &mut nodes,
                            &mut pending,
                            out,
                        )?,
                    }
                }
            };
            nodes[index] = Some(node);
        }
        let mut frozen = Vec::new();
        out.meter.grow(&mut frozen, nodes.len())?;
        out.meter.work(nodes.len())?;
        for node in nodes {
            frozen.push(node.ok_or_else(invalid)?);
        }
        Ok(Frozen(frozen))
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one checked arena pass, with a branch for each actual constant variant"
    )]
    fn thaw(frozen: &Frozen, input: &mut Import<'_>) -> Result<Self> {
        input.meter.add(super::super::TransferBound::Bytes, 8)?;
        let mut locals = Locals::default();
        input.meter.grow(&mut locals.0, frozen.0.len())?;
        input.meter.work(frozen.0.len())?;
        locals.0.resize_with(frozen.0.len(), || None);
        let mut heights = Vec::new();
        input.meter.grow(&mut heights, frozen.0.len())?;
        input.meter.work(frozen.0.len())?;
        heights.resize(frozen.0.len(), 0_usize);
        for (index, node) in frozen.0.iter().enumerate().rev() {
            input.meter.allocation::<Self>(4)?;
            input.meter.node()?;
            input.meter.add(super::super::TransferBound::Bytes, 1)?;
            let mut height = 1;
            let mut child = |child: usize| -> Result<()> {
                let depth = heights.get(child).copied().ok_or_else(invalid)?;
                if child <= index || depth == 0 {
                    return Err(invalid());
                }
                height = height.max(depth.checked_add(1).ok_or_else(invalid)?);
                Ok(())
            };
            match node {
                Node::Sequence(parts)
                | Node::Tuple(parts)
                | Node::Record { fields: parts, .. } => {
                    input.meter.add(
                        super::super::TransferBound::Bytes,
                        if matches!(node, Node::Record { .. }) {
                            24
                        } else {
                            8
                        },
                    )?;
                    if matches!(node, Node::Record { .. }) {
                        input.meter.work(2)?;
                    }
                    input.meter.work(parts.len())?;
                    for part in parts {
                        child(*part)?;
                    }
                }
                Node::Packed { value, .. } => {
                    input.meter.work(1)?;
                    child(*value)?;
                }
                _ => (),
            }
            input.meter.depth(height)?;
            let value = match node {
                Node::Unit => Self::Unit,
                Node::Integer {
                    negative,
                    magnitude,
                } => Self::Integer {
                    negative: bool::thaw(negative, input)?,
                    magnitude: Magnitude::thaw(magnitude, input)?,
                },
                Node::F32(bits) => Self::F32(u32::thaw(bits, input)?),
                Node::F64(bits) => Self::F64(u64::thaw(bits, input)?),
                Node::Text(text) => Self::Text(String::thaw(text, input)?),
                Node::Sequence(parts)
                | Node::Tuple(parts)
                | Node::Record { fields: parts, .. } => {
                    let mut parts = children(parts, index, &mut locals, input)?;
                    let fields = core::mem::take(&mut parts.0);
                    match node {
                        Node::Sequence(_) => Self::Sequence(fields),
                        Node::Tuple(_) => Self::Tuple(fields),
                        Node::Record {
                            meaning,
                            constructor,
                            ..
                        } => Self::Record {
                            meaning: *meaning,
                            constructor: *constructor,
                            fields,
                        },
                        _ => unreachable!("owned constant children"),
                    }
                }
                Node::Packed {
                    source,
                    target,
                    value,
                } => {
                    input.meter.add(super::super::TransferBound::Bytes, 8)?;
                    let source = Rc::<Meaning>::thaw(source, input)?;
                    let target = Rc::<Meaning>::thaw(target, input)?;
                    input.meter.allocation::<Self>(1)?;
                    input.meter.payload::<Self>(1)?;
                    input.meter.edges(1)?;
                    Self::Packed {
                        source,
                        target,
                        value: Box::new(take(&mut locals, *value, index)?),
                    }
                }
            };
            heights[index] = height;
            locals.0[index] = Some(value);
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
    fn refs(
        frozen: &Frozen,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        for node in &frozen.0 {
            visit(None)?;
            if let Node::Packed { source, target, .. } = node {
                visit(Some(source.0))?;
                visit(Some(target.0))?;
            }
        }
        Ok(())
    }
    fn remap(frozen: &mut Frozen, indexes: &[usize]) -> Result<()> {
        for node in &mut frozen.0 {
            if let Node::Packed { source, target, .. } = node {
                source.0 = *indexes.get(source.0).ok_or_else(invalid)?;
                target.0 = *indexes.get(target.0).ok_or_else(invalid)?;
            }
        }
        Ok(())
    }
    fn release(self) {
        drop(crate::admission::producer::Constants(alloc::vec![self]));
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::admission::{transfer::Meter, TransferLimits};

    #[test]
    fn deep_prepared_constants_copy_and_drop_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let mut source = Constant::Unit;
                for _ in 0..10_000 {
                    source = Constant::Tuple(alloc::vec![source]);
                }
                let source = Owner::new(source);
                let limits = TransferLimits {
                    depth: 10_001,
                    ..TransferLimits::default()
                };
                let mut meter = Meter::new(limits).unwrap();
                let mut out = Export {
                    meter: &mut meter,
                    keys: alloc::collections::BTreeMap::new(),
                    nodes: Vec::new(),
                    pending: Vec::new(),
                    depth: 0,
                };
                let frozen = source.get().freeze(&mut out).unwrap();
                assert_eq!(frozen.0.len(), 10_001);
                let mut meter = Meter::new(limits).unwrap();
                let mut input = Import {
                    meter: &mut meter,
                    locals: Vec::new(),
                    depth: 0,
                };
                let restored =
                    Owner::new(Constant::thaw(&frozen, &mut input).unwrap());
                let mut cursor = restored.get();
                let mut count = 1;
                while let Constant::Tuple(parts) = cursor {
                    assert_eq!(parts.len(), 1);
                    cursor = &parts[0];
                    count += 1;
                }
                assert_eq!(count, 10_001);
                drop(restored);
                let less = TransferLimits {
                    depth: 10_000,
                    ..limits
                };
                let mut meter = Meter::new(less).unwrap();
                let mut out = Export {
                    meter: &mut meter,
                    keys: alloc::collections::BTreeMap::new(),
                    nodes: Vec::new(),
                    pending: Vec::new(),
                    depth: 0,
                };
                assert!(matches!(
                    source.get().freeze(&mut out),
                    Err(crate::admission::TransferError::LimitExceeded {
                        bound: crate::admission::TransferBound::Depth,
                        ..
                    })
                ));
                let mut meter = Meter::new(less).unwrap();
                let mut input = Import {
                    meter: &mut meter,
                    locals: Vec::new(),
                    depth: 0,
                };
                assert!(matches!(
                    Constant::thaw(&frozen, &mut input),
                    Err(crate::admission::TransferError::LimitExceeded {
                        bound: crate::admission::TransferBound::Depth,
                        ..
                    })
                ));
                drop(frozen);
                drop(source);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
