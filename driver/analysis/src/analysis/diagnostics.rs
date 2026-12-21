//! Stable semantic codes and exact source placement, independent of message text.
use super::{Diagnostic, InputError, Related, Severity, Sources};
use crate::{ast::Module, check, infer, resolve, token::Span};
use alloc::{
    collections::BTreeSet,
    string::{String, ToString},
    vec::Vec,
};

fn related(
    diagnostic: &mut Diagnostic,
    sources: Sources<'_>,
    origin: &resolve::Origin,
    span: Span,
    message: &str,
) -> Result<(), InputError> {
    let item = Related {
        location: sources.location(origin, span)?,
        message: String::from(message),
    };
    if !diagnostic.related.contains(&item) {
        diagnostic.related.push(item);
    }
    Ok(())
}

pub(super) fn checked(
    error: &check::Error,
    sources: Sources<'_>,
) -> Result<Diagnostic, InputError> {
    let mut origin = resolve::Origin::This;
    #[deny(clippy::wildcard_enum_match_arm)]
    let (span, entry, message) = match error {
        check::Error::Syntax(error) => {
            (error.span, error.reason.entry(), error.reason.to_string())
        }
        check::Error::Resolve(error) => {
            (error.span, error.reason.entry(), error.reason.to_string())
        }
        check::Error::Type(error) => {
            (error.span, error.reason.entry(), error.reason.to_string())
        }
        check::Error::File { stem, error } => {
            origin = resolve::Origin::File(stem.clone());
            (error.span, error.reason.entry(), error.reason.to_string())
        }
        check::Error::FileResolve { stem, error } => {
            origin = resolve::Origin::File(stem.clone());
            (error.span, error.reason.entry(), error.reason.to_string())
        }
        check::Error::FileType { stem, error } => {
            origin = resolve::Origin::File(stem.clone());
            (error.span, error.reason.entry(), error.reason.to_string())
        }
        check::Error::Compile {
            origin: at,
            span,
            what,
            reason,
        } => {
            origin.clone_from(at);
            (*span, reason.check_entry(), what.describe(reason))
        }
    };
    let mut diagnostic = Diagnostic {
        location: sources.location(&origin, span)?,
        entry,
        message,
        severity: Severity::Error,
        related: Vec::new(),
    };
    match error {
        check::Error::Resolve(error)
        | check::Error::FileResolve { error, .. } => {
            if let resolve::Reason::Duplicate { first } = &error.reason {
                related(
                    &mut diagnostic,
                    sources,
                    &origin,
                    *first,
                    "declared here",
                )?;
            }
        }
        check::Error::Type(error) | check::Error::FileType { error, .. } => {
            match &error.reason {
                infer::Reason::Mismatch { other, .. }
                | infer::Reason::NoField { other, .. } => {
                    related(
                        &mut diagnostic,
                        sources,
                        &origin,
                        *other,
                        "required here",
                    )?;
                }
                infer::Reason::DeclarationValue {
                    origin,
                    declaration,
                    ..
                } => {
                    related(
                        &mut diagnostic,
                        sources,
                        origin,
                        *declaration,
                        "declared here",
                    )?;
                }
                _ => {}
            }
        }
        _ => {}
    }
    Ok(diagnostic)
}

fn uses(
    module: &Module,
    home: Option<&str>,
    declarations: &crate::decl::Declarations,
    files: &[(String, Module)],
) -> Vec<(String, Span)> {
    resolve::imported_modules(module)
        .into_iter()
        .filter_map(|(root, span)| {
            if !root.starts_with("self.")
                && declarations.get_module(&root).is_some()
            {
                return None;
            }
            resolve::module_key(home, &root)
                .filter(|key| files.iter().any(|(name, _)| name == key))
                .map(|key| (key, span))
        })
        .collect()
}

pub(super) fn imports(
    diagnostic: &mut Diagnostic,
    module: &Module,
    files: &[(String, Module)],
    declarations: &crate::decl::Declarations,
    sources: Sources<'_>,
) -> Result<(), InputError> {
    if diagnostic.location.source == sources.current {
        return Ok(());
    }
    for (stem, span) in uses(module, sources.current_file, declarations, files)
    {
        let mut pending = alloc::vec![stem];
        let mut seen = BTreeSet::new();
        let mut reaches = false;
        while let Some(stem) = pending.pop() {
            if !seen.insert(stem.clone()) {
                continue;
            }
            let Some((_, file)) =
                files.iter().find(|(known, _)| known == &stem)
            else {
                continue;
            };
            if sources.source(&resolve::Origin::File(stem.clone()))?
                == diagnostic.location.source
            {
                reaches = true;
                break;
            }
            pending.extend(
                uses(file, Some(&stem), declarations, files)
                    .into_iter()
                    .map(|(stem, _)| stem),
            );
        }
        if reaches {
            related(
                diagnostic,
                sources,
                &resolve::Origin::This,
                span,
                "imported here",
            )?;
        }
    }
    Ok(())
}

pub(super) fn warning(
    warning: &crate::typed::Warning,
    sources: Sources<'_>,
) -> Result<Diagnostic, InputError> {
    Ok(Diagnostic {
        location: sources.location(&resolve::Origin::This, warning.span)?,
        severity: Severity::Warning,
        entry: warning.entry(),
        message: String::from(match warning.style {
            crate::ast::CallStyle::Space => {
                "ambiguous call: one tuple argument"
            }
            crate::ast::CallStyle::Parenthesized => {
                "ambiguous call: an argument list"
            }
        }),
        related: Vec::new(),
    })
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod catalog_tests;
