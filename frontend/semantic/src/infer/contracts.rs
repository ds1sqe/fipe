//! Source contracts remain detached from each actual inference instantiation.
//! Record host uses and query original written and supplied contracts
//! and their binders in detached inference state.
use super::{
    last,
    lower::{SelfKind, Vars},
    Callee, Infer, LexicalFacts, Slot,
};
use crate::{
    ast::{self, Entry, ItemKind},
    limits::meanings::canonical_body_type,
    resolve::Origin,
    token::Span,
    typed::contract::{
        ContractUse, Member, Place, SourceContract, SourceExpression, UseSite,
    },
    typed::files::FileCache,
    types::{Obligation, Scheme, Type, Var},
};
use alloc::{rc::Rc, vec::Vec};

impl Callee {
    pub(super) fn host_use(&self) -> Option<ContractUse> {
        Some(ContractUse {
            source: Rc::clone(self.source_contract.as_ref()?).into(),
            callable: self.whole(),
            meanings: self.meanings.clone(),
            receiver: self
                .supplied
                .as_ref()
                .map(|(_, ty, _)| ty.clone())
                .or_else(|| self.owner.clone()),
        })
    }
}

impl<'a> Infer<'a> {
    pub(super) fn record_host_use(&mut self, site: UseSite, callee: &Callee) {
        let Some(usage) = callee.host_use() else {
            return;
        };
        let old = self.state.host_uses.insert(site, usage);
        self.state.journal(super::trial::Undo::HostUse(site, old));
    }

    pub(super) fn record_owed_host_use(
        &mut self,
        owed: &super::Owed,
        callee: &Callee,
    ) {
        let at = owed.contract_use.as_ref().map_or(owed.span, |key| key.at);
        if owed.contract_reads.is_empty() {
            self.record_host_use(UseSite::Member(at, 0), callee);
        } else {
            for (index, _) in owed.contract_reads.iter().enumerate() {
                self.record_host_use(UseSite::Member(at, index), callee);
            }
        }
    }

    fn contract_module(&mut self, origin: &Origin) -> Rc<ast::Module> {
        if let Some(module) = self.contract_modules.get(origin) {
            return Rc::clone(module);
        }
        let module = Rc::new(
            self.owner(origin).expect("checked contract owner").clone(),
        );
        self.contract_modules
            .insert(origin.clone(), Rc::clone(&module));
        module
    }

    /// Query-only schema construction has no shared source/cache side effects.
    fn contract_query<'b>(&'b self, cache: &'b FileCache) -> Infer<'b> {
        let mut query = Infer::new_indexed(
            self.module,
            self.resolved,
            self.declarations,
            self.files,
            self.frame,
            &self.visiting,
            cache,
            Rc::clone(&self.indexes),
            Rc::clone(&self.expression_ids),
            Rc::clone(&self.operators),
        );
        LexicalFacts::capture(&self.state).install(&mut query.state);
        query.state.subst = self.state.subst.clone();
        query.state.status.clone_from(&self.state.status);
        query.items.clone_from(&self.items);
        query.groups.clone_from(&self.groups);
        query.self_type.clone_from(&self.self_type);
        query.declared_home.clone_from(&self.declared_home);
        query
            .checked_file_scope
            .clone_from(&self.checked_file_scope);
        query.source_contracts.clone_from(&self.source_contracts);
        query.contract_modules.clone_from(&self.contract_modules);
        query.capture_contracts = false;
        query.capture_intrinsics = self.capture_intrinsics;
        query.state.host_uses.clear();
        query
    }

    pub(super) fn source_binders(
        &mut self,
        source: &SourceContract,
    ) -> (Vec<(alloc::string::String, Var)>, usize) {
        let origin = &source.member.origin;
        let Some(module) = self.owner(origin) else {
            return (Vec::new(), 0);
        };
        let site = source.member.declaration;
        let (annotation, implementation) = source_annotation(module, site);
        let Some(scope) = self.scope(origin) else {
            return (Vec::new(), 0);
        };
        let mut vars = Vars::new(SelfKind::None);
        if let Some((target, _)) = implementation {
            let owner = self.lower(&scope, target, &mut vars);
            vars.self_kind = SelfKind::Type(owner);
        }
        if source.body.is_some() {
            if let Some(claim) = implementation.and_then(|(_, claim)| claim) {
                self.lower(&scope, claim, &mut vars);
            }
        }
        if let Some(annotation) = annotation {
            self.signature(&scope, annotation, &mut vars);
        }
        if source.body.is_none() {
            if let Some(claim) = implementation.and_then(|(_, claim)| claim) {
                self.lower(&scope, claim, &mut vars);
            }
        }
        if source.member.origin == Origin::Prelude
            && source.member.owner.is_none()
            && matches!(source.member.name.as_str(), "to" | "try")
        {
            if let Some(index) =
                vars.names.iter().position(|(name, _)| name == "b")
            {
                let target = vars.names.remove(index);
                vars.names.insert(0, target);
            }
        }
        let names = vars
            .names
            .iter()
            .map(|(name, ty)| {
                let index = vars
                    .names
                    .iter()
                    .position(|(_, other)| other == ty)
                    .expect("binder present");
                (name.clone(), Var(super::count(index)))
            })
            .collect();
        (names, vars.names.len())
    }

    /// Map the original declaration's binder names to this signature's actual
    /// values before `finish_callee` discards names and retains impl aliases.
    pub(super) fn declared_source_arguments(
        &self,
        source: &SourceContract,
        vars: &Vars,
    ) -> Option<Vec<Type>> {
        if source.scheme.variables.is_empty() {
            return Some(Vec::new());
        }
        let cache = self.file_cache.documentation_fork();
        let mut query = self.contract_query(&cache);
        query.state.subst = crate::types::Subst::default();
        let (binders, _) = query.source_binders(source);
        if !query.state.errors.is_empty() {
            return None;
        }
        let mut actual = alloc::vec![None; source.scheme.variables.len()];
        for (name, ordinal) in binders {
            let value = &vars
                .names
                .iter()
                .find(|(candidate, _)| *candidate == name)?
                .1;
            let place = actual.get_mut(ordinal.0 as usize)?;
            if place.is_none() {
                *place = Some(value.clone());
            }
        }
        actual.into_iter().collect()
    }

    pub(super) fn original_signature(
        &mut self,
        member: Member,
        slots: &[Slot],
        result: &Type,
        self_spot: Option<usize>,
        vars: &Vars,
    ) -> Option<Rc<SourceContract>> {
        let origin = &member.origin;
        if !self.capture_contracts
            || (*origin == Origin::Prelude && !self.capture_intrinsics)
        {
            return None;
        }
        let key = (origin.clone(), member.declaration);
        if let Some(known) = self.source_contracts.get(&key) {
            return Some(Rc::clone(known));
        }
        let whole = slots.iter().rev().fold(result.clone(), |result, slot| {
            Type::function(slot.ty.clone(), result)
        });
        let mut scheme = Scheme::mono(whole);
        scheme.obligations.clone_from(&vars.obligations);
        let names: Vec<Type> =
            vars.names.iter().map(|(_, ty)| ty.clone()).collect();
        let module = self.contract_module(origin);
        let places = slots
            .iter()
            .map(|slot| Place {
                place: slot.place_kind.clone(),
                ty: slot.ty.clone(),
                default: slot.value.map(|value| SourceExpression {
                    origin: origin.clone(),
                    module: Rc::clone(&module),
                    value,
                }),
            })
            .collect();
        let contract = self.finish_source_contract(
            member, scheme, &names, places, self_spot, None,
        );
        self.source_contracts.insert(key, Rc::clone(&contract));
        Some(contract)
    }

    pub(super) fn original_written(
        &mut self,
        origin: &Origin,
        name: &str,
        site: Span,
        value: ast::ExprId,
        scheme: &Scheme,
        owner: Option<Type>,
    ) -> Option<Rc<SourceContract>> {
        if !self.capture_contracts
            || (*origin == Origin::Prelude && !self.capture_intrinsics)
        {
            return None;
        }
        Some(
            self.query_original_written(
                origin, name, site, value, scheme, owner,
            ),
        )
    }

    pub(super) fn query_original_written(
        &mut self,
        origin: &Origin,
        name: &str,
        site: Span,
        value: ast::ExprId,
        scheme: &Scheme,
        owner: Option<Type>,
    ) -> Rc<SourceContract> {
        let key = (origin.clone(), site);
        if let Some(known) = self.source_contracts.get(&key) {
            return Rc::clone(known);
        }
        let module = self.contract_module(origin);
        let declaration = written_declaration(&module, site);
        let cache = self.file_cache.documentation_fork();
        let (scheme, names, places, self_spot, owner, claim, errors) = {
            let mut query = self.contract_query(&cache);
            // Original inferred binders must never consult the caller's solver.
            query.state.subst = crate::types::Subst::default();
            let mut vars = Vars::new(SelfKind::None);
            let scope = query.scope(origin).expect("checked written owner");
            let declaration = declaration.unwrap_or((None, None));
            let (owner, claim) =
                query.written_owner(&scope, &mut vars, declaration, owner);
            let heads = match &module.expressions[value.0].kind {
                ast::ExprKind::Arms(arms) => {
                    Some(super::arms::heads_in(&module, arms))
                }
                _ => None,
            };
            let (scheme, names, callee) =
                if let Some(annotation) = declaration.0 {
                    let (scheme, names) =
                        query.annotated_scheme(&scope, annotation, &mut vars);
                    let mut callee =
                        query.with_heads(scheme.ty.clone(), heads.as_deref());
                    query.overlay_declared_signature(
                        &mut callee,
                        &module,
                        annotation,
                        origin,
                        (name, site),
                        site,
                    );
                    (scheme, names, callee)
                } else {
                    let names = inferred_binders(owner.as_ref(), scheme);
                    let callee =
                        query.with_heads(scheme.ty.clone(), heads.as_deref());
                    (scheme.clone(), names, callee)
                };
            let places = written_places(&callee, origin, &module);
            (
                scheme,
                names,
                places,
                callee.self_slot,
                owner,
                claim,
                query.state.errors,
            )
        };
        self.state.errors.extend(errors);
        let member = Member {
            origin: origin.clone(),
            owner,
            name: name.into(),
            declaration: site,
            claim,
            provider: false,
        };
        let body = Some(SourceExpression {
            origin: origin.clone(),
            module,
            value,
        });
        let contract = self.finish_source_contract(
            member, scheme, &names, places, self_spot, body,
        );
        self.source_contracts.insert(key, Rc::clone(&contract));
        contract
    }

    /// Resolve a written member's owner before lowering its claim.
    fn written_owner(
        &mut self,
        scope: &super::lower::Scope<'a>,
        vars: &mut Vars,
        (annotation, implementation): WrittenDeclaration,
        owner: Option<Type>,
    ) -> (Option<Type>, Option<Type>) {
        let symbolic_owner = implementation.map(|(target, _)| {
            let owner = self.lower(scope, target, vars);
            vars.self_kind = SelfKind::Type(owner.clone());
            owner
        });
        let owner = if annotation.is_some() {
            symbolic_owner.clone().or(owner)
        } else {
            owner.or_else(|| symbolic_owner.clone())
        };
        let claim = implementation.and_then(|(_, claim)| claim).map(|claim| {
            let claim = self.lower(scope, claim, vars);
            specialize_written_claim(
                claim,
                symbolic_owner.as_ref(),
                owner.as_ref(),
            )
        });
        (owner, claim)
    }

    /// Build the written function type and its binders from the annotation.
    fn annotated_scheme(
        &mut self,
        scope: &super::lower::Scope<'a>,
        annotation: ast::TypeId,
        vars: &mut Vars,
    ) -> (Scheme, Vec<Type>) {
        let (slots, result, _) = self.signature(scope, annotation, vars);
        let mut scheme =
            Scheme::mono(slots.iter().rev().fold(result, |result, slot| {
                Type::function(slot.ty.clone(), result)
            }));
        scheme.obligations.clone_from(&vars.obligations);
        let names = vars.names.iter().map(|(_, ty)| ty.clone()).collect();
        (scheme, names)
    }

    /// Supplied annotations must be read with their symbolic owner, not the caller's.
    pub(super) fn original_supplied(
        &mut self,
        origin: &Origin,
        owner: &str,
        module: &'a ast::Module,
        annotation: ast::TypeId,
        member: &ast::Name,
    ) -> Option<Rc<SourceContract>> {
        if !self.capture_contracts
            || (*origin == Origin::Prelude && !self.capture_intrinsics)
        {
            return None;
        }
        let key = (origin.clone(), member.span);
        if let Some(known) = self.source_contracts.get(&key) {
            return Some(Rc::clone(known));
        }
        let cache = self.file_cache.documentation_fork();
        let (named, slots, result, self_spot, vars, claim) = {
            let mut query = self.contract_query(&cache);
            let scope = query.scope(origin).expect("checked supplied owner");
            let implementation = module.entries.iter().find_map(|entry| {
                let Entry::Item(ast::Item {kind:ItemKind::Impl {target,claim,members},..})=entry else{return None};
                members.iter().any(|entry|matches!(entry,ast::ImplMember::Named{name,..} if name.span==member.span)).then_some((*target,*claim))
            });
            let mut vars = Vars::new(SelfKind::None);
            let named = if let Some((target, _)) = implementation {
                if self.capture_intrinsics && *origin == Origin::Prelude {
                    query.bind_array_parameters(module, target, &mut vars);
                }
                query.lower(&scope, target, &mut vars)
            } else {
                let parameters =
                    query.type_item(module, owner).map_or(&[][..], |(p, _)| p);
                let arguments: Vec<_> =
                    parameters.iter().map(|_| query.fresh()).collect();
                vars.names.extend(
                    parameters
                        .iter()
                        .zip(arguments.iter())
                        .map(|(p, a)| (super::last(&p.name), a.clone())),
                );
                Type::named(origin.clone(), owner, arguments)
            };
            vars.self_kind = SelfKind::Type(named.clone());
            let (slots, result, explicit) =
                query.signature(&scope, annotation, &mut vars);
            let self_spot =
                supplied_self_spot(&super::last(member), &slots, explicit);
            let claim = implementation
                .and_then(|(_, claim)| claim)
                .map(|claim| query.lower(&scope, claim, &mut vars));
            (named, slots, result, self_spot, vars, claim)
        };
        // The query owns fresh variables beyond the caller's substitution. Copy its
        // complete symbolic types; normalization never applies the caller's solver.
        let mut scheme =
            Scheme::mono(slots.iter().rev().fold(result, |result, slot| {
                Type::function(slot.ty.clone(), result)
            }));
        scheme.obligations.clone_from(&vars.obligations);
        let binders: Vec<_> =
            vars.names.iter().map(|(_, ty)| ty.clone()).collect();
        let module = self.contract_module(origin);
        let places = slots
            .iter()
            .map(|slot| Place {
                place: slot.place_kind.clone(),
                ty: slot.ty.clone(),
                default: slot.value.map(|value| SourceExpression {
                    origin: origin.clone(),
                    module: Rc::clone(&module),
                    value,
                }),
            })
            .collect();
        // Build the schema closure in a fresh detached query with sufficient variable
        // slots; none of its variables can be rewritten by the caller afterwards.
        let member_key = Member {
            origin: origin.clone(),
            owner: Some(named),
            name: super::last(member),
            declaration: member.span,
            claim,
            provider: true,
        };
        let contract = self.finish_source_contract(
            member_key, scheme, &binders, places, self_spot, None,
        );
        self.source_contracts.insert(key, Rc::clone(&contract));
        Some(contract)
    }

    /// Bind bare names for the element and length of an intrinsic array.
    fn bind_array_parameters(
        &mut self,
        module: &ast::Module,
        target: ast::TypeId,
        vars: &mut Vars,
    ) {
        if let ast::TypeKind::Array { element, length } =
            &module.types[target.0].kind
        {
            for id in [element, length] {
                if let ast::TypeKind::Named { name, arguments } =
                    &module.types[id.0].kind
                {
                    if arguments.is_empty() && name.segments.len() == 1 {
                        vars.names.push((super::last(name), self.fresh()));
                    }
                }
            }
        }
    }

    pub(super) fn finish_source_contract(
        &mut self,
        mut member: Member,
        mut scheme: Scheme,
        binders: &[Type],
        mut places: Vec<Place>,
        self_spot: Option<usize>,
        body: Option<SourceExpression>,
    ) -> Rc<SourceContract> {
        let mut seeds = alloc::vec![scheme.ty.clone()];
        if let Some(owner) = &member.owner {
            seeds.push(owner.clone());
        }
        if let Some(claim) = &member.claim {
            seeds.push(claim.clone());
        }
        for obligation in &scheme.obligations {
            let _ = obligation.map(|ty| {
                seeds.push(ty.clone());
                ty.clone()
            });
        }
        let named = self.source_named(seeds);
        let normalize = normalizer(binders, &member.origin);
        scheme.ty = normalize(&scheme.ty);
        scheme.obligations = scheme
            .obligations
            .iter()
            .map(|obligation| normalized_obligation(obligation, &normalize))
            .collect();
        for (ty, _, site) in &mut scheme.literals {
            *ty = normalize(ty);
            *site = Span::default();
        }
        scheme.variables = (0..binders.len())
            .map(|index| Var(super::count(index)))
            .collect();
        member.owner = member.owner.as_ref().map(&normalize);
        member.claim = member.claim.as_ref().map(&normalize);
        for place in &mut places {
            place.ty = normalize(&place.ty);
        }
        drop(normalize);
        Rc::new(SourceContract {
            member,
            scheme,
            places,
            self_spot,
            body,
            named,
        })
    }
}

/// A source annotation and its enclosing impl target and claim.
type WrittenDeclaration = (
    Option<ast::TypeId>,
    Option<(ast::TypeId, Option<ast::TypeId>)>,
);

/// Scan all entries for the annotation and impl that supply the binders.
fn source_annotation(module: &ast::Module, site: Span) -> WrittenDeclaration {
    let mut annotation = None;
    let mut implementation = None;
    for entry in &module.entries {
        match entry {
            Entry::Item(ast::Item {
                kind: ItemKind::Declare { name, ty },
                ..
            }) if name.span == site => annotation = Some(*ty),
            Entry::Line(id) => {
                if let ast::ExprKind::Bind {
                    pattern,
                    annotation: ty,
                    ..
                } = &module.expressions[id.0].kind
                {
                    if module.patterns[pattern.0].span == site {
                        annotation = *ty;
                    }
                }
            }
            Entry::Item(ast::Item {
                kind:
                    ItemKind::Impl {
                        target,
                        claim,
                        members,
                    },
                ..
            }) => {
                for member in members {
                    let ast::ImplMember::Named {
                        name,
                        annotation: ty,
                        ..
                    } = member
                    else {
                        continue;
                    };
                    if name.span == site {
                        annotation = *ty;
                        implementation = Some((*target, *claim));
                    }
                }
            }
            Entry::Item(_) => {}
        }
    }
    (annotation, implementation)
}

/// Find the written annotation and enclosing impl at a declaration site.
fn written_declaration(
    module: &ast::Module,
    site: Span,
) -> Option<WrittenDeclaration> {
    module.entries.iter().find_map(|entry| match entry {
        Entry::Line(id) => match &module.expressions[id.0].kind {
            ast::ExprKind::Bind {
                pattern,
                annotation,
                ..
            } if module.patterns[pattern.0].span == site => {
                Some((*annotation, None))
            }
            _ => None,
        },
        Entry::Item(ast::Item {
            kind:
                ItemKind::Impl {
                    target,
                    claim,
                    members,
                },
            ..
        }) => members.iter().find_map(|entry| match entry {
            ast::ImplMember::Named {
                name, annotation, ..
            } if name.span == site => {
                Some((*annotation, Some((*target, *claim))))
            }
            _ => None,
        }),
        Entry::Item(_) => None,
    })
}

/// Substitute actual owner arguments for symbolic variables in a claim.
fn specialize_written_claim(
    claim: Type,
    symbolic_owner: Option<&Type>,
    owner: Option<&Type>,
) -> Type {
    match (symbolic_owner, owner) {
        (
            Some(Type::Named {
                arguments: symbolic,
                ..
            }),
            Some(Type::Named { arguments, .. }),
        ) => {
            let bindings: Vec<_> = symbolic
                .iter()
                .zip(arguments)
                .filter_map(|(symbolic, argument)| match symbolic {
                    Type::Var(var) => Some((*var, argument.clone())),
                    _ => None,
                })
                .collect();
            crate::types::replace(&claim, &bindings)
        }
        _ => claim,
    }
}

/// Keep owner arguments first and add only missing scheme variables.
fn inferred_binders(owner: Option<&Type>, scheme: &Scheme) -> Vec<Type> {
    let mut names = match owner {
        Some(Type::Named { arguments, .. }) => arguments.clone(),
        _ => Vec::new(),
    };
    for variable in &scheme.variables {
        let ty = Type::Var(*variable);
        if !names.contains(&ty) {
            names.push(ty);
        }
    }
    names
}

/// Keep each written spot and its default in the original module.
fn written_places(
    callee: &Callee,
    origin: &Origin,
    module: &Rc<ast::Module>,
) -> Vec<Place> {
    callee
        .spots
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|slot| Place {
            place: slot.place_kind.clone(),
            ty: slot.ty.clone(),
            default: slot.value.map(|value| SourceExpression {
                origin: origin.clone(),
                module: Rc::clone(module),
                value,
            }),
        })
        .collect()
}

pub(super) fn supplied_self_spot(
    member: &str,
    slots: &[Slot],
    explicit: Option<usize>,
) -> Option<usize> {
    explicit.or_else(|| {
        (!matches!(
            member,
            "read" | "literal" | "from" | "try_from" | "pure" | "empty"
        ))
        .then(|| slots.len().checked_sub(1))
        .flatten()
    })
}

fn normalizer<'a>(
    names: &'a [Type],
    origin: &'a Origin,
) -> impl Fn(&Type) -> Type + 'a {
    let variables: Vec<_> = names
        .iter()
        .enumerate()
        .filter_map(|(index, ty)| match ty {
            Type::Var(var) => Some((*var, Type::Var(Var(super::count(index))))),
            _ => None,
        })
        .collect();
    let rigid: Vec<_> = names
        .iter()
        .enumerate()
        .filter_map(|(index, ty)| match ty {
            Type::Rigid(name) => Some((name.clone(), Var(super::count(index)))),
            _ => None,
        })
        .collect();
    move |ty| {
        crate::types::replace(&canonical_body_type(ty, &rigid), &variables)
            .rehome(origin)
    }
}
fn normalized_obligation(
    obligation: &Obligation,
    normalize: &impl Fn(&Type) -> Type,
) -> Obligation {
    let mut obligation = obligation.map(normalize);
    match &mut obligation {
        Obligation::Claim { dot, .. } | Obligation::Member { dot, .. } => {
            *dot = Span::default();
        }
    }
    obligation
}

mod named;

#[cfg(test)]
#[path = "contracts_tests.rs"]
mod detached_query_tests;
