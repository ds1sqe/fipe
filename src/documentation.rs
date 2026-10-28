//! Documentation entries, fenced examples and symbol links; other Markdown stays opaque.

use crate::token::Span;
use alloc::vec::Vec;

mod owners;
mod source;
pub use source::{Block, Line, Text};

/// Documentation structure, borrowing the parser's normalized documentation text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document<'a> {
    pub entries: Vec<Entry<'a>>,
    pub examples: Vec<Example<'a>>,
    pub links: Vec<Link<'a>>,
}

/// A symbol link written as `` [`name`] ``; resolution belongs to the code's scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link<'a> {
    pub target: &'a str,
    pub span: Span,
}

/// A parameter or return description outside code fences and indented code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    pub kind: Kind<'a>,
    /// The complete entry's byte range in the documentation text.
    pub span: Span,
    /// Markdown after the head, including any indented continuation lines.
    pub description: &'a str,
}

/// The concise documentation heads, independent of signature layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind<'a> {
    Parameter(&'a str),
    Return,
}

/// One fenced code block, with byte ranges relative to documentation text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Example<'a> {
    pub info: &'a str,
    pub code: &'a str,
    pub span: Span,
    pub code_span: Span,
    /// An unclosed fence is retained for rendering and explicit runner diagnostics.
    pub closed: bool,
}

impl Example<'_> {
    /// Only the exact two-word `fipe test` info string requests execution.
    #[must_use]
    pub fn is_test(&self) -> bool {
        self.info.split_whitespace().eq(["fipe", "test"])
    }
}

/// Read structural heads, fences and symbol links without executing code or resolving names.
///
/// Heads and fences admit up to three leading spaces. Four spaces or a tab
/// denote literal code. Quotes and other list markers do not introduce heads.
/// Descriptions may continue on lines indented by two or three spaces.
#[must_use]
pub fn parse(text: &str) -> Document<'_> {
    let mut document = Document::default();
    let mut offset = 0;
    let mut fence = None;
    let mut continuation: Option<(usize, usize)> = None;
    let mut prose_start = None;
    for physical in text.split_inclusive('\n') {
        let line = physical.trim_end_matches(['\r', '\n']);
        let end = offset + line.len();
        let next = offset + physical.len();
        let prose = unindent(line);
        let opening = prose.and_then(opens);
        if fence.is_none()
            && opening.is_none()
            && prose
                .is_some_and(|line| !line.starts_with('>') && !line.is_empty())
        {
            prose_start.get_or_insert(offset);
        } else if let Some(start) = prose_start.take() {
            links(&text[start..offset], start, &mut document.links);
        }
        if let Some((marker, length, index)) = fence {
            if prose.is_some_and(|line| closes(line, marker, length)) {
                let example: &mut Example<'_> = &mut document.examples[index];
                example.code_span.end = offset;
                example.code = &text[example.code_span.start..offset];
                example.span.end = next;
                example.closed = true;
                fence = None;
            }
        } else if let Some((marker, length, info)) = opening {
            continuation = None;
            fence = Some((marker, length, document.examples.len()));
            document.examples.push(Example {
                info,
                code: &text[next..],
                span: Span {
                    start: offset,
                    end: text.len(),
                },
                code_span: Span {
                    start: next,
                    end: text.len(),
                },
                closed: false,
            });
        } else if let Some((kind, description)) = prose.and_then(head) {
            let index = document.entries.len();
            continuation = Some((index, end - description.len()));
            document.entries.push(Entry {
                kind,
                span: Span { start: offset, end },
                description,
            });
        } else if let Some((index, start)) = continuation {
            if prose.is_some()
                && line.starts_with("  ")
                && !line.trim().is_empty()
            {
                document.entries[index].span.end = end;
                document.entries[index].description = &text[start..end];
            } else if !line.trim().is_empty() {
                continuation = None;
            }
        }
        offset = next;
    }
    if let Some(start) = prose_start {
        links(&text[start..], start, &mut document.links);
    }
    document
}

fn unindent(line: &str) -> Option<&str> {
    let prose = line.trim_start_matches(' ');
    (line.len() - prose.len() <= 3 && !prose.starts_with('\t')).then_some(prose)
}

fn opens(line: &str) -> Option<(u8, usize, &str)> {
    let marker = *line.as_bytes().first()?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let length = line.bytes().take_while(|byte| *byte == marker).count();
    let info = line.get(length..)?.trim();
    (length >= 3 && (marker != b'`' || !info.contains('`')))
        .then_some((marker, length, info))
}

fn closes(line: &str, marker: u8, length: usize) -> bool {
    let count = line.bytes().take_while(|byte| *byte == marker).count();
    count >= length && line[count..].trim().is_empty()
}

fn head(line: &str) -> Option<(Kind<'_>, &str)> {
    if let Some(description) = line.strip_prefix("->") {
        return description_body(description).map(|body| (Kind::Return, body));
    }
    let (name, description) = line.strip_prefix("- ")?.split_once(':')?;
    let mut chars = name.chars();
    let first = chars.next()?;
    if !(first.is_ascii_lowercase() || first == '_')
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    description_body(description).map(|body| (Kind::Parameter(name), body))
}

fn description_body(text: &str) -> Option<&str> {
    if text.is_empty() {
        Some(text)
    } else {
        text.strip_prefix(' ')
    }
}

fn links<'a>(text: &'a str, offset: usize, found: &mut Vec<Link<'a>>) {
    let bytes = text.as_bytes();
    let markdown = markdown_links(bytes);
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\' {
            at += 1;
            at += text[at..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if bytes[at] == b'[' {
            if let Ok(index) = markdown.binary_search_by_key(&at, |pair| pair.0)
            {
                at = markdown[index].1;
                continue;
            }
        }
        if text[at..].starts_with("[`") && (at == 0 || bytes[at - 1] != b'!') {
            let start = at + 2;
            if let Some(length) = text[start..].find('`') {
                let close = start + length;
                let end = close + 2;
                let target = &text[start..close];
                if bytes.get(close + 1) == Some(&b']')
                    && !matches!(bytes.get(end), Some(b'(' | b'['))
                    && symbol_name(target)
                {
                    found.push(Link {
                        target,
                        span: Span {
                            start: offset + at,
                            end: offset + end,
                        },
                    });
                    at = end;
                    continue;
                }
            }
        }
        if bytes[at] == b'`' {
            let count =
                bytes[at..].iter().take_while(|byte| **byte == b'`').count();
            at += count;
            let mut close = at;
            while close < bytes.len() {
                if bytes[close] != b'`' {
                    close += 1;
                    continue;
                }
                let run = bytes[close..]
                    .iter()
                    .take_while(|byte| **byte == b'`')
                    .count();
                close += run;
                if run == count {
                    at = close;
                    break;
                }
            }
        } else {
            // Byte scanning preserves ASCII marker positions around UTF-8 prose.
            at += text[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
}

fn symbol_name(name: &str) -> bool {
    name.split('.').all(|part| {
        let mut bytes = part.bytes();
        bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

fn markdown_links(bytes: &[u8]) -> Vec<(usize, usize)> {
    // Index once so unmatched bracket runs do not cause quadratic rescanning.
    let mut stack = Vec::new();
    let mut pairs = Vec::new();
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        if *byte == b'\\' {
            at += 2;
            continue;
        }
        match byte {
            b'[' | b'(' => stack.push((*byte, at)),
            b']' | b')' => {
                if let Some((open, start)) = stack.pop() {
                    if matches!((open, byte), (b'[', b']') | (b'(', b')')) {
                        pairs.push((start, at + 1));
                    } else {
                        stack.clear();
                    }
                }
            }
            _ => {}
        }
        at += 1;
    }
    pairs.sort_unstable_by_key(|pair| pair.0);
    pairs
        .iter()
        .filter_map(|(start, end)| {
            if bytes[*start] != b'['
                || !matches!(bytes.get(*end), Some(b'[' | b'('))
            {
                return None;
            }
            let destination =
                pairs.binary_search_by_key(end, |pair| pair.0).ok()?;
            Some((*start, pairs[destination].1))
        })
        .collect()
}
