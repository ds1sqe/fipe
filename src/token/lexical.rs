use core::fmt;

/// Stable diagnostic categories; hosts own presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    UnterminatedQuote,
    BadEscape,
    InvalidUtf8,
    Stray(char),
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
