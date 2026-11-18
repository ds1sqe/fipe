//! Executable fragments in an original module's lexical context.
use super::{finish, resolved_stages, Error, Options};
use crate::{
    ast::{Entry, Module},
    decl::Declarations,
    infer, ir, resolve,
};
use alloc::{string::String, vec::Vec};

/// The original module context of an independently checked fragment.
#[derive(Clone, Copy, Debug)]
pub enum Context<'a> {
    /// Original entry source followed by a blank barrier and fragment source.
    /// `fragment_start` is the fragment's byte offset, between top-level entries.
    /// Earlier bindings run as setup; earlier standalone expressions do not run.
    Entry {
        module: &'a Module,
        fragment_start: usize,
        home: Option<&'a str>,
    },
    /// A standalone fragment. The original owner is retained unchanged in `files`.
    File { stem: &'a str, fragment: &'a Module },
}

/// A checked fragment and its exact runtime namespace provenance.
#[derive(Debug)]
pub struct ContextUnit {
    pub unit: ir::Unit,
    /// Indexed by the VM's `Fault.namespace`, including distinct This/File(main).
    pub origins: Vec<resolve::Origin>,
}

/// A malformed context request or located source diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextError {
    MissingOwner(String),
    /// The boundary crosses a top-level item or expression.
    Boundary,
    Diagnostics(Vec<Error>),
}

/// Check an executable fragment with its original module identity and privacy.
///
/// File fragments see the owner's final private bindings and imports. Their own
/// declarations and setup remain separate, and cannot change the owner's graph.
/// No I/O, source loading, documentation extraction or Host execution occurs.
///
/// # Errors
/// Missing owners, invalid entry boundaries, and normal checking diagnostics.
///
/// # Panics
/// Only if an internal checker invariant is broken.
pub fn check_context(
    context: Context<'_>,
    declarations: &Declarations,
    files: &[(String, Module)],
    options: Options,
) -> Result<ContextUnit, ContextError> {
    check_context_inner(
        context,
        declarations,
        files,
        options,
        &infer::files::FileCache::default(),
    )
}

/// Check a fragment using the original prepared owner's private scope.
///
/// # Errors
/// The same context and checking refusals as [`check_context`].
///
/// # Panics
/// Only if an internal checker invariant is broken.
pub fn check_context_prepared(
    context: Context<'_>,
    prepared: &crate::library::Prepared,
    options: Options,
) -> Result<ContextUnit, ContextError> {
    check_context_inner(
        context,
        prepared.declarations(),
        prepared.modules(),
        options,
        &infer::files::FileCache::with_prepared(prepared.clone()),
    )
}

fn check_context_inner(
    context: Context<'_>,
    declarations: &Declarations,
    files: &[(String, Module)],
    options: Options,
    cache: &infer::files::FileCache,
) -> Result<ContextUnit, ContextError> {
    let (module, fragment_start, checked) = match context {
        Context::Entry {
            module,
            fragment_start,
            home,
        } => {
            if module.entries.iter().any(|entry| {
                let span = match entry {
                    Entry::Line(id) => module.expressions[id.0].span,
                    Entry::Item(item) => item.span,
                };
                span.start < fragment_start && fragment_start < span.end
            }) {
                return Err(ContextError::Boundary);
            }
            let checked = super::stages(
                module,
                declarations,
                files,
                None,
                cache,
                options,
                (usize::MAX, 0, home),
            );
            (module, Some(fragment_start), checked)
        }
        Context::File { stem, fragment } => {
            let owner =
                infer::files::check_file(stem, declarations, files, cache, &[])
                    .ok_or_else(|| {
                        ContextError::MissingOwner(String::from(stem))
                    })?;
            let resolution = if cache.has_prepared_sources() {
                resolve::resolve_context_sources(
                    fragment,
                    declarations,
                    cache.sources(files),
                    stem,
                    &owner.resolved,
                )
            } else {
                resolve::resolve_context(
                    fragment,
                    declarations,
                    files,
                    stem,
                    &owner.resolved,
                )
            };
            let checked = resolved_stages(
                fragment,
                declarations,
                files,
                None,
                cache,
                (options, usize::MAX, 0),
                resolution,
            );
            (fragment, None, checked)
        }
    };
    finish(
        module,
        declarations,
        files,
        options,
        cache,
        checked,
        fragment_start,
        None,
    )
    .map_err(ContextError::Diagnostics)
}
