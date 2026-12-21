//! One member of a source as the interface records it: its kind and name,
//! the original span, and the declaration text without written bodies.
use super::sources::Source;
use crate::{
    ast::{
        Entry, ExprKind, ImplMember, Item, ItemKind, Member, Module,
        PatternKind,
    },
    documentation::Text,
    resolve::{last, named},
    token::Span,
};
use alloc::{format, string::String};
use core::ops::Range;
use fipe_base::artifact::MemberKind;

/// A member of one source, by the name it is declared under.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Local {
    Value(String),
    Type(String),
    Constructor { ty: String, name: String },
    Method { ty: String, name: String },
}

/// What the interface says of one member.
pub(super) struct Described {
    pub kind: MemberKind,
    pub name: String,
    pub public: bool,
    /// Bytes of the original source, from `pub` or the first word to the end.
    pub original: Range<usize>,
    /// The span of the declared name, which the checker's contracts cite.
    pub site: Option<Span>,
    /// The documentation lines as written, `""` when there are none.
    pub docs: String,
    /// The declaration without its written body; the whole binding when it
    /// has no written type.
    pub declaration: String,
    /// A value with no written type, whose body fixes its type.
    pub inferred: bool,
    /// Where the signature lies in `declaration`.
    pub signature: Range<usize>,
}

/// Everything about one member read off its syntax, as spans of the
/// original source.
struct Facts<'a> {
    kind: MemberKind,
    name: String,
    public: bool,
    site: Option<Span>,
    doc: Option<&'a Text>,
    /// The first byte of the member, `pub` included.
    begin: usize,
    /// The end of the whole member, written body included.
    end: usize,
    /// The end of the declaration, which keeps no written body.
    declared: usize,
    /// The signature, which lies in `begin..declared`.
    signature: Range<usize>,
    inferred: bool,
}

impl Facts<'_> {
    fn describe(self, source: &Source<'_>) -> Option<Described> {
        let declaration = source.text.get(self.begin..self.declared)?;
        let start = self.signature.start.checked_sub(self.begin)?;
        let end = self.signature.end.checked_sub(self.begin)?;
        Some(Described {
            kind: self.kind,
            name: format!("{}.{}", source.name, self.name),
            public: self.public,
            original: self.begin..self.end,
            site: self.site,
            docs: docs(source.text, self.doc),
            declaration: String::from(declaration),
            inferred: self.inferred,
            signature: start..end,
        })
    }
}

/// The member of `source` named `local`, if it is declared there.
pub(super) fn describe(
    source: &Source<'_>,
    local: &Local,
) -> Option<Described> {
    let module = source.module?;
    module
        .entries
        .iter()
        .find_map(|entry| match (entry, local) {
            (Entry::Item(item), Local::Value(name)) => {
                declared_value(source, module, item, name)
            }
            (Entry::Line(id), Local::Value(name)) => {
                bound_value(source, module, *id, name)
            }
            (Entry::Item(item), Local::Type(name)) => {
                declared_type(source, item, name)
            }
            (Entry::Item(item), Local::Constructor { ty, name }) => {
                declared_constructor(source, item, ty, name)
            }
            (Entry::Item(item), Local::Method { ty, name }) => {
                declared_method(source, module, item, ty, name)
            }
            _ => None,
        })
}

/// The member whose declared name sits at `site`, for the places the
/// checker's contracts cite by span.
pub(super) fn locate(source: &Source<'_>, site: Span) -> Option<Local> {
    let module = source.module?;
    module.entries.iter().find_map(|entry| match entry {
        Entry::Item(Item {
            kind: ItemKind::Declare { name, .. },
            ..
        }) if name.span == site => Some(Local::Value(last(name))),
        Entry::Item(Item {
            kind:
                ItemKind::Impl {
                    target, members, ..
                },
            ..
        }) => members.iter().find_map(|member| match member {
            ImplMember::Named { name, .. } if name.span == site => {
                Some(Local::Method {
                    ty: named(module, *target)?,
                    name: last(name),
                })
            }
            _ => None,
        }),
        Entry::Line(id) => {
            let ExprKind::Bind { pattern, .. } = &module.expressions[id.0].kind
            else {
                return None;
            };
            let pattern = &module.patterns[pattern.0];
            match &pattern.kind {
                PatternKind::Name(name) if pattern.span == site => {
                    Some(Local::Value(last(name)))
                }
                _ => None,
            }
        }
        Entry::Item(_) => None,
    })
}

/// The start of `pub` before `start`, when the member is public.
fn begin(text: &str, start: usize, public: bool) -> usize {
    if !public {
        return start;
    }
    text.get(..start)
        .map(str::trim_end)
        .and_then(|head| head.strip_suffix("pub"))
        .map_or(start, str::len)
}

/// The documentation lines as written, from the start of the first line
/// to the end of the last.
fn docs(text: &str, doc: Option<&Text>) -> String {
    let (Some(first), Some(last)) = (
        doc.and_then(|d| d.lines.first()),
        doc.and_then(|d| d.lines.last()),
    ) else {
        return String::new();
    };
    let start = text
        .get(..first.source.start)
        .and_then(|head| head.rfind('\n'))
        .map_or(0, |at| at + 1);
    let end = text
        .get(last.source.end..)
        .and_then(|tail| tail.find('\n'))
        .map_or(text.len(), |at| last.source.end + at);
    text.get(start..end).map(String::from).unwrap_or_default()
}

fn declared_value(
    source: &Source<'_>,
    module: &Module,
    item: &Item,
    wanted: &str,
) -> Option<Described> {
    let ItemKind::Declare { name, ty } = &item.kind else {
        return None;
    };
    if last(name) != wanted {
        return None;
    }
    let begin = begin(source.text, item.span.start, item.public);
    let signature = module.types[ty.0].span;
    Facts {
        kind: MemberKind::Value,
        name: last(name),
        public: item.public,
        site: Some(name.span),
        doc: item.doc.as_ref(),
        begin,
        end: item.span.end,
        declared: item.span.end,
        signature: signature.start..signature.end,
        inferred: false,
    }
    .describe(source)
}

fn bound_value(
    source: &Source<'_>,
    module: &Module,
    id: crate::ast::ExprId,
    wanted: &str,
) -> Option<Described> {
    let expression = &module.expressions[id.0];
    let ExprKind::Bind {
        doc,
        public,
        pattern,
        annotation,
        ..
    } = &expression.kind
    else {
        return None;
    };
    let pattern = &module.patterns[pattern.0];
    let PatternKind::Name(name) = &pattern.kind else {
        return None;
    };
    if last(name) != wanted {
        return None;
    }
    let begin = begin(source.text, expression.span.start, *public);
    // Without a written type the signature is the name alone and the body
    // stays in the declaration, since it is what fixes the type.
    let signature =
        annotation.map_or(pattern.span, |ty| module.types[ty.0].span);
    Facts {
        kind: MemberKind::Value,
        name: last(name),
        public: *public,
        site: Some(pattern.span),
        doc: doc.as_ref(),
        begin,
        end: expression.span.end,
        declared: if annotation.is_some() {
            signature.end
        } else {
            expression.span.end
        },
        signature: signature.start..signature.end,
        inferred: annotation.is_none(),
    }
    .describe(source)
}

fn declared_type(
    source: &Source<'_>,
    item: &Item,
    wanted: &str,
) -> Option<Described> {
    let ItemKind::Type { resource, name, .. } = &item.kind else {
        return None;
    };
    if last(name) != wanted {
        return None;
    }
    let begin = begin(source.text, item.span.start, item.public);
    let kind = if *resource {
        MemberKind::ResourceType
    } else {
        MemberKind::Type
    };
    Facts {
        kind,
        name: last(name),
        public: item.public,
        site: None,
        doc: item.doc.as_ref(),
        begin,
        end: item.span.end,
        declared: item.span.end,
        signature: begin..item.span.end,
        inferred: false,
    }
    .describe(source)
}

fn declared_constructor(
    source: &Source<'_>,
    item: &Item,
    ty: &str,
    wanted: &str,
) -> Option<Described> {
    let ItemKind::Type { name, members, .. } = &item.kind else {
        return None;
    };
    if last(name) != ty {
        return None;
    }
    let written = members.iter().flatten().find_map(|member| match member {
        Member::Constructor {
            name, span, doc, ..
        } if last(name) == wanted => Some((*span, doc.as_ref())),
        _ => None,
    });
    let (span, doc, begin) = match written {
        Some((span, doc)) => (span, doc, span.start),
        None if wanted == ty => {
            let begin = begin(source.text, item.span.start, item.public);
            (item.span, item.doc.as_ref(), begin)
        }
        None => return None,
    };
    Facts {
        kind: MemberKind::Constructor,
        name: String::from(wanted),
        public: item.public,
        site: None,
        doc,
        begin,
        end: span.end,
        declared: span.end,
        signature: begin..span.end,
        inferred: false,
    }
    .describe(source)
}

fn declared_method(
    source: &Source<'_>,
    module: &Module,
    item: &Item,
    ty: &str,
    wanted: &str,
) -> Option<Described> {
    let ItemKind::Impl {
        target,
        claim,
        members,
    } = &item.kind
    else {
        return None;
    };
    if named(module, *target)? != ty {
        return None;
    }
    let (member, public, doc, annotation, span) =
        members.iter().find_map(|member| match member {
            ImplMember::Named {
                doc,
                public,
                name,
                annotation,
                span,
                ..
            } if last(name) == wanted => {
                Some((name, *public, doc, annotation, *span))
            }
            _ => None,
        })?;
    let text = source.text;
    let header = |span: Span| text.get(span.start..span.end);
    let target_text = header(module.types[target.0].span)?;
    let claim_text = match claim {
        Some(claim) => format!(": {}", header(module.types[claim.0].span)?),
        None => String::new(),
    };
    let signature =
        annotation.map_or(member.span, |ty| module.types[ty.0].span);
    // Without a written type the whole member stays, as for a binding.
    let declared_end = if annotation.is_some() {
        signature.end
    } else {
        span.end
    };
    let written = text.get(span.start..declared_end)?;
    let prefix = format!("impl {target_text}{claim_text} {{ ");
    let start = prefix.len() + signature.start.checked_sub(span.start)?;
    let end = start + signature.end - signature.start;
    Some(Described {
        kind: MemberKind::Method,
        name: format!("{}.{ty}.{wanted}", source.name),
        public: public || claim.is_some(),
        original: span.start..span.end,
        site: Some(member.span),
        docs: docs(text, doc.as_ref()),
        declaration: format!("{prefix}{written} }}"),
        inferred: annotation.is_none(),
        signature: start..end,
    })
}
