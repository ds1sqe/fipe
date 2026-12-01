//! Source contracts remain detached from each actual inference instantiation.
use super::{
    lower::{SelfKind, Vars},
    Callee, Infer, LexicalFacts, Slot,
};
use crate::{
    admission::{
        ContractUse, Member, Named, Place, SourceContract, SourceExpression,
        UseSite,
    },
    ast::{self, Entry, ItemKind},
    resolve::Origin,
    token::Span,
    types::{Obligation, Scheme, Type, Var},
};
use alloc::{collections::BTreeSet, rc::Rc, vec::Vec};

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
    fn contract_query<'b>(
        &'b self,
        cache: &'b super::files::FileCache,
    ) -> Infer<'b> {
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

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(super) fn source_binders(
        &mut self,
        source: &SourceContract,
    ) -> (Vec<(alloc::string::String, Var)>, usize) {
        let origin = &source.member.origin;
        let Some(module) = self.owner(origin) else {
            return (Vec::new(), 0);
        };
        let site = source.member.declaration;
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
                        if let ast::ImplMember::Named {
                            name,
                            annotation: ty,
                            ..
                        } = member
                        {
                            if name.span == site {
                                annotation = *ty;
                                implementation = Some((*target, *claim));
                            }
                        }
                    }
                }
                Entry::Item(_) => {}
            }
        }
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

    #[allow(
        clippy::too_many_lines,
        reason = "one contract query whose steps share the detached query state"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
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
        let declaration = module.entries.iter().find_map(|entry| match entry {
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
        });
        let cache = self.file_cache.documentation_fork();
        let (scheme, names, places, self_spot, owner, claim, errors) = {
            let mut query = self.contract_query(&cache);
            // Original inferred binders must never consult the caller's solver.
            query.state.subst = crate::types::Subst::default();
            let mut vars = Vars::new(SelfKind::None);
            let scope = query.scope(origin).expect("checked written owner");
            let (annotation, implementation) =
                declaration.unwrap_or((None, None));
            let symbolic_owner = implementation.map(|(target, _)| {
                let owner = query.lower(&scope, target, &mut vars);
                vars.self_kind = SelfKind::Type(owner.clone());
                owner
            });
            let owner = if annotation.is_some() {
                symbolic_owner.clone().or(owner)
            } else {
                owner.or_else(|| symbolic_owner.clone())
            };
            let claim =
                implementation.and_then(|(_, claim)| claim).map(|claim| {
                    let claim = query.lower(&scope, claim, &mut vars);
                    match (&symbolic_owner, &owner) {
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
                                .filter_map(|(symbolic, argument)| {
                                    match symbolic {
                                        Type::Var(var) => {
                                            Some((*var, argument.clone()))
                                        }
                                        _ => None,
                                    }
                                })
                                .collect();
                            crate::types::replace(&claim, &bindings)
                        }
                        _ => claim,
                    }
                });
            let heads = match &module.expressions[value.0].kind {
                ast::ExprKind::Arms(arms) => {
                    Some(super::arms::heads_in(&module, arms))
                }
                _ => None,
            };
            let (scheme, names, callee) = if let Some(annotation) = annotation {
                let (slots, result, _) =
                    query.signature(&scope, annotation, &mut vars);
                let mut scheme = Scheme::mono(
                    slots.iter().rev().fold(result, |result, slot| {
                        Type::function(slot.ty.clone(), result)
                    }),
                );
                scheme.obligations.clone_from(&vars.obligations);
                let names =
                    vars.names.iter().map(|(_, ty)| ty.clone()).collect();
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
                let mut names = match &owner {
                    Some(Type::Named { arguments, .. }) => arguments.clone(),
                    _ => Vec::new(),
                };
                for variable in &scheme.variables {
                    let ty = Type::Var(*variable);
                    if !names.contains(&ty) {
                        names.push(ty);
                    }
                }
                let callee =
                    query.with_heads(scheme.ty.clone(), heads.as_deref());
                (scheme.clone(), names, callee)
            };
            let places = callee
                .spots
                .as_deref()
                .unwrap_or(&[])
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

    /// Supplied annotations must be read with their symbolic owner, not the caller's.
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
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
                    if let ast::TypeKind::Array { element, length } =
                        &module.types[target.0].kind
                    {
                        for id in [element, length] {
                            if let ast::TypeKind::Named { name, arguments } =
                                &module.types[id.0].kind
                            {
                                if arguments.is_empty()
                                    && name.segments.len() == 1
                                {
                                    vars.names.push((
                                        super::last(name),
                                        query.fresh(),
                                    ));
                                }
                            }
                        }
                    }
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
    #[allow(
        clippy::too_many_lines,
        reason = "one detached query over the named seeds and their members"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(super) fn source_named(&mut self, seeds: Vec<Type>) -> Vec<Named> {
        let cache = self.file_cache.documentation_fork();
        let (mut named, modules, errors) = {
            let mut query = self.contract_query(&cache);
            // The original walker gives each named schema all declared binders;
            // frozen source variables are identifiers, not substitution lengths.
            let mut shapes = query.original_shapes_from(seeds);
            let mut named = Vec::new();
            let mut seen = BTreeSet::new();
            while let Some(shape) = shapes.pop() {
                let Type::Named { name, arguments } = &shape.ty else {
                    continue;
                };
                if !seen.insert(name.clone()) {
                    continue;
                }
                let module = query.contract_module(&name.origin);
                let predicates = module
                    .entries
                    .iter()
                    .find_map(|entry| match entry {
                        Entry::Item(ast::Item {
                            kind:
                                ItemKind::Type {
                                    name: found,
                                    limits,
                                    ..
                                },
                            ..
                        }) if super::last(found) == name.name => Some(
                            limits
                                .iter()
                                .filter_map(|limit| match limit {
                                    ast::Limit::Test(value) => {
                                        Some(SourceExpression {
                                            origin: name.origin.clone(),
                                            module: Rc::clone(&module),
                                            value: *value,
                                        })
                                    }
                                    ast::Limit::Member { .. } => None,
                                })
                                .collect(),
                        ),
                        _ => None,
                    })
                    .unwrap_or_default();
                let mut members = query.member_limits(
                    &shape.ty,
                    &shape.ty,
                    Span::default(),
                    &mut Vec::new(),
                );
                let mut parameter_contracts = Vec::new();
                if let Some((parameters, limits)) =
                    module.entries.iter().find_map(|entry| match entry {
                        Entry::Item(ast::Item {
                            kind:
                                ItemKind::Type {
                                    name: found,
                                    parameters,
                                    limits,
                                    ..
                                },
                            ..
                        }) if super::last(found) == name.name => {
                            Some((parameters, limits))
                        }
                        _ => None,
                    })
                {
                    let mut vars = Vars::new(SelfKind::Type(shape.ty.clone()));
                    vars.names.extend(parameters.iter().zip(arguments).map(
                        |(parameter, argument)| {
                            (super::last(&parameter.name), argument.clone())
                        },
                    ));
                    let scope = query
                        .scope(&name.origin)
                        .expect("named contract owner");
                    for parameter in parameters {
                        parameter_contracts.push((
                            parameter.name.is_uppercase(),
                            parameter.bound.map_or_else(Vec::new, |id| {
                                let parts = match &module.types[id.0].kind {
                                    ast::TypeKind::Both(parts) => parts.clone(),
                                    _ => alloc::vec![id],
                                };
                                parts
                                    .iter()
                                    .map(|id| {
                                        query.lower(&scope, *id, &mut vars)
                                    })
                                    .collect()
                            }),
                            parameter
                                .default
                                .map(|id| query.lower(&scope, id, &mut vars)),
                        ));
                    }
                    for limit in limits {
                        if let ast::Limit::Member {
                            name: member, ty, ..
                        } = limit
                        {
                            let ty = query.lower(&scope, *ty, &mut vars);
                            let obligation = Obligation::Member {
                                head: shape.ty.clone(),
                                name: super::last(member),
                                ty,
                                dot: Span::default(),
                            };
                            if !members.contains(&obligation) {
                                members.push(obligation);
                            }
                        }
                    }
                }
                let mut dependencies = Vec::new();
                for (_, bound, default) in &parameter_contracts {
                    dependencies.extend(bound.iter().chain(default).cloned());
                }
                for member in &members {
                    let _ = member.map(|ty| {
                        dependencies.push(ty.clone());
                        ty.clone()
                    });
                }
                shapes.extend(query.original_shapes_from(dependencies));
                named.push(Named {
                    module,
                    shape,
                    parameters: parameter_contracts,
                    members,
                    predicates,
                });
            }
            (named, query.contract_modules, query.state.errors)
        };
        self.contract_modules.extend(modules);
        self.state.errors.extend(errors);
        for value in &mut named {
            normalize_named(value);
        }
        named
    }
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
        crate::types::replace(
            &super::canonical_body_type(ty, &rigid),
            &variables,
        )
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
fn normalize_named(named: &mut Named) {
    let Type::Named { name, arguments } = &named.shape.ty else {
        return;
    };
    let origin = name.origin.clone();
    let mut order = arguments.clone();
    let mut variables = Vec::new();
    for ty in &order {
        ty.variables(&mut variables);
    }
    for member in &named.members {
        let _ = member.map(|ty| {
            ty.variables(&mut variables);
            ty.clone()
        });
    }
    for variable in variables {
        let ty = Type::Var(variable);
        if !order.contains(&ty) {
            order.push(ty);
        }
    }
    let normalize = normalizer(&order, &origin);
    for (_, bound, default) in &mut named.parameters {
        *bound = bound.iter().map(&normalize).collect();
        *default = default.as_ref().map(&normalize);
    }
    named.shape.ty = normalize(&named.shape.ty);
    named.shape.bases = named.shape.bases.iter().map(&normalize).collect();
    for constructor in &mut named.shape.constructors {
        for field in &mut constructor.fields {
            field.ty = normalize(&field.ty);
        }
    }
    named.members = named
        .members
        .iter()
        .map(|obligation| normalized_obligation(obligation, &normalize))
        .collect();
}

#[cfg(test)]
mod detached_query_tests {
    use super::*;

    #[test]
    fn contract_query_shares_only_immutable_lookups() {
        let module = crate::parse::parse(crate::lex::lex("1 + 2")).unwrap();
        let declarations = crate::decl::Declarations::new();
        let resolved =
            crate::resolve::resolve(&module, &declarations, &[]).unwrap();
        let cache = super::super::files::FileCache::new();
        let query = Infer::new(
            &module,
            &resolved,
            &declarations,
            &[],
            None,
            &[],
            &cache,
        );
        let detached_cache = cache.documentation_fork();
        let mut detached = query.contract_query(&detached_cache);
        assert!(Rc::ptr_eq(&query.indexes, &detached.indexes));
        assert!(Rc::ptr_eq(&query.expression_ids, &detached.expression_ids));
        assert!(Rc::ptr_eq(&query.operators, &detached.operators));
        detached.state.subst.fresh();
        detached.state.env.push(Type::Unit);
        detached.state.types[0] = Some(Type::Unit);
        assert_eq!(query.state.subst.count(), 0);
        assert!(query.state.env.is_empty());
        assert!(query.state.types.iter().all(Option::is_none));
        let another = query.contract_query(&detached_cache);
        assert_eq!(another.state.subst.count(), 0);
        assert!(another.state.env.is_empty());
        assert!(another.state.types.iter().all(Option::is_none));
    }
}
