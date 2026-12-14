//! Prose, examples and parameter entries above a definition.
use super::{code, line_start, rows, spelling, Edit, Site};
use crate::{
    ast::Module,
    documentation::{self, LogicalBlock, ParameterStyle, Text},
    format::{layout, Options, SignatureStyle},
    lex::Lexed,
    token::{Keyword, Kind, Span, Token},
};
use alloc::{
    string::{String, ToString},
    vec::Vec,
};

pub(super) fn definition(
    text: &str,
    lexed: &Lexed,
    module: &Module,
    site: &Site<'_>,
    parameters: &[&LogicalBlock<'_>],
    options: Options,
    edits: &mut Vec<Edit>,
) -> Option<()> {
    let style = options.docs?;
    let mut parent = if options.signature == SignatureStyle::Shared
        && style != ParameterStyle::Entries
    {
        promoted_parent(module, site)
    } else {
        site.definition.and_then(|definition| {
            let parts: Vec<_> = documentation::definition_parts(definition)
                .into_iter()
                .filter_map(|(parameter, text)| {
                    parameter.is_none().then_some(text.text.clone())
                })
                .collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        })
    };
    if style == ParameterStyle::Entries {
        let entries = parameters
            .iter()
            .map(|block| {
                let name = spelling(module, block, style)?;
                let mut lines = block.text.split('\n');
                let mut entry =
                    alloc::format!("- {name}: {}", lines.next().unwrap());
                for line in lines {
                    entry.push_str("\n  \\ ");
                    entry.push_str(line);
                }
                Some(entry)
            })
            .collect::<Option<Vec<_>>>()?
            .join("\n");
        if let Some(parent) = &mut parent {
            parent.push('\n');
            parent.push_str(&entries);
        } else {
            parent = Some(entries);
        }
    }
    if let Some(raw) = site.definition {
        let span = definition_span(text, lexed, raw, parent.is_none())?;
        let indent = layout::column(text, span.start);
        let replacement =
            parent.map_or_else(String::new, |body| rows(&body, indent));
        edits.push((span, replacement, Vec::new()));
    } else if let Some(parent) = parent {
        let start = if site.constructor {
            edits
                .iter()
                .map(|edit| edit.0.start)
                .min()
                .unwrap_or(site.owner.start)
        } else {
            declaration_start(lexed, site.owner.start)
        };
        let line = line_start(text, start);
        let prefix = &text[line..start];
        let own_row = prefix.trim_matches('\u{feff}').trim().is_empty();
        let indent = if own_row {
            layout::column(text, start)
        } else {
            4
        };
        let mut replacement = String::new();
        if !own_row {
            replacement.push('\n');
            replacement.push_str(&" ".repeat(indent));
        }
        let first_code = !lexed
            .tokens
            .iter()
            .any(|token| code(token) && token.span.start < start);
        if first_code && module.doc.is_none() {
            replacement.push_str("##\n\n");
            replacement.push_str(&" ".repeat(indent));
        }
        replacement.push_str(&rows(&parent, indent));
        replacement.push('\n');
        replacement.push_str(&" ".repeat(indent));
        edits.push((Span { start, end: start }, replacement, Vec::new()));
    }
    Some(())
}

fn promoted_parent(module: &Module, site: &Site<'_>) -> Option<String> {
    let parts: Vec<_> = module
        .logical_documentation_blocks()
        .into_iter()
        .filter(|block| block.owner == Some(site.owner))
        .filter_map(|block| {
            let text = if block.parameter.is_none() {
                block.text.to_string()
            } else {
                documentation::parse_body(&block.text)
                    .examples
                    .iter()
                    .map(|example| {
                        block.text[example.span.start..example.span.end]
                            .trim_end_matches('\n')
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            (!text.is_empty()).then_some(text)
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn definition_span(
    text: &str,
    lexed: &Lexed,
    raw: &Text,
    removing: bool,
) -> Option<Span> {
    let first = doc_token(lexed, raw.lines.first()?.source)?;
    let last = doc_token(lexed, raw.lines.last()?.source)?;
    let mut span = Span {
        start: first.span.start,
        end: last.span.end,
    };
    if removing {
        let start = line_start(text, span.start);
        if text[start..span.start].trim().is_empty() {
            span.start = start;
        }
        // Delete the removed row's terminator, not an outside blank boundary.
        if text.as_bytes().get(span.end) == Some(&b'\n') {
            span.end += 1;
        }
    }
    Some(span)
}

fn doc_token(lexed: &Lexed, source: Span) -> Option<&Token> {
    let index = lexed
        .tokens
        .partition_point(|token| token.span.start <= source.start);
    lexed.tokens[..index].iter().rev().find(|token| {
        matches!(token.kind, Kind::Doc(_)) && source.end <= token.span.end
    })
}

fn declaration_start(lexed: &Lexed, start: usize) -> usize {
    let before = lexed
        .tokens
        .partition_point(|token| token.span.end <= start);
    lexed.tokens[..before]
        .iter()
        .rev()
        .find(|token| code(token) && token.span.end <= start)
        .filter(|token| token.kind == Kind::Kw(Keyword::Pub))
        .map_or(start, |token| token.span.start)
}
