//! Rename: what may be renamed, to what, and the span of the name in
//! each place that spells it.
#![deny(clippy::wildcard_enum_match_arm)]

use std::borrow::Cow;
use std::collections::BTreeMap;

use fipe_ast::{ast, documentation};
use fipe_base::error::{cli, Entry};
use fipe_base::token::{Kind, Span};
use fipe_lex::lex::lex;
use fipe_parse::parse;
use fipe_semantic::resolve::{
    self, Alias, Origin, Reference, Resolved, Target,
};

use crate::{analysis::Analysis, loader::Host};

type Selection<T> = Result<T, (&'static Entry, &'static str)>;

pub(crate) const HOST_NAME: &str = "a prelude or host name cannot be renamed";

const NO_NAME: (&Entry, &str) =
    (&cli::LSP_RENAME_TARGET, "nothing here can be renamed");

/// A record field label written in a record expression or pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldLabel {
    /// `answer` in `Point { answer: answer }`: only the field.
    Separate,
    /// `answer` in `Point { answer }`: one word for the field and for
    /// the value or binding.
    Shared,
}

/// The field labels of every record expression and pattern in `module`,
/// read from the parsed fields and not from the text around them.
pub(crate) fn field_labels(
    module: &ast::Module,
) -> impl Iterator<Item = (Span, FieldLabel)> + '_ {
    let outside = |span: Span| {
        module
            .malformed
            .iter()
            .all(|bad| span.end <= bad.start || bad.end <= span.start)
    };
    let expressions = module.expressions.iter().flat_map(|expr| {
        let ast::ExprKind::Record { fields, .. } = &expr.kind else {
            return Vec::new();
        };
        fields
            .iter()
            .map(|field| {
                // A shared name is one token read as the field and the
                // value, so the value has no span of its own.
                let shared = field.span == field.name.span;
                (field.name.span, shared)
            })
            .collect()
    });
    let patterns = module.patterns.iter().flat_map(|pattern| {
        let ast::PatternKind::Record { fields, .. } = &pattern.kind else {
            return Vec::new();
        };
        fields
            .iter()
            .map(|field| (field.name.span, field.pattern.is_none()))
            .collect()
    });
    expressions
        .chain(patterns)
        .filter(move |(span, _)| outside(*span))
        .map(|(span, shared)| {
            let label = if shared {
                FieldLabel::Shared
            } else {
                FieldLabel::Separate
            };
            (span, label)
        })
}

/// The byte offset in `text` of the first of `spans` that is a shared
/// field name.
pub(crate) fn shared_field(
    text: &str,
    spans: &std::collections::BTreeSet<(usize, usize)>,
) -> Option<usize> {
    let module = parse::parse_partial(lex(text));
    let shared: Vec<(usize, usize)> = field_labels(&module)
        .filter(|(_, label)| *label == FieldLabel::Shared)
        .map(|(span, _)| (span.start, span.end))
        .collect();
    spans
        .iter()
        .find(|span| shared.contains(span))
        .map(|(start, _)| *start)
}

/// A cursor on a field label selects no binding. The label is not the
/// record type, and a shared name cannot change on one side.
fn field_label_at(
    analysis: &Analysis,
    offset: usize,
) -> Option<(&'static Entry, &'static str)> {
    let offset = analysis.on_name(offset);
    let (_, label) = field_labels(&analysis.module)
        .find(|(span, _)| span.start <= offset && offset < span.end)?;
    Some(match label {
        FieldLabel::Separate => (
            &cli::LSP_RENAME_MEMBER,
            "a field is not renamed: rename it where it is declared, \
             and its uses by hand",
        ),
        FieldLabel::Shared => (
            &cli::LSP_RENAME_SHORTHAND,
            "this name is both a field and a value: write both names to \
             rename the value",
        ),
    })
}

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
            Origin::Prelude | Origin::Commands | Origin::Host(_) => {
                Err((&cli::LSP_RENAME_EXTERNAL, HOST_NAME))
            }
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
    pub(crate) const fn origin(&self) -> Option<&Origin> {
        match self {
            Self::Target(target) => crate::origin(target),
            Self::Alias(alias) => Some(&alias.origin),
        }
    }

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
/// In a qualified type member, the name before the member denotes
/// the type. An import itself may have two bindings. The editor
/// checks the uses in other scripts before deciding which to edit.
/// This helper has only the loaded files when following a public
/// type alias. In `bridge.Known.answer`, if `Known` aliases a host
/// type, identifying its declaration requires the current host.
/// The helper declines that selection. The editor supplies the host
/// and can rename the alias in the script.
///
/// ```
/// use fipe_lsp::{actions::rename::selected, analysis::Analysis, loader::Host};
/// let text = "count = 4\ncount\n";
/// let analysis = Analysis::new(text, None, &Host::default(), &|_| None);
/// let (_, name) = selected(&analysis, text.rfind("count").unwrap()).unwrap();
/// assert_eq!(name, "count");
/// let path = std::env::temp_dir().join("entry.fipe");
/// let text = "use lib\nlib.Light.answer\n";
/// let library = "pub type Light { Light, Dark }\nimpl Light { pub answer = 4 }\n";
/// let analysis = Analysis::new(text, Some(&path), &Host::default(), &|_| Some(library.into()));
/// let (name, _) = selected(&analysis, 12).unwrap();
/// use fipe_lsp::actions::rename::Symbol;
/// assert!(matches!(name, Symbol::Target(fipe_semantic::resolve::Target::Type { .. })));
/// // A field label never selects its record type.
/// let text = "type Point { answer: Integer }\nanswer = 4\np = Point { answer: answer }\n";
/// let analysis = Analysis::new(text, None, &Host::default(), &|_| None);
/// let label = text.find("Point { answer: answer").unwrap() + 8;
/// assert!(selected(&analysis, label).is_err());
/// assert_eq!(selected(&analysis, label + 8).unwrap().1, "answer");
/// ```
///
/// # Errors
/// The cursor is on a field, module name or other location without an
/// editable binding.
pub fn selected(
    analysis: &crate::analysis::Analysis,
    offset: usize,
) -> Result<(Symbol, String), &'static str> {
    let reference = reference_at(analysis, offset, None);
    selected_with_entry(analysis, offset, reference.as_deref())
        .map_err(|(_, reason)| reason)
}

pub(crate) fn qualifiers<'a>(
    text: &str,
    resolved: &'a Resolved,
) -> BTreeMap<usize, &'a Origin> {
    resolved
        .references
        .iter()
        .filter_map(|reference| {
            let Target::Module(origin) = &reference.target else {
                return None;
            };
            let end = reference.span.end;
            (text.as_bytes().get(end) == Some(&b'.'))
                .then_some((end + 1, origin))
        })
        .collect()
}

/// A dotted segment is normally recorded as a value between two dots.
/// For `m.T.member.field` the expression names a type member, with one
/// further field. Count back over that tail to find the actual type name.
pub(crate) fn member_types<'a>(
    syntax: &'a ast::Module,
    resolved: &'a Resolved,
) -> impl Iterator<Item = (Span, &'a str, &'a Target)> {
    resolved.expressions().filter_map(|(id, target)| {
        let (head, tail) = if let Target::Members { head, members } = target {
            (head.as_ref(), members.len())
        } else {
            (target, 0)
        };
        let Target::TypeMember { ty, .. } = head else {
            return None;
        };
        // A script can export a local alias for a type from the host.
        if !matches!(ty.as_ref(), Target::Type { .. }) {
            return None;
        }
        let (ast::ExprKind::Name(name) | ast::ExprKind::Instance { name, .. }) =
            &syntax.expr(id)?.kind
        else {
            return None;
        };
        let index = name.segments.len().checked_sub(2 + tail)?;
        if index == 0 {
            // An unqualified type already has its exact local binding.
            return None;
        }
        let spelling = name.segments[index].as_str();
        let start = name.span.start
            + name.segments[..index]
                .iter()
                .map(|part| part.len() + 1)
                .sum::<usize>();
        let span = Span {
            start,
            end: start + spelling.len(),
        };
        Some((span, spelling, ty.as_ref()))
    })
}

/// The type and a constructor exported under the same spelling can
/// have different aliases. A public import may also pass an alias on.
pub(crate) fn type_aliases(
    origin: &Origin,
    resolved: &Resolved,
) -> BTreeMap<String, Alias> {
    let aliases: BTreeMap<_, _> = resolved
        .references
        .iter()
        .filter_map(|r| {
            let alias = r.alias.as_ref()?;
            matches!(r.target, Target::Type { .. }).then_some((r.span, alias))
        })
        .collect();
    resolved
        .exports
        .iter()
        .filter_map(|export| {
            let Target::Type { .. } = export.target else {
                return None;
            };
            let mut alias = (*aliases.get(&export.span)?).clone();
            if alias.origin == Origin::This {
                alias.origin = origin.clone();
            }
            Some((export.name.clone(), alias))
        })
        .collect()
}

pub(crate) fn reference_at<'a>(
    analysis: &'a Analysis,
    offset: usize,
    host: Option<&Host>,
) -> Option<Cow<'a, Reference>> {
    let Some((span, spelling, ty)) =
        member_types(&analysis.module, &analysis.resolved)
            .find(|(span, _, _)| span.start <= offset && offset <= span.end)
    else {
        return analysis.reference_at(offset).map(Cow::Borrowed);
    };
    let alias = analysis.resolved.references.iter().find_map(|reference| {
        let Target::Module(origin @ Origin::File(stem)) = &reference.target
        else {
            return None;
        };
        if reference.span.end + 1 != span.start
            || crate::origin(ty) == Some(origin)
        {
            return None;
        }
        if host.is_none() && matches!(crate::origin(ty), Some(Origin::Host(_)))
        {
            return None;
        }
        let index =
            analysis.files.iter().position(|file| &file.stem == stem)?;
        let module = host.map_or_else(
            || analysis.file_resolved(&Host::default(), index),
            |host| analysis.file_resolved(host, index),
        );
        type_aliases(origin, &module).remove(spelling)
    });
    Some(Cow::Owned(Reference {
        span,
        target: ty.clone(),
        alias,
    }))
}

pub(crate) fn selected_with_entry(
    analysis: &crate::analysis::Analysis,
    offset: usize,
    reference: Option<&Reference>,
) -> Selection<(Symbol, String)> {
    if let Some(refusal) = field_label_at(analysis, offset) {
        return Err(refusal);
    }
    if let Some(reference) = reference {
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

/// A record has one declaration in two namespaces. An explicitly named
/// constructor has a declaration of its own. Navigation also lists
/// same-named constructors when looking up a type's references.
#[derive(Clone, Copy)]
pub(crate) enum Matching {
    Exact,
    Record,
    References,
}

/// Name segments recorded in one resolution, preserving explicit aliases.
///
/// This list alone can give a constructor or no segment for the type
/// in `lib.Light.answer`. Editor rename also reads the expression.
///
/// For an imported type, use [`crate::analysis::Analysis::rename_references`]
/// to check its constructor against the declaration in the other file.
///
/// ```
/// use fipe_lsp::{actions::rename, analysis::Analysis, loader::Host};
/// let text = "type Light { Light, Dark }\np: Light = Light\n";
/// let analysis = Analysis::new(text, None, &Host::default(), &|_| None);
/// let (ty, _) = rename::selected(&analysis, 5).unwrap();
/// let start = text.find(": Light").unwrap() + 2;
/// assert_eq!(rename::sites(&analysis.resolved, &ty), [(start, start + 5)]);
/// ```
#[must_use]
pub fn sites(
    resolved: &resolve::Resolved,
    symbol: &Symbol,
) -> Vec<(usize, usize)> {
    let matching = if symbol.origin() == Some(&Origin::This) {
        declared(resolved, symbol)
    } else {
        Matching::References
    };
    matching_sites(resolved, symbol, matching)
}

pub(crate) fn declared(owner: &resolve::Resolved, symbol: &Symbol) -> Matching {
    let name = match symbol {
        Symbol::Target(Target::Type { name, .. }) => name,
        Symbol::Target(Target::Constructor { ty, name, .. }) if ty == name => {
            name
        }
        Symbol::Target(_) | Symbol::Alias(_) => return Matching::Exact,
    };
    let ty = Target::Type {
        origin: Origin::This,
        name: name.clone(),
    };
    let constructor = Target::Constructor {
        origin: Origin::This,
        ty: name.clone(),
        name: name.clone(),
    };
    if owner
        .site(&ty)
        .is_some_and(|site| owner.site(&constructor) == Some(site))
    {
        Matching::Record
    } else {
        Matching::Exact
    }
}

pub(crate) fn matching_sites(
    resolved: &resolve::Resolved,
    symbol: &Symbol,
    matching: Matching,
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
                    && (same(&reference.target, target, matching)
                        || local.as_ref() == Some(&reference.target))
            }
        };
        let span = (reference.span.start, reference.span.end);
        if matches {
            found.insert(span);
        }
    }
    found.into_iter().collect()
}

fn same(found: &Target, target: &Target, matching: Matching) -> bool {
    let constructor_of = |value: &Target, ty: &Target| {
        matches!((value, ty),
            (Target::Constructor { origin, ty, name }, Target::Type { origin: wanted, name: declared })
                if origin == wanted && ty == declared && name == declared)
    };
    found == target
        || match matching {
            Matching::Exact => false,
            Matching::Record => {
                constructor_of(found, target) || constructor_of(target, found)
            }
            Matching::References => constructor_of(found, target),
        }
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
