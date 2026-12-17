//! The native unit codec used by the `fipe-native build` command.

#![forbid(unsafe_code)]

pub mod codec;

use std::{ffi::OsStr, fmt};

/// Display one build argument on one line.
///
/// Keep printable UTF-8 text. Double backslashes and show controls
/// and line separators as escapes. Write each byte outside UTF-8 as
/// `\xNN`. Use single quotes around an empty argument or one containing
/// a space or apostrophe, and write an apostrophe as `\'`.
///
/// ```
/// use fipe_native::display_argument;
/// use std::ffi::OsStr;
/// assert_eq!(display_argument(OsStr::new("a\nb")).to_string(), r"a\nb");
/// assert_eq!(display_argument(OsStr::new(r"a\nb")).to_string(), r"a\\nb");
/// let name = OsStr::new("Sam's café");
/// assert_eq!(display_argument(name).to_string(), r"'Sam\'s café'");
/// ```
#[must_use]
pub fn display_argument(arg: &OsStr) -> impl fmt::Display + '_ {
    use fmt::Write as _;

    let bytes = arg.as_encoded_bytes();
    let quote =
        bytes.is_empty() || bytes.contains(&b' ') || bytes.contains(&b'\'');
    fmt::from_fn(move |f| {
        if quote {
            f.write_char('\'')?;
        }
        for chunk in bytes.utf8_chunks() {
            for ch in chunk.valid().chars() {
                if ch.is_control()
                    || matches!(ch, '\\' | '\'' | '\u{2028}' | '\u{2029}')
                {
                    write!(f, "{}", ch.escape_default())?;
                } else {
                    f.write_char(ch)?;
                }
            }
            for byte in chunk.invalid() {
                write!(f, "\\x{byte:02x}")?;
            }
        }
        if quote {
            f.write_char('\'')?;
        }
        Ok(())
    })
}
