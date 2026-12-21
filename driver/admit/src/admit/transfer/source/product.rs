//! Product for scalars, containers and leaf source types, and the macros
//! that derive it for structs, enums and tuples.
use super::{Export, Import, Owner, Product, Ref, Result};
use crate::codec::{Codec, DecodeError, Reader, Result as Decoded, Writer};
use crate::hir::{owned::Forest, Type};
use crate::meter::transfer::{invalid, TransferBound, TransferMeter};
use crate::{ast::Literal, types::Subst};
use alloc::collections::BTreeMap;
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
use core::mem::take;

macro_rules! copied_scalar {
    ($ty:ty, $value:pat => $bytes:expr) => {
        impl Product for $ty {
            type Owned = Self;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self> {
                if !out.meter.data_only() {
                    out.meter.work(1)?;
                }
                let $value = self;
                out.meter.add(TransferBound::Bytes, $bytes)?;
                Ok(*self)
            }
            fn thaw(value: &mut Self, input: &mut Import<'_>) -> Result<Self> {
                if !input.meter.data_only() {
                    input.meter.work(1)?;
                }
                let $value = &*value;
                input.meter.add(TransferBound::Bytes, $bytes)?;
                Ok(*value)
            }
            fn refs(
                _: &Self,
                visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
            ) -> Result<()> {
                visit(None)?;
                Ok(())
            }
            fn remap(_: &mut Self, _: &[usize]) -> Result<()> {
                Ok(())
            }
            fn release(self) {}
        }
    };
}
macro_rules! scalars {
    ($($ty:ty),+ $(,)?) => {$( copied_scalar!($ty, _ => core::mem::size_of::<$ty>()); )+};
}
scalars!(
    usize,
    u64,
    u32,
    u8,
    i64,
    bool,
    crate::token::Span,
    crate::ast::ExprId,
    crate::ast::PatternId,
    crate::ast::TypeId,
    crate::ast::CallStyle,
    crate::ast::BinaryOp,
    crate::ast::PipeOp,
    crate::hir::Derived,
    crate::hir::Mode,
    crate::hir::Rebuild,
    crate::hir::CastRow,
    crate::hir::ConversionMode,
    crate::types::Var,
    crate::typed::CastRow,
    crate::typed::plan::Phase,
    crate::typed::plan::Frequency,
    crate::typed::plan::CheckRole,
    crate::typed::plan::Reason,
    crate::admit::Charges,
    crate::mir::shape::HiddenRole,
);
copied_scalar!(
    crate::admit::UseSite,
    value => {
        use crate::admit::UseSite;
        match value {
            UseSite::Callee(_) | UseSite::Pattern(_) | UseSite::Cast(_) => 17,
            UseSite::Access(_, _)
            | UseSite::Member(_, _)
            | UseSite::Default(_, _) => 25,
        }
    }
);
copied_scalar!(crate::hir::host::BodyUse, _ => 9);
copied_scalar!(
    crate::hir::InstantiationTarget,
    _ => 9
);
scalars!(());
scalars!(crate::hir::Phase);

impl<T: Product, const N: usize> Product for [T; N] {
    type Owned = Vec<T::Owned>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        let mut result = Vec::new();
        out.meter.grow(&mut result, N)?;
        for value in self {
            result.push(value.freeze(out)?);
        }
        Ok(result)
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        if value.len() != N {
            return Err(invalid());
        }
        input.meter.edges(N)?;
        let mut decoded = Owner::new(Vec::new());
        input
            .meter
            .grow(decoded.0.as_mut().expect("array staging"), N)?;
        for field in value {
            decoded
                .0
                .as_mut()
                .expect("array staging")
                .push(T::thaw(field, input)?);
        }
        match decoded.take().try_into() {
            Ok(array) => Ok(array),
            Err(values) => {
                <Vec<T> as Product>::release(values);
                Err(invalid())
            }
        }
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        <Vec<T> as Product>::refs(value, visit)
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        <Vec<T> as Product>::remap(value, indexes)
    }
    fn release(self) {
        for value in self {
            value.release();
        }
    }
}

// A cache import moves the decoded leaf out with `$take`.
macro_rules! copied_product {
    ($ty:ty, $function:path, $take:expr) => {
        impl Product for $ty {
            type Owned = Self;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self> {
                $function(out.meter, self)
            }
            fn thaw(value: &mut Self, input: &mut Import<'_>) -> Result<Self> {
                if input.moving {
                    return Ok($take(value));
                }
                $function(input.meter, value)
            }
            fn refs(
                _: &Self,
                visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
            ) -> Result<()> {
                visit(None)?;
                Ok(())
            }
            fn remap(_: &mut Self, _: &[usize]) -> Result<()> {
                Ok(())
            }
            fn release(self) {
                drop(self);
            }
        }
    };
}
copied_product!(crate::token::Magnitude, TransferMeter::magnitude, take);
copied_product!(Literal, crate::typed::transfer::literal, |value| {
    core::mem::replace(value, Literal::Unit)
});
copied_product!(
    crate::resolve::Origin,
    crate::decl::origin::origin,
    |value| { core::mem::replace(value, crate::resolve::Origin::This) }
);
copied_product!(Subst, crate::typed::transfer::substitution, take);

macro_rules! owner_copy {
    ($ty:ty) => {
        impl Product for $ty {
            type Owned = Owner<Self>;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
                Ok(Owner::new(self.transfer_copy(out.meter)?))
            }
            fn thaw(
                value: &mut Self::Owned,
                input: &mut Import<'_>,
            ) -> Result<Self> {
                value.thaw_leaf(input, Self::transfer_copy)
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
    };
}
owner_copy!(crate::typed::binding::Head);

impl Product for crate::infer::declarations::Projection {
    type Owned = Owner<Self>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        Ok(Owner::new(if out.caching() {
            self.cache_copy(out.meter)?
        } else {
            self.transfer_copy(out.meter)?
        }))
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        value.thaw_leaf(input, Self::transfer_copy)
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

impl Product for crate::resolve::Resolved {
    type Owned = Owner<Self>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        Ok(Owner::new(self.transfer_copy(out.meter)?))
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        value.thaw_leaf(input, Self::transfer_copy)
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
        self.transfer_release();
    }
}

macro_rules! tree_product {
    ($ty:ty, $owner:ty, $copy:path, $release:expr) => {
        impl Product for $ty {
            type Owned = $owner;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
                $copy(out.meter, self)
            }
            fn thaw(
                value: &mut Self::Owned,
                input: &mut Import<'_>,
            ) -> Result<Self> {
                let [root] = value.0.as_slice() else {
                    return Err(invalid());
                };
                // The codec bounds a decoded tree's depth below the
                // transfer's, so a moved tree needs no second walk.
                if input.moving {
                    return value.0.pop().ok_or_else(invalid);
                }
                $copy(input.meter, root)?.0.pop().ok_or_else(invalid)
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
                $release(self);
            }
        }
    };
}
tree_product!(
    crate::types::Type,
    crate::types::SourceTypes,
    crate::typed::transfer::source_type,
    |root| drop(crate::types::SourceTypes(alloc::vec![root]))
);
tree_product!(
    Type,
    Forest,
    crate::admit::transfer::copy::ir_type,
    |root| drop(Forest(alloc::vec![root]))
);
tree_product!(
    crate::hir::Predicate,
    crate::hir::owned::Predicates,
    crate::admit::transfer::copy::predicate,
    |root| drop(crate::hir::owned::Predicates(alloc::vec![root]))
);
tree_product!(
    crate::hir::Pattern,
    crate::value::copy::Patterns,
    crate::admit::transfer::copy::pattern,
    |root| drop(crate::value::copy::Patterns(alloc::vec![root]))
);

impl<T: Product> Product for core::cell::RefCell<T> {
    type Owned = T::Owned;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        self.borrow().freeze(out)
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        Ok(Self::new(T::thaw(value, input)?))
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        T::refs(value, visit)
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        T::remap(value, indexes)
    }
    fn release(self) {
        self.into_inner().release();
    }
}

impl Product for crate::typed::TypedLink {
    type Owned = Ref<crate::typed::Typed>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        (**self).freeze(out)
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        Ok(<Rc<crate::typed::Typed> as Product>::thaw(value, input)?.into())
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

impl Product for crate::admit::ContractLink {
    type Owned = Ref<crate::admit::SourceContract>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        self.rc().freeze(out)
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        Ok(
            <Rc<crate::admit::SourceContract> as Product>::thaw(value, input)?
                .into(),
        )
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

impl Product for String {
    type Owned = Self;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self> {
        out.meter.text(self)
    }
    fn thaw(value: &mut Self, input: &mut Import<'_>) -> Result<Self> {
        if input.moving {
            return Ok(core::mem::take(value));
        }
        input.meter.text(value)
    }
    fn refs(
        _: &Self,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        Ok(())
    }
    fn remap(_: &mut Self, _: &[usize]) -> Result<()> {
        Ok(())
    }
    fn release(self) {}
}

pub(super) fn freeze_vector<T: Product>(
    len: usize,
    meter: &mut TransferMeter,
) -> Result<Vec<T::Owned>> {
    meter.edges(len)?;
    meter.payload::<T>(len)?;
    meter.add(TransferBound::Bytes, 8)?;
    let mut values = Vec::new();
    meter.grow(&mut values, len)?;
    Ok(values)
}

impl<T: Product> Product for Vec<T> {
    type Owned = Vec<T::Owned>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        let mut values = freeze_vector::<T>(self.len(), out.meter)?;
        for value in self {
            values.push(value.freeze(out)?);
        }
        Ok(values)
    }
    fn thaw(values: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        input.meter.edges(values.len())?;
        input.meter.add(TransferBound::Bytes, 8)?;
        input.meter.payload::<T>(values.len())?;
        let mut owned = Owner::new(Self::new());
        input
            .meter
            .grow(owned.0.as_mut().expect("owned vector"), values.len())?;
        for value in values {
            owned
                .0
                .as_mut()
                .expect("owned vector")
                .push(T::thaw(value, input)?);
        }
        Ok(owned.take())
    }
    fn refs(
        values: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        for value in values {
            T::refs(value, visit)?;
        }
        Ok(())
    }
    fn remap(values: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        for value in values {
            T::remap(value, indexes)?;
        }
        Ok(())
    }
    fn release(self) {
        for value in self {
            value.release();
        }
    }
}

impl<T: Product> Product for Option<T> {
    type Owned = Option<T::Owned>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        out.meter.add(TransferBound::Bytes, 1)?;
        self.as_ref().map(|value| value.freeze(out)).transpose()
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        input.meter.work(1)?;
        input.meter.add(TransferBound::Bytes, 1)?;
        value
            .as_mut()
            .map(|value| T::thaw(value, input))
            .transpose()
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        if let Some(value) = value {
            T::refs(value, visit)?;
        }
        Ok(())
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        if let Some(value) = value {
            T::remap(value, indexes)?;
        }
        Ok(())
    }
    fn release(self) {
        if let Some(value) = self {
            value.release();
        }
    }
}

impl<T: Product> Product for Box<T> {
    type Owned = Box<T::Owned>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        out.meter.payload::<T>(1)?;
        out.meter.allocation::<T::Owned>(1)?;
        Ok(Box::new((**self).freeze(out)?))
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        input.meter.payload::<T>(1)?;
        input.meter.allocation::<T>(1)?;
        Ok(Self::new(T::thaw(value, input)?))
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        T::refs(value, visit)
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        T::remap(value, indexes)
    }
    fn release(self) {
        (*self).release();
    }
}

// Only the actual concrete source-map keys participate. Their comparison
// bounds include string bytes without invoking an unmetered Ord comparison.
trait MapKey {
    fn comparison_width(&self) -> Option<usize>;
}
impl MapKey for usize {
    fn comparison_width(&self) -> Option<usize> {
        Some(1)
    }
}
impl MapKey for u32 {
    fn comparison_width(&self) -> Option<usize> {
        Some(1)
    }
}
impl MapKey for crate::resolve::Origin {
    fn comparison_width(&self) -> Option<usize> {
        match self {
            Self::Host(name) | Self::File(name) => name.len().checked_add(2),
            Self::Line(_) => Some(2),
            Self::This | Self::Prelude | Self::Commands => Some(1),
        }
    }
}
impl MapKey for crate::admit::UseSite {
    fn comparison_width(&self) -> Option<usize> {
        Some(match self {
            Self::Callee(_) | Self::Pattern(_) | Self::Cast(_) => 3,
            Self::Access(_, _) | Self::Member(_, _) | Self::Default(_, _) => 4,
        })
    }
}
impl MapKey for crate::typed::MemberContractUse {
    fn comparison_width(&self) -> Option<usize> {
        self.origin.comparison_width()?.checked_add(8)
    }
}
impl<A: MapKey, B: MapKey> MapKey for (A, B) {
    fn comparison_width(&self) -> Option<usize> {
        self.0
            .comparison_width()?
            .checked_add(self.1.comparison_width()?)?
            .checked_add(1)
    }
}
impl<A: MapKey, B: MapKey, C: MapKey> MapKey for (A, B, C) {
    fn comparison_width(&self) -> Option<usize> {
        self.0
            .comparison_width()?
            .checked_add(self.1.comparison_width()?)?
            .checked_add(self.2.comparison_width()?)?
            .checked_add(1)
    }
}

impl<K: Product + Ord + MapKey, V: Product> Product for BTreeMap<K, V> {
    type Owned = Vec<(K::Owned, V::Owned)>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        out.meter.edges(self.len())?;
        out.meter.payload::<(K, V)>(self.len())?;
        out.meter.add(TransferBound::Bytes, 8)?;
        let mut values = Vec::new();
        out.meter.grow(&mut values, self.len())?;
        for (key, value) in self {
            values.push((key.freeze(out)?, value.freeze(out)?));
        }
        Ok(values)
    }
    fn thaw(values: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        input.meter.add(TransferBound::Bytes, 8)?;
        let mut owned = Owner::new(Self::new());
        for (key, value) in values {
            input.meter.work(1)?;
            input.meter.payload::<(K, V)>(1)?;
            let mut key = Owner::new(K::thaw(key, input)?);
            let mut value = Owner::new(V::thaw(value, input)?);
            let count = owned
                .get()
                .len()
                .checked_add(1)
                .ok_or(crate::admit::RunBound::Work)?;
            let comparisons = count
                .checked_mul(2)
                .and_then(|count| {
                    count.checked_mul(key.get().comparison_width()?)
                })
                .ok_or(crate::admit::RunBound::Work)?;
            input.meter.work(comparisons)?;
            // Reserve possible splits through a binary-height bound before
            // either standard-library lookup. This is a defined conservative
            // logical allowance, not allocator bytes or an RSS promise.
            let slots = usize::try_from(count.ilog2())
                .ok()
                .and_then(|levels| levels.checked_add(3))
                .and_then(|levels| levels.checked_mul(16))
                .ok_or(crate::admit::RunBound::Work)?;
            input.meter.allocation::<(K, V)>(slots)?;
            input.meter.allocation::<usize>(slots)?;
            if owned
                .0
                .as_ref()
                .expect("owned map")
                .contains_key(key.0.as_ref().expect("key"))
            {
                return Err(invalid());
            }
            owned
                .0
                .as_mut()
                .expect("owned map")
                .insert(key.take(), value.take());
        }
        Ok(owned.take())
    }
    fn refs(
        values: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        for (key, value) in values {
            K::refs(key, visit)?;
            V::refs(value, visit)?;
        }
        Ok(())
    }
    fn remap(values: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        for (key, value) in values {
            K::remap(key, indexes)?;
            V::remap(value, indexes)?;
        }
        Ok(())
    }
    fn release(self) {
        for (key, value) in self {
            key.release();
            value.release();
        }
    }
}

macro_rules! tuple {
    ($($ty:ident:$index:tt),+) => {
        impl<$($ty:Product),+> Product for ($($ty,)+) {
            type Owned = ($($ty::Owned,)+);
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> { Ok(($(self.$index.freeze(out)?,)+)) }
            fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
                let mut values = ($(Owner::new($ty::thaw(&mut value.$index, input)?),)+);
                Ok(($(values.$index.take(),)+))
            }
            fn refs(value: &Self::Owned, visit: &mut dyn FnMut(Option<usize>) -> Result<()>) -> Result<()> {
        visit(None)?; $($ty::refs(&value.$index, visit)?;)+ Ok(()) }
            fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> { $($ty::remap(&mut value.$index, indexes)?;)+ Ok(()) }
            fn release(self) { $(self.$index.release();)+ }
        }
    };
}
tuple!(A:0, B:1);
tuple!(A:0, B:1, C:2);
tuple!(A:0, B:1, C:2, D:3);

// Explicit field schemas keep the compiler responsible for every original
// field's type and for Send of its owned replacement.
macro_rules! product_struct {
    ($frozen:ident, $original:path, {$($field:ident: $ty:ty),* $(,)? $(; $($omitted:ident),+)?}) => {
        product_struct!($frozen, $original, {$($field: $ty,)* $(; $($omitted),+)?}, fields);
    };
    ($frozen:ident, $original:path, {$($field:ident: $ty:ty),* $(,)? $(; $($omitted:ident),+)?}, $release:ident) => {
        pub struct $frozen { $(pub(in crate::admit::transfer::source) $field: <$ty as Product>::Owned,)* }
        crate::codec::codec_struct!($frozen { $($field),* });
        impl Product for $original {
            type Owned = $frozen;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
                out.product(|out| {
                    if !out.meter.data_only() { out.meter.node()?; }
                    Ok($frozen { $($field: self.$field.freeze(out)?,)* })
                })
            }
            fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
                input.product(|input| {
                    if !input.meter.data_only() { input.meter.node()?; }
                    $(let mut $field = Owner::new(<$ty as Product>::thaw(&mut value.$field, input)?);)*
                    Ok(build_product!($release, Self, {$($field: $field.take()),*} $([$($omitted),+])?))
                })
            }
            fn refs(value: &Self::Owned, visit: &mut dyn FnMut(Option<usize>) -> Result<()>) -> Result<()> {
        visit(None)?; $(<$ty as Product>::refs(&value.$field, visit)?;)* Ok(()) }
            fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> { $(<$ty as Product>::remap(&mut value.$field, indexes)?;)* Ok(()) }
            fn release(self) { release_product!($release, self, {$($field,)*} $([$($omitted),+])?); }
        }
    };
}

// Builds a thawed value. A product whose omitted fields are private to
// its crate is assembled from its default and the retained fields.
macro_rules! build_product {
    (private, $original:ty, {$($field:ident: $value:expr),*} $([$($omitted:ident),+])?) => {{
        let mut built = <$original as Default>::default();
        $(built.$field = $value;)*
        built
    }};
    ($release:ident, $original:ty, {$($field:ident: $value:expr),*} $([$($omitted:ident),+])?) => {
        Self { $($field: $value,)* $($($omitted: Default::default(),)+)? }
    };
}

macro_rules! release_product {
    (private, $value:expr, {$($field:ident,)*} $([$($omitted:ident),+])?) => {
        let Self { $($field,)* .. } = $value;
        $($field.release();)*
    };
    (fields, $value:expr, {$($field:ident,)*} $([$($omitted:ident),+])?) => {
        let Self { $($field,)* $($($omitted: _,)+)? } = $value;
        $($field.release();)*
    };
    (drop, $value:expr, {$($field:ident,)*}) => { drop($value); };
    (program, $value:expr, {$($field:ident,)*}) => {
        let mut value = $value;
        crate::mir::shape::drain_program(&mut value);
    };
}

macro_rules! product_enum {
    ($frozen:ident, $original:path,
        {$($named:ident {$($field:ident: $field_ty:ty),* $(,)? $(; $($omitted:ident),+)?}),* $(,)?},
        {$($tuple:ident ($($item:ident: $item_ty:ty),+ $(,)?)),* $(,)?},
        {$($unit:ident),* $(,)?}) => {
        pub enum $frozen {
            $($named { $($field: <$field_ty as Product>::Owned,)* },)*
            $($tuple($(<$item_ty as Product>::Owned,)+),)*
            $($unit,)*
        }
        impl Codec for $frozen {
            fn put(&self, out: &mut Writer) {
                #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
                enum Tag { $($named,)* $($tuple,)* $($unit,)* }
                out.nest(|out| match self {
                    $($frozen::$named { $($field,)* } => { out.uint(Tag::$named as u64); $($field.put(out);)* },)*
                    $($frozen::$tuple($($item,)+) => { out.uint(Tag::$tuple as u64); $($item.put(out);)+ },)*
                    $($frozen::$unit => out.uint(Tag::$unit as u64),)*
                });
            }
            fn get(input: &mut Reader<'_>) -> Decoded<Self> {
                #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
                enum Tag { $($named,)* $($tuple,)* $($unit,)* }
                input.nest(|input| {
                    let tag = input.uint()?;
                    $(if tag == Tag::$named as u64 {
                        return Ok($frozen::$named { $($field: Codec::get(input)?,)* });
                    })*
                    $(if tag == Tag::$tuple as u64 {
                        $(let $item = Codec::get(input)?;)+
                        return Ok($frozen::$tuple($($item,)+));
                    })*
                    $(if tag == Tag::$unit as u64 {
                        return Ok($frozen::$unit);
                    })*
                    Err(DecodeError::Malformed)
                })
            }
        }
        impl Product for $original {
            type Owned = $frozen;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
                out.product(|out| {
                out.meter.node()?;
                out.meter.add(TransferBound::Bytes, 1)?;
                Ok(match self {
                    $(Self::$named { $($field,)* $($($omitted: _,)+)? } => $frozen::$named { $($field: $field.freeze(out)?,)* },)*
                    $(Self::$tuple($($item,)+) => $frozen::$tuple($($item.freeze(out)?,)+),)*
                    $(Self::$unit => $frozen::$unit,)*
                })
                })
            }
            fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
                input.product(|input| {
                input.meter.node()?;
                input.meter.add(TransferBound::Bytes, 1)?;
                Ok(match value {
                    $($frozen::$named { $($field,)* } => {
                        $(let mut $field = Owner::new(<$field_ty as Product>::thaw($field, input)?);)*
                        Self::$named { $($field: $field.take(),)* $($($omitted: Default::default(),)+)? }
                    },)*
                    $($frozen::$tuple($($item,)+) => {
                        $(let mut $item = Owner::new(<$item_ty as Product>::thaw($item, input)?);)+
                        Self::$tuple($($item.take(),)+)
                    },)*
                    $($frozen::$unit => Self::$unit,)*
                })
                })
            }
            fn refs(value: &Self::Owned, visit: &mut dyn FnMut(Option<usize>) -> Result<()>) -> Result<()> {
        visit(None)?;
                match value {
                    $($frozen::$named { $($field,)* } => { $(<$field_ty as Product>::refs($field, visit)?;)* },)*
                    $($frozen::$tuple($($item,)+) => { $(<$item_ty as Product>::refs($item, visit)?;)+ },)*
                    $($frozen::$unit => (),)*
                } Ok(())
            }
            fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
                match value {
                    $($frozen::$named { $($field,)* } => { $(<$field_ty as Product>::remap($field, indexes)?;)* },)*
                    $($frozen::$tuple($($item,)+) => { $(<$item_ty as Product>::remap($item, indexes)?;)+ },)*
                    $($frozen::$unit => (),)*
                } Ok(())
            }
            fn release(self) {
                match self {
                    $(Self::$named { $($field,)* $($($omitted: _,)+)? } => { $($field.release();)* },)*
                    $(Self::$tuple($($item,)+) => { $($item.release();)+ },)*
                    $(Self::$unit => (),)*
                }
            }
        }
    };
}

product_enum!(FrozenLit, crate::types::Lit, {
    Int { negative: bool, magnitude: crate::token::Magnitude },
    Float { whole: Option<(bool, crate::token::Magnitude)> },
}, {}, { Text, Bytes });
product_enum!(FrozenSupply, crate::typed::binding::SpotSupply, {}, {
    Expr(value: crate::ast::ExprId), Collected(values: Vec<crate::ast::ExprId>),
    Default(value: crate::typed::known::Known), True(value: crate::token::Span),
    Typed(value: crate::types::Type, span: crate::token::Span),
    Declared(origin: crate::resolve::Origin, value: crate::ast::ExprId),
}, {});

macro_rules! type_forest {
    ($owner:ty, $ty:ty) => {
        impl Product for $owner {
            type Owned = <Vec<$ty> as Product>::Owned;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
                self.0.freeze(out)
            }
            fn thaw(
                value: &mut Self::Owned,
                input: &mut Import<'_>,
            ) -> Result<Self> {
                Ok(Self(<Vec<$ty> as Product>::thaw(value, input)?))
            }
            fn refs(
                value: &Self::Owned,
                visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
            ) -> Result<()> {
                visit(None)?;
                <Vec<$ty> as Product>::refs(value, visit)
            }
            fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
                <Vec<$ty> as Product>::remap(value, indexes)
            }
            fn release(self) {
                drop(self);
            }
        }
    };
}
type_forest!(crate::hir::owned::Forest, crate::hir::Type);
type_forest!(crate::types::SourceTypes, crate::types::Type);
