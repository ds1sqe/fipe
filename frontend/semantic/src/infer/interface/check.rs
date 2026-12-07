//! Checking declarations into an interface: each member's source contract, the
//! checked expressions, and the projection each member gets.
use super::{
    invalid,
    preflight::preflight_context,
    probe::Probes,
    projection::{Atoms, Identity, Projection},
    projector::Projector,
};
use crate::{
    ast::{self, Entry, ExprKind, ItemKind},
    decl::{Declarations, Kind},
    infer::{catalog::Interface, declare::check_declarations, Infer},
    meter::interface::{Error, InterfaceMeter, Limits},
    resolve::{self, sources::SourceContext, Origin},
    typed::{self, contract::SourceContract, files::FileCache},
};
use alloc::{rc::Rc, string::String, vec::Vec};

pub fn check(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    limits: Limits,
) -> Result<Interface, Error> {
    check_mode(declarations, SourceContext::raw(files), limits, false, None)
}

/// The same checked projector retains original Prelude entries only inside
/// the source-owned boundary, under its independent preparation meter.
pub fn check_context_bounded(
    declarations: &Declarations,
    context: SourceContext<'_>,
    limits: Limits,
    run: Rc<crate::meter::RunMeter>,
) -> Result<Interface, Error> {
    check_mode(declarations, context, limits, true, Some(run))
}

fn check_mode(
    declarations: &Declarations,
    context: SourceContext<'_>,
    limits: Limits,
    capture_intrinsics: bool,
    run: Option<Rc<crate::meter::RunMeter>>,
) -> Result<Interface, Error> {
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

#[expect(
    clippy::too_many_lines,
    reason = "the interface check's ordered phases share one meter and cache"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
pub(super) fn check_with(
    declarations: &Declarations,
    context: SourceContext<'_>,
    limits: Limits,
    capture_intrinsics: bool,
    run: Option<Rc<crate::meter::RunMeter>>,
    probes: &mut Probes,
) -> Result<Interface, Error> {
    let files = context.files;
    let mut meter = run.map_or_else(
        || InterfaceMeter::new(limits),
        |run| InterfaceMeter::with_run(limits, run),
    );
    let declared_contexts = preflight_context(declarations, files, &mut meter)?;
    for (index, (context, origin)) in declared_contexts {
        if let Some(error) = check_declarations(&context, origin).first() {
            return Err(invalid(index, error.span));
        }
    }
    let cache = FileCache::fresh(context);
    let mut sources = Vec::new();
    let mut checked = Vec::new();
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
        let module = &namespace.module;
        meter.work(
            (module.expressions.len()
                + module.patterns.len()
                + module.types.len()
                + 1) as u64,
        )?;
        let resolve_catalog = if capture_intrinsics {
            resolve::resolve_original_context_catalog
        } else {
            resolve::resolve_declared_catalog
        };
        if let Some(error) =
            resolve_catalog(module, declarations, &home, context).first()
        {
            return Err(invalid(module_index, error.span));
        }
        let resolve_source = if capture_intrinsics {
            resolve::resolve_original_context_source
        } else {
            resolve::resolve_declared_source_in_sources
        };
        let (source_resolved, errors) =
            resolve_source(module, declarations, &home, context);
        if let Some((site, _)) =
            errors.iter().find(|(_, errors)| !errors.is_empty())
        {
            return Err(invalid(module_index, *site));
        }
        let mut query = Infer::new(
            module,
            &source_resolved,
            declarations,
            files,
            None,
            &[],
            &cache,
        );
        query.capture_intrinsics = capture_intrinsics;
        query.declared_home = Some(home.clone());
        query.declare();
        query.declare_source_bindings();
        for declaration in &namespace.values {
            if matches!(declaration.kind, Kind::Type { .. }) {
                continue;
            }
            meter.members(1)?;
            meter.work(1)?;
            let source = if matches!(declaration.kind, Kind::Binding { .. }) {
                query
                    .declared_value(&home, &declaration.name, declaration.span)
                    .source_contract
            } else {
                let annotation = module
                    .entries
                    .iter()
                    .find_map(|entry| match entry {
                        Entry::Item(ast::Item {
                            kind: ItemKind::Declare { name, ty },
                            ..
                        }) if super::last(name) == declaration.name => {
                            Some(*ty)
                        }
                        _ => None,
                    })
                    .ok_or_else(|| invalid(module_index, declaration.span))?;
                let mut vars =
                    super::lower::Vars::new(super::lower::SelfKind::None);
                let scope = query
                    .scope(&home)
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
            sources.push(source);
        }
        for entry in &module.entries {
            if let Entry::Item(ast::Item {
                kind:
                    ItemKind::Impl {
                        target, members, ..
                    },
                ..
            }) = entry
            {
                let owner = match super::lower::named(module, *target) {
                    Some(owner) => owner,
                    // Original array implementations have no nominal owner word;
                    // original_supplied obtains their actual target from the impl.
                    None if capture_intrinsics && home == Origin::Prelude => {
                        String::new()
                    }
                    None => {
                        return Err(invalid(
                            module_index,
                            module.types[target.0].span,
                        ))
                    }
                };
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
                            &home,
                            &owner,
                            module,
                            annotation.ok_or_else(|| {
                                invalid(module_index, name.span)
                            })?,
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
        }
        if let Some(error) = query.state.errors.first() {
            return Err(invalid(module_index, error.span));
        }
        let (typed, errors) = query.finish();
        if let Some(error) = errors.first() {
            return Err(invalid(module_index, error.span));
        }
        let typed = Rc::new(typed);
        let source_resolved = Rc::new(source_resolved);
        for source in &sources {
            if source.member.origin == home {
                if let Some(body) = &source.body {
                    checked.push(typed::DeclaredExpression {
                        origin: home.clone(),
                        value: body.value,
                        resolved: Rc::clone(&source_resolved),
                        typed: Rc::clone(&typed).into(),
                    });
                }
            }
        }
    }
    // These are actual checked decisions produced while obtaining original
    // schemes; parsed defaults are kept parsed when the checker never used them.
    checked.extend(cache.expressions.borrow().values().cloned());
    for (stem, file) in cache.files.borrow().iter() {
        let home = Origin::File(stem.clone());
        if let Some((_, module)) = files.iter().find(|(name, _)| name == stem) {
            for entry in &module.entries {
                if let Entry::Line(id) = entry {
                    if let ExprKind::Bind { value, .. } =
                        module.expressions[id.0].kind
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
    }
    let mut projections = Vec::new();
    for source in &sources {
        meter.work(checked.len() as u64)?;
        let mut projector = Projector::new(
            declarations,
            context,
            &sources,
            &checked,
            &mut meter,
            probes,
        );
        projector.contract(source)?;
        projector.drain()?;
        projections.push(Projection {
            identity: Identity::new(source),
            available: source_available(source, declarations),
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
        probes.usage = Some(meter.usage());
    }
    Ok(Interface {
        members: Rc::new(crate::typed::contract::Contracts(sources)),
        projections: Rc::new(projections),
        checked: Rc::new(checked),
    })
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
