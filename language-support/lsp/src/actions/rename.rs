//! Rename: what may be renamed, to what, and the span of the name in
//! each place that spells it.

use fipe_ast::documentation;
use fipe_base::token::Kind;
use fipe_lex::lex::lex;
use fipe_parse::parse;
use fipe_semantic::resolve::{self, Origin, Target};

/// The target a rename at a node acts on.
///
/// The head of a member chain, or the type of a type member, when the
/// rename is at that head (`on_head`); a field or member itself, a
/// host, prelude or module name is refused.
///
/// # Errors
/// The target is not the document's or its files' to rename.
pub fn renamed(target: &Target, on_head: bool) -> Result<Target, &'static str> {
    let target = match target {
        Target::Members { head, .. } if on_head => head.as_ref(),
        Target::TypeMember { ty, .. } if on_head => ty.as_ref(),
        Target::Members { .. } | Target::TypeMember { .. } => {
            return Err("a field or member is not renamed: rename it where \
                        it is declared, and its uses by hand");
        }
        other => other,
    };
    match target {
        Target::Local { .. } => Ok(target.clone()),
        Target::Value { origin, .. }
        | Target::Constructor { origin, .. }
        | Target::Type { origin, .. } => match origin {
            Origin::This | Origin::File(_) => Ok(target.clone()),
            Origin::Prelude | Origin::Commands | Origin::Host(_) => {
                Err("a prelude or host name cannot be renamed")
            }
            Origin::Line(_) => Err("a session line's name cannot be renamed"),
        },
        Target::Module(_) => Err("a module is renamed by renaming its file"),
        _ => Err("nothing here can be renamed"),
    }
}

/// The name `target` binds; a local's is the text at its site.
#[must_use]
pub fn old_name(text: &str, target: &Target) -> Option<String> {
    match target {
        Target::Local { site } => {
            text.get(site.start..site.end).map(String::from)
        }
        Target::Value { name, .. }
        | Target::Constructor { name, .. }
        | Target::Type { name, .. } => Some(name.clone()),
        _ => None,
    }
}

/// Whether `new` may replace `old`: one name of one segment, of the
/// same case, since the case says whether a name is a type or
/// constructor.
#[must_use]
pub fn valid(old: &str, new: &str) -> bool {
    let tokens: Vec<Kind> = lex(new)
        .tokens
        .into_iter()
        .map(|token| token.kind)
        .filter(|kind| !matches!(kind, Kind::Newline | Kind::Eof))
        .collect();
    let upper = |name: &str| name.starts_with(|c: char| c.is_ascii_uppercase());
    matches!(tokens.as_slice(), [Kind::Name(segments)] if segments.len() == 1)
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

/// Select the exact source binding under the cursor.
///
/// # Errors
/// The cursor names a field, module file or binding outside editable sources.
pub fn selected(
    analysis: &crate::analysis::Analysis,
    offset: usize,
) -> Result<(Symbol, String), &'static str> {
    if let Some(reference) = analysis.reference_at(offset) {
        if let Some(alias) = &reference.alias {
            if !matches!(alias.origin, Origin::This | Origin::File(_)) {
                return Err("a prelude or host alias cannot be renamed");
            }
            let old = analysis
                .text
                .get(reference.span.start..reference.span.end)
                .ok_or("nothing here can be renamed")?;
            return Ok((Symbol::Alias(alias.clone()), old.into()));
        }
        let target = renamed(&reference.target, true)?;
        let old = old_name(&analysis.text, &target)
            .ok_or("nothing here can be renamed")?;
        return Ok((Symbol::Target(target), old));
    }
    let declared = analysis.declaration_at(offset);
    let target = declared
        .clone()
        .filter(|target| !matches!(target, Target::Local { .. }))
        .or_else(|| analysis.targets_at(offset).into_iter().next())
        .or(declared)
        .ok_or("nothing here can be renamed")?;
    let on_head = analysis.target_at(offset).is_none_or(|(node, _)| {
        let start = crate::analysis::Analysis::span(&analysis.module, node)
            .map(|s| s.0);
        crate::analysis::name_at(&analysis.text, offset).map(|s| s.0) == start
    });
    let target = renamed(&target, on_head)?;
    let old = old_name(&analysis.text, &target)
        .ok_or("nothing here can be renamed")?;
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
