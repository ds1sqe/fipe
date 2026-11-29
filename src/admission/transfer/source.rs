//! Owned source products. Shared ownership becomes typed private ordinals;
//! source syntax, compiler bodies and handler proof remain distinct.
use super::{invalid, Meter, TransferError};
use crate::admission::cache::{
    codec::{self, Result as Decoded},
    Codec, DecodeError, Reader, Writer,
};
use alloc::{
    boxed::Box, collections::BTreeMap, rc::Rc, string::String, vec::Vec,
};
use core::marker::PhantomData;

type Result<T> = core::result::Result<T, TransferError>;

pub struct Ref<T: ?Sized>(usize, PhantomData<fn(&T)>);
impl<T: ?Sized> Copy for Ref<T> {}
impl<T: ?Sized> Clone for Ref<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Codec for Ref<T> {
    fn put(&self, out: &mut Writer) {
        self.0.put(out);
    }
    fn get(input: &mut Reader<'_>) -> Decoded<Self> {
        Ok(Self(usize::get(input)?, PhantomData))
    }
}

// This trait maps only this crate's concrete checked products. There is no
// dynamic type loader, public constructor or execution wrapper; the only
// byte form is the private compilation cache codec of each owned value.
#[allow(
    clippy::redundant_pub_crate,
    reason = "associated products contain crate-private cleanup owners"
)]
pub(crate) trait Product: Sized {
    type Owned: Send + Codec;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned>;
    // A cache import may move owned leaves out of `frozen`; a transfer
    // import copies them and leaves its packet unchanged.
    fn thaw(frozen: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self>;
    // None visits a structural field; Some visits a shared ordinal. Both
    // events let callers pay before traversing metadata, including leaves.
    fn refs(
        frozen: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()>;
    fn remap(frozen: &mut Self::Owned, indexes: &[usize]) -> Result<()>;
    fn release(self);
}

#[allow(
    clippy::redundant_pub_crate,
    reason = "this guard is bounded by the sealed crate-private Product trait"
)]
pub(crate) struct Owner<T: Product>(Option<T>);
impl<T: Product> Owner<T> {
    pub const fn new(value: T) -> Self {
        Self(Some(value))
    }
    pub const fn get(&self) -> &T {
        self.0.as_ref().expect("owned product")
    }
    pub(super) const fn take(&mut self) -> T {
        self.0.take().expect("owned product")
    }
    // A cache import moves the frozen leaf out; a transfer import copies it.
    fn thaw_leaf(
        &mut self,
        input: &mut Import<'_>,
        copy: impl FnOnce(&T, &mut Meter) -> Result<T>,
    ) -> Result<T> {
        if input.moving {
            self.0.take().ok_or_else(invalid)
        } else {
            copy(self.0.as_ref().ok_or_else(invalid)?, input.meter)
        }
    }
}
impl<T: Product + Codec> Codec for Owner<T> {
    fn put(&self, out: &mut Writer) {
        self.get().put(out);
    }
    fn get(input: &mut Reader<'_>) -> Decoded<Self> {
        <T as Codec>::get(input).map(Self::new)
    }
}
impl<T: Product> Drop for Owner<T> {
    fn drop(&mut self) {
        if let Some(value) = self.0.take() {
            value.release();
        }
    }
}

macro_rules! copied_scalar {
    ($ty:ty, $value:pat => $bytes:expr) => {
        impl Product for $ty {
            type Owned = Self;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self> {
                if !out.meter.data_only {
                    out.meter.work(1)?;
                }
                let $value = self;
                out.meter.add(super::TransferBound::Bytes, $bytes)?;
                Ok(*self)
            }
            fn thaw(value: &mut Self, input: &mut Import<'_>) -> Result<Self> {
                if !input.meter.data_only {
                    input.meter.work(1)?;
                }
                let $value = &*value;
                input.meter.add(super::TransferBound::Bytes, $bytes)?;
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
    crate::ir::Derived,
    crate::ir::Mode,
    crate::ir::Rebuild,
    crate::ir::CastRow,
    crate::ir::ConversionMode,
    crate::types::Var,
    crate::typed::CastRow,
    crate::limits::Phase,
    crate::limits::Frequency,
    crate::limits::CheckRole,
    crate::limits::Reason,
    crate::admission::Charges,
    crate::compile::admission::HiddenRole,
);
copied_scalar!(
    crate::admission::UseSite,
    value => {
        use crate::admission::UseSite;
        match value {
            UseSite::Callee(_) | UseSite::Pattern(_) | UseSite::Cast(_) => 17,
            UseSite::Access(_, _)
            | UseSite::Member(_, _)
            | UseSite::Default(_, _) => 25,
        }
    }
);
copied_scalar!(crate::admission::BodyUse, _ => 9);
copied_scalar!(
    crate::ir::InstantiationTarget,
    _ => 9
);
scalars!(());
scalars!(crate::ir::Phase);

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
    ($ty:ty, $method:ident, $take:expr) => {
        impl Product for $ty {
            type Owned = Self;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self> {
                out.meter.$method(self)
            }
            fn thaw(value: &mut Self, input: &mut Import<'_>) -> Result<Self> {
                if input.moving {
                    return Ok($take(value));
                }
                input.meter.$method(value)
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
copied_product!(crate::token::Magnitude, magnitude, core::mem::take);
copied_product!(crate::ast::Literal, literal, |value| {
    core::mem::replace(value, crate::ast::Literal::Unit)
});
copied_product!(crate::resolve::Origin, origin, |value| {
    core::mem::replace(value, crate::resolve::Origin::This)
});
copied_product!(crate::types::Subst, substitution, core::mem::take);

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
owner_copy!(crate::infer::Head);

impl Product for crate::infer::interface::Projection {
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
    ($ty:ty, $owner:ty, $copy:ident, $release:expr) => {
        impl Product for $ty {
            type Owned = $owner;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
                out.meter.$copy(self)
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
                input.meter.$copy(root)?.0.pop().ok_or_else(invalid)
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
    source_type,
    |root| drop(crate::types::SourceTypes(alloc::vec![root]))
);
tree_product!(
    crate::ir::Type,
    crate::value::resource::Forest,
    ir_type,
    |root| drop(crate::value::resource::Forest(alloc::vec![root]))
);
tree_product!(
    crate::ir::Predicate,
    crate::value::resource::Predicates,
    predicate,
    |root| drop(crate::value::resource::Predicates(alloc::vec![root]))
);
tree_product!(
    crate::ir::Pattern,
    crate::admission::producer::Patterns,
    pattern,
    |root| drop(crate::admission::producer::Patterns(alloc::vec![root]))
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

impl Product for crate::admission::ContractLink {
    type Owned = Ref<crate::admission::SourceContract>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        self.rc().freeze(out)
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        Ok(<Rc<crate::admission::SourceContract> as Product>::thaw(
            value, input,
        )?
        .into())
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

fn freeze_vector<T: Product>(
    len: usize,
    meter: &mut Meter,
) -> Result<Vec<T::Owned>> {
    meter.edges(len)?;
    meter.payload::<T>(len)?;
    meter.add(super::TransferBound::Bytes, 8)?;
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
        input.meter.add(super::TransferBound::Bytes, 8)?;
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
        out.meter.add(super::TransferBound::Bytes, 1)?;
        self.as_ref().map(|value| value.freeze(out)).transpose()
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        input.meter.work(1)?;
        input.meter.add(super::TransferBound::Bytes, 1)?;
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
impl MapKey for crate::admission::UseSite {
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
        out.meter.add(super::TransferBound::Bytes, 8)?;
        let mut values = Vec::new();
        out.meter.grow(&mut values, self.len())?;
        for (key, value) in self {
            values.push((key.freeze(out)?, value.freeze(out)?));
        }
        Ok(values)
    }
    fn thaw(values: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        input.meter.add(super::TransferBound::Bytes, 8)?;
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
                .ok_or(crate::admission::RunBound::Work)?;
            let comparisons = count
                .checked_mul(2)
                .and_then(|count| {
                    count.checked_mul(key.get().comparison_width()?)
                })
                .ok_or(crate::admission::RunBound::Work)?;
            input.meter.work(comparisons)?;
            // Reserve possible splits through a binary-height bound before
            // either standard-library lookup. This is a defined conservative
            // logical allowance, not allocator bytes or an RSS promise.
            let slots = usize::try_from(count.ilog2())
                .ok()
                .and_then(|levels| levels.checked_add(3))
                .and_then(|levels| levels.checked_mul(16))
                .ok_or(crate::admission::RunBound::Work)?;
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
        pub struct $frozen { $($field: <$ty as Product>::Owned,)* }
        codec::codec_struct!($frozen { $($field),* });
        impl Product for $original {
            type Owned = $frozen;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
                out.product(|out| {
                    if !out.meter.data_only { out.meter.node()?; }
                    Ok($frozen { $($field: self.$field.freeze(out)?,)* })
                })
            }
            fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
                input.product(|input| {
                    if !input.meter.data_only { input.meter.node()?; }
                    $(let mut $field = Owner::new(<$ty as Product>::thaw(&mut value.$field, input)?);)*
                    Ok(Self { $($field: $field.take(),)* $($($omitted: Default::default(),)+)? })
                })
            }
            fn refs(value: &Self::Owned, visit: &mut dyn FnMut(Option<usize>) -> Result<()>) -> Result<()> {
        visit(None)?; $(<$ty as Product>::refs(&value.$field, visit)?;)* Ok(()) }
            fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> { $(<$ty as Product>::remap(&mut value.$field, indexes)?;)* Ok(()) }
            fn release(self) { release_product!($release, self, {$($field,)*} $([$($omitted),+])?); }
        }
    };
}

macro_rules! release_product {
    (fields, $value:expr, {$($field:ident,)*} $([$($omitted:ident),+])?) => {
        let Self { $($field,)* $($($omitted: _,)+)? } = $value;
        $($field.release();)*
    };
    (drop, $value:expr, {$($field:ident,)*}) => { drop($value); };
    (program, $value:expr, {$($field:ident,)*}) => {
        let mut value = $value;
        crate::compile::admission::drain_program(&mut value);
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
                out.meter.add(super::TransferBound::Bytes, 1)?;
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
                input.meter.add(super::TransferBound::Bytes, 1)?;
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

macro_rules! registry {
    ($($kind:ident: $original:ty),+ $(,)?) => {
        enum Pending { $($kind(Rc<$original>),)+ Witnesses(Rc<Witnesses>) }
        enum FrozenNode { Vacant, $($kind(Box<<$original as Product>::Owned>),)+ Witnesses(Vec<<Witness as Product>::Owned>) }
        enum Local { $($kind(Rc<$original>),)+ Witnesses(Rc<Witnesses>) }
        impl Pending {
            fn freeze(&self, out: &mut Export<'_>) -> Result<FrozenNode> {
                Ok(match self {
                    $(Self::$kind(value) => {
                        out.meter.payload::<$original>(1)?;
                        out.meter.allocation::<<$original as Product>::Owned>(1)?;
                        FrozenNode::$kind(Box::new((**value).freeze(out)?))
                    },)+
                    Self::Witnesses(values) => {
                        out.meter.add(super::TransferBound::Bytes, 8)?; out.meter.edges(values.len())?;
                        out.meter.payload::<Witness>(values.len())?;
                        let mut copied = Vec::new(); out.meter.grow(&mut copied, values.len())?;
                        for value in values.iter() { copied.push(value.freeze(out)?); }
                        FrozenNode::Witnesses(copied)
                    }
                })
            }
        }
        impl Pending {
            fn share(&self) -> Local {
                match self { $(Self::$kind(value) => Local::$kind(Rc::clone(value)),)+ Self::Witnesses(value) => Local::Witnesses(Rc::clone(value)) }
            }
        }
        impl Codec for FrozenNode {
            fn put(&self, out: &mut Writer) {
                match self {
                    Self::Vacant => out.fail(),
                    $(Self::$kind(value) => { out.uint(Kind::$kind as u64); value.put(out); },)+
                    Self::Witnesses(values) => { out.uint(Kind::Witnesses as u64); values.put(out); }
                }
            }
            fn get(input: &mut Reader<'_>) -> Decoded<Self> {
                let tag = input.uint()?;
                $(if tag == Kind::$kind as u64 { return Ok(Self::$kind(Codec::get(input)?)); })+
                if tag == Kind::Witnesses as u64 { return Ok(Self::Witnesses(Codec::get(input)?)); }
                Err(DecodeError::Malformed)
            }
        }
        impl FrozenNode {
            fn refs(&self, visit: &mut dyn FnMut(Option<usize>) -> Result<()>) -> Result<()> {
        visit(None)?;
                match self { Self::Vacant => Err(invalid()), $(Self::$kind(value) => <$original as Product>::refs(value, visit),)+ Self::Witnesses(values) => <Vec<Witness> as Product>::refs(values, visit) }
            }
            fn remap(&mut self, indexes: &[usize]) -> Result<()> {
                match self { Self::Vacant => Err(invalid()), $(Self::$kind(value) => <$original as Product>::remap(value, indexes),)+ Self::Witnesses(values) => <Vec<Witness> as Product>::remap(values, indexes) }
            }
            fn thaw(&mut self, input: &mut Import<'_>) -> Result<Local> {
                if let Self::Big(value) = self {
                    if !input.meter.data_only { input.meter.work(1)?; }
                    if !super::canonical_big(value.negative, &value.magnitude) {
                        return Err(invalid());
                    }
                }
                Ok(match self {
                    Self::Vacant => return Err(invalid()),
                    $(Self::$kind(value) => {
                        input.meter.payload::<$original>(1)?;
                        input.meter.allocation::<$original>(1)?;
                        input.meter.allocation::<usize>(2)?;
                        Local::$kind(Rc::new(<$original as Product>::thaw(value, input)?))
                    },)+
                    Self::Witnesses(values) => {
                        let mut values = Owner::new(<Vec<Witness> as Product>::thaw(values, input)?);
                        input.meter.allocation::<Witness>(values.0.as_ref().expect("witnesses").len())?;
                        input.meter.allocation::<usize>(2)?;
                        Local::Witnesses(Rc::from(values.take()))
                    }
                })
            }
        }
        impl Local {
            fn share(&self) -> Self {
                match self { $(Self::$kind(value) => Self::$kind(Rc::clone(value)),)+ Self::Witnesses(value) => Self::Witnesses(Rc::clone(value)) }
            }
            // The same identity key an export gives the original allocation.
            fn key(&self) -> (Kind, usize) {
                match self {
                    $(Self::$kind(value) => (Kind::$kind, Rc::as_ptr(value) as usize),)+
                    Self::Witnesses(value) => (Kind::Witnesses, Rc::as_ptr(value).cast::<()>() as usize),
                }
            }
            fn release(self) {
                match self {
                    $(Self::$kind(value) => { if let Ok(value) = Rc::try_unwrap(value) { value.release(); } },)+
                    Self::Witnesses(value) => drop(value),
                }
            }
        }
        $(impl Product for Rc<$original> {
            type Owned = Ref<$original>;
            fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
                let key = (Kind::$kind, Rc::as_ptr(self) as usize);
                if !out.meter.data_only { out.meter.edges(1)?; }
                out.meter.add(super::TransferBound::Bytes, 8)?;
                if let Some(index) = out.find(key)? { return Ok(Ref(index, PhantomData)); }
                let index = out.reserve(key)?;
                out.schedule(index, Pending::$kind(Rc::clone(self)))?;
                Ok(Ref(index, PhantomData))
            }
            fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
                if !input.meter.data_only { input.meter.edges(1)?; }
                input.meter.add(super::TransferBound::Bytes, 8)?;
                match input.locals.get(value.0) { Some(Local::$kind(value)) => Ok(Rc::clone(value)), _ => Err(invalid()) }
            }
            fn refs(value: &Self::Owned, visit: &mut dyn FnMut(Option<usize>) -> Result<()>) -> Result<()> {
        visit(None)?; visit(Some(value.0)) }
            fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> { value.0 = *indexes.get(value.0).ok_or_else(invalid)?; Ok(()) }
            fn release(self) { if let Ok(value) = Rc::try_unwrap(self) { value.release(); } }
        })+
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        enum Kind { $($kind,)+ Witnesses }
    };
}

type Witness = (usize, Rc<crate::value::Meaning>);
type Witnesses = [Witness];

registry!(
    Ast: crate::ast::Module,
    Resolved: crate::resolve::Resolved,
    Typed: crate::typed::Typed,
    Contract: crate::admission::SourceContract,
    Instantiation: crate::ir::InstantiationBindings,
    Meaning: crate::value::Meaning,
    Shape: crate::compile::admission::BodyShape,
    Requirements: crate::admission::Requirements,
    Interface: crate::admission::Interface,
    Contracts: crate::admission::Contracts,
    Projections: Vec<crate::infer::interface::Projection>,
    Checked: Vec<crate::typed::DeclaredExpression>,
    Tables: core::cell::RefCell<crate::ir::Tables>,
    Catalog: crate::admission::producer::Catalog,
    Producer: crate::admission::producer::Producer,
    Code: crate::admission::producer::Code,
    Program: crate::mir::Program,
    Big: crate::value::BigInt,
    Text: String,
    Values: Vec<crate::value::Value>,
    Record: crate::value::Record,
    Closure: crate::value::Closure,
    Packed: crate::value::Packed,
    Association: crate::value::PackAssociation,
    Stamp: (),
);

pub struct Export<'m> {
    pub meter: &'m mut Meter,
    keys: BTreeMap<(Kind, usize), usize>,
    nodes: Vec<FrozenNode>,
    pending: Vec<(usize, Pending)>,
    depth: usize,
    // Ordinals below `base` name nodes of an already encoded cache entry.
    base: usize,
    // A cache export keeps each new node's original allocation alive, so
    // its address cannot be reused while a later entry is keyed by it.
    retained: Option<Vec<Option<Local>>>,
}
impl<'m> Export<'m> {
    const fn new(meter: &'m mut Meter) -> Self {
        Self {
            meter,
            keys: BTreeMap::new(),
            nodes: Vec::new(),
            pending: Vec::new(),
            depth: 0,
            base: 0,
            retained: None,
        }
    }
    fn seeded(meter: &'m mut Meter, base: Option<&Base>) -> Self {
        let mut export = Self::new(meter);
        if let Some(base) = base {
            export.keys.clone_from(&base.keys);
            export.base = base.locals.len();
        }
        export.retained = Some(Vec::new());
        export
    }
    fn set(&mut self, index: usize, node: FrozenNode) {
        self.nodes[index - self.base] = node;
    }
    /// A compilation cache entry, which only `seeded` starts.
    const fn caching(&self) -> bool {
        self.retained.is_some()
    }

    fn product<T>(
        &mut self,
        copy: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let depth = self.depth.checked_add(1).ok_or_else(invalid)?;
        self.meter.depth(depth)?;
        self.depth = depth;
        let result = copy(self);
        self.depth -= 1;
        result
    }
    fn find(&self, key: (Kind, usize)) -> Result<Option<usize>> {
        self.meter.identity_work(self.keys.len())?;
        Ok(self.keys.get(&key).copied())
    }

    fn reserve(&mut self, key: (Kind, usize)) -> Result<usize> {
        self.meter.node()?;
        self.meter
            .identity_insert::<(Kind, usize), usize>(self.keys.len())?;
        self.meter.grow(&mut self.nodes, 1)?;
        let index = self.base + self.nodes.len();
        self.nodes.push(FrozenNode::Vacant);
        if let Some(retained) = &mut self.retained {
            retained.push(None);
        }
        self.keys.insert(key, index);
        Ok(index)
    }
    fn schedule(&mut self, index: usize, value: Pending) -> Result<()> {
        if let Some(retained) = &mut self.retained {
            retained[index - self.base] = Some(value.share());
        }
        // Leaf payloads cannot enqueue another identity. Copy them immediately
        // so a wide collection of strings needs no second queue of Rc owners.
        if matches!(value, Pending::Text(_))
            || (self.meter.data_only && matches!(value, Pending::Big(_)))
        {
            let node = value.freeze(self)?;
            self.set(index, node);
        } else {
            self.meter.grow(&mut self.pending, 1)?;
            self.pending.push((index, value));
        }
        Ok(())
    }
    fn finish(mut self) -> Result<Vec<FrozenNode>> {
        self.drain()?;
        Ok(self.nodes)
    }
    fn drain(&mut self) -> Result<()> {
        while let Some((index, value)) = self.pending.pop() {
            let node = value.freeze(self)?;
            self.set(index, node);
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Coverage {
    pub bodies: Vec<bool>,
    pub constants: Vec<bool>,
    pub globals: Vec<bool>,
    pub modules: Vec<bool>,
}
product_struct!(FrozenCoverage, Coverage, {
    bodies: Vec<bool>, constants: Vec<bool>, globals: Vec<bool>, modules: Vec<bool>,
});

pub enum Global {
    Unavailable,
    Unset,
    Completed(crate::value::Value),
}
product_enum!(FrozenGlobal, Global, {}, { Completed(value: crate::value::Value) }, { Unavailable, Unset });

pub struct Run {
    pub program: Rc<crate::mir::Program>,
    pub shapes: Vec<Option<Rc<crate::compile::admission::BodyShape>>>,
    pub owners: Vec<Rc<crate::admission::producer::Catalog>>,
    pub root: crate::value::Value,
    pub globals: Vec<Global>,
    pub initialized: Vec<bool>,
    pub coverage: Coverage,
    pub catalog: Rc<crate::admission::producer::Catalog>,
    // Keep source-only Executable input outside the packet's type graph.
    // Code's producer releases the metadata arena last.
    pub code: Rc<crate::admission::producer::Code>,
}
product_struct!(FrozenRun, Run, {
    program: Rc<crate::mir::Program>,
    shapes: Vec<Option<Rc<crate::compile::admission::BodyShape>>>,
    owners: Vec<Rc<crate::admission::producer::Catalog>>,
    root: crate::value::Value, globals: Vec<Global>, initialized: Vec<bool>, coverage: Coverage,
    catalog: Rc<crate::admission::producer::Catalog>,
    code: Rc<crate::admission::producer::Code>,
});

/// A private owned source/data graph. The whole type participates in Packet's
/// compiler Send check; Pending and Local can never be stored here.
pub struct Graph<F> {
    pub(super) root: F,
    nodes: Vec<FrozenNode>,
}

pub type Snapshot = Graph<FrozenRun>;
pub(super) type Data = Graph<FrozenValue>;

impl Snapshot {
    pub fn freeze(run: &Run, meter: &mut Meter) -> Result<Self> {
        meter.payload::<Run>(1)?;
        meter.work(run.coverage.constants.len())?;
        meter.work(run.coverage.globals.len())?;
        meter.add(
            super::TransferBound::Roots,
            run.coverage
                .constants
                .iter()
                .filter(|covered| **covered)
                .count()
                .checked_add(
                    run.coverage
                        .globals
                        .iter()
                        .filter(|covered| **covered)
                        .count(),
                )
                .ok_or_else(invalid)?,
        )?;
        meter.value_depth(&run.root)?;
        for global in &run.globals {
            if let Global::Completed(value) = global {
                meter.value_depth(value)?;
            }
        }
        for value in &run.program.constants {
            meter.value_depth(value)?;
        }
        freeze_graph(run, meter)
    }
}

fn freeze_graph<T: Product>(
    value: &T,
    meter: &mut Meter,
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
    meter: &mut Meter,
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
    meter: &mut Meter,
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

impl<F> Graph<F> {
    fn import<'m>(&mut self, meter: &'m mut Meter) -> Result<Import<'m>> {
        self.import_from(meter, None, false)
    }
    // A cache entry's first ordinals are the nodes of its decoded base.
    fn import_from<'m>(
        &mut self,
        meter: &'m mut Meter,
        base: Option<&Base>,
        moving: bool,
    ) -> Result<Import<'m>> {
        let mut input = Import {
            meter,
            locals: Vec::new(),
            depth: 0,
            moving,
        };
        let offset = base.map_or(0, |base| base.locals.len());
        input.meter.grow(
            &mut input.locals,
            offset.checked_add(self.nodes.len()).ok_or_else(invalid)?,
        )?;
        for local in base.iter().flat_map(|base| &base.locals) {
            input
                .locals
                .push(local.as_ref().ok_or_else(invalid)?.share());
        }
        for (index, node) in self.nodes.iter_mut().enumerate() {
            let index = offset + index;
            // Data references already resolve against this child-first prefix
            // during Value::thaw. Source products can contain opaque ordinals.
            if !input.meter.data_only {
                node.refs(&mut |child| {
                    input.meter.work(1)?;
                    let Some(child) = child else {
                        return Ok(());
                    };
                    input.meter.edges(1)?;
                    if child < index {
                        Ok(())
                    } else {
                        Err(invalid())
                    }
                })?;
            }
            let local = node.thaw(&mut input)?;
            input.locals.push(local);
        }
        Ok(input)
    }
}

impl Snapshot {
    pub fn thaw(&mut self, meter: &mut Meter) -> Result<Run> {
        meter.payload::<Run>(1)?;
        let mut input = self.import(meter)?;
        let mut run = Owner::new(Run::thaw(&mut self.root, &mut input)?);
        let value = run.0.as_ref().expect("staged run");
        input.meter.value_depth(&value.root)?;
        for global in &value.globals {
            if let Global::Completed(value) = global {
                input.meter.value_depth(value)?;
            }
        }
        for value in &value.program.constants {
            input.meter.value_depth(value)?;
        }
        let program = &value.program;
        let tables = program.tables.borrow();
        if value.shapes.len() != program.bodies.len()
            || !Rc::ptr_eq(&program.tables, &value.catalog.tables)
            || value.owners.len() != program.bodies.len()
            || value.globals.len() != tables.definitions.len()
            || value.initialized.len() != tables.modules.len()
            || value.coverage.globals.len() != value.globals.len()
            || value.coverage.bodies.len() != program.bodies.len()
            || value.coverage.constants.len() != program.constants.len()
            || value.coverage.modules.len() != tables.modules.len()
        {
            return Err(invalid());
        }
        drop(tables);
        input.meter.work(value.coverage.constants.len())?;
        input.meter.work(value.coverage.globals.len())?;
        input.meter.add(
            super::TransferBound::Roots,
            value
                .coverage
                .constants
                .iter()
                .filter(|covered| **covered)
                .count()
                .checked_add(
                    value
                        .coverage
                        .globals
                        .iter()
                        .filter(|covered| **covered)
                        .count(),
                )
                .ok_or_else(invalid)?,
        )?;
        for (state, covered) in
            value.globals.iter().zip(&value.coverage.globals)
        {
            input.meter.work(1)?;
            if !matches!(
                (state, covered),
                (Global::Unavailable, false)
                    | (Global::Unset | Global::Completed(_), true)
            ) {
                return Err(invalid());
            }
        }
        for local in &input.locals {
            input.meter.work(1)?;
            // The host input's and each host reply's entry must name an
            // entry of its tables before compile or a run indexes it.
            if let Local::Program(program) = local {
                check_program_indices(program, input.meter)?;
            }
            if let Local::Tables(table) = local {
                let table = table.borrow();
                input.meter.work(table.declarations.len())?;
                if table.declarations.iter().any(|declaration| {
                    declaration
                        .reply
                        .is_some_and(|entry| entry >= table.entries.len())
                }) {
                    return Err(invalid());
                }
                // Validate private nominal-cache coordinates before any staged
                // source owner or machine can be published.
                drop(input.meter.inspect(|meter| {
                    table
                        .resource_cache
                        .transfer_snapshot(table.meanings.len(), meter)
                })?);
            }
        }
        input.attach(&value.code.owner)?;
        Ok(run.take())
    }
}

/// Refuses a program whose host input names no entry of its tables, or
/// whose main, init, global, definition or test names no body of its own,
/// or whose init names no module of its tables.
fn check_program_indices(
    program: &crate::mir::Program,
    meter: &Meter,
) -> Result<()> {
    let tables = program.tables.borrow();
    if program
        .input
        .is_some_and(|entry| entry >= tables.entries.len())
    {
        return Err(invalid());
    }
    meter.work(
        1 + program.inits.len()
            + program.globals.len()
            + program.definitions.len()
            + program.tests.len(),
    )?;
    let body = |index: usize| index < program.bodies.len();
    if !body(program.main)
        || !program
            .inits
            .iter()
            .all(|&(module, init)| module < tables.modules.len() && body(init))
        || !program
            .globals
            .iter()
            .chain(&program.definitions)
            .chain(&program.tests)
            .flatten()
            .all(|&index| body(index))
    {
        return Err(invalid());
    }
    Ok(())
}

impl Data {
    pub(super) fn freeze_data(
        root: &crate::value::Value,
        meter: &mut Meter,
    ) -> Result<Self> {
        use crate::value::Value;
        meter.data_only = true;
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

    pub(super) fn thaw_data(
        &mut self,
        meter: &mut Meter,
    ) -> Result<crate::value::Value> {
        meter.data_only = true;
        meter.edges(1)?;
        meter.payload::<crate::value::Value>(1)?;
        meter.run.nodes(self.nodes.len())?;
        self.data_depth(meter)?;
        // Meter::new already reserved the root cleanup worklist.
        let mut input = self.import(meter)?;
        crate::value::Value::thaw_prepaid(&mut self.root, &mut input)
    }

    // Each previously decoded backing allocation has one height, even when
    // reached under both Seq and Tuple tags or along paths of different depth.
    fn data_depth(&self, meter: &mut Meter) -> Result<()> {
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

/// A view of stamps minted by this unpublished reconstruction arena.
/// Its private constructor cannot wrap a caller-supplied catalog stamp.
pub struct FreshStamps<'a>(&'a [Local]);
impl FreshStamps<'_> {
    pub(crate) fn get(&self, ordinal: usize) -> Option<&Rc<()>> {
        match self.0.get(ordinal) {
            Some(Local::Stamp(stamp)) => Some(stamp),
            _ => None,
        }
    }
}
#[cfg(test)]
pub fn test_fresh_stamps<T>(
    count: usize,
    visit: impl FnOnce(&FreshStamps<'_>) -> T,
) -> T {
    let locals: Vec<_> =
        (0..count).map(|_| Local::Stamp(Rc::new(()))).collect();
    visit(&FreshStamps(&locals))
}

pub struct Import<'m> {
    pub meter: &'m mut Meter,
    locals: Vec<Local>,
    depth: usize,
    // A cache import consumes its decoded graph: owned leaves move out of
    // it instead of being copied. A transfer import never sets this, so its
    // packet is left unchanged for another attempt.
    moving: bool,
}
impl Import<'_> {
    fn product<T>(
        &mut self,
        copy: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let depth = self.depth.checked_add(1).ok_or_else(invalid)?;
        self.meter.depth(depth)?;
        self.depth = depth;
        let result = copy(self);
        self.depth -= 1;
        result
    }

    fn attach(
        &mut self,
        producer: &crate::admission::producer::Producer,
    ) -> Result<()> {
        for local in &self.locals {
            self.meter.work(1)?;
            if let Local::Catalog(catalog) = local {
                if !producer.transfer_catalog_valid(catalog, self.meter)? {
                    return Err(invalid());
                }
            }
        }
        let mut metadata = Vec::new();
        let mut producers = Vec::new();
        self.meter.grow(&mut metadata, self.locals.len())?;
        self.meter.grow(&mut producers, self.locals.len())?;
        self.meter.allocation::<SourceOwner>(1)?;
        self.meter.allocation::<usize>(2)?;
        self.meter.work(self.locals.len())?;
        for local in self.locals.drain(..) {
            match local {
                Local::Producer(value) => producers.push(value),
                Local::Code(value) => drop(value),
                value => metadata.push(value),
            }
        }
        let owner = Rc::new(SourceOwner(metadata));
        self.meter.work(producers.len())?;
        for producer in producers {
            producer.transfer_attach(Rc::clone(&owner));
        }
        Ok(())
    }
}
impl Import<'_> {
    fn attach_entry(&mut self, offset: usize) -> Result<()> {
        let producers: Vec<_> = self.locals[offset..]
            .iter()
            .filter_map(|local| match local {
                Local::Producer(value) => Some(Rc::clone(value)),
                _ => None,
            })
            .collect();
        if producers.is_empty() {
            return Ok(());
        }
        for local in &self.locals[offset..] {
            if let Local::Catalog(catalog) = local {
                for producer in &producers {
                    if !producer.transfer_catalog_valid(catalog, self.meter)? {
                        return Err(invalid());
                    }
                }
            }
        }
        let metadata: Vec<_> = self
            .locals
            .drain(offset..)
            .filter(|local| {
                !matches!(local, Local::Producer(_) | Local::Code(_))
            })
            .collect();
        let owner = Rc::new(SourceOwner(metadata));
        for producer in producers {
            producer.transfer_attach(Rc::clone(&owner));
        }
        Ok(())
    }
}
impl Drop for Import<'_> {
    fn drop(&mut self) {
        while let Some(value) = self.locals.pop() {
            value.release();
        }
    }
}

/// Destination-local cleanup ownership, never part of a Send packet.
/// It excludes Code/Producer nodes so the producer cannot own itself.
pub struct SourceOwner(Vec<Local>);
impl Drop for SourceOwner {
    fn drop(&mut self) {
        while let Some(value) = self.0.pop() {
            value.release();
        }
    }
}

/// The nodes of already decoded or encoded cache entries. A later entry
/// seeded with it refers to these nodes by ordinal instead of copying them,
/// so sharing with the base survives a round trip.
pub struct Base {
    keys: BTreeMap<(Kind, usize), usize>,
    // Encode-side bases keep the original allocations their keys name. An
    // inline pack association has no owner of its own and stays None there.
    locals: Vec<Option<Local>>,
}
impl Base {
    pub const fn len(&self) -> usize {
        self.locals.len()
    }
    fn decoded(locals: &[Local]) -> Self {
        Self {
            keys: locals
                .iter()
                .enumerate()
                .map(|(index, local)| (local.key(), index))
                .collect(),
            locals: locals.iter().map(|local| Some(local.share())).collect(),
        }
    }
}
impl Drop for Base {
    fn drop(&mut self) {
        while let Some(value) = self.locals.pop() {
            if let Some(value) = value {
                value.release();
            }
        }
    }
}

impl<F: Codec> Graph<F> {
    /// The entry payload: format, base length, nodes and root.
    pub fn encode(&self, base: usize, side: &impl Codec) -> Option<Vec<u8>> {
        let mut out = Writer::new();
        out.uint(codec::FORMAT);
        side.put(&mut out);
        base.put(&mut out);
        self.nodes.put(&mut out);
        self.root.put(&mut out);
        out.finish()
    }

    /// # Errors
    ///
    /// Any byte that `encode` would not write for a graph over `base`.
    pub fn decode<S: Codec>(bytes: &[u8], base: usize) -> Decoded<(Self, S)> {
        Self::read(&mut Reader::new(bytes), base)
    }

    /// Decode a graph `encode` wrote over no base, from bytes nobody here
    /// trusts: one work unit per byte, and decoded text charged against
    /// the payload quota before each copy.
    ///
    /// # Errors
    ///
    /// The work or payload quota, and any byte `encode` would not write
    /// (`InvalidPacket`).
    #[cfg(feature = "checkpoint")]
    pub fn decode_metered(bytes: &[u8], meter: &mut Meter) -> Result<Self> {
        meter.work(bytes.len())?;
        let left = meter.limits.payload.saturating_sub(meter.used.payload);
        let mut input = Reader::bounded(bytes, left);
        let (graph, ()) =
            Self::read(&mut input, 0).map_err(|error| match error {
                DecodeError::Thaw(error) => error,
                _ => invalid(),
            })?;
        let spent = left - input.text_left().unwrap_or(left);
        meter.add(super::TransferBound::Payload, spent)?;
        Ok(graph)
    }

    /// The text bytes decoding `bytes` copies.
    #[cfg(all(test, feature = "checkpoint"))]
    pub fn decoded_text(bytes: &[u8]) -> usize {
        let mut input = Reader::bounded(bytes, usize::MAX);
        assert!(Self::read::<()>(&mut input, 0).is_ok(), "an encoded graph");
        usize::MAX - input.text_left().unwrap_or(usize::MAX)
    }

    fn read<S: Codec>(
        input: &mut Reader<'_>,
        base: usize,
    ) -> Decoded<(Self, S)> {
        if input.uint()? != codec::FORMAT {
            return Err(DecodeError::Format);
        }
        let side = S::get(input)?;
        if input.size()? != base {
            return Err(DecodeError::Base);
        }
        let nodes = Vec::get(input)?;
        let root = F::get(input)?;
        if !input.is_empty() {
            return Err(DecodeError::Trailing);
        }
        Ok((Self { root, nodes }, side))
    }
}

/// Freeze a cache entry. Allocations already in `base` become base ordinals;
/// the returned base adds this entry's nodes after them.
pub fn freeze_entry<T: Product>(
    value: &T,
    base: Option<&Base>,
    meter: &mut Meter,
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

/// Thaw a decoded cache entry over its decoded base, consuming it. Its
/// producers own its other new nodes, as an imported snapshot's producer
/// does.
pub fn thaw_entry<T: Product>(
    mut graph: Graph<T::Owned>,
    base: Option<&Base>,
    meter: &mut Meter,
) -> Result<(T, Base)> {
    let offset = base.map_or(0, Base::len);
    let mut input = graph.import_from(meter, base, true)?;
    let mut value = Owner::new(T::thaw(&mut graph.root, &mut input)?);
    let next = Base::decoded(&input.locals);
    input.attach_entry(offset)?;
    Ok((value.take(), next))
}

include!("schema.rs");
mod constant;
mod defaults;
mod known;
mod tree;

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
    Meaning(Ref<crate::value::Meaning>),
    Packed(Ref<crate::value::Packed>),
}
codec::codec_enum!(FrozenValue {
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

impl crate::value::Value {
    fn thaw_prepaid(
        value: &mut FrozenValue,
        input: &mut Import<'_>,
    ) -> Result<Self> {
        input.meter.add(super::TransferBound::Bytes, 1)?;
        Ok(match value {
            FrozenValue::Unit => Self::Unit,
            FrozenValue::Int(v) => Self::Int(i64::thaw(v, input)?),
            FrozenValue::F32(v) if f32::from_bits(*v).is_finite() => {
                Self::F32(f32::from_bits(u32::thaw(v, input)?))
            }
            FrozenValue::F64(v) if f64::from_bits(*v).is_finite() => {
                Self::F64(f64::from_bits(u64::thaw(v, input)?))
            }
            FrozenValue::Big(v) => Self::Big(
                <Rc<crate::value::BigInt> as Product>::thaw(v, input)?,
            ),
            FrozenValue::Text(v) => {
                Self::Text(<Rc<String> as Product>::thaw(v, input)?)
            }
            FrozenValue::Seq(v) => {
                Self::Seq(<Rc<Vec<Self>> as Product>::thaw(v, input)?)
            }
            FrozenValue::Tuple(v) => {
                Self::Tuple(<Rc<Vec<Self>> as Product>::thaw(v, input)?)
            }
            FrozenValue::Record(v) => Self::Record(
                <Rc<crate::value::Record> as Product>::thaw(v, input)?,
            ),
            FrozenValue::Closure(v) => {
                Self::Function(<Rc<crate::value::Closure> as Product>::thaw(
                    v, input,
                )?)
            }
            FrozenValue::Meaning(v) => {
                Self::Meaning(<Rc<crate::value::Meaning> as Product>::thaw(
                    v, input,
                )?)
            }
            FrozenValue::Packed(v) => Self::Packed(
                <Rc<crate::value::Packed> as Product>::thaw(v, input)?,
            ),
            FrozenValue::F32(_) | FrozenValue::F64(_) => return Err(invalid()),
        })
    }
}

impl Product for crate::value::Value {
    type Owned = FrozenValue;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        out.meter.allocation::<Self>(4)?;
        out.meter.add(super::TransferBound::Bytes, 1)?;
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
                if !super::canonical_big(v.negative, &v.magnitude) {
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
                    at: crate::admission::Locator::default(),
                })
            }
            Self::F32(_) | Self::F64(_) => return Err(invalid()),
        })
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        input.meter.allocation::<Self>(4)?;
        Self::thaw_prepaid(value, input)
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
product_struct!(FrozenRecord, crate::value::Record, { meaning: usize, constructor: usize, fields: Vec<crate::value::Value> });
product_struct!(FrozenClosure, crate::value::Closure, {
    body: usize, captures: Vec<crate::value::Value>, meanings: Vec<crate::ir::Type>,
    filled: Vec<crate::value::Value>, guards: Vec<crate::value::Guard>,
}, drop);
product_struct!(FrozenGuard, crate::value::Guard, {
    spot: usize, entry: usize, predicate: crate::ir::Predicate, witnesses: Rc<Witnesses>,
}, drop);
product_struct!(FrozenAssociation, crate::value::PackAssociation, { bindings: Vec<(usize, Rc<()>)> });
product_enum!(FrozenLit, crate::types::Lit, {
    Int { negative: bool, magnitude: crate::token::Magnitude },
    Float { whole: Option<(bool, crate::token::Magnitude)> },
}, {}, { Text, Bytes });
product_enum!(FrozenSupply, crate::infer::Supply, {}, {
    Expr(value: crate::ast::ExprId), Collected(values: Vec<crate::ast::ExprId>),
    Default(value: crate::limits::known::Known), True(value: crate::token::Span),
    Typed(value: crate::types::Type, span: crate::token::Span),
    Declared(origin: crate::resolve::Origin, value: crate::ast::ExprId),
}, {});

impl Product for Rc<Witnesses> {
    type Owned = Ref<Witnesses>;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        out.meter.edges(1)?;
        out.meter.add(super::TransferBound::Bytes, 8)?;
        let key = (Kind::Witnesses, Self::as_ptr(self).cast::<()>() as usize);
        if let Some(index) = out.find(key)? {
            return Ok(Ref(index, PhantomData));
        }
        let index = out.reserve(key)?;
        out.schedule(index, Pending::Witnesses(Self::clone(self)))?;
        Ok(Ref(index, PhantomData))
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        input.meter.add(super::TransferBound::Bytes, 8)?;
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

impl Product for crate::value::Meaning {
    type Owned = crate::value::resource::Forest;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        out.meter.ir_type(self.as_type())
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        Ok(Self::new(<crate::ir::Type as Product>::thaw(value, input)?))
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
    source: Ref<crate::value::Meaning>,
    target: Ref<crate::value::Meaning>,
    value: FrozenValue,
    association: Option<Ref<crate::value::PackAssociation>>,
}
codec::codec_struct!(FrozenPacked {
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
        out.meter.add(super::TransferBound::Bytes, 1)?;
        if association.is_some() {
            out.meter.edges(1)?;
            out.meter.add(super::TransferBound::Bytes, 8)?;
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
        let source = <Rc<crate::value::Meaning> as Product>::thaw(
            &mut value.source,
            input,
        )?;
        let target = <Rc<crate::value::Meaning> as Product>::thaw(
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

owner_copy!(crate::admission::producer::Generations);

impl Product for crate::admission::Contracts {
    type Owned = <Vec<Rc<crate::admission::SourceContract>> as Product>::Owned;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        self.0.freeze(out)
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        Ok(Self(
            <Vec<Rc<crate::admission::SourceContract>> as Product>::thaw(
                value, input,
            )?,
        ))
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        <Vec<Rc<crate::admission::SourceContract>> as Product>::refs(
            value, visit,
        )
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        <Vec<Rc<crate::admission::SourceContract>> as Product>::remap(
            value, indexes,
        )
    }
    fn release(self) {
        drop(self);
    }
}

product_struct!(FrozenInterface, crate::admission::Interface, {
    members: Rc<crate::admission::Contracts>,
    projections: Rc<Vec<crate::infer::interface::Projection>>,
    checked: Rc<Vec<crate::typed::DeclaredExpression>>,
}, drop);

pub struct FrozenCatalog {
    tables: <Rc<core::cell::RefCell<crate::ir::Tables>> as Product>::Owned,
    interface: <Rc<crate::admission::Interface> as Product>::Owned,
    prelude_selectors: <Vec<Option<usize>> as Product>::Owned,
    generations: <crate::admission::producer::Generations as Product>::Owned,
    revision: u64,
}
codec::codec_struct!(FrozenCatalog {
    tables,
    interface,
    prelude_selectors,
    generations,
    revision
});
impl Product for crate::admission::producer::Catalog {
    type Owned = FrozenCatalog;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        Ok(FrozenCatalog {
            tables: self.tables.freeze(out)?,
            interface: self.interface.freeze(out)?,
            prelude_selectors: self.prelude_selectors.freeze(out)?,
            generations: self.generations.freeze(out)?,
            revision: self.revision.freeze(out)?,
        })
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        let tables =
            <Rc<core::cell::RefCell<crate::ir::Tables>> as Product>::thaw(
                &mut value.tables,
                input,
            )?;
        let interface = <Rc<crate::admission::Interface> as Product>::thaw(
            &mut value.interface,
            input,
        )?;
        let prelude_selectors = <Vec<Option<usize>> as Product>::thaw(
            &mut value.prelude_selectors,
            input,
        )?;
        let generations = crate::admission::producer::Generations::thaw(
            &mut value.generations,
            input,
        )?;
        let revision = u64::thaw(&mut value.revision, input)?;
        Self::transfer_reconstruct(
            tables,
            interface,
            prelude_selectors,
            generations,
            revision,
            input.meter,
        )
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        visit(Some(value.tables.0))?;
        visit(Some(value.interface.0))
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        value.tables.0 = *indexes.get(value.tables.0).ok_or_else(invalid)?;
        value.interface.0 =
            *indexes.get(value.interface.0).ok_or_else(invalid)?;
        Ok(())
    }
    fn release(self) {
        drop(self);
    }
}

pub struct FrozenProducer {
    latest: <Option<Rc<crate::admission::producer::Catalog>> as Product>::Owned,
    next_revision: u64,
    next_generation: u64,
    intrinsics: <Rc<crate::admission::Interface> as Product>::Owned,
    canonical: <crate::decl::Declarations as Product>::Owned,
}
codec::codec_struct!(FrozenProducer {
    latest,
    next_revision,
    next_generation,
    intrinsics,
    canonical
});
impl Product for crate::admission::producer::Producer {
    type Owned = FrozenProducer;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        let view = self.transfer_view(out.meter)?;
        Ok(FrozenProducer {
            latest: view.latest.freeze(out)?,
            next_revision: view.next_revision.freeze(out)?,
            next_generation: view.next_generation.freeze(out)?,
            intrinsics: view.intrinsics.freeze(out)?,
            canonical: view.canonical.freeze(out)?,
        })
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        let latest =
            <Option<Rc<crate::admission::producer::Catalog>> as Product>::thaw(
                &mut value.latest,
                input,
            )?;
        let intrinsics = <Rc<crate::admission::Interface> as Product>::thaw(
            &mut value.intrinsics,
            input,
        )?;
        let mut canonical = Owner::new(crate::decl::Declarations::thaw(
            &mut value.canonical,
            input,
        )?);
        let next_revision = u64::thaw(&mut value.next_revision, input)?;
        let next_generation = u64::thaw(&mut value.next_generation, input)?;
        Ok(Self::transfer_reconstruct(
            latest,
            next_revision,
            next_generation,
            intrinsics,
            canonical.take(),
        ))
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        <Option<Rc<crate::admission::producer::Catalog>> as Product>::refs(
            &value.latest,
            visit,
        )?;
        visit(Some(value.intrinsics.0))?;
        crate::decl::Declarations::refs(&value.canonical, visit)
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        <Option<Rc<crate::admission::producer::Catalog>> as Product>::remap(
            &mut value.latest,
            indexes,
        )?;
        value.intrinsics.0 =
            *indexes.get(value.intrinsics.0).ok_or_else(invalid)?;
        crate::decl::Declarations::remap(&mut value.canonical, indexes)
    }
    fn release(self) {
        drop(self);
    }
}

product_struct!(FrozenCode, crate::admission::producer::Code, {
    program: crate::mir::Program,
    shapes: Vec<Rc<crate::compile::admission::BodyShape>>,
    roots: Vec<usize>, catalog: Rc<crate::admission::producer::Catalog>,
    owner: Rc<crate::admission::producer::Producer>, charges: crate::admission::Charges,
}, drop);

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
type_forest!(crate::value::resource::Forest, crate::ir::Type);
type_forest!(crate::types::SourceTypes, crate::types::Type);

impl Product for crate::value::resource::ResourceCache {
    type Owned = <Vec<(usize, Rc<()>)> as Product>::Owned;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        out.meter
            .inspect(|meter| self.transfer_snapshot(usize::MAX, meter))?
            .freeze(out)
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        let mut entries =
            Owner::new(<Vec<(usize, Rc<()>)> as Product>::thaw(value, input)?);
        let mut ordinals = Vec::new();
        input.meter.grow(&mut ordinals, entries.get().len())?;
        input.meter.work(entries.get().len())?;
        for ((index, _), (_, reference)) in
            entries.take().into_iter().zip(value)
        {
            ordinals.push((index, reference.0));
        }
        let stamps = FreshStamps(&input.locals);
        input.meter.inspect(|meter| {
            Self::transfer_reconstruct(&ordinals, &stamps, usize::MAX, meter)
        })
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        <Vec<(usize, Rc<()>)> as Product>::refs(value, visit)
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        <Vec<(usize, Rc<()>)> as Product>::remap(value, indexes)
    }
    fn release(self) {
        drop(self);
    }
}

#[cfg(test)]
pub(super) mod tests {
    extern crate std;
    use super::*;
    use crate::{
        admission::{
            CheckedMachine, CheckedSession, Interface, Limits, ProducerLimits,
            Profile, ProfileLimits, RunLimits, TransferLimits,
        },
        embed::Outcome,
        value::Value,
    };

    #[test]
    fn generated_transfer_schema_matches_rust_products() {
        let python = if cfg!(windows) { "python" } else { "python3" };
        let status = std::process::Command::new(python)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["scripts/generate-source-schemas.py", "--check"])
            .status()
            .expect("run the transfer schema generator with Python 3");
        assert!(status.success(), "regenerate the transfer schema");
    }

    pub(in crate::admission::transfer) fn data_cycle(
        data: &mut Data,
        insert: bool,
    ) {
        let last = data.nodes.len() - 1;
        let FrozenNode::Values(values) = &mut data.nodes[last] else {
            panic!("container")
        };
        if insert {
            values.push(FrozenValue::Seq(Ref(last, PhantomData)));
        } else {
            assert!(
                matches!(values.pop(), Some(FrozenValue::Seq(index)) if index.0 == last)
            );
        }
    }

    #[test]
    fn malformed_numeric_source_nodes_refuse_before_reconstruction() {
        for mut value in [
            FrozenValue::F32(f32::NAN.to_bits()),
            FrozenValue::F32(f32::INFINITY.to_bits()),
            FrozenValue::F64(f64::NAN.to_bits()),
            FrozenValue::F64(f64::NEG_INFINITY.to_bits()),
        ] {
            let mut meter = Meter::new(TransferLimits::default()).unwrap();
            let mut input = Import {
                meter: &mut meter,
                locals: Vec::new(),
                depth: 0,
                moving: false,
            };
            assert!(matches!(
                Value::thaw(&mut value, &mut input),
                Err(TransferError::InvalidPacket { .. })
            ));
        }
        for (negative, number, valid) in [
            (false, "0", false),
            (true, "9223372036854775808", false),
            (false, "9223372036854775808", true),
            (true, "9223372036854775809", true),
        ] {
            let mut node = FrozenNode::Big(Box::new(FrozenBig {
                negative,
                magnitude: crate::token::Magnitude::parse(number, 10).unwrap(),
            }));
            let mut meter = Meter::new(TransferLimits::default()).unwrap();
            let mut input = Import {
                meter: &mut meter,
                locals: Vec::new(),
                depth: 0,
                moving: false,
            };
            let result = node.thaw(&mut input);
            if valid {
                result.unwrap().release();
            } else {
                assert!(matches!(
                    result,
                    Err(TransferError::InvalidPacket { .. })
                ));
            }
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one creation mutation matrix checks returned ownership and valid boundary counters"
    )]
    fn malformed_creation_generations_refuse_without_consuming_the_packet() {
        let declarations = crate::decl::Declarations::new();
        let profile = Rc::new(
            Profile::<(), ()>::new(
                Interface::check(&declarations, &[], Limits::default())
                    .unwrap(),
                Vec::new(),
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report)) =
            session.line("f: Integer -> Integer = n => n + 1\nf")
        else {
            panic!("checked source")
        };
        let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
        let _ = machine
            .run(report.executable().unwrap(), RunLimits::default())
            .unwrap();
        let root = machine.retain_result().unwrap();
        for mutation in 0..10 {
            let mut packet =
                machine.export(&root, TransferLimits::default()).unwrap();
            let charges = packet.charges();
            let snapshot = packet.contents.source_mut();
            let producer = snapshot
                .nodes
                .iter()
                .position(|node| matches!(node, FrozenNode::Producer(_)))
                .unwrap();
            let (next_generation, next_revision) =
                match &snapshot.nodes[producer] {
                    FrozenNode::Producer(owner) => {
                        (owner.next_generation, owner.next_revision)
                    }
                    _ => unreachable!(),
                };
            let FrozenNode::Catalog(catalog) =
                &mut snapshot.nodes[snapshot.root.catalog.0]
            else {
                panic!("catalog")
            };
            let spaces = catalog
                .generations
                .0
                .as_mut()
                .expect("generations")
                .transfer_test_spaces();
            match mutation {
                0 => spaces
                    .iter_mut()
                    .flatten()
                    .for_each(|generation| *generation = u64::MAX),
                1 | 2 => {
                    let generation = spaces.iter_mut().flatten().max().unwrap();
                    *generation =
                        next_generation + if mutation == 1 { 1000 } else { 0 };
                }
                3 => *spaces.iter_mut().flatten().next().unwrap() = 0,
                4 => {
                    let duplicate = *spaces.iter().flatten().next().unwrap();
                    let second = spaces
                        .iter_mut()
                        .filter(|space| !space.is_empty())
                        .nth(1)
                        .unwrap();
                    second[0] = duplicate;
                }
                5 => spaces
                    .iter_mut()
                    .find(|space| space.len() > 1)
                    .unwrap()
                    .swap(0, 1),
                6 => catalog.revision = next_revision,
                7..=9 => {
                    let FrozenNode::Producer(owner) =
                        &mut snapshot.nodes[producer]
                    else {
                        unreachable!()
                    };
                    match mutation {
                        7 => owner.next_generation = 0,
                        8 => owner.next_revision = 0,
                        9 => {
                            owner.next_generation = u64::MAX;
                            owner.next_revision = u64::MAX;
                        }
                        _ => unreachable!(),
                    }
                }
                _ => unreachable!(),
            }
            let result = CheckedMachine::import(
                packet,
                Rc::clone(&profile),
                None,
                TransferLimits::default(),
            );
            if mutation == 9 {
                let (mut destination, root) =
                    result.unwrap_or_else(|failure| {
                        panic!(
                            "valid exhausted counters: {:?}",
                            failure.into_parts().1
                        )
                    });
                assert!(matches!(
                    destination
                        .run_root(
                            &root,
                            Some(Value::Int(1)),
                            RunLimits::default()
                        )
                        .unwrap(),
                    Outcome::Done(Ok(Value::Int(2)))
                ));
            } else {
                let Err(failure) = result else {
                    panic!("accepted malformed creation {mutation}")
                };
                let (packet, error) = failure.into_parts();
                assert!(
                    matches!(error, TransferError::InvalidPacket { .. }),
                    "{mutation}: {error:?}"
                );
                assert_eq!(packet.charges(), charges);
                // A failed borrow-only decode leaves the malformed structure intact.
                let Err(retry) = CheckedMachine::import(
                    packet,
                    Rc::clone(&profile),
                    None,
                    TransferLimits::default(),
                ) else {
                    panic!("mutation disappeared")
                };
                assert!(matches!(
                    retry.into_parts().1,
                    TransferError::InvalidPacket { .. }
                ));
            }
        }
        assert!(matches!(
            machine
                .run_root(&root, Some(Value::Int(2)), RunLimits::default())
                .unwrap(),
            Outcome::Done(Ok(Value::Int(3)))
        ));
    }

    #[test]
    fn forged_reply_and_input_entries_refuse_without_consuming_the_packet() {
        use crate::{
            admission::{Entry, Invocation, Transport},
            embed::Reply,
        };
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("io", "pub small: Integer -> U8")
            .unwrap();
        let interface =
            Interface::check(&declarations, &[], Limits::default()).unwrap();
        let entry = Entry::new(
            interface.provider(0).unwrap(),
            Transport::Value,
            |(): &mut (), call: Invocation<'_>| {
                Reply::Value(Ok(call.arguments()[0].clone()))
            },
        );
        let profile = Rc::new(
            Profile::new(
                interface,
                alloc::vec![entry],
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        // A declaration with a reply entry and a last line with an input
        // entry, so each forgery only changes an index.
        let Outcome::Done(Ok(report)) = session.line(
            "use io\ng: Integer -> U8 = n => io.small n\nf: U8 -> Integer = n => n\nf",
        ) else {
            panic!("checked source")
        };
        let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
        let _ = machine
            .run(report.executable().unwrap(), RunLimits::default())
            .unwrap();
        let root = machine.retain_result().unwrap();
        for input in [false, true] {
            let mut packet =
                machine.export(&root, TransferLimits::default()).unwrap();
            let charges = packet.charges();
            let snapshot = packet.contents.source_mut();
            let at = snapshot.root.program.0;
            let FrozenNode::Program(program) = &snapshot.nodes[at] else {
                panic!("program")
            };
            assert!(program.input.is_some());
            let tables = program.tables.0;
            let FrozenNode::Tables(tables) = &mut snapshot.nodes[tables] else {
                panic!("tables")
            };
            // The first index past the entries names no entry.
            let past = tables.entries.len();
            if input {
                let FrozenNode::Program(program) = &mut snapshot.nodes[at]
                else {
                    unreachable!()
                };
                program.input = Some(past);
            } else {
                let reply = tables
                    .declarations
                    .iter_mut()
                    .find_map(|declaration| declaration.reply.as_mut())
                    .expect("a reply entry");
                *reply = past;
            }
            let Err(failure) = CheckedMachine::import(
                packet,
                Rc::clone(&profile),
                None,
                TransferLimits::default(),
            ) else {
                panic!("accepted a forged entry, input {input}")
            };
            let (packet, error) = failure.into_parts();
            assert!(
                matches!(error, TransferError::InvalidPacket { .. }),
                "input {input}: {error:?}"
            );
            assert_eq!(packet.charges(), charges);
        }
    }

    #[test]
    fn forged_body_indices_refuse_without_consuming_the_packet() {
        let declarations = crate::decl::Declarations::new();
        let profile = Rc::new(
            Profile::<(), ()>::new(
                Interface::check(&declarations, &[], Limits::default())
                    .unwrap(),
                Vec::new(),
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        // A module init, a stored global, an impl value member no line
        // stores, a function and a limit test, so each index kind exists.
        let code = crate::admission::Executable::check_source(
            "use state\nstate.f",
            declarations,
            alloc::vec![(
                "state".into(),
                "pub type Pos: Integer where self > 0\npub type P { n: Integer }\nimpl P { zero = P 0 }\npub saved = 2\npub f: Integer -> Pos = n => Pos (n + P.zero.n + saved)".into(),
            )],
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
        let _ = machine.run(&code, RunLimits::default()).unwrap();
        let root = machine.retain_result().unwrap();
        for kind in [
            "main",
            "init",
            "init module",
            "global",
            "definition",
            "test",
        ] {
            let mut packet =
                machine.export(&root, TransferLimits::default()).unwrap();
            let charges = packet.charges();
            let snapshot = packet.contents.source_mut();
            let at = snapshot.root.program.0;
            let FrozenNode::Program(program) = &snapshot.nodes[at] else {
                panic!("program")
            };
            let FrozenNode::Tables(tables) = &snapshot.nodes[program.tables.0]
            else {
                panic!("tables")
            };
            let modules = tables.modules.len();
            let FrozenNode::Program(program) = &mut snapshot.nodes[at] else {
                unreachable!()
            };
            // The first index past the bodies (or modules) names none.
            let past = program.bodies.len();
            let some = |indexes: &mut Vec<Option<usize>>| {
                indexes
                    .iter_mut()
                    .flatten()
                    .next()
                    .map(|index| *index = past)
            };
            let forged = match kind {
                "main" => {
                    program.main = past;
                    Some(())
                }
                "init" => program.inits.first_mut().map(|init| init.1 = past),
                "init module" => {
                    program.inits.first_mut().map(|init| init.0 = modules)
                }
                "global" => some(&mut program.globals),
                "definition" => some(&mut program.definitions),
                _ => some(&mut program.tests),
            };
            assert!(forged.is_some(), "no {kind} index to forge");
            let Err(failure) = CheckedMachine::import(
                packet,
                Rc::clone(&profile),
                None,
                TransferLimits::default(),
            ) else {
                panic!("accepted a forged {kind} index")
            };
            let (packet, error) = failure.into_parts();
            assert!(
                matches!(error, TransferError::InvalidPacket { .. }),
                "{kind}: {error:?}"
            );
            assert_eq!(packet.charges(), charges);
        }
        // The unforged packet still imports and runs.
        let packet = machine.export(&root, TransferLimits::default()).unwrap();
        let (mut destination, root) = CheckedMachine::import(
            packet,
            profile,
            None,
            TransferLimits::default(),
        )
        .unwrap_or_else(|failure| panic!("{:?}", failure.into_parts().1));
        assert!(matches!(
            destination
                .run_root(&root, Some(Value::Int(1)), RunLimits::default())
                .unwrap(),
            Outcome::Done(Ok(Value::Int(3)))
        ));
    }

    #[test]
    fn the_program_index_scan_is_charged_per_index() {
        // A module init, a global, a definition and a limit test.
        let code = crate::admission::Executable::check_source(
            "use state\nstate.f",
            crate::decl::Declarations::new(),
            alloc::vec![(
                "state".into(),
                "pub type Pos: Integer where self > 0\npub saved = 2\npub f: Integer -> Pos = n => Pos (n + saved)".into(),
            )],
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let program = &code.0.program;
        let indices = 1
            + program.inits.len()
            + program.globals.len()
            + program.definitions.len()
            + program.tests.len();
        assert!(indices > 4, "{indices}");
        for (work, admitted) in [(indices - 1, false), (indices, true)] {
            let meter = Meter::new(TransferLimits {
                run: RunLimits {
                    work: u64::try_from(work).unwrap(),
                    ..RunLimits::default()
                },
                ..TransferLimits::default()
            })
            .unwrap();
            assert_eq!(
                check_program_indices(program, &meter).is_ok(),
                admitted,
                "work {work} of {indices}"
            );
        }
    }

    #[test]
    fn derived_defaults_and_bound_roots_roundtrip() {
        fn roundtrip<T: Product + PartialEq + core::fmt::Debug>(value: T) {
            let mut meter = Meter::new(TransferLimits::default()).unwrap();
            let mut export = Export::new(&mut meter);
            let mut frozen = value.freeze(&mut export).unwrap();
            assert!(export.finish().unwrap().is_empty());
            let mut meter = Meter::new(TransferLimits::default()).unwrap();
            let mut input = Import {
                meter: &mut meter,
                locals: Vec::new(),
                depth: 0,
                moving: false,
            };
            let restored =
                Owner::new(T::thaw(&mut frozen, &mut input).unwrap());
            assert_eq!(&value, restored.get());
            value.release();
        }
        let selected = crate::typed::Selected::Field {
            head: crate::types::Type::Unit,
            index: 3,
        };
        roundtrip(crate::typed::Root {
            selected: selected.clone(),
            meanings: Vec::new(),
            bound: Some(crate::typed::Bound {
                defaults: alloc::vec![(
                    2,
                    crate::typed::DefaultValue::Type(crate::types::Type::Unit),
                )],
                ..crate::typed::Bound::default()
            }),
        });
        roundtrip(crate::typed::DispatchRow {
            default: Some(crate::typed::DefaultValue::Type(
                crate::types::Type::Unit,
            )),
            host_contract: None,
            receiver: crate::types::Type::Unit,
            receiver_spot: Some(0),
            argument: None,
            selected,
            meanings: Vec::new(),
            ty: crate::types::Type::Unit,
        });
        roundtrip(crate::ir::Definition {
            derived_default: true,
            namespace: 0,
            label: String::from("default"),
            span: crate::token::Span { start: 0, end: 1 },
            parameters: Vec::new(),
            hidden: Vec::new(),
            ty: crate::ir::Type::Unit,
            body: 2,
            slot: 3,
        });
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "genuine compiled init/main effects distinguish the pending-state fixture and two destination invocations"
    )]
    fn pending_initializer_runs_once_before_root_and_never_source_main() {
        use crate::admission::{Entry, Invocation, Transport};
        use crate::embed::Reply;
        fn binding(
            declarations: &crate::decl::Declarations,
        ) -> Rc<Profile<'static, Vec<i64>, Reply>> {
            let interface =
                Interface::check(declarations, &[], Limits::default()).unwrap();
            let selector = interface
                .members()
                .iter()
                .position(|member| member.member.name == "echo")
                .unwrap();
            let entry = Entry::new(
                interface.provider(selector).unwrap(),
                Transport::Value,
                |calls: &mut Vec<i64>, call: Invocation<'_>| {
                    let [Value::Int(value)] = call.arguments() else {
                        panic!("integer call")
                    };
                    calls.push(*value);
                    Reply::Value(Ok(Value::Int(*value)))
                },
            );
            Rc::new(
                Profile::new(
                    interface,
                    alloc::vec![entry],
                    ProfileLimits::default(),
                )
                .unwrap(),
            )
        }
        fn finish(
            machine: &mut CheckedMachine<'_, Vec<i64>, Reply>,
            calls: &mut Vec<i64>,
            mut outcome: Outcome<core::result::Result<Value, crate::vm::Fault>>,
        ) -> Value {
            loop {
                match outcome {
                    Outcome::Done(value) => return value.unwrap(),
                    Outcome::Request(_) => {
                        let (call, reply) = machine
                            .dispatch(calls, RunLimits::default())
                            .unwrap()
                            .into_parts();
                        outcome = machine
                            .reply(&call, reply, RunLimits::default())
                            .unwrap();
                    }
                }
            }
        }
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("io", "pub echo: Integer -> Integer")
            .unwrap();
        let code = crate::admission::Executable::check_source("use state\nuse io\nio.echo 999\nstate.f", declarations.clone(), alloc::vec![("state".into(), "use io\npub make: Integer -> (Integer -> Integer) = k => (n => io.echo (k + n))\npub saved = make (io.echo 10)\npub f: Integer -> Integer = n => saved n".into())], crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let mut machine = CheckedMachine::new(binding(&declarations), None);
        let mut source_calls = Vec::new();
        let outcome = machine.run(&code, RunLimits::default()).unwrap();
        assert!(matches!(
            finish(&mut machine, &mut source_calls, outcome),
            Value::Function(_)
        ));
        assert_eq!(source_calls, [10, 999]);
        let root = machine.retain_result().unwrap();
        let limits = TransferLimits {
            allocations: 256 * 1024 * 1024,
            ..TransferLimits::default()
        };
        let mut meter = Meter::new(limits).unwrap();
        let mut run = Owner::new(
            machine
                .transfer_export(
                    &root.value,
                    root.origin.as_ref().unwrap(),
                    &mut meter,
                )
                .unwrap(),
        );
        let original = run.get();
        let module = original
            .program
            .tables
            .borrow()
            .modules
            .iter()
            .position(|module| module.label == "state")
            .unwrap();
        let init = original
            .program
            .inits
            .iter()
            .find(|(index, _)| *index == module)
            .unwrap()
            .1;
        let Value::Function(function) = &original.root else {
            panic!("root")
        };
        let references = crate::vm::admission::program_generation_references(
            &original.program,
            &original.shapes,
            &[function.body, init],
            crate::vm::admission::ReferenceOrigins::Bodies(&original.owners),
            &original.catalog,
            &Rc::clone(&meter.run),
        )
        .unwrap();
        let coverage = crate::vm::admission::transfer_dependencies(
            &original.program,
            &references,
            &mut meter,
        )
        .unwrap();
        let mut stores = Vec::new();
        for block in &original.program.bodies[init].blocks {
            for statement in &block.statements {
                if let crate::mir::Statement::Store { definition, .. } =
                    statement
                {
                    stores.push(*definition);
                }
            }
        }
        // The code, value and metadata are genuine checked output. Only the
        // copied saved state is reset to its pending form; source VM is intact.
        let staged = run.0.as_mut().unwrap();
        staged.initialized[module] = false;
        for (index, global) in staged.globals.iter_mut().enumerate() {
            let state = if !coverage.globals[index] {
                Global::Unavailable
            } else if stores.contains(&index) {
                Global::Unset
            } else {
                crate::vm::admission::transfer_global(&machine.machine, index)
                    .map_or(Global::Unset, |value| {
                        Global::Completed(value.clone())
                    })
            };
            core::mem::replace(global, state).release();
        }
        staged.coverage = coverage;
        assert!(!staged.coverage.bodies[staged.program.main]);
        let mut meter = Meter::new(limits).unwrap();
        let snapshot = Snapshot::freeze(run.get(), &mut meter).unwrap();
        let packet = super::super::TransferPacket {
            schema: super::super::SCHEMA,
            build: core::any::TypeId::of::<super::super::TransferBuild>(),
            contents: super::super::Contents::Source(snapshot),
            charges: meter.finish(),
        };
        let (mut destination, root) = CheckedMachine::import(
            packet,
            binding(&declarations),
            None,
            limits,
        )
        .unwrap_or_else(|failure| {
            panic!("pending import: {:?}", failure.into_parts().1)
        });
        let mut calls = Vec::new();
        destination
            .begin_root(&root, Some(Value::Int(2)), RunLimits::default())
            .unwrap();
        assert!(calls.is_empty());
        let result = loop {
            match destination.next_stop(RunLimits::default()).unwrap() {
                crate::vm::Stop::Request(_) => {
                    let (call, reply) = destination
                        .dispatch(&mut calls, RunLimits::default())
                        .unwrap()
                        .into_parts();
                    let outcome = destination
                        .reply(&call, reply, RunLimits::default())
                        .unwrap();
                    break finish(&mut destination, &mut calls, outcome);
                }
                crate::vm::Stop::Done(result) => break result.unwrap(),
                _ => (),
            }
        };
        assert_eq!(result, Value::Int(12));
        assert_eq!(calls, [10, 12]);
        let outcome = destination
            .run_root(&root, Some(Value::Int(3)), RunLimits::default())
            .unwrap();
        assert_eq!(
            finish(&mut destination, &mut calls, outcome),
            Value::Int(13)
        );
        assert_eq!(
            calls,
            [10, 12, 13],
            "initializer once; main's 999 never runs"
        );
        assert_eq!(source_calls, [10, 999]);
    }

    #[test]
    fn complete_checked_source_and_captured_alias_roundtrip() {
        fn send<T: Send>() {}
        send::<Snapshot>();
        let declarations = crate::decl::Declarations::new();
        let interface =
            Interface::check(&declarations, &[], Limits::default()).unwrap();
        let profile = Rc::new(
            Profile::<(), ()>::new(
                interface,
                Vec::new(),
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(report) = session.line("make: String -> (String -> String) = greeting => (who => greeting ++ who)\nmake \"hello λ\"") else { panic!("no files") };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = report.executable().unwrap();
        let mut machine = CheckedMachine::new(profile, None);
        assert!(matches!(
            machine.run(code, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(Value::Function(_)))
        ));
        let root = machine.retain_result().unwrap();
        let generous = TransferLimits {
            allocations: 256 * 1024 * 1024,
            ..TransferLimits::default()
        };
        let mut meter = Meter::new(generous).unwrap();
        let run = Owner::new(
            machine
                .transfer_export(
                    &root.value,
                    root.origin.as_ref().unwrap(),
                    &mut meter,
                )
                .unwrap(),
        );
        let mut snapshot =
            Snapshot::freeze(run.0.as_ref().unwrap(), &mut meter).unwrap();
        let exported = meter.finish();
        assert!(exported.bytes > "hello λ".len());
        let original = run.0.as_ref().unwrap();
        let Value::Function(function) = &original.root else {
            panic!("closure")
        };
        let Value::Text(original_text) = &function.captures[0] else {
            panic!("captured text")
        };
        assert!(original.program.constants.iter().any(|value| matches!(value, Value::Text(text) if Rc::ptr_eq(text, original_text))));
        std::thread::spawn(move || {
            let mut meter = Meter::new(generous).unwrap();
            let restored = Owner::new(snapshot.thaw(&mut meter).unwrap());
            let restored = restored.0.as_ref().unwrap();
            let Value::Function(function) = &restored.root else { panic!("restored closure") };
            let Value::Text(text) = &function.captures[0] else { panic!("restored capture") };
            assert_eq!(text.as_str(), "hello λ");
            assert!(restored.program.constants.iter().any(|value| matches!(value, Value::Text(constant) if Rc::ptr_eq(constant, text))));
            let shape = restored.shapes[function.body].as_ref().unwrap();
            assert_eq!(shape.source_node, restored.program.bodies[function.body].node);
            assert_eq!(restored.program.bodies[function.body].captures, 1);
            let decoded = meter.finish();
            assert_eq!(decoded.bytes, exported.bytes, "independent source bytes");
            assert_eq!(decoded.payload, exported.payload, "independent decoded payload");
            assert_eq!(decoded.depth, exported.depth, "independent maximum depth");
        }).join().unwrap();
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one transactional scenario compares both catalogs and a later ordinary run"
    )]
    fn failed_copies_and_staged_proof_leave_source_values_fuel_and_stamps() {
        fn stamps(code: &crate::admission::Executable) -> Vec<(usize, Rc<()>)> {
            let mut meter = Meter::new(TransferLimits::default()).unwrap();
            let tables = code.0.catalog.tables.borrow();
            tables
                .resource_cache
                .transfer_snapshot(tables.meanings.len(), &mut meter)
                .unwrap()
        }
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("io", "pub type resource File").unwrap();
        let interface =
            Interface::check(&declarations, &[], Limits::default()).unwrap();
        let profile = Rc::new(
            Profile::<(), ()>::new(
                interface,
                Vec::new(),
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(first)) = session.line("use io\nkeep: io.File -> io.File = x => x\nf: Integer -> Integer = n => n + 1\nf") else { panic!("resource description and retained callable") };
        assert!(first.diagnostics().is_empty(), "{:?}", first.diagnostics());
        let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
        let mut twin = CheckedMachine::new(Rc::clone(&profile), None);
        let _ = machine
            .run(first.executable().unwrap(), RunLimits::default())
            .unwrap();
        let _ = twin
            .run(first.executable().unwrap(), RunLimits::default())
            .unwrap();
        let Outcome::Done(Ok(second)) = session.line("f") else {
            panic!("second genuine catalog")
        };
        assert!(
            second.diagnostics().is_empty(),
            "{:?}",
            second.diagnostics()
        );
        let _ = machine
            .run(second.executable().unwrap(), RunLimits::default())
            .unwrap();
        let _ = twin
            .run(second.executable().unwrap(), RunLimits::default())
            .unwrap();
        let root = machine.retain_result().unwrap();
        let Value::Function(function) = &root.value else {
            panic!("retained function")
        };
        let address = Rc::as_ptr(function);
        let before = [
            stamps(first.executable().unwrap()),
            stamps(second.executable().unwrap()),
        ];
        assert!(!before[0].is_empty());
        let fuel = machine.machine.charged();
        let limits = TransferLimits {
            allocations: 256 * 1024 * 1024,
            ..TransferLimits::default()
        };
        let failure = machine.export(
            &root,
            TransferLimits {
                allocations: 500_000,
                ..limits
            },
        );
        assert!(matches!(
            failure,
            Err(crate::admission::TransferError::LimitExceeded {
                bound: crate::admission::TransferBound::Allocations,
                ..
            })
        ));
        let packet = machine.export(&root, limits).unwrap();
        let charges = packet.charges();
        let mut short = limits;
        short.run.members = 0;
        let Err(failure) =
            CheckedMachine::import(packet, Rc::clone(&profile), None, short)
        else {
            panic!("staged destination proof must pay members")
        };
        let (packet, error) = failure.into_parts();
        assert!(
            matches!(
                error,
                crate::admission::TransferError::Run(
                    crate::admission::RunError::LimitExceeded {
                        bound: crate::admission::RunBound::Members,
                        ..
                    }
                )
            ),
            "{error:?}"
        );
        assert_eq!(packet.charges(), charges);
        let Ok((_destination, _root)) =
            CheckedMachine::import(packet, profile, None, limits)
        else {
            panic!("retry the untouched packet")
        };
        assert_eq!(machine.machine.charged(), fuel);
        let Value::Function(function) = &root.value else {
            panic!("same retained function")
        };
        assert_eq!(Rc::as_ptr(function), address);
        for (old, code) in before
            .iter()
            .zip([first.executable().unwrap(), second.executable().unwrap()])
        {
            let now = stamps(code);
            assert_eq!(old.len(), now.len());
            for ((old_index, old_stamp), (index, stamp)) in old.iter().zip(&now)
            {
                assert_eq!(old_index, index);
                assert!(Rc::ptr_eq(old_stamp, stamp));
            }
        }
        let Outcome::Done(Ok(later)) = session.line("f 7") else {
            panic!("later ordinary source")
        };
        let code = later.executable().unwrap();
        assert!(matches!(
            machine.run(code, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(Value::Int(8)))
        ));
        assert!(matches!(
            twin.run(code, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(Value::Int(8)))
        ));
        assert_eq!(machine.machine.charged(), twin.machine.charged());
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "source and destination threads exercise all four independent teardown paths"
    )]
    fn whole_source_packet_and_staged_owner_drop_on_a_small_stack() {
        for path in 0..4 {
            let packet = std::thread::Builder::new()
                .stack_size(512 * 1024)
                .spawn(|| {
                    let declarations = crate::decl::Declarations::new();
                    let profile = Rc::new(
                        Profile::<(), ()>::new(
                            Interface::check(
                                &declarations,
                                &[],
                                Limits::default(),
                            )
                            .unwrap(),
                            Vec::new(),
                            ProfileLimits::default(),
                        )
                        .unwrap(),
                    );
                    let mut session = CheckedSession::new(
                        declarations,
                        crate::check::Options::default(),
                        Limits::default(),
                        ProducerLimits::default(),
                    )
                    .unwrap();
                    let Outcome::Done(Ok(report)) =
                        session.line("f: Integer -> Integer = n => n\nf")
                    else {
                        panic!("checked source")
                    };
                    let mut machine = CheckedMachine::new(profile, None);
                    let _ = machine
                        .run(report.executable().unwrap(), RunLimits::default())
                        .unwrap();
                    let root = machine.retain_result().unwrap();
                    let limits = TransferLimits {
                        depth: 2049,
                        allocations: 1024 * 1024 * 1024,
                        ..TransferLimits::default()
                    };
                    let mut meter = Meter::new(limits).unwrap();
                    let mut run = Owner::new(
                        machine
                            .transfer_export(
                                &root.value,
                                root.origin.as_ref().unwrap(),
                                &mut meter,
                            )
                            .unwrap(),
                    );
                    // Mechanical teardown stress over a genuine checked source
                    // graph. It creates no public caller-to-root conversion.
                    let mut value = Value::Unit;
                    for _ in 0..2048 {
                        value = Value::seq(alloc::vec![value]);
                    }
                    core::mem::replace(
                        &mut run.0.as_mut().unwrap().root,
                        value,
                    )
                    .release();
                    let snapshot =
                        Snapshot::freeze(run.get(), &mut meter).unwrap();
                    super::super::TransferPacket {
                        schema: super::super::SCHEMA,
                        build: core::any::TypeId::of::<
                            super::super::TransferBuild,
                        >(),
                        contents: super::super::Contents::Source(snapshot),
                        charges: meter.finish(),
                    }
                })
                .unwrap()
                .join()
                .unwrap();
            std::thread::Builder::new()
                .stack_size(512 * 1024)
                .spawn(move || {
                    if path == 0 {
                        drop(packet);
                        return;
                    }
                    let profile = Rc::new(
                        Profile::<(), ()>::new(
                            Interface::check(
                                &crate::decl::Declarations::new(),
                                &[],
                                Limits::default(),
                            )
                            .unwrap(),
                            Vec::new(),
                            ProfileLimits::default(),
                        )
                        .unwrap(),
                    );
                    let limits = TransferLimits {
                        depth: if path == 1 { 2048 } else { 2049 },
                        allocations: 1024 * 1024 * 1024,
                        ..TransferLimits::default()
                    };
                    let result =
                        CheckedMachine::import(packet, profile, None, limits);
                    if path == 1 {
                        let Err(failure) = result else {
                            panic!("deep staged refusal")
                        };
                        let (packet, error) = failure.into_parts();
                        assert!(matches!(
                            error,
                            TransferError::LimitExceeded {
                                bound: crate::admission::TransferBound::Depth,
                                ..
                            }
                        ));
                        drop(packet);
                    } else {
                        let (machine, root) =
                            result.unwrap_or_else(|failure| {
                                panic!(
                                    "deep owner: {:?}",
                                    failure.into_parts().1
                                )
                            });
                        if path == 2 {
                            drop(root);
                            drop(machine);
                        } else {
                            drop(machine);
                            drop(root);
                        }
                    }
                })
                .unwrap()
                .join()
                .unwrap();
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "inclusive boundary and recoverable retry for all nine independent quotas"
    )]
    fn callable_import_quotas_accept_exact_and_refuse_one_less() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("io", "pub echo: Integer -> Integer")
            .unwrap();
        let interface =
            Interface::check(&declarations, &[], Limits::default()).unwrap();
        let selector = interface
            .members()
            .iter()
            .position(|member| member.member.name == "echo")
            .unwrap();
        let calls = Rc::new(core::cell::Cell::new(0));
        let observed = Rc::clone(&calls);
        let entry = crate::admission::Entry::new(
            interface.provider(selector).unwrap(),
            crate::admission::Transport::Value,
            move |&mut (), call: crate::admission::Invocation<'_>| {
                observed.set(observed.get() + 1);
                crate::embed::Reply::Value(Ok(call.arguments()[0].clone()))
            },
        );
        let profile = Rc::new(
            Profile::new(
                interface,
                alloc::vec![entry],
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report)) = session
            .line("use io\nf: Integer -> Integer = n => io.echo (n + 1)\nf")
        else {
            panic!("checked source")
        };
        let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
        let _ = machine
            .run(report.executable().unwrap(), RunLimits::default())
            .unwrap();
        let root = machine.retain_result().unwrap();
        let generous = TransferLimits {
            allocations: 256 * 1024 * 1024,
            ..TransferLimits::default()
        };
        let mut sample = machine.export(&root, generous).unwrap();
        let mut meter = Meter::new(generous).unwrap();
        let run =
            Owner::new(sample.contents.source_mut().thaw(&mut meter).unwrap());
        let staged = meter
            .inspect(|meter| {
                CheckedMachine::transfer_import(
                    run.get(),
                    Rc::clone(&profile),
                    None,
                    meter,
                )
            })
            .unwrap();
        meter.edges(3).unwrap();
        let used = meter.finish();
        drop(staged);
        assert!(used.run.members > 0, "destination comparisons are charged");
        for index in 0..9 {
            for zero in [false, true] {
                let mut exact = generous;
                match index {
                    0 => exact.bytes = used.bytes,
                    1 => exact.payload = used.payload,
                    2 => exact.allocations = used.allocations,
                    3 => exact.depth = used.depth,
                    4 => exact.roots = used.roots,
                    5 => exact.run.nodes = used.run.nodes,
                    6 => exact.run.edges = used.run.edges,
                    7 => exact.run.work = used.run.work,
                    8 => exact.run.members = used.run.members,
                    _ => unreachable!(),
                }
                let mut less = exact;
                match index {
                    0 => less.bytes = if zero { 0 } else { exact.bytes - 1 },
                    1 => {
                        less.payload = if zero { 0 } else { exact.payload - 1 }
                    }
                    2 => {
                        less.allocations =
                            if zero { 0 } else { exact.allocations - 1 }
                    }
                    3 => less.depth = if zero { 0 } else { exact.depth - 1 },
                    4 => less.roots = if zero { 0 } else { exact.roots - 1 },
                    5 => {
                        less.run.nodes =
                            if zero { 0 } else { exact.run.nodes - 1 }
                    }
                    6 => {
                        less.run.edges =
                            if zero { 0 } else { exact.run.edges - 1 }
                    }
                    7 => {
                        less.run.work =
                            if zero { 0 } else { exact.run.work - 1 }
                    }
                    8 => {
                        less.run.members =
                            if zero { 0 } else { exact.run.members - 1 }
                    }
                    _ => unreachable!(),
                }
                let packet = machine.export(&root, generous).unwrap();
                let original = packet.charges();
                let Err(failure) = CheckedMachine::import(
                    packet,
                    Rc::clone(&profile),
                    None,
                    less,
                ) else {
                    panic!("one less {index}")
                };
                let (packet, error) = failure.into_parts();
                assert_eq!(packet.charges(), original);
                assert_eq!(
                    calls.get(),
                    0,
                    "one-less refusal cannot call the host"
                );
                match (index, error) {
                    (
                        0,
                        TransferError::LimitExceeded {
                            bound: crate::admission::TransferBound::Bytes,
                            ..
                        },
                    )
                    | (
                        1,
                        TransferError::LimitExceeded {
                            bound: crate::admission::TransferBound::Payload,
                            ..
                        },
                    )
                    | (
                        2,
                        TransferError::LimitExceeded {
                            bound: crate::admission::TransferBound::Allocations,
                            ..
                        },
                    )
                    | (
                        3,
                        TransferError::LimitExceeded {
                            bound: crate::admission::TransferBound::Depth,
                            ..
                        },
                    )
                    | (
                        4,
                        TransferError::LimitExceeded {
                            bound: crate::admission::TransferBound::Roots,
                            ..
                        },
                    )
                    | (
                        5,
                        TransferError::Run(
                            crate::admission::RunError::LimitExceeded {
                                bound: crate::admission::RunBound::Nodes,
                                ..
                            },
                        ),
                    )
                    | (
                        6,
                        TransferError::Run(
                            crate::admission::RunError::LimitExceeded {
                                bound: crate::admission::RunBound::Edges,
                                ..
                            },
                        ),
                    )
                    | (
                        7,
                        TransferError::Run(
                            crate::admission::RunError::LimitExceeded {
                                bound: crate::admission::RunBound::Work,
                                ..
                            },
                        ),
                    )
                    | (
                        8,
                        TransferError::Run(
                            crate::admission::RunError::LimitExceeded {
                                bound: crate::admission::RunBound::Members,
                                ..
                            },
                        ),
                    ) => (),
                    (index, error) => {
                        panic!("wrong refusal {index}: {error:?}")
                    }
                }
                let (_machine, imported) = CheckedMachine::import(
                    packet,
                    Rc::clone(&profile),
                    None,
                    exact,
                )
                .unwrap_or_else(|failure| {
                    panic!("exact {index}: {:?}", failure.into_parts().1)
                });
                assert!(matches!(imported.value, Value::Function(_)));
                assert_eq!(
                    calls.get(),
                    0,
                    "exact import only proves the host call"
                );
            }
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "each mutation and its inverse remain adjacent around the recovery transaction"
    )]
    fn malformed_source_ordinals_shapes_coverage_and_stamps_return_unchanged() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("io", "pub type resource File").unwrap();
        let profile = Rc::new(
            Profile::<(), ()>::new(
                Interface::check(&declarations, &[], Limits::default())
                    .unwrap(),
                Vec::new(),
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
        for text in ["use io\nkeep: io.File -> io.File = x => x\nf: Integer -> Integer = n => n\nf", "f"] {
            let Outcome::Done(Ok(report)) = session.line(text) else { panic!("genuine source") };
            let _ = machine.run(report.executable().unwrap(), RunLimits::default()).unwrap();
        }
        let root = machine.retain_result().unwrap();
        let crate::value::Value::Function(function) = &root.value else {
            panic!("function")
        };
        let body = function.body;
        let limits = TransferLimits {
            allocations: 256 * 1024 * 1024,
            ..TransferLimits::default()
        };
        let mut packet = machine.export(&root, limits).unwrap();
        let original = packet.charges();
        for case in 0..7 {
            let snapshot = packet.contents.source_mut();
            let program = snapshot.root.program.0;
            let shape = snapshot.root.shapes[body].as_ref().unwrap().0;
            let mut saved = 0;
            match case {
                0 => packet.schema += 1,
                1 => packet.build = core::any::TypeId::of::<()>(),
                2 => snapshot.root.program.0 = snapshot.nodes.len(),
                3 => snapshot.root.program.0 = snapshot.root.code.0,
                4 => snapshot.root.coverage.bodies[body] = false,
                5 => {
                    let FrozenNode::Shape(shape) = &mut snapshot.nodes[shape]
                    else {
                        panic!("compiler shape")
                    };
                    saved = shape.source_node;
                    shape.source_node = usize::MAX;
                }
                6 => {
                    let FrozenNode::Catalog(catalog) =
                        &snapshot.nodes[snapshot.root.catalog.0]
                    else {
                        panic!("catalog")
                    };
                    saved = catalog.tables.0;
                    let FrozenNode::Tables(tables) = &mut snapshot.nodes[saved]
                    else {
                        panic!("tables")
                    };
                    assert!(!tables.resource_cache.is_empty());
                    tables.resource_cache.push(tables.resource_cache[0]);
                }
                _ => unreachable!(),
            }
            let Err(failure) = CheckedMachine::import(
                packet,
                Rc::clone(&profile),
                None,
                limits,
            ) else {
                panic!("malformed case {case}")
            };
            let (returned, error) = failure.into_parts();
            packet = returned;
            assert_eq!(packet.charges(), original);
            assert!(
                matches!(
                    error,
                    TransferError::InvalidPacket { .. }
                        | TransferError::Run(
                            crate::admission::RunError::InvalidReference { .. }
                            | crate::admission::RunError::InvalidInputReference { .. }
                        )
                ),
                "case {case}: {error:?}"
            );
            let snapshot = packet.contents.source_mut();
            match case {
                0 => {
                    assert_eq!(packet.schema, super::super::SCHEMA + 1);
                    packet.schema = super::super::SCHEMA;
                }
                1 => {
                    assert_eq!(packet.build, core::any::TypeId::of::<()>());
                    packet.build =
                        core::any::TypeId::of::<super::super::TransferBuild>();
                }
                2 | 3 => {
                    assert_ne!(snapshot.root.program.0, program);
                    snapshot.root.program.0 = program;
                }
                4 => {
                    assert!(!snapshot.root.coverage.bodies[body]);
                    snapshot.root.coverage.bodies[body] = true;
                }
                5 => {
                    let FrozenNode::Shape(shape) = &mut snapshot.nodes[shape]
                    else {
                        panic!("compiler shape")
                    };
                    assert_eq!(shape.source_node, usize::MAX);
                    shape.source_node = saved;
                }
                6 => {
                    let FrozenNode::Tables(tables) = &mut snapshot.nodes[saved]
                    else {
                        panic!("tables")
                    };
                    assert_eq!(
                        tables
                            .resource_cache
                            .pop()
                            .map(|(index, stamp)| (index, stamp.0)),
                        tables
                            .resource_cache
                            .first()
                            .map(|(index, stamp)| (*index, stamp.0))
                    );
                }
                _ => unreachable!(),
            }
        }
        let (_machine, root) =
            CheckedMachine::import(packet, profile, None, limits)
                .unwrap_or_else(|failure| {
                    panic!("repaired packet: {:?}", failure.into_parts().1)
                });
        assert!(matches!(root.value, Value::Function(_)));
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one identity fixture compares pack, association, witness and cache aliases across threads"
    )]
    fn owned_graph_preserves_pack_associations_and_witness_array_classes() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("io", "pub type resource File").unwrap();
        let profile = Rc::new(
            Profile::<(), ()>::new(
                Interface::check(&declarations, &[], Limits::default())
                    .unwrap(),
                Vec::new(),
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(first)) = session.line("use io\nkeep: io.File -> io.File = x => x\nf: Integer -> Integer = n => n\nf") else { panic!("genuine source") };
        let mut machine = CheckedMachine::new(profile, None);
        let _ = machine
            .run(first.executable().unwrap(), RunLimits::default())
            .unwrap();
        let Outcome::Done(Ok(second)) = session.line("f") else {
            panic!("genuine cached source")
        };
        let _ = machine
            .run(second.executable().unwrap(), RunLimits::default())
            .unwrap();
        let root = machine.retain_result().unwrap();
        let limits = TransferLimits {
            allocations: 256 * 1024 * 1024,
            ..TransferLimits::default()
        };
        let mut meter = Meter::new(limits).unwrap();
        let mut run = Owner::new(
            machine
                .transfer_export(
                    &root.value,
                    root.origin.as_ref().unwrap(),
                    &mut meter,
                )
                .unwrap(),
        );
        let table = run.get().catalog.tables.borrow();
        let stamps = table
            .resource_cache
            .transfer_snapshot(table.meanings.len(), &mut meter)
            .unwrap();
        let (meaning, stamp) = stamps.first().cloned().unwrap();
        drop(table);
        let source_stamp = Rc::as_ptr(&stamp) as usize;
        let checked = Rc::new(crate::value::Packed::checked(
            crate::ir::Type::Unit,
            crate::ir::Type::Unit,
            Value::Unit,
            alloc::vec![(meaning, Rc::clone(&stamp))],
        ));
        let copied = Rc::new((*checked).clone());
        let distinct = Rc::new(crate::value::Packed::checked(
            crate::ir::Type::Unit,
            crate::ir::Type::Unit,
            Value::Unit,
            alloc::vec![(meaning, stamp)],
        ));
        let (source, target) = checked.roots();
        let witnesses: Rc<Witnesses> =
            Rc::from(alloc::vec![(0, Rc::clone(&source))]);
        let equal_witnesses: Rc<Witnesses> =
            Rc::from(alloc::vec![(0, Rc::clone(&source))]);
        let Value::Function(function) = &run.get().root else {
            panic!("original function")
        };
        let mut function = (**function).clone();
        function.guards = alloc::vec![
            crate::value::Guard {
                spot: 0,
                entry: 0,
                predicate: crate::ir::Predicate::All(Vec::new()),
                witnesses: Rc::clone(&witnesses)
            },
            crate::value::Guard {
                spot: 0,
                entry: 0,
                predicate: crate::ir::Predicate::All(Vec::new()),
                witnesses
            },
            crate::value::Guard {
                spot: 0,
                entry: 0,
                predicate: crate::ir::Predicate::All(Vec::new()),
                witnesses: equal_witnesses
            },
        ];
        // Mechanical identity stress over a genuine checked source owner. The
        // extra guard/packs are a private fixture, never an execution permit.
        core::mem::replace(&mut run.0.as_mut().unwrap().root, Value::Unit)
            .release();
        run.0.as_mut().unwrap().root = Value::Tuple(Rc::new(alloc::vec![
            Value::Packed(Rc::clone(&checked)),
            Value::Packed(checked),
            Value::Packed(copied),
            Value::Packed(distinct),
            Value::Meaning(source),
            Value::Meaning(target),
            Value::Function(Rc::new(function))
        ]));
        let mut snapshot = Snapshot::freeze(run.get(), &mut meter).unwrap();
        std::thread::spawn(move || {
            let mut meter = Meter::new(limits).unwrap();
            let restored = Owner::new(snapshot.thaw(&mut meter).unwrap());
            let Value::Tuple(values) = &restored.get().root else {
                panic!("identity tuple")
            };
            let (
                Value::Packed(a),
                Value::Packed(alias),
                Value::Packed(b),
                Value::Packed(c),
                Value::Meaning(source),
                Value::Meaning(target),
                Value::Function(function),
            ) = (
                &values[0], &values[1], &values[2], &values[3], &values[4],
                &values[5], &values[6],
            )
            else {
                panic!("identity fixture")
            };
            assert!(Rc::ptr_eq(a, alias));
            assert!(!Rc::ptr_eq(a, b));
            assert!(core::ptr::eq(
                a.association().unwrap(),
                b.association().unwrap()
            ));
            assert!(!core::ptr::eq(
                a.association().unwrap(),
                c.association().unwrap()
            ));
            let (a_source, a_target) = a.roots();
            assert!(Rc::ptr_eq(&a_source, source));
            assert!(Rc::ptr_eq(&a_target, target));
            assert!(Rc::ptr_eq(
                &function.guards[0].witnesses,
                &function.guards[1].witnesses
            ));
            assert!(!Rc::ptr_eq(
                &function.guards[0].witnesses,
                &function.guards[2].witnesses
            ));
            assert!(Rc::ptr_eq(&function.guards[0].witnesses[0].1, source));
            let tables = restored.get().catalog.tables.borrow();
            let entries = tables
                .resource_cache
                .transfer_snapshot(tables.meanings.len(), &mut meter)
                .unwrap();
            let stamp = &a.association().unwrap().bindings[0].1;
            assert_ne!(Rc::as_ptr(stamp) as usize, source_stamp);
            assert!(entries.iter().any(|(index, cached)| *index == meaning
                && Rc::ptr_eq(cached, stamp)));
        })
        .join()
        .unwrap();
    }
    #[test]
    fn retargeted_writer_exports_bodies_without_delivery_input() {
        let declarations = crate::decl::Declarations::new();
        let interface =
            Interface::check(&declarations, &[], Limits::default()).unwrap();
        let profile = Rc::new(
            Profile::<(), ()>::new(
                interface,
                Vec::new(),
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
        for text in [
            "type P: Show { n: Integer }",
            "g: () -> String = u => (P 1).show",
            "h = g",
        ] {
            let Outcome::Done(Ok(report)) = session.line(text) else {
                panic!("setup")
            };
            assert!(report.diagnostics().is_empty());
            let _ = machine
                .run(report.executable().unwrap(), RunLimits::default())
                .unwrap();
        }
        let Outcome::Done(Ok(writer)) =
            session.line("impl P: Show { show = self => \"written\" }\nh")
        else {
            panic!("writer")
        };
        let code = writer.executable().unwrap();
        assert!(!code.1.as_ref().unwrap().is_empty());
        let Outcome::Done(Ok(ahead)) = session.line("0") else {
            panic!("ahead")
        };
        assert!(ahead.diagnostics().is_empty());
        let _ = machine.run(code, RunLimits::default()).unwrap();
        let root = machine.retain_result().unwrap();
        let limits = TransferLimits::default();
        let mut meter = Meter::new(limits).unwrap();
        let run = Owner::new(
            machine
                .transfer_export(
                    &root.value,
                    root.origin.as_ref().unwrap(),
                    &mut meter,
                )
                .unwrap(),
        );
        assert!(Rc::ptr_eq(
            &run.get().code,
            &machine.terminal_code().unwrap().0
        ));
        let definitions = run.get().program.definitions.clone();
        let bodies = run.get().program.bodies.len();
        let mut snapshot = Snapshot::freeze(run.get(), &mut meter).unwrap();
        let mut meter = Meter::new(limits).unwrap();
        let restored = Owner::new(snapshot.thaw(&mut meter).unwrap());
        assert_eq!(restored.get().program.definitions, definitions);
        assert_eq!(restored.get().program.bodies.len(), bodies);
        let packet = machine.export(&root, limits).unwrap();
        let (mut destination, root) =
            CheckedMachine::import(packet, profile, None, limits)
                .unwrap_or_else(|error| {
                    panic!("import refused: {:?}", error.into_parts().1)
                });
        assert!(
            matches!(destination.run_root(&root, Some(Value::Unit), RunLimits::default()).unwrap(), Outcome::Done(Ok(Value::Text(text))) if text.as_str() == "written")
        );
    }
    #[test]
    fn source_run_and_code_layouts_are_stable() {
        assert_eq!(core::mem::size_of::<Run>(), 232);
        assert_eq!(core::mem::size_of::<FrozenRun>(), 232);
        assert_eq!(
            core::mem::size_of::<crate::admission::producer::Code>(),
            328
        );
        assert_eq!(core::mem::size_of::<FrozenCode>(), 336);
    }

    #[test]
    fn imported_code_never_lowers_unrelated_definitions() {
        fn counts(code: &crate::admission::Executable) -> (usize, usize) {
            let program = &code.0.program;
            (
                program.definitions.iter().flatten().count(),
                program.bodies.len(),
            )
        }
        let declarations = crate::decl::Declarations::new();
        let interface =
            Interface::check(&declarations, &[], Limits::default()).unwrap();
        let profile = Rc::new(
            Profile::<(), ()>::new(
                interface,
                Vec::new(),
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
        let Outcome::Done(Ok(unused)) =
            session.line("unused: () -> Integer = u => 999")
        else {
            panic!("unused definition")
        };
        let _ = machine
            .run(unused.executable().unwrap(), RunLimits::default())
            .unwrap();
        let Outcome::Done(Ok(report)) =
            session.line("f: () -> Integer = u => 7\nf")
        else {
            panic!("source")
        };
        let code = report.executable().unwrap();
        let expected = counts(code);
        assert!(
            code.0.program.definitions[0].is_none(),
            "the earlier function is not part of this artifact's lowering"
        );
        let _ = machine.run(code, RunLimits::default()).unwrap();
        let root = machine.retain_result().unwrap();
        // The packet's latest catalog contains a definition the source never ran.
        let Outcome::Done(Ok(ahead)) =
            session.line("extra: () -> Integer = u => 999")
        else {
            panic!("ahead")
        };
        assert!(ahead.diagnostics().is_empty());
        let limits = TransferLimits::default();
        let packet = machine.export(&root, limits).unwrap();
        let (mut destination, root) =
            CheckedMachine::import(packet, profile, None, limits)
                .unwrap_or_else(|error| {
                    panic!("import: {:?}", error.into_parts().1)
                });
        let installed = destination.terminal_code().unwrap();
        for imported in [root.origin.as_ref().unwrap(), &installed] {
            let meter =
                Rc::new(crate::admission::RunMeter::new(RunLimits::default()));
            let latest = imported.0.owner.latest(&meter).unwrap().unwrap();
            assert!(!Rc::ptr_eq(&latest, &imported.0.catalog));
            assert_eq!(
                counts(imported),
                expected,
                "import preserves the program"
            );
            let after = imported.in_latest(&meter).unwrap();
            assert_eq!(
                counts(&after),
                expected,
                "no unrelated definition or body is lowered"
            );
        }
        assert!(matches!(
            destination
                .run_root(&root, Some(Value::Unit), RunLimits::default())
                .unwrap(),
            Outcome::Done(Ok(Value::Int(7)))
        ));
        assert_eq!(counts(&destination.terminal_code().unwrap()), expected);
    }
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;
    use crate::{admission::TransferLimits, infer, typed};

    #[test]
    fn deep_diagnostic_causes_are_omitted_from_the_packet() {
        let mut reason = infer::Reason::TypeDepth;
        for _ in 0..10_000 {
            reason = infer::Reason::Default {
                name: String::new(),
                cause: Some(Box::new(reason)),
            };
        }
        let mut typed = typed::Typed::default();
        typed.documentation.push(typed::DocumentationLink {
            span: crate::token::Span::default(),
            members: Vec::new(),
            issues: alloc::vec![typed::DocumentationIssue::Inference(
                infer::Error {
                    span: crate::token::Span::default(),
                    reason,
                }
            )],
        });
        let mut meter = Meter::new(TransferLimits::default()).unwrap();
        let mut out = Export::new(&mut meter);
        let mut frozen = typed.freeze(&mut out).unwrap();
        let mut input = Import {
            meter: &mut meter,
            locals: Vec::new(),
            depth: 0,
            moving: false,
        };
        assert!(typed::Typed::thaw(&mut frozen, &mut input)
            .unwrap()
            .documentation
            .is_empty());
        let issue = typed.documentation.pop().unwrap().issues.pop().unwrap();
        let typed::DocumentationIssue::Inference(error) = issue else {
            unreachable!()
        };
        let mut reason = error.reason;
        while let infer::Reason::Default {
            cause: Some(next), ..
        } = reason
        {
            reason = *next;
        }
    }
}
