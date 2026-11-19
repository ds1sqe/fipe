//! Constructor defaults retain their actual source links in a flat tree.
use super::{invalid, Export, Import, Owner, Product, Result};
use crate::{token::Span, typed::DefaultValue, types::Type};
use alloc::{boxed::Box, vec::Vec};

type Owned<T> = <T as Product>::Owned;
pub struct Frozen(Vec<Node>);
enum Node {
    Record {
        ty: Owned<Type>,
        fields: Vec<(Span, Owned<Type>, usize)>,
    },
    Array {
        ty: Owned<Type>,
        element: usize,
    },
    Leaf(Leaf),
}
enum Leaf {
    Prepared {
        contract: Owned<Option<crate::admission::ContractUse>>,
        selected: Owned<Box<crate::typed::Selected>>,
        meanings: Owned<Vec<Type>>,
        ty: Owned<Type>,
    },
    Declared {
        origin: Owned<crate::resolve::Origin>,
        value: Owned<crate::ast::ExprId>,
    },
    Expression(Owned<Box<crate::typed::DeclaredExpression>>),
    Type(Owned<Type>),
}
impl Leaf {
    fn freeze(value: &DefaultValue, out: &mut Export<'_>) -> Result<Self> {
        Ok(match value {
            DefaultValue::Prepared {
                contract,
                selected,
                meanings,
                ty,
            } => Self::Prepared {
                contract: contract.freeze(out)?,
                selected: selected.freeze(out)?,
                meanings: meanings.freeze(out)?,
                ty: ty.freeze(out)?,
            },
            DefaultValue::Declared { origin, value } => Self::Declared {
                origin: origin.freeze(out)?,
                value: value.freeze(out)?,
            },
            DefaultValue::Expression(value) => {
                Self::Expression(value.freeze(out)?)
            }
            DefaultValue::Type(ty) => Self::Type(ty.freeze(out)?),
            DefaultValue::Record { .. } | DefaultValue::Array { .. } => {
                return Err(invalid())
            }
        })
    }
    fn thaw(&self, input: &mut Import<'_>) -> Result<DefaultValue> {
        Ok(match self {
            Self::Prepared {
                contract,
                selected,
                meanings,
                ty,
            } => {
                let mut contract =
                    Owner::new(Option::<crate::admission::ContractUse>::thaw(
                        contract, input,
                    )?);
                let mut selected = Owner::new(
                    Box::<crate::typed::Selected>::thaw(selected, input)?,
                );
                let mut meanings =
                    Owner::new(Vec::<Type>::thaw(meanings, input)?);
                let mut ty = Owner::new(Type::thaw(ty, input)?);
                DefaultValue::Prepared {
                    contract: contract.take(),
                    selected: selected.take(),
                    meanings: meanings.take(),
                    ty: ty.take(),
                }
            }
            Self::Declared { origin, value } => DefaultValue::Declared {
                origin: crate::resolve::Origin::thaw(origin, input)?,
                value: crate::ast::ExprId::thaw(value, input)?,
            },
            Self::Expression(value) => DefaultValue::Expression(Box::<
                crate::typed::DeclaredExpression,
            >::thaw(
                value, input,
            )?),
            Self::Type(ty) => DefaultValue::Type(Type::thaw(ty, input)?),
        })
    }
    fn refs(
        &self,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        match self {
            Self::Prepared {
                contract,
                selected,
                meanings,
                ty,
            } => {
                Option::<crate::admission::ContractUse>::refs(contract, visit)?;
                Box::<crate::typed::Selected>::refs(selected, visit)?;
                Vec::<Type>::refs(meanings, visit)?;
                Type::refs(ty, visit)?;
            }
            Self::Declared { origin, value } => {
                crate::resolve::Origin::refs(origin, visit)?;
                crate::ast::ExprId::refs(value, visit)?;
            }
            Self::Expression(value) => {
                Box::<crate::typed::DeclaredExpression>::refs(value, visit)?;
            }
            Self::Type(ty) => Type::refs(ty, visit)?,
        }
        Ok(())
    }
    fn remap(&mut self, indexes: &[usize]) -> Result<()> {
        match self {
            Self::Prepared {
                contract,
                selected,
                meanings,
                ty,
            } => {
                Option::<crate::admission::ContractUse>::remap(
                    contract, indexes,
                )?;
                Box::<crate::typed::Selected>::remap(selected, indexes)?;
                Vec::<Type>::remap(meanings, indexes)?;
                Type::remap(ty, indexes)?;
            }
            Self::Declared { origin, value } => {
                crate::resolve::Origin::remap(origin, indexes)?;
                crate::ast::ExprId::remap(value, indexes)?;
            }
            Self::Expression(value) => {
                Box::<crate::typed::DeclaredExpression>::remap(value, indexes)?;
            }
            Self::Type(ty) => Type::remap(ty, indexes)?,
        }
        Ok(())
    }
    fn release(value: DefaultValue) {
        match value {
            DefaultValue::Prepared {
                contract,
                selected,
                meanings,
                ty,
            } => {
                contract.release();
                selected.release();
                meanings.release();
                ty.release();
            }
            DefaultValue::Declared { origin, value } => {
                origin.release();
                value.release();
            }
            DefaultValue::Expression(value) => value.release(),
            DefaultValue::Type(ty) => ty.release(),
            DefaultValue::Record { .. } | DefaultValue::Array { .. } => {
                unreachable!("default tree children were detached")
            }
        }
    }
}

impl Product for DefaultValue {
    type Owned = Frozen;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Frozen> {
        let nodes =
            super::tree::freeze(self, out, true, |value, enqueue, out| {
                out.meter.add(super::super::TransferBound::Bytes, 1)?;
                let node = match value {
                    Self::Record { ty, fields } => {
                        out.meter
                            .payload::<(Span, Type, Self)>(fields.len())?;
                        let ty = ty.freeze(out)?;
                        out.meter.add(super::super::TransferBound::Bytes, 8)?;
                        let mut copied = Vec::new();
                        out.meter.grow(&mut copied, fields.len())?;
                        for (span, ty, child) in fields {
                            copied.push((
                                span.freeze(out)?,
                                ty.freeze(out)?,
                                enqueue(child, out)?,
                            ));
                        }
                        Node::Record { ty, fields: copied }
                    }
                    Self::Array { ty, element } => {
                        out.meter.payload::<Self>(1)?;
                        Node::Array {
                            ty: ty.freeze(out)?,
                            element: enqueue(element, out)?,
                        }
                    }
                    leaf => Node::Leaf(Leaf::freeze(leaf, out)?),
                };
                Ok(node)
            })?;
        Ok(Frozen(nodes))
    }
    fn thaw(frozen: &Frozen, input: &mut Import<'_>) -> Result<Self> {
        super::tree::thaw(&frozen.0, input, |node, child, input| {
            input.meter.add(super::super::TransferBound::Bytes, 1)?;
            let value = match node {
                Node::Record { ty, fields } => {
                    input.meter.add(
                        super::super::TransferBound::Bytes,
                        fields
                            .len()
                            .checked_mul(8)
                            .and_then(|bytes| bytes.checked_add(8))
                            .ok_or_else(invalid)?,
                    )?;
                    input.meter.payload::<(Span, Type, Self)>(fields.len())?;
                    let mut value = Owner::new(Self::Record {
                        ty: Type::thaw(ty, input)?,
                        fields: Vec::new(),
                    });
                    let Self::Record { fields: copied, .. } =
                        value.0.as_mut().expect("default record")
                    else {
                        unreachable!()
                    };
                    input.meter.grow(copied, fields.len())?;
                    for (span, ty, index) in fields {
                        let span = Span::thaw(span, input)?;
                        let mut ty = Owner::new(Type::thaw(ty, input)?);
                        let value = child(*index, input)?;
                        copied.push((span, ty.take(), value));
                    }
                    value.take()
                }
                Node::Array { ty, element } => {
                    input.meter.add(super::super::TransferBound::Bytes, 8)?;
                    input.meter.payload::<Self>(1)?;
                    let mut ty = Owner::new(Type::thaw(ty, input)?);
                    input.meter.allocation::<Self>(1)?;
                    let element = child(*element, input)?;
                    Self::Array {
                        ty: ty.take(),
                        element: Box::new(element),
                    }
                }
                Node::Leaf(leaf) => leaf.thaw(input)?,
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
            match node {
                Node::Record { ty, fields } => {
                    Type::refs(ty, visit)?;
                    for (_, ty, _) in fields {
                        Type::refs(ty, visit)?;
                    }
                }
                Node::Array { ty, .. } => Type::refs(ty, visit)?,
                Node::Leaf(leaf) => leaf.refs(visit)?,
            }
        }
        Ok(())
    }
    fn remap(frozen: &mut Frozen, indexes: &[usize]) -> Result<()> {
        for node in &mut frozen.0 {
            match node {
                Node::Record { ty, fields } => {
                    Type::remap(ty, indexes)?;
                    for (_, ty, _) in fields {
                        Type::remap(ty, indexes)?;
                    }
                }
                Node::Array { ty, .. } => Type::remap(ty, indexes)?,
                Node::Leaf(leaf) => leaf.remap(indexes)?,
            }
        }
        Ok(())
    }
    fn release(self) {
        let mut pending = alloc::vec![self];
        while let Some(value) = pending.pop() {
            match value {
                Self::Record { ty, fields } => {
                    ty.release();
                    for (_, ty, value) in fields {
                        ty.release();
                        pending.push(value);
                    }
                }
                Self::Array { ty, element } => {
                    ty.release();
                    pending.push(*element);
                }
                leaf => Leaf::release(leaf),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::admission::{transfer::Meter, TransferLimits};

    #[test]
    fn deep_default_metadata_copies_and_drops_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let mut source = DefaultValue::Type(Type::Unit);
                for _ in 0..10_000 {
                    source = DefaultValue::Array {
                        ty: Type::Unit,
                        element: Box::new(source),
                    };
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
                let mut short = Meter::new(TransferLimits {
                    depth: 10_000,
                    ..limits
                })
                .unwrap();
                let mut out = Export {
                    meter: &mut short,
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
                let mut meter = Meter::new(limits).unwrap();
                let mut input = Import {
                    meter: &mut meter,
                    locals: Vec::new(),
                    depth: 0,
                };
                let restored = Owner::new(
                    DefaultValue::thaw(&frozen, &mut input).unwrap(),
                );
                let mut cursor = restored.get();
                let mut count = 1;
                while let DefaultValue::Array { element, .. } = cursor {
                    cursor = element;
                    count += 1;
                }
                assert_eq!(count, 10_001);
                drop(restored);
                drop(frozen);
                drop(source);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
