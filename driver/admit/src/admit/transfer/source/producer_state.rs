//! The producer's catalogs, contracts, checked declarations, code and
//! resource cache.
use super::{stamps, Export, FreshStamps, Import, Owner, Product, Result};
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::transfer::invalid;
use alloc::{rc::Rc, vec::Vec};

owner_copy!(crate::admit::producer::Generations);

impl Product for crate::typed::contract::Contracts {
    type Owned = <Vec<Rc<crate::admit::SourceContract>> as Product>::Owned;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        self.0.freeze(out)
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        Ok(Self(
            <Vec<Rc<crate::admit::SourceContract>> as Product>::thaw(
                value, input,
            )?,
        ))
    }
    fn refs(
        value: &Self::Owned,
        visit: &mut dyn FnMut(Option<usize>) -> Result<()>,
    ) -> Result<()> {
        visit(None)?;
        <Vec<Rc<crate::admit::SourceContract>> as Product>::refs(value, visit)
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        <Vec<Rc<crate::admit::SourceContract>> as Product>::remap(
            value, indexes,
        )
    }
    fn release(self) {
        drop(self);
    }
}

product_struct!(FrozenCheckedDeclarations, CheckedDeclarations, {
    members: Rc<crate::typed::contract::Contracts>,
    projections: Rc<Vec<crate::infer::declarations::Projection>>,
    checked: Rc<Vec<crate::typed::DeclaredExpression>>,
}, drop);

pub struct FrozenCatalog {
    pub(super) tables:
        <Rc<core::cell::RefCell<crate::hir::Tables>> as Product>::Owned,
    checked_declarations: <Rc<CheckedDeclarations> as Product>::Owned,
    prelude_selectors: <Vec<Option<usize>> as Product>::Owned,
    pub(super) generations:
        <crate::admit::producer::Generations as Product>::Owned,
    pub(super) revision: u64,
}
crate::codec::codec_struct!(FrozenCatalog {
    tables,
    checked_declarations,
    prelude_selectors,
    generations,
    revision
});
impl Product for crate::admit::producer::Catalog {
    type Owned = FrozenCatalog;
    fn freeze(&self, out: &mut Export<'_>) -> Result<Self::Owned> {
        Ok(FrozenCatalog {
            tables: self.tables.freeze(out)?,
            checked_declarations: self.checked_declarations.freeze(out)?,
            prelude_selectors: self.prelude_selectors.freeze(out)?,
            generations: self.generations.freeze(out)?,
            revision: self.revision.freeze(out)?,
        })
    }
    fn thaw(value: &mut Self::Owned, input: &mut Import<'_>) -> Result<Self> {
        let tables =
            <Rc<core::cell::RefCell<crate::hir::Tables>> as Product>::thaw(
                &mut value.tables,
                input,
            )?;
        let checked_declarations = <Rc<CheckedDeclarations> as Product>::thaw(
            &mut value.checked_declarations,
            input,
        )?;
        let prelude_selectors = <Vec<Option<usize>> as Product>::thaw(
            &mut value.prelude_selectors,
            input,
        )?;
        let generations = crate::admit::producer::Generations::thaw(
            &mut value.generations,
            input,
        )?;
        let revision = u64::thaw(&mut value.revision, input)?;
        Self::transfer_reconstruct(
            tables,
            checked_declarations,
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
        visit(Some(value.checked_declarations.0))
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        value.tables.0 = *indexes.get(value.tables.0).ok_or_else(invalid)?;
        value.checked_declarations.0 = *indexes
            .get(value.checked_declarations.0)
            .ok_or_else(invalid)?;
        Ok(())
    }
    fn release(self) {
        drop(self);
    }
}

pub struct FrozenProducer {
    latest: <Option<Rc<crate::admit::producer::Catalog>> as Product>::Owned,
    pub(super) next_revision: u64,
    pub(super) next_generation: u64,
    intrinsics: <Rc<CheckedDeclarations> as Product>::Owned,
    canonical: <crate::decl::Declarations as Product>::Owned,
}
crate::codec::codec_struct!(FrozenProducer {
    latest,
    next_revision,
    next_generation,
    intrinsics,
    canonical
});
impl Product for crate::admit::producer::Producer {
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
            <Option<Rc<crate::admit::producer::Catalog>> as Product>::thaw(
                &mut value.latest,
                input,
            )?;
        let intrinsics = <Rc<CheckedDeclarations> as Product>::thaw(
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
        <Option<Rc<crate::admit::producer::Catalog>> as Product>::refs(
            &value.latest,
            visit,
        )?;
        visit(Some(value.intrinsics.0))?;
        crate::decl::Declarations::refs(&value.canonical, visit)
    }
    fn remap(value: &mut Self::Owned, indexes: &[usize]) -> Result<()> {
        <Option<Rc<crate::admit::producer::Catalog>> as Product>::remap(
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

product_struct!(FrozenCode, crate::admit::producer::Code, {
    program: crate::mir::Program,
    shapes: Vec<Rc<crate::mir::shape::BodyShape>>,
    roots: Vec<usize>, catalog: Rc<crate::admit::producer::Catalog>,
    owner: Rc<crate::admit::producer::Producer>, charges: crate::admit::Charges,
}, drop);

impl Product for crate::hir::resource_cache::ResourceCache {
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
            stamps::transfer_reconstruct(&ordinals, &stamps, usize::MAX, meter)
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
