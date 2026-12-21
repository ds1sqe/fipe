//! Check declarations and collect the checked expressions, source contracts
//! and projections for their members.
use super::{
    invalid,
    preflight::preflight_context,
    probe::Probes,
    projection::{Atoms, Identity, Projection},
    projector::Projector,
};
use crate::{
    ast::{self, Entry, ExprKind, ItemKind, TypeId},
    decl::{Declarations, Declared, Kind, Namespace},
    infer::{
        catalog::CheckedDeclarations, declare::check_declarations, last, lower,
        Infer,
    },
    meter::declarations::{DeclarationMeter, Error, Limits},
    resolve::{self, sources::SourceContext, Origin, Resolved},
    typed::{
        self,
        contract::SourceContract,
        files::{CheckedFile, FileCache},
    },
};
use alloc::{rc::Rc, string::String, vec::Vec};

pub fn check(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    limits: Limits,
) -> Result<CheckedDeclarations, Error> {
    check_mode(declarations, SourceContext::raw(files), limits, false, None)
}

/// The same checked projector retains original Prelude entries only inside
/// the source-owned boundary, under its independent preparation meter.
pub fn check_context_bounded(
    declarations: &Declarations,
    context: SourceContext<'_>,
    limits: Limits,
    run: Rc<crate::meter::RunMeter>,
) -> Result<CheckedDeclarations, Error> {
    check_mode(declarations, context, limits, true, Some(run))
}

fn check_mode(
    declarations: &Declarations,
    context: SourceContext<'_>,
    limits: Limits,
    capture_intrinsics: bool,
    run: Option<Rc<crate::meter::RunMeter>>,
) -> Result<CheckedDeclarations, Error> {
    let mut probes = Probes::default();
    check_with(
        declarations,
        context,
        limits,
        capture_intrinsics,
        run,
        &mut probes,
    )
}

pub(super) fn check_with(
    declarations: &Declarations,
    context: SourceContext<'_>,
    limits: Limits,
    capture_intrinsics: bool,
    run: Option<Rc<crate::meter::RunMeter>>,
    probes: &mut Probes,
) -> Result<CheckedDeclarations, Error> {
    let files = context.files;
    let mut meter = run.map_or_else(
        || DeclarationMeter::new(limits),
        |run| DeclarationMeter::with_run(limits, run),
    );
    let declared_contexts = preflight_context(declarations, files, &mut meter)?;
    for (index, (context, origin)) in declared_contexts {
        if let Some(error) = check_declarations(&context, origin).first() {
            return Err(invalid(index, error.span));
        }
    }
    let mut checking = Checking {
        cache: FileCache::fresh(context),
        sources: Vec::new(),
        checked: Vec::new(),
        meter,
        declarations,
        context,
        capture_intrinsics,
    };
    for (module_index, (home, namespace)) in
        core::iter::once((Origin::Prelude, &declarations.prelude))
            .filter(|_| capture_intrinsics)
            .chain(declarations.commands.iter().map(|n| (Origin::Commands, n)))
            .chain(
                declarations
                    .modules
                    .iter()
                    .map(|n| (Origin::Host(n.name.clone()), n)),
            )
            .enumerate()
    {
        checking.namespace(module_index, &home, namespace)?;
    }
    checking.cached_expressions();
    checking.project(probes)
}

/// One check in progress: the facts each step reads, the meter and file cache
/// its queries share, and the source contracts and checked expressions gathered
/// so far.
///
/// The fields drop in declaration order, as the locals they replace did:
/// `FileCache`'s drop drains the typed files it still owns.
struct Checking<'a> {
    checked: Vec<typed::DeclaredExpression>,
    sources: Vec<Rc<SourceContract>>,
    cache: FileCache,
    meter: DeclarationMeter,
    declarations: &'a Declarations,
    context: SourceContext<'a>,
    capture_intrinsics: bool,
}

impl<'a> Checking<'a> {
    /// Resolves and types one namespace's module with one query, takes the
    /// source contract of each declared value and named impl member, and keeps
    /// the checked bodies of the namespace's own members.
    fn namespace(
        &mut self,
        module_index: usize,
        home: &Origin,
        namespace: &'a Namespace,
    ) -> Result<(), Error> {
        let module = &namespace.module;
        self.meter.work(
            (module.expressions.len()
                + module.patterns.len()
                + module.types.len()
                + 1) as u64,
        )?;
        let source_resolved = self.resolve(module_index, home, module)?;
        let mut query = Infer::new(
            module,
            &source_resolved,
            self.declarations,
            self.context.files,
            None,
            &[],
            &self.cache,
        );
        query.capture_intrinsics = self.capture_intrinsics;
        query.declared_home = Some(home.clone());
        query.declare();
        query.declare_source_bindings();
        for declaration in &namespace.values {
            if matches!(declaration.kind, Kind::Type { .. }) {
                continue;
            }
            self.meter.members(1)?;
            self.meter.work(1)?;
            let source = declared_source(
                &mut query,
                module,
                home,
                declaration,
                module_index,
            )?;
            self.sources.push(source);
        }
        impl_sources(
            &mut query,
            module,
            home,
            self.capture_intrinsics,
            module_index,
            &mut self.meter,
            &mut self.sources,
        )?;
        if let Some(error) = query.state.errors.first() {
            return Err(invalid(module_index, error.span));
        }
        let (typed, errors) = query.finish();
        if let Some(error) = errors.first() {
            return Err(invalid(module_index, error.span));
        }
        let typed = Rc::new(typed);
        let source_resolved = Rc::new(source_resolved);
        for source in &self.sources {
            if source.member.origin == *home {
                if let Some(body) = &source.body {
                    self.checked.push(typed::DeclaredExpression {
                        origin: home.clone(),
                        value: body.value,
                        resolved: Rc::clone(&source_resolved),
                        typed: Rc::clone(&typed).into(),
                    });
                }
            }
        }
        Ok(())
    }

    /// Resolves a namespace's catalog, then its source, refusing the first
    /// error of each.
    fn resolve(
        &self,
        module_index: usize,
        home: &Origin,
        module: &'a ast::Module,
    ) -> Result<Resolved, Error> {
        let resolve_catalog = if self.capture_intrinsics {
            resolve::resolve_original_context_catalog
        } else {
            resolve::resolve_declared_catalog
        };
        if let Some(error) =
            resolve_catalog(module, self.declarations, home, self.context)
                .first()
        {
            return Err(invalid(module_index, error.span));
        }
        let resolve_source = if self.capture_intrinsics {
            resolve::resolve_original_context_source
        } else {
            resolve::resolve_declared_source_in_sources
        };
        let (source_resolved, errors) =
            resolve_source(module, self.declarations, home, self.context);
        if let Some((site, _)) =
            errors.iter().find(|(_, errors)| !errors.is_empty())
        {
            return Err(invalid(module_index, *site));
        }
        Ok(source_resolved)
    }

    /// Adds the checked decisions the file cache made and the written bindings
    /// of each file it checked.
    fn cached_expressions(&mut self) {
        // These are actual checked decisions produced while obtaining original
        // schemes; parsed defaults are kept parsed when the checker never used them.
        self.checked
            .extend(self.cache.expressions.borrow().values().cloned());
        for (stem, file) in self.cache.files.borrow().iter() {
            let home = Origin::File(stem.clone());
            if let Some((_, module)) =
                self.context.files.iter().find(|(name, _)| name == stem)
            {
                file_bindings(&mut self.checked, &home, module, file);
            }
        }
    }

    /// Build the checked declarations with a separate projector for each
    /// source contract.
    fn project(
        mut self,
        probes: &mut Probes,
    ) -> Result<CheckedDeclarations, Error> {
        let mut projections = Vec::new();
        for source in &self.sources {
            self.meter.work(self.checked.len() as u64)?;
            let mut projector = Projector::new(
                self.declarations,
                self.context,
                &self.sources,
                &self.checked,
                &mut self.meter,
                probes,
            );
            projector.contract(source)?;
            projector.drain()?;
            projections.push(Projection {
                identity: Identity::new(source),
                available: source_available(source, self.declarations),
                atoms: Atoms::built(projector.atoms),
                modules: projector
                    .modules
                    .into_iter()
                    .filter(|origin| *origin != Origin::Prelude)
                    .collect(),
                members: projector.dependencies.len()
                    + projector.instances.len()
                    + 1,
            });
        }
        #[cfg(test)]
        {
            probes.usage = Some(self.meter.usage());
        }
        Ok(CheckedDeclarations {
            members: Rc::new(crate::typed::contract::Contracts(self.sources)),
            projections: Rc::new(projections),
            checked: Rc::new(self.checked),
        })
    }
}

/// A declared value's source contract: a binding's from its declared value, a
/// `declare`'s from its written signature.
fn declared_source(
    query: &mut Infer<'_>,
    module: &ast::Module,
    home: &Origin,
    declaration: &Declared,
    module_index: usize,
) -> Result<Rc<SourceContract>, Error> {
    let source = if matches!(declaration.kind, Kind::Binding { .. }) {
        query
            .declared_value(home, &declaration.name, declaration.span)
            .source_contract
    } else {
        let annotation = declare_annotation(module, &declaration.name)
            .ok_or_else(|| invalid(module_index, declaration.span))?;
        let mut vars = lower::Vars::new(lower::SelfKind::None);
        let scope = query
            .scope(home)
            .ok_or_else(|| invalid(module_index, declaration.span))?;
        let (slots, result, self_spot) =
            query.signature(&scope, annotation, &mut vars);
        query.original_signature(
            crate::typed::contract::Member {
                origin: home.clone(),
                owner: None,
                name: declaration.name.clone(),
                declaration: declaration.span,
                claim: None,
                provider: true,
            },
            &slots,
            &result,
            self_spot,
            &vars,
        )
    };
    let Some(source) = source else {
        return Err(invalid(module_index, declaration.span));
    };
    Ok(source)
}

/// The type the module's `declare` of `declared` writes.
fn declare_annotation(module: &ast::Module, declared: &str) -> Option<TypeId> {
    module.entries.iter().find_map(|entry| match entry {
        Entry::Item(ast::Item {
            kind: ItemKind::Declare { name, ty },
            ..
        }) if last(name) == declared => Some(*ty),
        _ => None,
    })
}

/// The source contract of each named member of each impl in the module.
fn impl_sources<'a>(
    query: &mut Infer<'a>,
    module: &'a ast::Module,
    home: &Origin,
    capture_intrinsics: bool,
    module_index: usize,
    meter: &mut DeclarationMeter,
    sources: &mut Vec<Rc<SourceContract>>,
) -> Result<(), Error> {
    for entry in &module.entries {
        let Entry::Item(ast::Item {
            kind:
                ItemKind::Impl {
                    target, members, ..
                },
            ..
        }) = entry
        else {
            continue;
        };
        let owner = impl_owner(
            module,
            *target,
            home,
            capture_intrinsics,
            module_index,
        )?;
        for member in members {
            let ast::ImplMember::Named {
                name,
                annotation,
                value,
                ..
            } = member
            else {
                continue;
            };
            meter.members(1)?;
            meter.work(1)?;
            let source = if value.is_none() {
                query.original_supplied(
                    home,
                    &owner,
                    module,
                    annotation
                        .ok_or_else(|| invalid(module_index, name.span))?,
                    name,
                )
            } else {
                let index = query
                    .items
                    .iter()
                    .position(|item| item.site == name.span)
                    .ok_or_else(|| invalid(module_index, name.span))?;
                query.item_callee(index, name.span).source_contract
            }
            .ok_or_else(|| invalid(module_index, name.span))?;
            sources.push(source);
        }
    }
    Ok(())
}

/// The owner word an impl's members are declared under.
fn impl_owner(
    module: &ast::Module,
    target: TypeId,
    home: &Origin,
    capture_intrinsics: bool,
    module_index: usize,
) -> Result<String, Error> {
    match lower::named(module, target) {
        Some(owner) => Ok(owner),
        // Original array implementations have no nominal owner word;
        // original_supplied obtains their actual target from the impl.
        None if capture_intrinsics && *home == Origin::Prelude => {
            Ok(String::new())
        }
        None => Err(invalid(module_index, module.types[target.0].span)),
    }
}

/// Adds each binding a file's lines write, as a checked expression of that
/// file.
pub(super) fn file_bindings(
    checked: &mut Vec<typed::DeclaredExpression>,
    home: &Origin,
    module: &ast::Module,
    file: &CheckedFile,
) {
    for entry in &module.entries {
        if let Entry::Line(id) = entry {
            if let ExprKind::Bind { value, .. } = module.expressions[id.0].kind
            {
                checked.push(typed::DeclaredExpression {
                    origin: home.clone(),
                    value,
                    resolved: Rc::clone(&file.resolved),
                    typed: Rc::clone(&file.typed).into(),
                });
            }
        }
    }
}

fn source_available(
    source: &SourceContract,
    declarations: &Declarations,
) -> bool {
    if source.member.origin == Origin::Commands {
        return true;
    }
    let module = match &source.member.origin {
        Origin::Host(name) => declarations.get_module(name).map(|n| &n.module),
        _ => None,
    };
    let Some(module) = module else { return false };
    module
        .entries
        .iter()
        .find_map(|entry| match entry {
            Entry::Item(item) => match &item.kind {
                ItemKind::Declare { name, .. }
                    if name.span == source.member.declaration =>
                {
                    Some(item.public)
                }
                ItemKind::Impl { members, claim, .. } => {
                    members.iter().find_map(|member| match member {
                        ast::ImplMember::Named { name, public, .. }
                            if name.span == source.member.declaration =>
                        {
                            Some(*public || claim.is_some())
                        }
                        _ => None,
                    })
                }
                _ => None,
            },
            Entry::Line(id) => match &module.expressions[id.0].kind {
                ExprKind::Bind {
                    pattern, public, ..
                } if module.patterns[pattern.0].span
                    == source.member.declaration =>
                {
                    Some(*public)
                }
                _ => None,
            },
        })
        .unwrap_or(false)
}
