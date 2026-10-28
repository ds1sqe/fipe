use crate::token::Span;
use alloc::{string::String, vec::Vec};
use core::ops::Deref;

/// One normalized documentation line and its original content, excluding markers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: Span,
    pub source: Span,
}

/// Owned documentation text with byte mappings to its originating source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    pub text: String,
    pub lines: Vec<Line>,
}

/// Documentation attached to one syntax owner; the module has no owner span.
#[derive(Clone, Copy, Debug)]
pub struct Block<'a> {
    pub owner: Option<Span>,
    /// The owner's declared name or binding pattern, when it has one.
    pub name: Option<Span>,
    pub text: &'a Text,
}

impl Text {
    pub(crate) fn push_line(&mut self, value: &str, source: Span) {
        if !self.lines.is_empty() {
            self.text.push('\n');
        }
        let start = self.text.len();
        self.text.push_str(value);
        self.lines.push(Line {
            text: Span {
                start,
                end: self.text.len(),
            },
            source,
        });
    }

    pub(crate) fn slice(&self, span: Span) -> Self {
        let Some(value) = self.text.get(span.start..span.end) else {
            return Self::default();
        };
        let mut result = Self {
            text: String::from(value),
            lines: Vec::new(),
        };
        for line in &self.lines {
            if line.text.end < span.start || line.text.start > span.end {
                continue;
            }
            let start = line.text.start.max(span.start);
            let end = line.text.end.min(span.end);
            if start > end {
                continue;
            }
            let Some(source_start) = map_offset(line.text, line.source, start)
            else {
                continue;
            };
            let Some(source_end) = map_offset(line.text, line.source, end)
            else {
                continue;
            };
            if self.text.get(start..end).is_none() {
                continue;
            }
            result.lines.push(Line {
                text: Span {
                    start: start - span.start,
                    end: end - span.start,
                },
                source: Span {
                    start: source_start,
                    end: source_end,
                },
            });
        }
        result
    }

    /// Map a normalized documentation range to its original source envelope.
    ///
    /// Multiline envelopes include intervening markers and line endings.
    /// Missing mappings or out-of-range inputs return `None`.
    #[must_use]
    pub fn source_span(&self, span: Span) -> Option<Span> {
        self.text.get(span.start..span.end)?;
        let source = Span {
            start: self.source_offset(span.start)?,
            end: self.source_offset(span.end)?,
        };
        (source.start <= source.end).then_some(source)
    }

    /// Map a documentation offset, including a line's end, to the original source.
    #[must_use]
    pub fn source_offset(&self, offset: usize) -> Option<usize> {
        if !self.text.is_char_boundary(offset) {
            return None;
        }
        let index =
            self.lines.partition_point(|line| line.text.start <= offset);
        let line = self.lines.get(index.checked_sub(1)?)?;
        self.text.get(line.text.start..line.text.end)?;
        map_offset(line.text, line.source, offset)
    }

    /// Map a source-content offset back to documentation text; markers have no mapping.
    #[must_use]
    pub fn text_offset(&self, offset: usize) -> Option<usize> {
        let index = self
            .lines
            .partition_point(|line| line.source.start <= offset);
        let line = self.lines.get(index.checked_sub(1)?)?;
        self.text.get(line.text.start..line.text.end)?;
        let text = map_offset(line.source, line.text, offset)?;
        self.text.is_char_boundary(text).then_some(text)
    }
}

fn map_offset(from: Span, to: Span, offset: usize) -> Option<usize> {
    let length = from.end.checked_sub(from.start)?;
    if to.end.checked_sub(to.start) != Some(length) {
        return None;
    }
    let delta = offset.checked_sub(from.start)?;
    if delta > length {
        return None;
    }
    to.start.checked_add(delta)
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self {
            text,
            lines: Vec::new(),
        }
    }
}
