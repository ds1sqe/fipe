//! Resolve type names and lower their type and number arguments.

use super::{Infer, Scope, SelfKind, Vars};
use crate::{
    ast::{Entry, ItemKind, Module, Name, TypeId, TypeKind},
    resolve::{Origin, Resolved, Target},
    token::Span,
    types::Type,
};
use alloc::{string::String, vec::Vec};

/// Expand the existing declaration import spelling, without resolving a new type.
fn declared_path(module: &Module, name: &Name) -> Vec<String> {
    let mut path = name.segments.clone();
    let imports: Vec<_> = module
        .entries
        .iter()
        .filter_map(|entry| {
            if let Entry::Item(crate::ast::Item {
                kind: ItemKind::Use { names },
                ..
            }) = entry
            {
                Some(names)
            } else {
                None
            }
        })
        .flatten()
        .collect();
    let mut limit = imports.len();
    while let Some((index, imported)) = imports
        .iter()
        .enumerate()
        .take(limit)
        .rev()
        .find(|(_, imported)| imported.local() == path[0])
    {
        let mut expanded = imported.segments.clone();
        expanded.extend_from_slice(&path[1..]);
        path = expanded;
        limit = index;
    }
    path
}

impl Infer<'_> {
    fn self_type_of(&mut self, _arguments: Vec<Type>, vars: &Vars) -> Type {
        match &vars.self_kind {
            SelfKind::Type(ty) => ty.clone(),
            SelfKind::None => self.fresh(),
        }
    }

    /// A type name through its declaration's resolved targets. Only the
    /// resolved nominal head belongs to `home`; actual arguments and
    /// substituted variables already carry their own checked origins.
    fn name_resolved(
        &mut self,
        resolved: &Resolved,
        home: &Origin,
        id: TypeId,
        arguments: Vec<Type>,
        vars: &Vars,
    ) -> Type {
        match resolved.ty(id) {
            Some(Target::Type { origin, name }) => {
                let origin = if *origin == Origin::This {
                    home.clone()
                } else {
                    origin.clone()
                };
                Type::named(origin, name, arguments)
            }
            Some(Target::Variable(name)) => {
                vars.names.iter().find(|(n, _)| n == name).map_or_else(
                    || Type::Rigid(name.clone()),
                    |(_, ty)| ty.clone(),
                )
            }
            Some(Target::SelfType) => self.self_type_of(arguments, vars),
            Some(Target::Module(origin)) => module_marker(origin),
            _ => self.fresh(),
        }
    }

    fn name_declared(
        &mut self,
        module: &Module,
        origin: &Origin,
        name: &Name,
        arguments: Vec<Type>,
        vars: &mut Vars,
    ) -> Type {
        let first = name.segments[0].as_str();
        if name.segments.len() == 1 {
            if let Some((_, ty)) = vars.names.iter().find(|(n, _)| n == first) {
                return ty.clone();
            }
            if first == "Self" {
                return self.self_type_of(arguments, vars);
            }
            if self.type_item(module, first).is_some() {
                return Type::named(origin.clone(), first, arguments);
            }
        }
        let path = declared_path(module, name);
        let full = path.join(".");
        if self.declarations.get_module(&full).is_some() {
            return module_marker(&Origin::Host(full));
        }
        let imported = module.entries.iter().any(|entry| {
            matches!(entry,
            Entry::Item(crate::ast::Item { kind: ItemKind::Use { names }, .. })
                if names.iter().any(|import| import.local() == first))
        });
        if path.len() > 1 || imported {
            let target = crate::resolve::imported_type_sources(
                module,
                self.declarations,
                self.file_cache.sources(self.files),
                origin,
                name,
            );
            return match target {
                Some(Target::Type { origin, name }) => {
                    Type::named(origin, &name, arguments)
                }
                Some(Target::Module(origin)) => module_marker(&origin),
                _ => self.fresh(),
            };
        }
        let declarations = self.declarations;
        if declarations.prelude.ty(first).is_some() {
            return Type::named(Origin::Prelude, first, arguments);
        }
        if declarations
            .commands
            .as_ref()
            .and_then(|c| c.ty(first))
            .is_some()
        {
            return Type::named(Origin::Commands, first, arguments);
        }
        if declarations.get_module(first).is_some() {
            return module_marker(&Origin::Host(String::from(first)));
        }
        self.variable(first, vars)
    }
}

/// `Rd<fs>`: the API reference a host module's name stands for.
fn module_marker(origin: &Origin) -> Type {
    let name = match origin {
        Origin::Host(name) | Origin::File(name) => name.as_str(),
        _ => "",
    };
    Type::named(origin.clone(), name, Vec::new())
}

impl<'a> Infer<'a> {
    pub(super) fn lower_name(
        &mut self,
        scope: &Scope<'a>,
        id: TypeId,
        vars: &mut Vars,
    ) -> Type {
        let module = scope.module(self.module);
        let node = &module.types[id.0];
        let TypeKind::Named { name, arguments } = &node.kind else {
            unreachable!("named type")
        };
        let head = self.lower_target(scope, id, Vec::new(), vars);
        let parameters = if let Type::Named { name, .. } = &head {
            self.owner(&name.origin)
                .and_then(|m| self.type_item(m, &name.name))
                .map(|(p, _)| p)
        } else {
            None
        };
        let last = name.segments.last().map_or("", String::as_str);
        let variable = vars.names.iter().any(|(n, _)| n == last)
            || matches!(head, Type::Var(_) | Type::Rigid(_));
        let impl_head = module.entries.iter().any(|entry| matches!(entry, Entry::Item(item) if matches!(item.kind, ItemKind::Impl { target, .. } if target == id)));
        if !impl_head
            && !variable
            && parameters.is_some_and(|ps| {
                arguments.len()
                    < ps.iter().filter(|p| p.default.is_none()).count()
            })
            && super::last(name) != "Self"
        {
            self.error(
                node.span,
                super::Reason::Limit {
                    message: String::from("missing type arguments"),
                },
            );
        }
        if super::last(name) == "Self" && !arguments.is_empty() {
            self.error(
                node.span,
                super::Reason::Limit {
                    message: String::from("Self cannot take type arguments"),
                },
            );
        }
        if variable {
            self.variable_kind(&super::last(name), false, vars, node.span);
            if !arguments.is_empty() {
                self.error(
                    node.span,
                    super::Reason::Limit {
                        message: String::from(
                            "a parameter cannot take type arguments",
                        ),
                    },
                );
            }
        }
        let mut arguments: Vec<_> = arguments
            .iter()
            .enumerate()
            .map(|(index, argument)| {
                let number = parameters
                    .and_then(|p| p.get(index))
                    .is_some_and(|p| !p.name.is_uppercase());
                if number {
                    self.lower_number(scope, *argument, vars)
                } else {
                    let ty = self.lower(scope, *argument, vars);
                    if matches!(ty, Type::Number(_) | Type::Sum(_)) {
                        self.error(
                            module.types[argument.0].span,
                            super::Reason::Limit {
                                message: String::from(
                                    "expected a type argument, found a number",
                                ),
                            },
                        );
                    }
                    ty
                }
            })
            .collect();
        if impl_head && arguments.is_empty() {
            if let Some(parameters) = parameters {
                arguments.extend(
                    parameters
                        .iter()
                        .map(|p| self.variable(&super::last(&p.name), vars)),
                );
            }
        }
        let ty = self.lower_target(scope, id, arguments, vars);
        self.check_arity(&ty, node.span);
        self.parameter_claims(&ty, vars, node.span);
        self.limited(ty)
    }
    /// Locate the checked dependency use, never report a foreign AST byte offset
    /// as though it belonged to this source. A synthetic dependency uses the unit.
    fn resource_reference_span(
        &self,
        origin: &Origin,
        module: &Module,
        written: Span,
    ) -> Span {
        if core::ptr::eq(module, self.module) {
            return written;
        }
        let owns = |target: &Target| match target {
            Target::Type { origin: known, .. }
            | Target::Value { origin: known, .. }
            | Target::Constructor { origin: known, .. }
            | Target::Module(known) => known == origin,
            _ => false,
        };
        self.module
            .types
            .iter()
            .enumerate()
            .find_map(|(id, ty)| {
                self.resolved
                    .ty(TypeId(id))
                    .filter(|target| owns(target))
                    .map(|_| ty.span)
            })
            .or_else(|| {
                self.resolved.expressions().find_map(|(id, target)| {
                    owns(target).then(|| self.module.expressions[id.0].span)
                })
            })
            .unwrap_or(self.module.span)
    }

    fn check_arity(&mut self, ty: &Type, span: Span) {
        if let Type::Named { name, arguments } = ty {
            if self
                .owner(&name.origin)
                .and_then(|m| self.type_item(m, &name.name))
                .is_some_and(|(parameters, _)| {
                    arguments.len() > parameters.len()
                })
            {
                self.error(
                    span,
                    super::Reason::ClaimBlock {
                        claim: ty.clone(),
                        problem: String::from("has too many type arguments"),
                    },
                );
            }
        }
    }

    fn lower_target(
        &mut self,
        scope: &Scope<'a>,
        id: TypeId,
        arguments: Vec<Type>,
        vars: &mut Vars,
    ) -> Type {
        let module = scope.module(self.module);
        let TypeKind::Named { name, .. } = &module.types[id.0].kind else {
            unreachable!()
        };
        if let Scope::Declared { module, origin } = scope {
            let own = match origin {
                Origin::File(stem) if module.resource_declarations() => {
                    Some(stem.clone())
                }
                _ => None,
            };
            let first = name.segments[0].as_str();
            let local = name.segments.len() == 1
                && (first == "Self"
                    || vars.names.iter().any(|(known, _)| known == first)
                    || self.type_item(module, first).is_some());
            let forbidden = own.or_else(|| {
                if local {
                    return None;
                }
                let path = declared_path(module, name);
                // Match name_declared: a full Host module is an API marker first.
                if self.declarations.get_module(&path.join(".")).is_some() {
                    return None;
                }
                let (_, parents) = path.split_last()?;
                let stem = parents.join(".");
                let home = match origin {
                    Origin::File(key) => Some(key.as_str()),
                    _ => None,
                };
                crate::resolve::module_key(home, &stem).filter(|stem| {
                    self.files.iter().any(|(file, module)| {
                        file == stem && module.resource_declarations()
                    })
                })
            });
            if let Some(stem) = forbidden {
                let at =
                    self.resource_reference_span(origin, module, name.span);
                self.error(at, super::Reason::ResourceInFile { module: stem });
                return self.fresh();
            }
        }
        match scope {
            Scope::This => {
                let resolved = self.resolved;
                self.name_resolved(resolved, &Origin::This, id, arguments, vars)
            }
            Scope::Line {
                resolved, index, ..
            } => self.name_resolved(
                resolved,
                &Origin::Line(*index),
                id,
                arguments,
                vars,
            ),
            Scope::Declared { module, origin } => {
                let cached = if let Origin::File(stem) = origin {
                    self.cached_file(stem)
                } else {
                    None
                };
                if let Some(checked) = cached {
                    self.name_resolved(
                        &checked.resolved,
                        origin,
                        id,
                        arguments,
                        vars,
                    )
                } else {
                    self.name_declared(module, origin, name, arguments, vars)
                }
            }
        }
    }

    fn variable_kind(
        &mut self,
        name: &str,
        number: bool,
        vars: &mut Vars,
        span: Span,
    ) {
        if vars
            .kinds
            .iter()
            .any(|(n, kind)| n == name && *kind != number)
        {
            self.error(
                span,
                super::Reason::Limit {
                    message: alloc::format!(
                        "{name} cannot be both a type and a number variable"
                    ),
                },
            );
        } else if !vars.kinds.iter().any(|(n, _)| n == name) {
            vars.kinds.push((String::from(name), number));
        }
    }

    pub(super) fn lower_number(
        &mut self,
        scope: &Scope<'a>,
        id: TypeId,
        vars: &mut Vars,
    ) -> Type {
        let node = &scope.module(self.module).types[id.0];
        match &node.kind {
            TypeKind::Number(n) => Type::Number(n.clone()),
            TypeKind::Sum(parts) => Type::sum(
                parts
                    .iter()
                    .map(|p| self.lower_number(scope, *p, vars))
                    .collect(),
            ),
            TypeKind::Named { name, arguments }
                if !name.is_uppercase()
                    && name.segments.len() == 1
                    && arguments.is_empty() =>
            {
                let name = super::last(name);
                self.variable_kind(&name, true, vars, node.span);
                self.variable(&name, vars)
            }
            _ => {
                self.error(
                    node.span,
                    super::Reason::Limit {
                        message: String::from("expected a number argument"),
                    },
                );
                Type::Number(0.into())
            }
        }
    }
}
