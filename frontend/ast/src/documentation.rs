//! Documentation entries, fenced examples and symbol links; other Markdown stays opaque.

use crate::token::Span;
use alloc::{collections::BTreeMap, vec::Vec};

mod logical;
mod owners;
#[doc(hidden)]
pub use logical::{definition_parts, labels};
pub use logical::{Issue, IssueReason, LogicalBlock, Parameter};
mod header;
pub use crate::ast::documentation::{
    Line, ParameterDocumentation, ParameterStyle, ParameterTarget, Text,
};
#[doc(hidden)]
pub use header::header;
mod source;
pub use source::Block;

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
    read(text, true, true)
}

/// Read one already-owned Markdown body without interpreting parameter heads.
#[must_use]
pub fn parse_body(text: &str) -> Document<'_> {
    read(text, false, true)
}

fn read(text: &str, structural: bool, content: bool) -> Document<'_> {
    let mut document = Document::default();
    let mut offset = 0;
    let mut fence = None;
    let mut continuation: Option<(usize, usize)> = None;
    let mut prose_start = None;
    let mut code = Vec::new();
    for physical in text.split_inclusive('\n') {
        let line = physical.trim_end_matches(['\r', '\n']);
        let end = offset + line.len();
        let next = offset + physical.len();
        // Explicit continuation quotes the complete suffix, including heads.
        let quoted =
            structural && continuation.is_some() && line.starts_with("  \\ ");
        let prose = unindent(line);
        let opening = prose.and_then(opens);
        if fence.is_none() && is_prose(line) {
            if prose_start.is_none() {
                let length = text[offset..]
                    .split_inclusive('\n')
                    .take_while(|line| {
                        is_prose(line.trim_end_matches(['\r', '\n']))
                    })
                    .map(str::len)
                    .sum::<usize>();
                let prose = &text[offset..offset + length];
                if content {
                    code.extend(links(prose, offset, &mut document.links));
                } else {
                    let bytes = prose.as_bytes();
                    let (_, spans) = markdown_links(bytes, &code_spans(bytes));
                    code.extend(spans.into_iter().map(|span| Span {
                        start: offset + span.start,
                        end: offset + span.end,
                    }));
                }
                prose_start = Some(offset);
            }
        } else {
            prose_start = None;
        }
        let index = code.partition_point(|span| span.start <= offset);
        let literal = index > 0 && offset < code[index - 1].end;
        if let Some((marker, length, index)) = fence {
            if prose.is_some_and(|line| closes(line, marker, length)) {
                if content {
                    let example: &mut Example<'_> =
                        &mut document.examples[index];
                    example.code_span.end = offset;
                    example.code = &text[example.code_span.start..offset];
                    example.span.end = next;
                    example.closed = true;
                }
                fence = None;
            }
        } else if quoted {
            let (index, start) = continuation.unwrap();
            document.entries[index].span.end = end;
            document.entries[index].description = &text[start..end];
        } else if let Some((marker, length, info)) = opening {
            continuation = None;
            fence = Some((marker, length, document.examples.len()));
            if content {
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
            }
        } else if let Some((kind, description)) =
            prose.filter(|_| structural && !literal).and_then(head)
        {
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
    document
}

fn is_prose(line: &str) -> bool {
    unindent(line).is_some_and(|line| {
        !line.is_empty() && !line.starts_with('>') && opens(line).is_none()
    })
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

#[doc(hidden)]
#[must_use]
pub fn head(line: &str) -> Option<(Kind<'_>, &str)> {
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

fn links<'a>(
    text: &'a str,
    offset: usize,
    found: &mut Vec<Link<'a>>,
) -> Vec<Span> {
    let bytes = text.as_bytes();
    let candidates = code_spans(bytes);
    let (markdown, code) = markdown_links(bytes, &candidates);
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
        let index = code.partition_point(|span| span.start <= at);
        if index > 0 && at < code[index - 1].end {
            at = code[index - 1].end;
        } else {
            // Byte scanning preserves ASCII marker positions around UTF-8 prose.
            at += text[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    code.into_iter()
        .map(|span| Span {
            start: offset + span.start,
            end: offset + span.end,
        })
        .collect()
}

// Index matching backtick runs once, including escaped runs that can close code.
#[doc(hidden)]
#[must_use]
pub fn code_spans(bytes: &[u8]) -> Vec<Span> {
    let mut runs = Vec::new();
    let mut at = 0;
    let mut escaped = false;
    while at < bytes.len() {
        if bytes[at] == b'`' {
            let start = at;
            while bytes.get(at) == Some(&b'`') {
                at += 1;
            }
            runs.push((start, at, escaped));
            escaped = false;
        } else {
            escaped = bytes[at] == b'\\' && !escaped;
            at += 1;
        }
    }
    let mut next = alloc::vec![None; runs.len()];
    let mut lengths = BTreeMap::new();
    for (index, &(start, end, _)) in runs.iter().enumerate().rev() {
        next[index] = lengths.insert(end - start, index);
    }
    let mut spans = Vec::new();
    for (index, &(start, _, escaped)) in runs.iter().enumerate() {
        if !escaped {
            if let Some(close) = next[index] {
                spans.push(Span {
                    start,
                    end: runs[close].1,
                });
            }
        }
    }
    spans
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

#[doc(hidden)]
#[must_use]
pub fn markdown_links(
    bytes: &[u8],
    candidates: &[Span],
) -> (Vec<(usize, usize)>, Vec<Span>) {
    // Index once so unmatched bracket runs do not cause quadratic rescanning.
    let mut stack = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut code = Vec::new();
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        let destination =
            stack.last().is_some_and(|(_, _, destination)| *destination);
        // Destinations treat backticks literally; labels and prose admit code spans.
        if !destination {
            if let Ok(index) =
                candidates.binary_search_by_key(&at, |span| span.start)
            {
                code.push(candidates[index]);
                at = candidates[index].end;
                continue;
            }
        }
        if *byte == b'\\' {
            at += 2;
            continue;
        }
        let parentheses =
            stack.last().is_some_and(|(open, _, _)| *open == b'(');
        let follows_label = at > 0
            && bytes[at - 1] == b']'
            && pairs.last().is_some_and(|pair| pair.1 == at);
        // Parentheses delimit destinations; brackets inside them are literal.
        match (*byte, parentheses) {
            (b'[', false) => {
                stack.push((*byte, at, destination || follows_label));
            }
            (b'(', _) if parentheses || follows_label => {
                stack.push((*byte, at, true));
            }
            (b']', false) | (b')', true) => {
                if let Some((_, start, _)) = stack.pop() {
                    pairs.push((start, at + 1));
                }
            }
            _ => {}
        }
        at += 1;
    }
    pairs.sort_unstable_by_key(|pair| pair.0);
    let markdown = pairs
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
        .collect();
    (markdown, code)
}
