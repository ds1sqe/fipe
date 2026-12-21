//! Refusing malformed declarations and files on the declaration meter before the
//! checker indexes them, and the file set a withdrawal keeps.
use super::{
    cost::{charge_metadata, charge_module},
    invalid,
    validate::validate,
};
use crate::{
    ast,
    decl::{Declarations, Namespace},
    meter::declarations::{Bound, DeclarationMeter, Error, Limits},
    resolve::Origin,
};
use alloc::{collections::BTreeSet, rc::Rc, string::String, vec::Vec};

/// File-independent safety preconditions before the private Session can index
/// caller-supplied Namespace metadata. Full semantic context waits for real files.
pub fn preflight_declarations(
    declarations: &Declarations,
    limits: Limits,
    run: Rc<crate::meter::RunMeter>,
) -> Result<(), Error> {
    preflight_context(
        declarations,
        &[],
        &mut DeclarationMeter::with_run(limits, run),
    )
    .map(|_| ())
}

/// Copy the exact file set the original Last.loaded withdrawal will retain.
/// The AST arenas and every copied byte use the existing source preflight.
pub fn copy_files_without(
    files: &[(String, ast::Module)],
    without: &[String],
    limits: Limits,
    run: Rc<crate::meter::RunMeter>,
) -> Result<Vec<(String, ast::Module)>, Error> {
    let mut meter = DeclarationMeter::with_run(limits, run);
    let mut copied = Vec::new();
    for (index, (stem, module)) in files.iter().enumerate() {
        let mut removed = false;
        for name in without {
            meter.work(
                (name.len() as u64)
                    .checked_add(stem.len() as u64)
                    .ok_or(Error::LimitExceeded { bound: Bound::Work })?,
            )?;
            if name == stem {
                removed = true;
                break;
            }
        }
        if removed {
            continue;
        }
        meter.modules(1)?;
        validate(module, index, &mut meter)?;
        charge_module(module, &mut meter)?;
        meter.work(stem.len() as u64)?;
        copied.push((stem.clone(), module.clone()));
    }
    Ok(copied)
}

type DeclaredContext = (usize, (Declarations, Origin));
pub(super) fn preflight_context(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    meter: &mut DeclarationMeter,
) -> Result<Vec<DeclaredContext>, Error> {
    meter.modules(
        declarations.modules.len()
            + usize::from(declarations.commands.is_some())
            + files.len(),
    )?;
    // Preflight public source containers before invoking the checker, whose arena
    // indexing assumes parser-produced references.
    for (index, module) in core::iter::once(&declarations.prelude.module)
        .chain(declarations.commands.iter().map(|n| &n.module))
        .chain(declarations.modules.iter().map(|n| &n.module))
        .chain(files.iter().map(|(_, m)| m))
        .enumerate()
    {
        validate(module, index, meter)?;
    }
    check_namespace_rules(declarations, meter)?;
    check_module_names(declarations, meter)?;
    let mut declared_contexts = Vec::new();
    for (index, namespace) in core::iter::once(&declarations.prelude)
        .chain(declarations.commands.iter())
        .chain(declarations.modules.iter())
        .enumerate()
    {
        let context = declared_context(declarations, index, namespace, meter)?;
        declared_contexts.push((index, context));
    }
    // Preparation above reads ASTs and table names/sizes, never table locators.
    for (index, namespace) in core::iter::once(&declarations.prelude)
        .chain(declarations.commands.iter())
        .chain(declarations.modules.iter())
        .enumerate()
    {
        charge_metadata(namespace, meter)?;
        if !namespace.metadata_matches_source() {
            return Err(invalid(index, namespace.module.span));
        }
    }
    check_files(declarations, files, meter)?;
    Ok(declared_contexts)
}

/// Each namespace's module has no resource-header error and no spot error;
/// the scan is charged before it is read.
fn check_namespace_rules(
    declarations: &Declarations,
    meter: &mut DeclarationMeter,
) -> Result<(), Error> {
    for (index, namespace) in core::iter::once(&declarations.prelude)
        .chain(declarations.commands.iter())
        .chain(declarations.modules.iter())
        .enumerate()
    {
        // Charge the scan and its maximum error collection before validation.
        meter.work(
            (namespace.module.entries.len() as u64)
                .checked_mul(2)
                .ok_or(Error::LimitExceeded { bound: Bound::Work })?,
        )?;
        if let Some(error) = crate::decl::resource_errors(namespace).first() {
            return Err(invalid(index, error.span));
        }
        if let Some(error) = crate::decl::spots::check_with_work(
            &namespace.module,
            &mut |amount| meter.work(amount),
        )?
        .first()
        {
            return Err(invalid(index, error.span));
        }
    }
    Ok(())
}

/// The prelude and commands keep their names, and every module name is valid,
/// unique and free of conflicts.
fn check_module_names(
    declarations: &Declarations,
    meter: &mut DeclarationMeter,
) -> Result<(), Error> {
    if declarations.prelude.name != "prelude"
        || declarations
            .commands
            .as_ref()
            .is_some_and(|n| n.name != "commands")
    {
        return Err(invalid(0, declarations.prelude.module.span));
    }
    let mut homes = BTreeSet::new();
    for (offset, namespace) in declarations.modules.iter().enumerate() {
        meter.work(namespace.name.len() as u64)?;
        meter.work(
            (namespace.name.len() as u64)
                .checked_mul(4)
                .ok_or(Error::LimitExceeded { bound: Bound::Work })?,
        )?;
        if !crate::decl::valid_module_name(&namespace.name)
            || !homes.insert(namespace.name.as_str())
        {
            return Err(invalid(
                1 + usize::from(declarations.commands.is_some()) + offset,
                namespace.module.span,
            ));
        }
    }
    for (offset, namespace) in declarations.modules.iter().enumerate() {
        if declarations
            .module_conflict_with_work(
                &namespace.name,
                namespace,
                &mut |amount| meter.work(amount),
            )?
            .is_some()
        {
            return Err(invalid(
                1 + usize::from(declarations.commands.is_some()) + offset,
                namespace.module.span,
            ));
        }
    }
    Ok(())
}

/// The modules a namespace sees (none for the prelude), its claims checked
/// against them, and its declared context.
fn declared_context(
    declarations: &Declarations,
    index: usize,
    namespace: &Namespace,
    meter: &mut DeclarationMeter,
) -> Result<(Declarations, Origin), Error> {
    let mut others = Vec::new();
    if index != 0 {
        meter.work(1)?;
        others.push(("prelude", &declarations.prelude.module));
        meter.work(declarations.modules.len() as u64)?;
        for other in &declarations.modules {
            if other.name != namespace.name {
                meter.work(1)?;
                others.push((other.name.as_str(), &other.module));
            }
        }
    }
    let mut errors = Vec::new();
    crate::decl::claims::check_with_work(
        &namespace.module,
        &others,
        &mut errors,
        &mut |amount| meter.work(amount),
    )?;
    if let Some(error) = errors.first() {
        return Err(invalid(index, error.span));
    }
    let context = namespace.declared_context_with_work(
        &others,
        &mut |name, module| {
            meter.work(1)?;
            meter.work(declarations.modules.len() as u64)?;
            let source = core::iter::once(&declarations.prelude)
                .chain(declarations.commands.iter())
                .chain(declarations.modules.iter())
                .find(|namespace| namespace.name == name)
                .ok_or_else(|| invalid(index, module.span))?;
            charge_module(module, meter)?;
            charge_metadata(source, meter)
        },
    )?;
    meter.work(2)?;
    Ok(context)
}

/// File stems are non-empty and unique, and no file declares resources or
/// breaks a spot rule.
fn check_files(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    meter: &mut DeclarationMeter,
) -> Result<(), Error> {
    let mut stems = BTreeSet::new();
    let first_file = 1
        + usize::from(declarations.commands.is_some())
        + declarations.modules.len();
    for (offset, (stem, module)) in files.iter().enumerate() {
        meter.work(stem.len() as u64)?;
        if stem.is_empty() || !stems.insert(stem.as_str()) {
            return Err(invalid(first_file + offset, module.span));
        }
    }
    for (offset, (_, module)) in files.iter().enumerate() {
        let index = first_file + offset;
        meter.work(module.entries.len() as u64)?;
        if module.resource_declarations() {
            return Err(invalid(index, module.span));
        }
        if let Some(error) =
            crate::decl::spots::check_with_work(module, &mut |amount| {
                meter.work(amount)
            })?
            .first()
        {
            return Err(invalid(index, error.span));
        }
    }
    Ok(())
}
