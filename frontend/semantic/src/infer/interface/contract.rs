//! Projecting a member's source contract and the named schemas its types reach.
use super::{
    cost::type_cost,
    invalid,
    projection::{nominal, Atom},
    projector::Projector,
};
use crate::{
    ast::{self, Entry, ItemKind},
    infer::{last, Infer},
    meter::declarations::Error,
    resolve::Origin,
    token::Span,
    typed::{contract::SourceContract, files::FileCache},
    types::{Type, TypeName},
};
use alloc::{rc::Rc, vec, vec::Vec};

impl Projector<'_> {
    pub(super) fn contract(
        &mut self,
        source: &SourceContract,
    ) -> Result<(), Error> {
        self.meter.work(
            type_cost(&source.scheme.ty)
                + source.named.len() as u64
                + source.places.len() as u64,
        )?;
        if let Some(body) = &source.body {
            self.arenas
                .entry(body.origin.clone())
                .or_insert_with(|| Rc::clone(&body.module));
        }
        for place in &source.places {
            if let Some(default) = &place.default {
                self.arenas
                    .entry(default.origin.clone())
                    .or_insert_with(|| Rc::clone(&default.module));
            }
        }
        self.contexts.push(source.clone());
        self.named_contexts.extend(source.named.iter().cloned());
        for named in &source.named {
            if let Some(name) = nominal(&named.shape.ty) {
                self.named_seen.insert(name);
            }
        }
        self.modules.insert(source.member.origin.clone());
        self.global(source)?;
        self.boolean(source.member.provider)?;
        self.optional_type(source.member.owner.as_ref())?;
        self.optional_type(source.member.claim.as_ref())?;
        self.count(source.scheme.variables.len())?;
        self.source_type(&source.scheme.ty)?;
        self.obligations(&source.scheme.obligations)?;
        self.count(source.scheme.literals.len())?;
        for (ty, form, _) in &source.scheme.literals {
            self.source_type(ty)?;
            self.atom(Atom::Forms(form.clone()))?;
        }
        self.count(source.self_spot.unwrap_or(usize::MAX))?;
        self.count(source.places.len())?;
        for place in &source.places {
            self.atom(Atom::Place(place.place.clone()))?;
            self.source_type(&place.ty)?;
            self.boolean(place.default.is_some())?;
            if let Some(value) = &place.default {
                self.code(value)?;
            }
        }
        let mut named: Vec<_> = source.named.iter().collect();
        named.sort_by_key(|named| nominal(&named.shape.ty));
        self.count(named.len())?;
        for named in named {
            self.named_schema(named)?;
        }
        Ok(())
    }
    fn named_schema(
        &mut self,
        named: &crate::typed::contract::Named,
    ) -> Result<(), Error> {
        if let Some(name) = nominal(&named.shape.ty) {
            self.modules.insert(name.origin.clone());
            self.arenas
                .entry(name.origin)
                .or_insert_with(|| Rc::clone(&named.module));
        }
        self.source_type(&named.shape.ty)?;
        let public = named
            .module
            .entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Item(item) => match &item.kind {
                    ItemKind::Type { name, .. }
                        if nominal(&named.shape.ty)
                            .is_some_and(|ty| ty.name == last(name)) =>
                    {
                        Some(item.public)
                    }
                    _ => None,
                },
                Entry::Line(_) => None,
            })
            .unwrap_or(false);
        self.boolean(public)?;
        self.boolean(named.shape.resource)?;
        self.meter.work(
            u64::try_from(named.shape.parameter_kinds.len())
                .unwrap_or(u64::MAX),
        )?;
        if named.shape.parameter_kinds.len() != named.parameters.len()
            || named
                .shape
                .parameter_kinds
                .iter()
                .zip(&named.parameters)
                .any(|(shape, (kind, _, _))| shape != kind)
        {
            return Err(Error::InvalidContract {
                module: 0,
                site: Span::default(),
            });
        }
        self.count(named.parameters.len())?;
        for (kind, bound, default) in &named.parameters {
            self.boolean(*kind)?;
            self.meter.work(bound.iter().map(type_cost).sum())?;
            self.atom(Atom::Bounds(bound.clone()))?;
            self.optional_type(default.as_ref())?;
        }
        self.count(named.shape.bases.len())?;
        for base in &named.shape.bases {
            self.source_type(base)?;
        }
        self.obligations(&named.members)?;
        self.count(named.shape.constructors.len())?;
        for constructor in &named.shape.constructors {
            self.text(&constructor.name)?;
            self.count(constructor.fields.len())?;
            for field in &constructor.fields {
                self.text(&field.name)?;
                self.boolean(field.public)?;
                self.source_type(&field.ty)?;
                self.boolean(field.default.is_some())?;
                if let Some(default) = &field.default {
                    self.default(
                        default,
                        &nominal(&named.shape.ty)
                            .map_or(Origin::Prelude, |name| name.origin),
                        &named.module,
                    )?;
                }
            }
        }
        self.count(named.predicates.len())?;
        for predicate in &named.predicates {
            self.code(predicate)?;
        }
        Ok(())
    }
    pub(super) fn code_types(
        &mut self,
        ty: &Type,
        home: &Origin,
    ) -> Result<(), Error> {
        fn names(ty: &Type, found: &mut Vec<TypeName>) {
            match ty {
                Type::Named { name, arguments } => {
                    found.push(name.clone());
                    for ty in arguments {
                        names(ty, found);
                    }
                }
                Type::Tuple(parts)
                | Type::Sum(parts)
                | Type::Either(parts)
                | Type::Both(parts) => {
                    for ty in parts {
                        names(ty, found);
                    }
                }
                Type::Not(ty) => names(ty, found),
                Type::Limited { name, meaning } => {
                    names(name, found);
                    names(meaning, found);
                }
                Type::Function { parameter, result }
                | Type::Array {
                    element: parameter,
                    length: result,
                } => {
                    names(parameter, found);
                    names(result, found);
                }
                _ => {}
            }
        }
        let ty = ty.rehome(home);
        let mut found = Vec::new();
        names(&ty, &mut found);
        if found.iter().all(|name| self.named_seen.contains(name)) {
            return Ok(());
        }
        self.meter.work(type_cost(&ty))?;
        let empty = ast::Module::default();
        let resolved = self
            .probes
            .resolved(&empty, self.declarations, self.context)
            .map_err(|()| invalid(0, Span::default()))?;
        let cache = FileCache::fresh(self.context);
        let mut query = Infer::new(
            &empty,
            &resolved,
            self.declarations,
            self.context.files,
            None,
            &[],
            &cache,
        );
        query.capture_contracts = false;
        let mut schemas = query.source_named(vec![ty]);
        if let Some(error) = query.state.errors.first() {
            return Err(invalid(0, error.span));
        }
        schemas.sort_by_key(|schema| nominal(&schema.shape.ty));
        schemas.retain(|schema| {
            nominal(&schema.shape.ty)
                .is_some_and(|name| self.named_seen.insert(name))
        });
        self.named_contexts.extend(schemas.iter().cloned());
        self.tag(224)?;
        self.count(schemas.len())?;
        for schema in &schemas {
            if let Some(name) = nominal(&schema.shape.ty) {
                self.modules.insert(name.origin);
            }
            self.named_schema(schema)?;
        }
        Ok(())
    }
}
