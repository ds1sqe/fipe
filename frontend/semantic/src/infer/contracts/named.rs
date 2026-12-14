//! The named types a source contract mentions, with their parameters,
//! predicates and member limits.
use super::{normalized_obligation, normalizer};
use crate::{
    ast::{self, Entry, ItemKind},
    infer::{
        lower::{SelfKind, Vars},
        Infer,
    },
    token::Span,
    typed::contract::{Named, SourceExpression},
    types::{Obligation, Type},
};
use alloc::{collections::BTreeSet, rc::Rc, vec::Vec};

impl Infer<'_> {
    pub(in super::super) fn source_named(
        &mut self,
        seeds: Vec<Type>,
    ) -> Vec<Named> {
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
                let predicates = named_predicates(&module, name);
                let mut members = query.member_limits(
                    &shape.ty,
                    &shape.ty,
                    Span::default(),
                    &mut Vec::new(),
                );
                let parameter_contracts = query.named_parameters(
                    &module,
                    &shape.ty,
                    name,
                    arguments,
                    &mut members,
                );
                let dependencies =
                    named_dependencies(&parameter_contracts, &members);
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

    /// Lower parameter contracts and add the named type's member limits.
    fn named_parameters(
        &mut self,
        module: &ast::Module,
        head: &Type,
        name: &crate::types::TypeName,
        arguments: &[Type],
        members: &mut Vec<Obligation>,
    ) -> Vec<(bool, Vec<Type>, Option<Type>)> {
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
            let mut vars = Vars::new(SelfKind::Type(head.clone()));
            vars.names.extend(parameters.iter().zip(arguments).map(
                |(parameter, argument)| {
                    (super::last(&parameter.name), argument.clone())
                },
            ));
            let scope = self.scope(&name.origin).expect("named contract owner");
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
                            .map(|id| self.lower(&scope, *id, &mut vars))
                            .collect()
                    }),
                    parameter
                        .default
                        .map(|id| self.lower(&scope, id, &mut vars)),
                ));
            }
            for limit in limits {
                if let ast::Limit::Member {
                    name: member, ty, ..
                } = limit
                {
                    let ty = self.lower(&scope, *ty, &mut vars);
                    let obligation = Obligation::Member {
                        head: head.clone(),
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
        parameter_contracts
    }
}

/// Collect the named declaration's limit tests in source order.
fn named_predicates(
    module: &Rc<ast::Module>,
    name: &crate::types::TypeName,
) -> Vec<SourceExpression> {
    module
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
                        ast::Limit::Test(value) => Some(SourceExpression {
                            origin: name.origin.clone(),
                            module: Rc::clone(module),
                            value: *value,
                        }),
                        ast::Limit::Member { .. } => None,
                    })
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default()
}

/// Collect types reached through parameter bounds, defaults and members.
fn named_dependencies(
    parameter_contracts: &[(bool, Vec<Type>, Option<Type>)],
    members: &[Obligation],
) -> Vec<Type> {
    let mut dependencies = Vec::new();
    for (_, bound, default) in parameter_contracts {
        dependencies.extend(bound.iter().chain(default).cloned());
    }
    for member in members {
        let _ = member.map(|ty| {
            dependencies.push(ty.clone());
            ty.clone()
        });
    }
    dependencies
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
