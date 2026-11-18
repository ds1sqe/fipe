//! A diagnostic cause chain is stored flat, with its actual terminal reason.
use super::{invalid, Export, Import, Owner, Product, Result};
use crate::infer::Reason;
use alloc::{boxed::Box, string::String, vec::Vec};
type Owned<T> = <T as Product>::Owned;
pub struct Frozen {
    defaults: Vec<String>,
    leaf: Option<Leaf>,
}

macro_rules! leaves {
    ({$($variant:ident {$($field:ident: $ty:ty),* $(,)?}),* $(,)?}, {$($unit:ident),* $(,)?}) => {
        enum Leaf { $($variant {$($field: Owned<$ty>,)*},)* $($unit,)* }
        fn freeze_leaf(value: &Reason, out: &mut Export<'_>) -> Result<Leaf> {
            out.meter.node()?; out.meter.add(super::super::TransferBound::Bytes, 1)?;
            Ok(match value {
                $(Reason::$variant {$($field,)*} => Leaf::$variant {$($field: $field.freeze(out)?,)*},)*
                $(Reason::$unit => Leaf::$unit,)*
                Reason::Default { .. } => return Err(invalid()),
            })
        }
        fn thaw_leaf(value: &Leaf, input: &mut Import<'_>) -> Result<Reason> {
            input.meter.node()?;
            input.meter.add(super::super::TransferBound::Bytes, 1)?;
            Ok(match value {
                $(Leaf::$variant {$($field,)*} => {
                    $(let mut $field = Owner::new(<$ty as Product>::thaw($field, input)?);)*
                    Reason::$variant {$($field: $field.take(),)*}
                },)*
                $(Leaf::$unit => Reason::$unit,)*
            })
        }
        impl Leaf {
            fn refs(&self, visit: &mut dyn FnMut(Option<usize>) -> Result<()>) -> Result<()> {
        visit(None)?;
                match self {
                    $(Self::$variant {$($field,)*} => {$(<$ty as Product>::refs($field, visit)?;)*},)*
                    $(Self::$unit => (),)*
                } Ok(())
            }
            fn remap(&mut self, indexes: &[usize]) -> Result<()> {
                match self {
                    $(Self::$variant {$($field,)*} => {$(<$ty as Product>::remap($field, indexes)?;)*},)*
                    $(Self::$unit => (),)*
                } Ok(())
            }
        }
        fn release_leaf(value: Reason) {
            match value {
                $(Reason::$variant {$($field,)*} => {$($field.release();)*},)*
                $(Reason::$unit => (),)*
                Reason::Default { .. } => unreachable!("cause chain was detached"),
            }
        }
    };
}
leaves!({
Spots { problem: crate::decl::SpotProblem },
CallReading { style: crate::ast::CallStyle },
Mismatch { expected: crate::types::Type, actual: crate::types::Type, other: crate::token::Span },
OutcomeText { family: crate::types::Type },
NoField { ty: crate::types::Type, other: crate::token::Span },
ClaimBlock { claim: crate::types::Type, problem: String },
MissingClaim { ty: crate::types::Type, claim: crate::types::Type },
MissingMember { ty: crate::types::Type, name: String },
NoCommonMeaning { forms: Vec<String> },
ResourceInFile { module: String },
Conversion { source: Option<crate::types::Type>, target: crate::types::Type, candidates: Vec<crate::types::Type> },
DeclarationValue { name: String, origin: crate::resolve::Origin, declaration: crate::token::Span },
UnknownSpot { name: String },
FlagOperand { name: String },
DuplicateSupply { name: String },
NotYetChecked { form: crate::resolve::Unchecked },
MissingField { name: String },
NotExact { ty: crate::types::Type },
NoBracketForm { ty: crate::types::Type },
FamilyClash { left: crate::types::Type, right: crate::types::Type },
NoPayload { name: String },
MissingPayload { good: bool, ty: crate::types::Type },
Limit { message: String },
Ambiguous { class: String },
PrivateMember { member: String },
PrivateField { field: String },
NoConstructor { field: String },
}, { TypeDepth, Occurs, UnknownFamily, NothingPayload, NotAFunction, NotRecord, ConflictingConversion, ExtraArgument, IfWithoutElse, LiteralApplied, PositionalBool, NonBoolChaining, FilledSpot, OpenSpot, NeedsMaybeOrResult, NeedsOutcome, Discarded, OutOfRange, ImportCycle });

impl Product for Reason {
    type Owned = Frozen;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Frozen> {
        out.meter.add(super::super::TransferBound::Bytes, 9)?;
        let mut defaults = Vec::new();
        let mut value = self;
        loop {
            out.meter
                .depth(defaults.len().checked_add(1).ok_or_else(invalid)?)?;
            if let Self::Default { name, cause } = value {
                out.meter.node()?;
                out.meter.edges(1)?;
                out.meter.add(super::super::TransferBound::Bytes, 1)?;
                out.meter.grow(&mut defaults, 1)?;
                defaults.push(name.freeze(out)?);
                let Some(cause) = cause else {
                    return Ok(Frozen {
                        defaults,
                        leaf: None,
                    });
                };
                out.meter.payload::<Self>(1)?;
                value = cause;
            } else {
                return Ok(Frozen {
                    defaults,
                    leaf: Some(freeze_leaf(value, out)?),
                });
            }
        }
    }
    fn thaw(frozen: &Frozen, input: &mut Import<'_>) -> Result<Self> {
        input.meter.add(
            super::super::TransferBound::Bytes,
            frozen.defaults.len().checked_add(9).ok_or_else(invalid)?,
        )?;
        let depth = frozen
            .defaults
            .len()
            .checked_add(usize::from(frozen.leaf.is_some()))
            .ok_or_else(invalid)?;
        if depth == 0 {
            return Err(invalid());
        }
        input.meter.depth(depth)?;
        let mut names = Vec::new();
        input.meter.edges(frozen.defaults.len())?;
        input.meter.grow(&mut names, frozen.defaults.len())?;
        for name in &frozen.defaults {
            names.push(String::thaw(name, input)?);
        }
        let value = if let Some(leaf) = &frozen.leaf {
            thaw_leaf(leaf, input)?
        } else {
            input.meter.node()?;
            Self::Default {
                name: names.pop().ok_or_else(invalid)?,
                cause: None,
            }
        };
        let mut value = Owner::new(value);
        for name in names.into_iter().rev() {
            input.meter.payload::<Self>(1)?;
            input.meter.node()?;
            input.meter.edges(1)?;
            input.meter.allocation::<Self>(1)?;
            let next = Self::Default {
                name,
                cause: Some(Box::new(value.take())),
            };
            value.0 = Some(next);
        }
        Ok(value.take())
    }
    fn refs(
        frozen: &Frozen,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        if let Some(leaf) = &frozen.leaf {
            leaf.refs(visit)?;
        }
        Ok(())
    }
    fn remap(frozen: &mut Frozen, indexes: &[usize]) -> Result<()> {
        if let Some(leaf) = &mut frozen.leaf {
            leaf.remap(indexes)?;
        }
        Ok(())
    }
    fn release(mut self) {
        loop {
            match self {
                Self::Default {
                    cause: Some(cause), ..
                } => self = *cause,
                Self::Default { cause: None, .. } => return,
                value => {
                    release_leaf(value);
                    return;
                }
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
    fn deep_diagnostic_causes_copy_and_drop_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let mut reason = Reason::TypeDepth;
                for _ in 0..10_000 {
                    reason = Reason::Default {
                        name: String::from("field"),
                        cause: Some(Box::new(reason)),
                    };
                }
                let source = Owner::new(reason);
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
                assert_eq!(frozen.defaults.len(), 10_000);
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
                let restored =
                    Owner::new(Reason::thaw(&frozen, &mut input).unwrap());
                let mut cursor = restored.get();
                let mut count = 1;
                while let Reason::Default {
                    cause: Some(cause), ..
                } = cursor
                {
                    cursor = cause;
                    count += 1;
                }
                assert_eq!(count, 10_001);
                assert!(matches!(cursor, Reason::TypeDepth));
                drop(restored);
                drop(frozen);
                drop(source);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
