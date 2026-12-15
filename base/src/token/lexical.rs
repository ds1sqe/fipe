#![deny(clippy::wildcard_enum_match_arm)]

use crate::error::{lex, Entry, Kind};
use core::fmt;

/// Stable diagnostic categories; hosts own presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    UnterminatedQuote,
    BadEscape,
    InvalidUtf8,
    Stray(char),
}

impl Reason {
    /// The catalogue entry shared by all instances of this reason.
    ///
    /// ```
    /// use fipe_base::token::lexical::Reason;
    /// assert_eq!(Reason::BadEscape.entry().code, "lex.bad-escape");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::UnterminatedQuote => &lex::UNTERMINATED_QUOTE,
            Self::BadEscape => &lex::BAD_ESCAPE,
            Self::InvalidUtf8 => &lex::INVALID_UTF8,
            Self::Stray(_) => &lex::STRAY,
        }
    }

    /// The diagnostic kind of this reason.
    ///
    /// ```
    /// use fipe_base::{error::Kind, token::lexical::Reason};
    /// assert_eq!(Reason::InvalidUtf8.kind(), Kind::Syntax);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnterminatedQuote => f.write_str("unterminated quote"),
            Self::BadEscape => f.write_str("invalid escape"),
            Self::InvalidUtf8 => f.write_str("string is not valid UTF-8"),
            Self::Stray(ch) => write!(f, "unexpected character {ch:?}"),
        }
    }
}

#[cfg(test)]
#[path = "lexical_tests.rs"]
mod tests;
