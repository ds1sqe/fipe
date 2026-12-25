//! Owned source products. Shared ownership becomes typed private ordinals;
//! source syntax, compiler bodies and handler proof remain distinct.
use crate::codec::{Codec, DecodeError, Reader, Result as Decoded, Writer};
use crate::meter::transfer::TransferBound;
use crate::meter::transfer::{invalid, TransferError, TransferMeter};
use alloc::collections::BTreeMap;
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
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
        copy: impl FnOnce(&T, &mut TransferMeter) -> Result<T>,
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

#[macro_use]
mod product;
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
                        out.meter.add(TransferBound::Bytes, 8)?; out.meter.edges(values.len())?;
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
                    if !input.meter.data_only() { input.meter.work(1)?; }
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
                if !out.meter.data_only() { out.meter.edges(1)?; }
                out.meter.add(TransferBound::Bytes, 8)?;
                if let Some(index) = out.find(key)? { return Ok(Ref(index, PhantomData)); }
                let index = out.reserve(key)?;
                out.schedule(index, Pending::$kind(Rc::clone(self)))?;
                Ok(Ref(index, PhantomData))
            }
            fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
                if !input.meter.data_only() { input.meter.edges(1)?; }
                input.meter.add(TransferBound::Bytes, 8)?;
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

type Witness = (usize, Rc<crate::hir::owned::Meaning>);
type Witnesses = [Witness];

registry!(
    Ast: crate::ast::Module,
    Resolved: crate::resolve::Resolved,
    Typed: crate::typed::Typed,
    Contract: crate::admit::SourceContract,
    Instantiation: crate::hir::InstantiationBindings,
    Meaning: crate::hir::owned::Meaning,
    Shape: crate::mir::shape::BodyShape,
    Requirements: crate::capture::Requirements,
    CheckedDeclarations: crate::infer::catalog::CheckedDeclarations,
    Contracts: crate::typed::contract::Contracts,
    Projections: Vec<crate::infer::declarations::Projection>,
    Checked: Vec<crate::typed::DeclaredExpression>,
    Tables: core::cell::RefCell<crate::hir::Tables>,
    Catalog: crate::admit::producer::Catalog,
    Producer: crate::admit::producer::Producer,
    Code: crate::admit::producer::Code,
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
    pub meter: &'m mut TransferMeter,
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
    const fn new(meter: &'m mut TransferMeter) -> Self {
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
    fn seeded(meter: &'m mut TransferMeter, base: Option<&Base>) -> Self {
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
            || (self.meter.data_only() && matches!(value, Pending::Big(_)))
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

/// A private owned source/data graph. The whole type participates in Packet's
/// compiler Send check; Pending and Local can never be stored here.
pub struct Graph<F> {
    pub(super) root: F,
    nodes: Vec<FrozenNode>,
}

pub type Snapshot = Graph<FrozenRun>;
pub(super) type Data = Graph<FrozenValue>;

mod stamps;
#[cfg(test)]
pub use stamps::test_fresh_stamps;
pub use stamps::FreshStamps;

pub struct Import<'m> {
    pub meter: &'m mut TransferMeter,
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
}
impl Drop for Import<'_> {
    fn drop(&mut self) {
        while let Some(value) = self.locals.pop() {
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
    /// The same nodes with `producer` in place of the base's own, so that
    /// a script encoded or decoded over it belongs to `producer`. `None`
    /// when `producer` is the base's own.
    pub fn owned_by(
        &self,
        producer: &Rc<crate::admit::producer::Producer>,
    ) -> Option<Self> {
        let new = Local::Producer(Rc::clone(producer));
        if self.keys.contains_key(&new.key()) {
            return None;
        }
        let mut keys = self.keys.clone();
        let locals = self
            .locals
            .iter()
            .enumerate()
            .map(|(index, local)| match local {
                Some(own @ Local::Producer(_)) => {
                    keys.remove(&own.key());
                    keys.insert(new.key(), index);
                    Some(new.share())
                }
                local => local.as_ref().map(Local::share),
            })
            .collect();
        Some(Self { keys, locals })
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
        out.uint(crate::codec::FORMAT);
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
        let mut input = Reader::new(bytes);
        if input.uint()? != crate::codec::FORMAT {
            return Err(DecodeError::Format);
        }
        let side = S::get(&mut input)?;
        if input.size()? != base {
            return Err(DecodeError::Base);
        }
        let nodes = Vec::get(&mut input)?;
        let root = F::get(&mut input)?;
        if !input.is_empty() {
            return Err(DecodeError::Trailing);
        }
        Ok((Self { root, nodes }, side))
    }
}

mod constant;
mod contracts;
mod defaults;
mod export;
mod import;
mod known;
mod producer_state;
mod schema;
mod snapshot;
mod tree;
mod values;
pub use export::freeze_entry;
pub use import::{thaw_entry, SourceOwner};
use snapshot::FrozenRun;
pub use snapshot::{Coverage, Global, Run};
pub use values::FrozenValue;
#[cfg(test)]
use {
    producer_state::FrozenCode, snapshot::check_program_indices,
    values::FrozenBig,
};

#[cfg(test)]
pub(super) mod tests;

#[cfg(test)]
mod diagnostic_tests;
