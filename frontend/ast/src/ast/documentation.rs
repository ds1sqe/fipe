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

/// The spelling used to attach a header body, before checking actual parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParameterTarget {
    Named(String),
    Slot(usize),
}

/// The original parameter documentation presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterStyle {
    Entries,
    Staircase,
    StaircaseNamed,
    Beside,
}

/// A header body with original source mappings; invalid attachments retain text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParameterDocumentation {
    pub target: ParameterTarget,
    pub style: ParameterStyle,
    pub text: Text,
    pub span: Span,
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
