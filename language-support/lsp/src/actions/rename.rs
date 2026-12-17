//! Rename: what may be renamed, to what, and the span of the name in
//! each place that spells it.
#![deny(clippy::wildcard_enum_match_arm)]

use fipe_ast::documentation;
use fipe_base::error::{cli, Entry};
use fipe_base::token::Kind;
use fipe_lex::lex::lex;
use fipe_parse::parse;
use fipe_semantic::resolve::{self, Origin, Target};

type Selection<T> = Result<T, (&'static Entry, &'static str)>;

const NO_NAME: (&Entry, &str) =
    (&cli::LSP_RENAME_TARGET, "nothing here can be renamed");

/// Choose the binding to rename.
///
/// With `on_head`, a member chain selects its head and a type member
/// selects its type.
///
/// ```
/// use fipe_lsp::actions::rename::renamed;
/// use fipe_semantic::resolve::{Origin, Target};
/// let module = Target::Module(Origin::Host("demo.math".into()));
/// assert_eq!(renamed(&module, true), Err("a module cannot be renamed directly"));
/// ```
///
/// # Errors
/// The target is a field, member, module or binding outside the editable
/// sources, or the target has no name to edit.
pub fn renamed(target: &Target, on_head: bool) -> Result<Target, &'static str> {
    renamed_with_entry(target, on_head).map_err(|(_, reason)| reason)
}

fn renamed_with_entry(target: &Target, on_head: bool) -> Selection<Target> {
    let target = match target {
        Target::Members { head, .. } if on_head => head.as_ref(),
        Target::TypeMember { ty, .. } if on_head => ty.as_ref(),
        Target::Members { .. } | Target::TypeMember { .. } => {
            return Err((
                &cli::LSP_RENAME_MEMBER,
                "a field or member is not renamed: rename it where \
                 it is declared, and its uses by hand",
            ));
        }
        Target::Local { .. }
        | Target::Value { .. }
        | Target::Constructor { .. }
        | Target::Type { .. }
        | Target::Module(_)
        | Target::Variable(_)
        | Target::SelfType
        | Target::Word => target,
    };
    match target {
        Target::Local { .. } => Ok(target.clone()),
        Target::Value { origin, .. }
        | Target::Constructor { origin, .. }
        | Target::Type { origin, .. } => match origin {
            Origin::This | Origin::File(_) => Ok(target.clone()),
            Origin::Prelude | Origin::Commands | Origin::Host(_) => Err((
                &cli::LSP_RENAME_EXTERNAL,
                "a prelude or host name cannot be renamed",
            )),
            Origin::Line(_) => Err((
                &cli::LSP_RENAME_LINE,
                "a session line's name cannot be renamed",
            )),
        },
        Target::Module(_) => Err((
            &cli::LSP_RENAME_MODULE,
            "a module cannot be renamed directly",
        )),
        Target::Variable(_)
        | Target::SelfType
        | Target::Members { .. }
        | Target::TypeMember { .. }
        | Target::Word => Err(NO_NAME),
    }
}

/// The name `target` binds. A local's name is the text at its site.
///
/// ```
/// use fipe_base::token::Span;
/// use fipe_lsp::actions::rename::old_name;
/// use fipe_semantic::resolve::Target;
/// let local = Target::Local { site: Span { start: 0, end: 5 } };
/// assert_eq!(old_name("count = 4", &local).as_deref(), Some("count"));
/// ```
#[must_use]
pub fn old_name(text: &str, target: &Target) -> Option<String> {
    match target {
        Target::Local { site } => {
            text.get(site.start..site.end).map(String::from)
        }
        Target::Value { name, .. }
        | Target::Constructor { name, .. }
        | Target::Type { name, .. } => Some(name.clone()),
        Target::Module(_)
        | Target::Variable(_)
        | Target::SelfType
        | Target::Members { .. }
        | Target::TypeMember { .. }
        | Target::Word => None,
    }
}

/// Whether all of `new` spells one name segment with the same initial
/// case as `old`. This checks spelling only. The selected declaration
/// determines whether `_` would discard a binding.
///
/// ```
/// use fipe_lsp::actions::rename::valid;
/// assert!(valid("inc", "step"));
/// assert!(valid("inc", "_"));
/// assert!(!valid("inc", "step # note"));
/// assert!(!valid("Point", "step"));
/// ```
#[must_use]
pub fn valid(old: &str, new: &str) -> bool {
    let lexed = lex(new);
    let [name, end] = lexed.tokens.as_slice() else {
        return false;
    };
    let upper = |name: &str| name.starts_with(|c: char| c.is_ascii_uppercase());
    lexed.errors.is_empty()
        && matches!(end.kind, Kind::Eof)
        && matches!(&name.kind, Kind::Name(parts) if parts.as_slice() == [new])
        && upper(old) == upper(new)
}

/// Where `name` is spelled within the span `start..end` of `text`: the
/// whole span, or one dotted segment of it.
#[must_use]
pub fn name_span(
    text: &str,
    (start, end): (usize, usize),
    name: &str,
) -> Option<(usize, usize)> {
    let slice = text.get(start..end)?;
    if slice == name {
        return Some((start, end));
    }
    let mut at = 0;
    for segment in slice.split('.') {
        if segment == name {
            return Some((start + at, start + at + name.len()));
        }
        at += segment.len() + 1;
    }
    None
}

/// A name's source identity; aliases do not rename their runtime target.
#[derive(Clone)]
pub enum Symbol {
    Target(Target),
    Alias(resolve::Alias),
}

impl Symbol {
    #[must_use]
    pub fn with_origin(&self, origin: Origin) -> Self {
        match self {
            Self::Target(target) => {
                Self::Target(crate::analysis::with_origin(target, origin))
            }
            Self::Alias(alias) => Self::Alias(resolve::Alias {
                origin,
                site: alias.site,
            }),
        }
    }
}

/// Select the source binding at a byte offset in the document.
///
/// ```
/// use fipe_lsp::{actions::rename::selected, analysis::Analysis, loader::Host};
/// let text = "count = 4\ncount\n";
/// let analysis = Analysis::new(text, None, &Host::default(), &|_| None);
/// let (_, name) = selected(&analysis, text.rfind("count").unwrap()).unwrap();
/// assert_eq!(name, "count");
/// ```
///
/// # Errors
/// The cursor is on a field, module name or other location without an
/// editable binding.
pub fn selected(
    analysis: &crate::analysis::Analysis,
    offset: usize,
) -> Result<(Symbol, String), &'static str> {
    selected_with_entry(analysis, offset).map_err(|(_, reason)| reason)
}

pub(crate) fn selected_with_entry(
    analysis: &crate::analysis::Analysis,
    offset: usize,
) -> Selection<(Symbol, String)> {
    if let Some(reference) = analysis.reference_at(offset) {
        if let Some(alias) = &reference.alias {
            if !matches!(alias.origin, Origin::This | Origin::File(_)) {
                return Err((
                    &cli::LSP_RENAME_EXTERNAL,
                    "a prelude or host alias cannot be renamed",
                ));
            }
            let old = analysis
                .text
                .get(reference.span.start..reference.span.end)
                .ok_or(NO_NAME)?;
            return Ok((Symbol::Alias(alias.clone()), old.into()));
        }
        let target = renamed_with_entry(&reference.target, true)?;
        let old = old_name(&analysis.text, &target).ok_or(NO_NAME)?;
        return Ok((Symbol::Target(target), old));
    }
    let declared = analysis.declaration_at(offset);
    let target = declared
        .clone()
        .filter(|target| !matches!(target, Target::Local { .. }))
        .or_else(|| analysis.targets_at(offset).into_iter().next())
        .or(declared)
        .ok_or(NO_NAME)?;
    let on_head = analysis.target_at(offset).is_none_or(|(node, _)| {
        let start = crate::analysis::Analysis::span(&analysis.module, node)
            .map(|s| s.0);
        crate::analysis::name_at(&analysis.text, offset).map(|s| s.0) == start
    });
    let target = renamed_with_entry(&target, on_head)?;
    let old = old_name(&analysis.text, &target).ok_or(NO_NAME)?;
    Ok((Symbol::Target(target), old))
}

/// Exact source segments that a rename may change, preserving explicit aliases.
#[must_use]
pub fn sites(
    resolved: &resolve::Resolved,
    symbol: &Symbol,
) -> Vec<(usize, usize)> {
    let local = match symbol {
        Symbol::Target(target) => resolved
            .exports
            .iter()
            .find(|export| export.target == *target)
            .map(|export| Target::Local { site: export.span }),
        Symbol::Alias(_) => None,
    };
    let mut found = std::collections::BTreeSet::new();
    for reference in &resolved.references {
        let matches = match symbol {
            Symbol::Alias(alias) => reference.alias.as_ref() == Some(alias),
            Symbol::Target(target) => {
                reference.alias.is_none()
                    && (same(&reference.target, target)
                        || local.as_ref().is_some_and(|target| {
                            same(&reference.target, target)
                        }))
            }
        };
        let span = (reference.span.start, reference.span.end);
        if matches {
            found.insert(span);
        }
    }
    found.into_iter().collect()
}

fn same(found: &Target, target: &Target) -> bool {
    found == target
        || matches!((found, target),
        (Target::Constructor { origin, ty, name }, Target::Type { origin: wanted, name: declared })
            if origin == wanted && ty == declared && name == declared)
}

/// Whether a replacement name could capture an existing name in an affected file.
#[must_use]
pub fn mentions(text: &str, name: &str) -> bool {
    let lexed = lex(text);
    if lexed.tokens.iter().any(|token| {
        matches!(&token.kind, Kind::Name(segments) if segments.first().is_some_and(|first| first == name))
    }) {
        return true;
    }
    parse::parse_partial(lexed)
        .logical_documentation_blocks()
        .iter()
        .any(|block| {
            documentation::parse_body(&block.text)
                .links
                .iter()
                .any(|link| link.target.split('.').next() == Some(name))
        })
}

#[cfg(test)]
#[path = "rename_tests.rs"]
mod tests;
