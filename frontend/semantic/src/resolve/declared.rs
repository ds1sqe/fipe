//! Resolution of declaration catalogs, source bodies and defaults.
use super::{
    last, named, sources,
    targets::{namespace_type, namespace_value},
    Error, Origin, Position, Resolved, Resolver, Space, Target,
};
use crate::{
    ast::{
        Entry, ExprId, ExprKind, ImplMember, ItemKind, Member, Module, Name,
        TypeId, TypeKind,
    },
    decl::{Declarations, Kind, Namespace},
    token::Span,
};
use alloc::{string::String, vec, vec::Vec};

fn declared_resolver<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    home: &'a Origin,
    owner: Option<&str>,
    sources: sources::SourceContext<'a>,
) -> Resolver<'a> {
    let mut resolver = Resolver::new(module, declarations, sources.files);
    resolver.sources = sources;
    if let Origin::File(stem) = home {
        if sources.owns_row(Some(stem)) {
            resolver.own = Some(stem);
        }
    }
    resolver.namespace_roots = true;
    resolver.self_type = owner.map(String::from);
    if let Some(owner) = owner {
        resolver.parameters = module
            .entries
            .iter()
            .find_map(|entry| {
                let Entry::Item(item) = entry else {
                    return None;
                };
                let ItemKind::Type {
                    name, parameters, ..
                } = &item.kind
                else {
                    return None;
                };
                (last(name) == owner).then(|| {
                    parameters
                        .iter()
                        .map(|parameter| last(&parameter.name))
                        .collect()
                })
            })
            .unwrap_or_default();
    }
    let namespace = match home {
        Origin::Prelude => Some(&declarations.prelude),
        Origin::Commands => declarations.commands.as_ref(),
        Origin::Host(name) => declarations.get_module(name),
        _ => None,
    };
    if let Some(namespace) = namespace {
        resolver.define_namespace(namespace, home);
    }
    for entry in &module.entries {
        if let Entry::Item(crate::ast::Item {
            kind: ItemKind::Use { names, .. },
            public,
            ..
        }) = entry
        {
            for name in names {
                resolver.import(name, *public);
            }
        }
    }

    resolver
}

impl Resolver<'_> {
    fn define_namespace(&mut self, namespace: &Namespace, home: &Origin) {
        for declaration in &namespace.types {
            let name = Name {
                segments: vec![declaration.name.clone()],
                span: declaration.span,
            };
            if let Some(target) =
                namespace_type(namespace, home.clone(), &declaration.name)
            {
                self.define(&name, Space::Type, target, false);
            }
            let Kind::Type { constructors, .. } = &declaration.kind else {
                continue;
            };
            for constructor in constructors {
                if let Some(target) =
                    namespace_value(namespace, home.clone(), constructor)
                {
                    let name = Name {
                        segments: vec![constructor.clone()],
                        span: declaration.span,
                    };
                    self.define(&name, Space::Value, target, false);
                }
            }
        }
        for declaration in &namespace.values {
            let name = Name {
                segments: vec![declaration.name.clone()],
                span: declaration.span,
            };
            if let Some(target) =
                namespace_value(namespace, home.clone(), &declaration.name)
            {
                self.define(&name, Space::Value, target, false);
            }
        }
    }
}

/// Resolve a declaration source in its supplied namespace, retaining lazy-group errors.
///
/// `module` must be the actual source AST admitted in `declarations` at `home`
/// (`Origin::Prelude`, `Origin::Commands` or `Origin::Host`). Documentation links
/// retain that namespace and each type/impl's `Self` scope; their errors remain
/// separate from program errors. This performs no I/O or evaluation.
#[must_use]
pub fn resolve_declared_source(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
) -> (Resolved, Vec<(Span, Vec<Error>)>) {
    resolve_declared_source_in(module, declarations, home, &[])
}

fn resolve_declared_source_in(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    files: &[(String, Module)],
) -> (Resolved, Vec<(Span, Vec<Error>)>) {
    resolve_declared_source_in_sources(
        module,
        declarations,
        home,
        sources::SourceContext::raw(files),
    )
}

pub fn resolve_declared_source_in_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    home: &Origin,
    sources: sources::SourceContext<'a>,
) -> (Resolved, Vec<(Span, Vec<Error>)>) {
    resolve_declared_source_mode(module, declarations, home, sources, false)
}

pub fn resolve_original_context_source(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    sources: sources::SourceContext<'_>,
) -> (Resolved, Vec<(Span, Vec<Error>)>) {
    resolve_declared_source_mode(
        module,
        declarations,
        home,
        sources,
        *home == Origin::Prelude,
    )
}

fn resolve_declared_source_mode<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    home: &Origin,
    sources: sources::SourceContext<'a>,
    structural: bool,
) -> (Resolved, Vec<(Span, Vec<Error>)>) {
    let mut resolver =
        declared_resolver(module, declarations, home, None, sources);
    let mut errors = Vec::new();
    for entry in &module.entries {
        let before = resolver.errors.len();
        let span = match entry {
            Entry::Item(item) => {
                let ItemKind::Impl {
                    target,
                    claim,
                    members,
                } = &item.kind
                else {
                    continue;
                };
                let bodies: Vec<_> = members
                    .iter()
                    .filter(|m| {
                        !matches!(m, ImplMember::Named { value: None, .. })
                    })
                    .cloned()
                    .collect();
                if structural {
                    resolver.structural_parameters(*target);
                }
                resolver.walk_impl(
                    *target,
                    *claim,
                    &bodies,
                    true,
                    item.doc.as_ref(),
                );
                resolver.structural_self = false;
                item.span
            }
            Entry::Line(id) => {
                let crate::ast::ExprKind::Bind {
                    annotation, value, ..
                } = module.expressions[id.0].kind
                else {
                    continue;
                };
                if let Some(annotation) = annotation {
                    resolver.declared_signature(annotation);
                }
                resolver.expr(value, Position::Other);
                module.expressions[id.0].span
            }
        };
        errors.push((span, resolver.errors.split_off(before)));
    }
    resolver.documentation_declarations();
    (resolver.resolved, errors)
}

/// Check schema names without resolving or consuming lazy expression defaults.
pub fn resolve_declared_catalog(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    sources: sources::SourceContext<'_>,
) -> Vec<Error> {
    resolve_declared_catalog_mode(module, declarations, home, sources, false)
}

pub fn resolve_original_context_catalog(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    sources: sources::SourceContext<'_>,
) -> Vec<Error> {
    resolve_declared_catalog_mode(
        module,
        declarations,
        home,
        sources,
        *home == Origin::Prelude,
    )
}

fn resolve_declared_catalog_mode(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    sources: sources::SourceContext<'_>,
    structural: bool,
) -> Vec<Error> {
    let mut resolver =
        declared_resolver(module, declarations, home, None, sources);
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        match &item.kind {
            ItemKind::Declare { ty, .. } => resolver.declared_signature(*ty),
            ItemKind::Type {
                name,
                parameters,
                base,
                members,
                limits,
                ..
            } => {
                resolver.self_type = Some(last(name));
                resolver.parameters =
                    parameters.iter().map(|p| last(&p.name)).collect();
                for p in parameters {
                    if let Some(id) = p.bound {
                        resolver.ty(id);
                    }
                    if let Some(id) = p.default {
                        resolver.ty(id);
                    }
                }
                if let Some(id) = base {
                    resolver.ty(*id);
                }
                resolver.catalog_members(members.as_deref().unwrap_or(&[]));
                for limit in limits {
                    if let crate::ast::Limit::Member { ty, .. } = limit {
                        resolver.ty(*ty);
                    }
                }
                resolver.self_type = None;
                resolver.parameters.clear();
            }
            ItemKind::Impl {
                target,
                claim,
                members,
            } => {
                resolver.catalog_impl(*target, *claim, members, structural);
            }
            ItemKind::Use { .. } => {}
        }
    }
    resolver.errors
}

impl Resolver<'_> {
    fn catalog_members(&mut self, members: &[Member]) {
        for member in members {
            match member {
                Member::Field(field) => self.ty(field.ty),
                Member::Constructor { fields, .. } => {
                    for field in fields {
                        self.ty(field.ty);
                    }
                }
            }
        }
    }

    fn catalog_impl(
        &mut self,
        target: TypeId,
        claim: Option<TypeId>,
        members: &[ImplMember],
        structural: bool,
    ) {
        if let TypeKind::Named { arguments, .. } =
            &self.module.types[target.0].kind
        {
            self.parameters = arguments
                .iter()
                .filter_map(|id| match &self.module.types[id.0].kind {
                    TypeKind::Named { name, arguments }
                        if arguments.is_empty() && name.segments.len() == 1 =>
                    {
                        Some(last(name))
                    }
                    _ => None,
                })
                .collect();
        }
        if structural {
            self.structural_parameters(target);
        }
        self.ty(target);
        self.self_type = named(self.module, target);
        if let Some(id) = claim {
            self.ty(id);
        }
        for member in members {
            if let ImplMember::Named {
                annotation: Some(id),
                ..
            } = member
            {
                self.declared_signature(*id);
            }
        }
        self.self_type = None;
        self.parameters.clear();
        self.structural_self = false;
    }
}

/// Overlay one actual default's earlier-spot scope onto the same source AST.
pub fn declared_overlay(base: &Resolved, extra: &Resolved) -> Resolved {
    let mut result = base.clone();
    for (target, added) in
        result.expressions.iter_mut().zip(extra.expressions.iter())
    {
        if added.is_some() {
            target.clone_from(added);
        }
    }
    for (target, added) in result.patterns.iter_mut().zip(extra.patterns.iter())
    {
        if added.is_some() {
            target.clone_from(added);
        }
    }
    for (target, added) in result.types.iter_mut().zip(extra.types.iter()) {
        if added.is_some() {
            target.clone_from(added);
        }
    }
    result
}

/// Resolve one declared spot default of a declaration module, with the
/// spots before it in scope by name and site. Its other names are the
/// prelude's and the commands'; what does not resolve stays unresolved.
#[cfg(test)]
pub(super) fn resolve_declared_expression(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    value: ExprId,
    spots: &[(String, Span)],
    owner: Option<&str>,
) -> (Resolved, Vec<Error>) {
    resolve_declared_expression_in_sources(
        module,
        declarations,
        home,
        value,
        spots,
        owner,
        sources::SourceContext::raw(&[]),
    )
}

pub fn resolve_declared_expression_in_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    home: &Origin,
    value: ExprId,
    spots: &[(String, Span)],
    owner: Option<&str>,
    sources: sources::SourceContext<'a>,
) -> (Resolved, Vec<Error>) {
    let mut resolver =
        declared_resolver(module, declarations, home, owner, sources);
    let scope = spots
        .iter()
        .map(|(name, site)| (name.clone(), Target::Local { site: *site }))
        .collect();
    resolver.scopes.push(scope);
    // A written binding owns its annotation; other declared expressions
    // (including signature defaults) do not reach unrelated bindings.
    let annotation = module.entries.iter().find_map(|entry| {
        let Entry::Line(id) = entry else { return None };
        let ExprKind::Bind {
            annotation,
            value: body,
            ..
        } = module.expressions[id.0].kind
        else {
            return None;
        };
        (body == value).then_some(annotation).flatten()
    });
    if let Some(annotation) = annotation {
        resolver.declared_signature(annotation);
    }
    resolver.expr(value, Position::Other);
    (resolver.resolved, resolver.errors)
}
