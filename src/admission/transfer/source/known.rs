//! Known facts are owned trees; their packet representation is a flat arena.
use super::{invalid, Export, Import, Owner, Product, Result};
use crate::admission::cache::codec::codec_struct;
use crate::{
    limits::known::{Failure, Feed, Function, Known, Range, Take},
    types::{Type, TypeName},
};
use alloc::{boxed::Box, string::String, vec::Vec};

type Owned<T> = <T as Product>::Owned;

pub struct Frozen {
    nodes: Vec<Node>,
}
struct Node {
    failure: Owned<Option<Failure>>,
    meaning: Owned<Option<TypeName>>,
    phase: Owned<crate::limits::Phase>,
    pure: bool,
    demanded: bool,
    holding: Owned<Option<crate::limits::Holding>>,
    range: Owned<Option<Range>>,
    exact: Option<String>,
    boolean: Option<bool>,
    names: Owned<Vec<TypeName>>,
    parts: Vec<(String, usize)>,
    element: Option<usize>,
    constructor: Option<String>,
    function: Option<FrozenFunction>,
}
struct FrozenFunction {
    parameters: Owned<Vec<Option<Type>>>,
    result: usize,
    feeds: Owned<Option<Vec<Feed>>>,
    takes: Owned<Vec<Take>>,
}
codec_struct!(Frozen { nodes });
codec_struct!(Node {
    failure,
    meaning,
    phase,
    pure,
    demanded,
    holding,
    range,
    exact,
    boolean,
    names,
    parts,
    element,
    constructor,
    function,
});
codec_struct!(FrozenFunction {
    parameters,
    result,
    feeds,
    takes
});

impl Product for Known {
    type Owned = Frozen;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Frozen> {
        out.meter.add(super::super::TransferBound::Bytes, 8)?;
        let nodes =
            super::tree::freeze(self, out, false, |value, enqueue, out| {
                out.meter.add(super::super::TransferBound::Bytes, 10)?;
                out.meter.add(
                    super::super::TransferBound::Bytes,
                    value.parts.len().checked_mul(8).ok_or_else(invalid)?,
                )?;
                let mut parts = Vec::new();
                out.meter.payload::<(String, Self)>(value.parts.len())?;
                out.meter.grow(&mut parts, value.parts.len())?;
                out.meter.edges(value.parts.len())?;
                for (name, child) in &value.parts {
                    let name = name.freeze(out)?;
                    let child = enqueue(child, out)?;
                    parts.push((name, child));
                }
                let element = value
                    .element
                    .as_ref()
                    .map(|child| enqueue(child, out))
                    .transpose()?;
                if element.is_some() {
                    out.meter.payload::<Self>(1)?;
                    out.meter.edges(1)?;
                    out.meter.add(super::super::TransferBound::Bytes, 8)?;
                }
                let function = if let Some(function) = &value.function {
                    out.meter.payload::<Function>(1)?;
                    out.meter.node()?;
                    out.meter.edges(1)?;
                    out.meter.add(super::super::TransferBound::Bytes, 8)?;
                    Some(FrozenFunction {
                        parameters: function.parameters.freeze(out)?,
                        result: enqueue(&function.result, out)?,
                        feeds: function.feeds.freeze(out)?,
                        takes: function.takes.freeze(out)?,
                    })
                } else {
                    None
                };
                Ok(Node {
                    failure: value.failure.freeze(out)?,
                    meaning: value.meaning.freeze(out)?,
                    phase: value.phase.freeze(out)?,
                    pure: value.pure.freeze(out)?,
                    demanded: value.demanded.freeze(out)?,
                    holding: value.holding.freeze(out)?,
                    range: value.range.freeze(out)?,
                    exact: value.exact.freeze(out)?,
                    boolean: value.boolean.freeze(out)?,
                    names: value.names.freeze(out)?,
                    parts,
                    element,
                    constructor: value.constructor.freeze(out)?,
                    function,
                })
            })?;
        Ok(Frozen { nodes })
    }
    fn thaw(frozen: &mut Frozen, input: &mut Import<'_>) -> Result<Self> {
        super::tree::thaw(&mut frozen.nodes, input, |node, child, input| {
            input.meter.add(
                super::super::TransferBound::Bytes,
                10_usize
                    .checked_add(
                        node.parts.len().checked_mul(8).ok_or_else(invalid)?,
                    )
                    .and_then(|bytes| {
                        bytes.checked_add(
                            usize::from(node.element.is_some()) * 8,
                        )
                    })
                    .and_then(|bytes| {
                        bytes.checked_add(
                            usize::from(node.function.is_some()) * 8,
                        )
                    })
                    .ok_or_else(invalid)?,
            )?;
            let mut value = Owner::new(Self {
                failure: Option::<Failure>::thaw(&mut node.failure, input)?,
                meaning: Option::<TypeName>::thaw(&mut node.meaning, input)?,
                phase: crate::limits::Phase::thaw(&mut node.phase, input)?,
                pure: bool::thaw(&mut node.pure, input)?,
                demanded: bool::thaw(&mut node.demanded, input)?,
                holding: Option::<crate::limits::Holding>::thaw(
                    &mut node.holding,
                    input,
                )?,
                range: Option::<Range>::thaw(&mut node.range, input)?,
                exact: Option::<String>::thaw(&mut node.exact, input)?,
                boolean: Option::<bool>::thaw(&mut node.boolean, input)?,
                names: Vec::<TypeName>::thaw(&mut node.names, input)?,
                parts: Vec::new(),
                element: None,
                constructor: Option::<String>::thaw(
                    &mut node.constructor,
                    input,
                )?,
                function: None,
            });
            let known = value.0.as_mut().expect("known facts");
            input.meter.payload::<(String, Self)>(node.parts.len())?;
            input.meter.grow(&mut known.parts, node.parts.len())?;
            for (name, index) in &mut node.parts {
                let name = String::thaw(name, input)?;
                let part = child(*index, input)?;
                known.parts.push((name, part));
            }
            if let Some(index) = node.element {
                input.meter.payload::<Self>(1)?;
                input.meter.allocation::<Self>(1)?;
                known.element = Some(Box::new(child(index, input)?));
            }
            if let Some(function) = &mut node.function {
                input.meter.payload::<Function>(1)?;
                input.meter.node()?;
                input.meter.allocation::<Function>(1)?;
                let mut parameters = Owner::new(Vec::<Option<Type>>::thaw(
                    &mut function.parameters,
                    input,
                )?);
                let feeds =
                    Option::<Vec<Feed>>::thaw(&mut function.feeds, input)?;
                let takes = Vec::<Take>::thaw(&mut function.takes, input)?;
                let result = child(function.result, input)?;
                known.function = Some(Box::new(Function {
                    parameters: parameters.take(),
                    result,
                    feeds,
                    takes,
                }));
            }
            Ok(value.take())
        })
    }
    fn refs(
        _: &Frozen,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        Ok(())
    }
    fn remap(_: &mut Frozen, _: &[usize]) -> Result<()> {
        Ok(())
    }
    fn release(self) {
        let mut pending = alloc::vec![self];
        while let Some(mut value) = pending.pop() {
            pending.extend(
                core::mem::take(&mut value.parts)
                    .into_iter()
                    .map(|(_, value)| value),
            );
            if let Some(element) = value.element.take() {
                pending.push(*element);
            }
            if let Some(function) = value.function.take() {
                let Function {
                    parameters,
                    result,
                    feeds: _,
                    takes: _,
                } = *function;
                parameters.release();
                pending.push(result);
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
    fn deep_saved_facts_copy_and_drop_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let mut source = Known::default();
                for _ in 0..10_000 {
                    source = Known {
                        element: Some(Box::new(source)),
                        ..Known::default()
                    };
                }
                let source = Owner::new(source);
                let limits = TransferLimits {
                    depth: 10_001,
                    ..TransferLimits::default()
                };
                let mut meter = Meter::new(limits).unwrap();
                let mut out = Export::new(&mut meter);
                let mut frozen = source.get().freeze(&mut out).unwrap();
                assert_eq!(frozen.nodes.len(), 10_001);
                let mut short = Meter::new(TransferLimits {
                    depth: 10_000,
                    ..limits
                })
                .unwrap();
                let mut out = Export::new(&mut short);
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
                    moving: false,
                };
                let restored =
                    Owner::new(Known::thaw(&mut frozen, &mut input).unwrap());
                let mut cursor = restored.get();
                let mut count = 1;
                while let Some(element) = &cursor.element {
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
