//! The source contract of a referenced member: one the check built, or one a
//! detached query builds from its written declaration, cached per site.
use super::{
    cost::{charge_module, origin_cost},
    invalid,
    projector::Projector,
    written::written_at,
};
use crate::{
    ast::{self, Entry, ExprId, ExprKind, ItemKind, TypeId},
    infer::Infer,
    meter::interface::Error,
    resolve::Origin,
    token::Span,
    typed::{
        self,
        contract::{SourceContract, SourceExpression},
        files::{CheckedFile, FileCache},
    },
    types::Type,
};
use alloc::{rc::Rc, vec::Vec};

impl Projector<'_> {
    pub(super) fn source(
        &mut self,
        origin: &Origin,
        site: Span,
    ) -> Result<Rc<SourceContract>, Error> {
        self.meter.work(origin_cost(origin) + 1)?;
        let key = (origin.clone(), site);
        if let Some(source) = self.source_cache.get(&key) {
            return Ok(Rc::clone(source));
        }
        let source = if let Some(source) = self.sources.iter().find(|source| {
            source.member.origin == *origin && source.member.declaration == site
        }) {
            Rc::clone(source)
        } else {
            self.foreign_contract(origin, site)?
        };
        self.source_cache.insert(key, Rc::clone(&source));
        Ok(source)
    }
    pub(super) fn foreign_contract(
        &mut self,
        origin: &Origin,
        site: Span,
    ) -> Result<Rc<SourceContract>, Error> {
        let module = self.module(origin).ok_or_else(|| invalid(0, site))?;
        charge_module(module, self.meter)?;
        self.meter.work(
            (module.expressions.len()
                + module.patterns.len()
                + module.types.len()
                + 1) as u64,
        )?;
        let empty = ast::Module::default();
        let resolved = self
            .probes
            .resolved(&empty, self.declarations, self.context)
            .map_err(|()| invalid(0, site))?;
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
        query.contract_modules.clone_from(&self.arenas);
        if let Origin::File(stem) = origin {
            if !self.checked.iter().any(|c| c.origin == *origin) {
                self.checked_file(origin, stem, module, &cache, site)?;
            }
        }
        if let Some((name, value)) = written_at(module, site) {
            return self
                .written_contract(&mut query, origin, site, &name, value);
        }
        let declared =
            declared_at(module, site).ok_or_else(|| invalid(0, site))?;
        self.declared_contract(&mut query, origin, site, declared)
    }
    /// Checks a file no check has typed yet and keeps the values it binds
    /// and the decisions its check cached; refuses a file with errors.
    fn checked_file(
        &mut self,
        origin: &Origin,
        stem: &str,
        module: &ast::Module,
        cache: &FileCache,
        site: Span,
    ) -> Result<(), Error> {
        let checked = super::files::check_file(
            stem,
            self.declarations,
            self.context.files,
            cache,
            &[],
        )
        .ok_or_else(|| invalid(0, site))?;
        if !checked.resolve_errors.is_empty() || !checked.type_errors.is_empty()
        {
            return Err(invalid(0, site));
        }
        file_values(&mut self.checked, origin, module, &checked);
        self.checked
            .extend(cache.expressions.borrow().values().cloned());
        Ok(())
    }
    /// The original contract of a written binding, under the scheme the
    /// checker gave its site.
    fn written_contract(
        &self,
        query: &mut Infer<'_>,
        origin: &Origin,
        site: Span,
        name: &str,
        value: ExprId,
    ) -> Result<Rc<SourceContract>, Error> {
        let checked = self
            .checked
            .iter()
            .find(|c| c.origin == *origin && c.value == value)
            .ok_or_else(|| invalid(0, site))?;
        let scheme = checked
            .typed
            .schemes
            .get(&(site.start, site.end))
            .cloned()
            .or_else(|| {
                checked
                    .typed
                    .frozen
                    .iter()
                    .find(|(key, _)| *key == (site.start, site.end))
                    .map(|(_, local)| local.scheme.clone())
            })
            .ok_or_else(|| invalid(0, site))?;
        Ok(query.query_original_written(
            origin,
            name,
            site,
            value,
            &scheme.rehome(origin),
            checked
                .typed
                .frozen
                .iter()
                .find(|(key, _)| *key == (site.start, site.end))
                .and_then(|(_, local)| {
                    local.owner.as_ref().map(|ty| ty.rehome(origin))
                }),
        ))
    }
    /// Lowers a member written by its signature alone into a new contract.
    fn declared_contract(
        &mut self,
        query: &mut Infer<'_>,
        origin: &Origin,
        site: Span,
        declared: SignatureOnly<'_>,
    ) -> Result<Rc<SourceContract>, Error> {
        let SignatureOnly {
            name,
            annotation,
            target,
            claim,
        } = declared;
        let scope = query.scope(origin).ok_or_else(|| invalid(0, site))?;
        let mut vars = super::lower::Vars::new(super::lower::SelfKind::None);
        let owner = target.map(|target| query.lower(&scope, target, &mut vars));
        if let Some(owner) = &owner {
            vars.self_kind = super::lower::SelfKind::Type(owner.clone());
        }
        let claim = claim.map(|claim| query.lower(&scope, claim, &mut vars));
        let (slots, result, explicit) =
            query.signature(&scope, annotation, &mut vars);
        let self_spot = if owner.is_some() {
            super::contracts::supplied_self_spot(
                &super::last(name),
                &slots,
                explicit,
            )
        } else {
            explicit
        };
        let names: Vec<_> =
            vars.names.iter().map(|(_, ty)| ty.clone()).collect();
        let mut scheme = crate::types::Scheme::mono(
            slots.iter().rev().fold(result, |result, slot| {
                Type::function(slot.ty.clone(), result)
            }),
        );
        scheme.obligations = vars.obligations;
        let source_module = self.arena(origin)?;
        let places = slots
            .iter()
            .map(|slot| crate::typed::contract::Place {
                place: slot.place_kind.clone(),
                ty: slot.ty.clone(),
                default: slot.value.map(|value| SourceExpression {
                    origin: origin.clone(),
                    module: Rc::clone(&source_module),
                    value,
                }),
            })
            .collect();
        Ok(query.finish_source_contract(
            crate::typed::contract::Member {
                origin: origin.clone(),
                owner,
                name: super::last(name),
                declaration: site,
                claim,
                provider: true,
            },
            scheme,
            &names,
            places,
            self_spot,
            None,
        ))
    }
}

/// A member written by its signature alone: a `declare`, or an annotated
/// impl member without a body.
#[derive(Clone, Copy)]
struct SignatureOnly<'m> {
    name: &'m ast::Name,
    annotation: TypeId,
    /// The impl's target type; `None` for a `declare`.
    target: Option<TypeId>,
    /// The impl's claim (`impl Target: Claim`), if any.
    claim: Option<TypeId>,
}

/// Each value a checked file's lines bind and its impls' named members
/// define, in entry order.
fn file_values(
    checked: &mut Vec<typed::DeclaredExpression>,
    origin: &Origin,
    module: &ast::Module,
    file: &CheckedFile,
) {
    for entry in &module.entries {
        match entry {
            Entry::Line(id) => {
                if let ExprKind::Bind { value, .. } =
                    module.expressions[id.0].kind
                {
                    checked.push(typed::DeclaredExpression {
                        origin: origin.clone(),
                        value,
                        resolved: Rc::clone(&file.resolved),
                        typed: Rc::clone(&file.typed).into(),
                    });
                }
            }
            Entry::Item(ast::Item {
                kind: ItemKind::Impl { members, .. },
                ..
            }) => {
                for member in members {
                    if let ast::ImplMember::Named {
                        value: Some(value), ..
                    } = member
                    {
                        checked.push(typed::DeclaredExpression {
                            origin: origin.clone(),
                            value: *value,
                            resolved: Rc::clone(&file.resolved),
                            typed: Rc::clone(&file.typed).into(),
                        });
                    }
                }
            }
            Entry::Item(_) => {}
        }
    }
}

/// The member written by its signature alone at `site`, if any.
fn declared_at(module: &ast::Module, site: Span) -> Option<SignatureOnly<'_>> {
    module.entries.iter().find_map(|entry| match entry {
        Entry::Item(ast::Item {
            kind: ItemKind::Declare { name, ty },
            ..
        }) if name.span == site => Some(SignatureOnly {
            name,
            annotation: *ty,
            target: None,
            claim: None,
        }),
        Entry::Item(ast::Item {
            kind:
                ItemKind::Impl {
                    target,
                    claim,
                    members,
                },
            ..
        }) => members.iter().find_map(|m| match m {
            ast::ImplMember::Named {
                name,
                annotation: Some(ty),
                value: None,
                ..
            } if name.span == site => Some(SignatureOnly {
                name,
                annotation: *ty,
                target: Some(*target),
                claim: *claim,
            }),
            _ => None,
        }),
        _ => None,
    })
}
