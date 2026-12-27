//! Runtime values: the frozen form of a value and of its payloads, and the
//! data packet that holds one value graph.
use super::product::freeze_vector;
use super::{
    Data, Export, FrozenNode, Import, Kind, Local, Owner, Pending, Product,
    Ref, Result, Witnesses,
};
use crate::hir::Type;
use crate::meter::transfer::{
    invalid, TransferBound, TransferError, TransferMeter,
};
use crate::value::Value;
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
use core::marker::PhantomData;

impl Data {
    pub(in super::super) fn freeze_data(
        root: &crate::value::Value,
        meter: &mut TransferMeter,
    ) -> Result<Self> {
        use crate::value::Value;
        meter.set_data_only();
        meter.payload::<Value>(1)?;
        meter.edges(1)?; // the root occurrence
        let mut out = Export::new(meter);
        // Each frame holds a prefix of already copied children. Register the
        // backing only once all of its child ordinals exist.
        let mut parents: Vec<(&Rc<Vec<Value>>, Vec<FrozenValue>)> = Vec::new();
        let mut next = Some(root);
        let root = loop {
            let atom = if let Some(value) = next {
                if let Value::Seq(parts) | Value::Tuple(parts) = value {
                    let key = (Kind::Values, Rc::as_ptr(parts) as usize);
                    if out.find(key)?.is_none() {
                        out.meter.depth(parents.len() + 1)?;
                        out.meter.payload::<Vec<Value>>(1)?;
                        out.meter.allocation::<Vec<FrozenValue>>(1)?;
                        let children =
                            freeze_vector::<Value>(parts.len(), out.meter)?;
                        out.meter.grow(&mut parents, 1)?;
                        parents.push((parts, children));
                        next = parts.first();
                        continue;
                    }
                }
                value.freeze(&mut out)?
            } else {
                let (parts, children) = parents.pop().ok_or_else(invalid)?;
                let index =
                    out.reserve((Kind::Values, Rc::as_ptr(parts) as usize))?;
                out.nodes[index] = FrozenNode::Values(Box::new(children));
                let value = parents
                    .last()
                    .map_or(root, |(parts, copied)| &parts[copied.len()]);
                value.freeze(&mut out)?
            };
            let Some((parts, copied)) = parents.last_mut() else {
                break atom;
            };
            copied.push(atom);
            next = parts.get(copied.len());
        };
        let graph = Self {
            root,
            nodes: out.finish()?,
        };
        graph.data_depth(meter)?;
        Ok(graph)
    }

    pub(in super::super) fn thaw_data(
        &mut self,
        meter: &mut TransferMeter,
    ) -> Result<crate::value::Value> {
        meter.set_data_only();
        meter.edges(1)?;
        meter.payload::<crate::value::Value>(1)?;
        meter.run().nodes(self.nodes.len())?;
        self.data_depth(meter)?;
        // transfer::new already reserved the root cleanup worklist.
        let mut input = self.import(meter)?;
        thaw_prepaid(&mut self.root, &mut input)
    }

    // Each previously decoded backing allocation has one height, even when
    // reached under both Seq and Tuple tags or along paths of different depth.
    fn data_depth(&self, meter: &mut TransferMeter) -> Result<()> {
        fn container(value: &FrozenValue) -> Result<Option<usize>> {
            match value {
                FrozenValue::Unit
                | FrozenValue::Int(_)
                | FrozenValue::F32(_)
                | FrozenValue::F64(_)
                | FrozenValue::Big(_)
                | FrozenValue::Text(_) => Ok(None),
                FrozenValue::Seq(r) | FrozenValue::Tuple(r) => Ok(Some(r.0)),
                FrozenValue::Record(_)
                | FrozenValue::Closure(_)
                | FrozenValue::Packed(_)
                | FrozenValue::Meaning(_) => Err(invalid()),
            }
        }
        let root = container(&self.root)?;
        let mut root_height = root.is_none().then_some(1);
        let mut heights = Vec::new();
        for (index, node) in self.nodes.iter().enumerate() {
            let parts = match node {
                FrozenNode::Big(_) | FrozenNode::Text(_) => continue,
                FrozenNode::Values(parts) => parts,
                _ => return Err(invalid()),
            };
            let mut height = 1;
            meter.work(parts.len())?;
            for part in parts.iter() {
                let child = if let Some(child) = container(part)? {
                    heights
                        .get(child)
                        .copied()
                        .filter(|h| *h > 0)
                        .ok_or_else(invalid)?
                } else {
                    1_usize
                };
                height = height.max(child.checked_add(1).ok_or_else(invalid)?);
            }
            if Some(index) == root {
                root_height = Some(height);
            }
            // Leaves have an implicit height of one. Only a container with a
            // later potential parent needs a slot, so flat lists need none.
            if index + 1 < self.nodes.len() {
                if heights.is_empty() {
                    meter.grow(&mut heights, self.nodes.len())?;
                    meter.work(self.nodes.len())?;
                    heights.resize(self.nodes.len(), 0);
                }
                heights[index] = height;
            }
        }
        meter.depth(root_height.ok_or_else(invalid)?)
    }
}

pub enum FrozenValue {
    Unit,
    Int(i64),
    F32(u32),
    F64(u64),
    Big(Ref<crate::value::BigInt>),
    Text(Ref<String>),
    Seq(Ref<Vec<crate::value::Value>>),
    Tuple(Ref<Vec<crate::value::Value>>),
    Record(Ref<crate::value::Record>),
    Closure(Ref<crate::value::Closure>),
    Meaning(Ref<crate::hir::owned::Meaning>),
    Packed(Ref<crate::value::Packed>),
}
crate::codec::codec_enum!(FrozenValue {
    Unit,
    Int(a),
    F32(a),
    F64(a),
    Big(a),
    Text(a),
    Seq(a),
    Tuple(a),
    Record(a),
    Closure(a),
    Meaning(a),
    Packed(a),
});

fn thaw_prepaid(
    value: &mut FrozenValue,
    input: &mut Import<'_>,
) -> Result<Value> {
    input.meter.add(TransferBound::Bytes, 1)?;
    Ok(match value {
        FrozenValue::Unit => Value::Unit,
        FrozenValue::Int(v) => Value::Int(i64::thaw(v, input)?),
        FrozenValue::F32(v) if f32::from_bits(*v).is_finite() => {
            Value::F32(f32::from_bits(u32::thaw(v, input)?))
        }
        FrozenValue::F64(v) if f64::from_bits(*v).is_finite() => {
            Value::F64(f64::from_bits(u64::thaw(v, input)?))
        }
        FrozenValue::Big(v) => {
            Value::Big(<Rc<crate::value::BigInt> as Product>::thaw(v, input)?)
        }
        FrozenValue::Text(v) => {
            Value::Text(<Rc<String> as Product>::thaw(v, input)?)
        }
        FrozenValue::Seq(v) => {
            Value::Seq(<Rc<Vec<Value>> as Product>::thaw(v, input)?)
        }
        FrozenValue::Tuple(v) => {
            Value::Tuple(<Rc<Vec<Value>> as Product>::thaw(v, input)?)
        }
        FrozenValue::Record(v) => Value::Record(
            <Rc<crate::value::Record> as Product>::thaw(v, input)?,
        ),
        FrozenValue::Closure(v) => Value::Function(
            <Rc<crate::value::Closure> as Product>::thaw(v, input)?,
        ),
        FrozenValue::Meaning(v) => {
            Value::Meaning(<Rc<crate::hir::owned::Meaning> as Product>::thaw(
                v, input,
            )?)
        }
        FrozenValue::Packed(v) => Value::Packed(
            <Rc<crate::value::Packed> as Product>::thaw(v, input)?,
        ),
        FrozenValue::F32(_) | FrozenValue::F64(_) => return Err(invalid()),
    })
}

impl Product for crate::value::Value {
    type Owned = FrozenValue;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        out.meter.allocation::<Self>(4)?;
        out.meter.add(TransferBound::Bytes, 1)?;
        Ok(match self {
            Self::Unit => FrozenValue::Unit,
            Self::Int(v) => FrozenValue::Int(v.freeze(out)?),
            Self::F32(v) if v.is_finite() => {
                FrozenValue::F32(v.to_bits().freeze(out)?)
            }
            Self::F64(v) if v.is_finite() => {
                FrozenValue::F64(v.to_bits().freeze(out)?)
            }
            Self::Big(v) => {
                if !crate::admit::transfer::canonical_big(
                    v.negative,
                    &v.magnitude,
                ) {
                    return Err(invalid());
                }
                FrozenValue::Big(v.freeze(out)?)
            }
            Self::Text(v) => FrozenValue::Text(v.freeze(out)?),
            Self::Seq(v) => FrozenValue::Seq(v.freeze(out)?),
            Self::Tuple(v) => FrozenValue::Tuple(v.freeze(out)?),
            Self::Record(v) => FrozenValue::Record(v.freeze(out)?),
            Self::Function(v) => FrozenValue::Closure(v.freeze(out)?),
            Self::Meaning(v) => FrozenValue::Meaning(v.freeze(out)?),
            Self::Packed(v) => FrozenValue::Packed(v.freeze(out)?),
            Self::Resource(_) => {
                return Err(TransferError::Affinity {
                    at: crate::admit::Locator::default(),
                })
            }
            Self::F32(_) | Self::F64(_) => return Err(invalid()),
        })
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        input.meter.allocation::<Self>(4)?;
        thaw_prepaid(value, input)
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        let index = match value {
            FrozenValue::Big(v) => v.0,
            FrozenValue::Text(v) => v.0,
            FrozenValue::Seq(v) | FrozenValue::Tuple(v) => v.0,
            FrozenValue::Record(v) => v.0,
            FrozenValue::Closure(v) => v.0,
            FrozenValue::Meaning(v) => v.0,
            FrozenValue::Packed(v) => v.0,
            FrozenValue::Unit
            | FrozenValue::Int(_)
            | FrozenValue::F32(_)
            | FrozenValue::F64(_) => return Ok(()),
        };
        visit(Some(index))
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        let index = match value {
            FrozenValue::Big(v) => &mut v.0,
            FrozenValue::Text(v) => &mut v.0,
            FrozenValue::Seq(v) | FrozenValue::Tuple(v) => &mut v.0,
            FrozenValue::Record(v) => &mut v.0,
            FrozenValue::Closure(v) => &mut v.0,
            FrozenValue::Meaning(v) => &mut v.0,
            FrozenValue::Packed(v) => &mut v.0,
            FrozenValue::Unit
            | FrozenValue::Int(_)
            | FrozenValue::F32(_)
            | FrozenValue::F64(_) => return Ok(()),
        };
        *index = *indexes.get(*index).ok_or_else(invalid)?;
        Ok(())
    }
    fn release(self) {
        crate::value::resource::Values::drain(self);
    }
}

product_struct!(FrozenBig, crate::value::BigInt, { negative: bool, magnitude: crate::token::Magnitude });
product_struct!(FrozenRecord, crate::value::Record, { meaning: usize, constructor: usize, fields: Vec<crate::value::Value> }, drop);
product_struct!(FrozenClosure, crate::value::Closure, {
    body: usize, captures: Vec<crate::value::Value>, meanings: Vec<crate::hir::Type>,
    filled: Vec<crate::value::Value>, guards: Vec<crate::value::Guard>,
}, drop);
product_struct!(FrozenGuard, crate::value::Guard, {
    spot: usize, entry: usize, predicate: crate::hir::Predicate, witnesses: Rc<Witnesses>,
}, drop);
product_struct!(FrozenAssociation, crate::value::PackAssociation, { bindings: Vec<(usize, Rc<()>)> });
impl Product for Rc<Witnesses> {
    type Owned = Ref<Witnesses>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        out.meter.edges(1)?;
        out.meter.add(TransferBound::Bytes, 8)?;
        let key = (Kind::Witnesses, Self::as_ptr(self).cast::<()>() as usize);
        if let Some(index) = out.find(key)? {
            return Ok(Ref(index, PhantomData));
        }
        let index = out.reserve(key)?;
        out.schedule(index, Pending::Witnesses(Self::clone(self)))?;
        Ok(Ref(index, PhantomData))
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        input.meter.add(TransferBound::Bytes, 8)?;
        input.meter.edges(1)?;
        match input.locals.get(value.0) {
            Some(Local::Witnesses(value)) => Ok(Self::clone(value)),
            _ => Err(invalid()),
        }
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        visit(Some(value.0))
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        value.0 = *indexes.get(value.0).ok_or_else(invalid)?;
        Ok(())
    }
    fn release(self) {
        drop(self);
    }
}

impl Product for crate::hir::owned::Meaning {
    type Owned = crate::hir::owned::Forest;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        crate::admit::transfer::copy::ir_type(out.meter, self.as_type())
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        Ok(Self::new(<Type as Product>::thaw(value, input)?))
    }
    fn refs(
        _: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        Ok(())
    }
    fn remap(_: &mut Self::Owned, _: &[usize]) -> Result<()> {
        Ok(())
    }
    fn release(self) {
        drop(self);
    }
}

pub struct FrozenPacked {
    source: Ref<crate::hir::owned::Meaning>,
    target: Ref<crate::hir::owned::Meaning>,
    value: FrozenValue,
    association: Option<Ref<crate::value::PackAssociation>>,
}
crate::codec::codec_struct!(FrozenPacked {
    source,
    target,
    value,
    association
});
impl Product for crate::value::Packed {
    type Owned = FrozenPacked;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        let (source, target) = self.roots();
        let association = if let Some(association) = self.association() {
            let key =
                (Kind::Association, core::ptr::from_ref(association) as usize);
            let index = if let Some(index) = out.find(key)? {
                index
            } else {
                let index = out.reserve(key)?;
                out.meter.allocation::<FrozenAssociation>(1)?;
                out.meter.payload::<crate::value::PackAssociation>(1)?;
                let copied = association.freeze(out)?;
                out.set(index, FrozenNode::Association(Box::new(copied)));
                index
            };
            Some(Ref(index, PhantomData))
        } else {
            None
        };
        out.meter.add(TransferBound::Bytes, 1)?;
        if association.is_some() {
            out.meter.edges(1)?;
            out.meter.add(TransferBound::Bytes, 8)?;
        }
        Ok(FrozenPacked {
            source: source.freeze(out)?,
            target: target.freeze(out)?,
            value: self.value().freeze(out)?,
            association,
        })
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        // Its private payload's iterative release uses one temporary Rc shell.
        input.meter.allocation::<Self>(1)?;
        input.meter.allocation::<usize>(2)?;
        input.meter.allocation::<crate::value::Value>(4)?;
        let source = <Rc<crate::hir::owned::Meaning> as Product>::thaw(
            &mut value.source,
            input,
        )?;
        let target = <Rc<crate::hir::owned::Meaning> as Product>::thaw(
            &mut value.target,
            input,
        )?;
        let mut payload =
            Owner::new(crate::value::Value::thaw(&mut value.value, input)?);
        let association =
            <Option<Rc<crate::value::PackAssociation>> as Product>::thaw(
                &mut value.association,
                input,
            )?;
        Ok(Self::transfer_roots(
            source,
            target,
            payload.take(),
            association,
        ))
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        visit(Some(value.source.0))?;
        visit(Some(value.target.0))?;
        crate::value::Value::refs(&value.value, visit)?;
        if let Some(association) = &value.association {
            visit(Some(association.0))?;
        }
        Ok(())
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        value.source.0 = *indexes.get(value.source.0).ok_or_else(invalid)?;
        value.target.0 = *indexes.get(value.target.0).ok_or_else(invalid)?;
        crate::value::Value::remap(&mut value.value, indexes)?;
        if let Some(association) = &mut value.association {
            association.0 = *indexes.get(association.0).ok_or_else(invalid)?;
        }
        Ok(())
    }
    fn release(self) {
        // Packed's private payload is released by the existing iterative owner.
        crate::value::resource::Values::drain(crate::value::Value::Packed(
            Rc::new(self),
        ));
    }
}
