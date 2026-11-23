//! Prepared constants keep their nominal roots in the shared registry, while
//! their owned children use a separate flat arena.
use super::{invalid, Export, Import, Product, Ref, Result};
use crate::admission::cache::codec::{codec_enum, codec_struct};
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
codec_struct!(Frozen { 0 });
codec_enum!(Node {
    Unit,
    Integer { negative, magnitude },
    F32(a),
    F64(a),
    Text(a),
    Sequence(a),
    Tuple(a),
    Record { meaning, constructor, fields },
    Packed { source, target, value },
});

fn children(
    indices: &[usize],
    take: &mut dyn FnMut(usize, &mut Import<'_>) -> Result<Constant>,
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
        values.0.push(take(*child, input)?);
    }
    Ok(values)
}

impl Product for Constant {
    type Owned = Frozen;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Frozen> {
        let nodes =
            super::tree::freeze(self, out, true, |value, enqueue, out| {
                out.meter.add(super::super::TransferBound::Bytes, 1)?;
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
                            children.push(enqueue(child, out)?);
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
                            value: enqueue(value, out)?,
                        }
                    }
                };
                Ok(node)
            })?;
        Ok(Frozen(nodes))
    }
    fn thaw(frozen: &mut Frozen, input: &mut Import<'_>) -> Result<Self> {
        super::tree::thaw(&mut frozen.0, input, |node, child, input| {
            input.meter.add(super::super::TransferBound::Bytes, 1)?;
            match &*node {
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
                }
                Node::Packed { .. } => {
                    input.meter.work(1)?;
                }
                _ => (),
            }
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
                    let mut parts = children(parts, child, input)?;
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
                    Self::Packed {
                        source,
                        target,
                        value: Box::new(child(*value, input)?),
                    }
                }
            };
            Ok(value)
        })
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
    use super::super::Owner;
    use super::*;
    use crate::admission::{transfer::Meter, TransferLimits};

    #[test]
    fn prepared_constant_tree_rejects_an_unreferenced_node() {
        let mut meter = Meter::new(TransferLimits::default()).unwrap();
        let mut input = Import {
            meter: &mut meter,
            locals: Vec::new(),
            depth: 0,
            moving: false,
        };
        let mut frozen = Frozen(alloc::vec![Node::Unit, Node::Unit]);
        assert!(matches!(
            Constant::thaw(&mut frozen, &mut input),
            Err(crate::admission::TransferError::InvalidPacket { .. })
        ));
    }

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
                let mut out = Export::new(&mut meter);
                let mut frozen = source.get().freeze(&mut out).unwrap();
                assert_eq!(frozen.0.len(), 10_001);
                let mut meter = Meter::new(limits).unwrap();
                let mut input = Import {
                    meter: &mut meter,
                    locals: Vec::new(),
                    depth: 0,
                    moving: false,
                };
                let restored = Owner::new(
                    Constant::thaw(&mut frozen, &mut input).unwrap(),
                );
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
                let mut out = Export::new(&mut meter);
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
                    moving: false,
                };
                assert!(matches!(
                    Constant::thaw(&mut frozen, &mut input),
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
