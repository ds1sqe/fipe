#![deny(clippy::wildcard_enum_match_arm)]
//! The error catalogue associates stable ids and codes with explanations.
//!
//! ```
//! use fipe_base::error;
//! let entry = error::find("LEX001").unwrap();
//! assert_eq!(entry.code, "lex.unterminated-quote");
//! ```

use core::fmt;

/// The information shared by every occurrence of a diagnostic.
///
/// ```
/// use fipe_base::error::{Entry, lex};
/// let entry: &Entry = &lex::BAD_ESCAPE;
/// assert_eq!(entry.id, "LEX002");
/// assert!(!entry.summary.is_empty());
/// assert!(!entry.why.is_empty());
/// assert!(!entry.fix.is_empty());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Three letters for the family and three digits starting at 001.
    pub id: &'static str,
    /// Stable dotted name used by tools.
    pub code: &'static str,
    pub kind: Kind,
    /// One line independent of the values at the error site.
    pub summary: &'static str,
    /// The rule the input broke.
    pub why: &'static str,
    /// How to correct the input.
    pub fix: &'static str,
}

impl Entry {
    /// The severity, id and code that precede a diagnostic's detail.
    /// Call style and documentation issues are warnings regardless of kind.
    ///
    /// ```
    /// use fipe_base::error::typ;
    /// assert_eq!(typ::MISMATCH.label().to_string(), "error[TYP004] type.mismatch");
    /// ```
    #[must_use]
    pub fn label(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| {
            let severity =
                if self.id.starts_with("WRN") || self.id.starts_with("DOC") {
                    "warning"
                } else {
                    "error"
                };
            write!(f, "{severity}[{}] {}", self.id, self.code)
        })
    }
}

/// Whether a character in one diagnostic field needs a visible escape.
/// Unicode line and paragraph separators can end a line even though
/// `char::is_control` excludes them.
///
/// ```
/// use fipe_base::error::needs_field_escape;
/// assert!(needs_field_escape('\n'));
/// assert!(needs_field_escape('\u{2028}'));
/// assert!(!needs_field_escape('é'));
/// ```
#[must_use]
pub const fn needs_field_escape(ch: char) -> bool {
    ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}')
}

/// Broad classification shared across diagnostic families.
///
/// ```
/// use fipe_base::error::{Kind, lex};
/// assert_eq!(lex::STRAY.kind, Kind::Syntax);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    Usage,
    Io,
    Syntax,
    Name,
    Type,
    Check,
    Limit,
    Refused,
    Fault,
    Corrupt,
    Defect,
}

/// The stable lowercase name used by tools.
///
/// ```
/// use fipe_base::error::Kind;
/// assert_eq!(Kind::Type.to_string(), "type");
/// ```
impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Usage => "usage",
            Self::Io => "io",
            Self::Syntax => "syntax",
            Self::Name => "name",
            Self::Type => "type",
            Self::Check => "check",
            Self::Limit => "limit",
            Self::Refused => "refused",
            Self::Fault => "fault",
            Self::Corrupt => "corrupt",
            Self::Defect => "defect",
        })
    }
}

macro_rules! catalogue {
    ($(
        $name:ident: $id:literal, $code:literal, $kind:ident,
        $summary:literal, $why:literal, $fix:literal;
    )+) => {
        use super::{Entry, Kind};

        $(
            #[doc = $summary]
            pub const $name: Entry = Entry {
                id: $id,
                code: $code,
                kind: Kind::$kind,
                summary: $summary,
                why: $why,
                fix: $fix,
            };
        )+

        /// All entries in this family in id order.
        pub const ALL: &[&Entry] = &[$(&$name),+];
    };
}

/// Lexical diagnostics.
///
/// ```
/// use fipe_base::error::lex;
/// assert_eq!(lex::ALL[0], &lex::UNTERMINATED_QUOTE);
/// assert!(lex::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod lex;

/// Syntax diagnostics.
///
/// ```
/// use fipe_base::error::syn;
/// assert_eq!(syn::ALL[0], &syn::INVALID_TOKEN_STREAM);
/// assert!(syn::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod syn;

/// Documentation diagnostics.
///
/// ```
/// use fipe_base::error::doc;
/// assert_eq!(doc::ALL[0], &doc::UNKNOWN_PARAMETER);
/// assert!(doc::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod doc;

/// Call style diagnostics.
///
/// ```
/// use fipe_base::error::wrn;
/// assert_eq!(wrn::ALL[0], &wrn::AMBIGUOUS_CALL);
/// assert!(wrn::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod wrn;

/// Compile-time evaluation diagnostics.
///
/// ```
/// use fipe_base::error::chk;
/// assert_eq!(chk::ALL[0], &chk::BUDGET);
/// assert!(chk::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod chk;

/// Name resolution diagnostics.
///
/// ```
/// use fipe_base::error::res;
/// assert_eq!(res::ALL[0], &res::DEFAULT_SCOPE);
/// assert!(res::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod res;

/// Type checking diagnostics.
///
/// ```
/// use fipe_base::error::typ;
/// assert_eq!(typ::ALL[0], &typ::SPOTS);
/// assert!(typ::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod typ;

/// Host declaration diagnostics.
///
/// ```
/// use fipe_base::error::dcl;
/// assert_eq!(dcl::ALL[0], &dcl::MODULE_NAME);
/// assert!(dcl::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod dcl;

/// Admission diagnostics.
///
/// ```
/// use fipe_base::error::adm;
/// assert_eq!(adm::ALL[0], &adm::INVALID_STATE);
/// assert!(adm::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod adm;

/// Run faults, host input and resource lookup diagnostics.
///
/// ```
/// use fipe_base::error::run;
/// assert_eq!(run::ALL[0], &run::BUDGET);
/// assert!(run::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod run;

/// Library source preparation diagnostics.
///
/// ```
/// use fipe_base::error::lib;
/// assert_eq!(lib::ALL[0], &lib::INVALID_NAME);
/// assert!(lib::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod lib;

/// Binary interface artifact diagnostics.
///
/// ```
/// use fipe_base::error::art;
/// assert_eq!(art::ALL[0], &art::WRONG_KIND);
/// assert!(art::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod art;

/// Host source, input, output, cache and argument diagnostics.
///
/// ```
/// use fipe_base::error::hst;
/// assert_eq!(hst::ALL[0], &hst::READ);
/// assert!(hst::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod hst;

/// Analysis source and input limit diagnostics.
///
/// ```
/// use fipe_base::error::ana;
/// assert_eq!(ana::ALL[0], &ana::INPUT);
/// assert!(ana::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod ana;

/// Interactive command, driver and platform diagnostics.
///
/// ```
/// use fipe_base::error::rep;
/// assert_eq!(rep::ALL[0], &rep::WRONG_REQUEST);
/// assert!(rep::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod rep;

/// Native code generation, startup and host pipe diagnostics.
///
/// ```
/// use fipe_base::error::nat;
/// assert_eq!(nat::ALL[0], &nat::SHORT);
/// assert!(nat::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod nat;

/// Command arguments and output diagnostics.
///
/// ```
/// use fipe_base::error::cli;
/// assert_eq!(cli::ALL[0], &cli::MISSING_COMMAND);
/// assert_eq!(cli::LSP_RENAME_EXTERNAL.id, "CLI147");
/// assert_eq!(cli::LSP_RENAME_EXTERNAL.code, "cli.lsp.rename-external");
/// assert_eq!(cli::LSP_RENAME_DISCARD.id, "CLI154");
/// assert_eq!(cli::LSP_RENAME_PATH.id, "CLI155");
/// assert_eq!(cli::LSP_RENAME_PATH.code, "cli.lsp.rename-path");
/// assert_eq!(cli::LSP_RENAME_IMPORT.id, "CLI156");
/// assert_eq!(cli::LSP_RENAME_IMPORT.code, "cli.lsp.rename-import");
/// assert_eq!(cli::LSP_RENAME_IMPORT.kind, fipe_base::error::Kind::Refused);
/// assert_eq!(cli::LSP_RENAME_SHORTHAND.id, "CLI157");
/// assert_eq!(cli::LSP_RENAME_SHORTHAND.code, "cli.lsp.rename-shorthand");
/// assert_eq!(cli::LSP_RENAME_SHORTHAND.kind, fipe_base::error::Kind::Refused);
/// assert!(cli::ALL.is_sorted_by_key(|entry| entry.id));
/// ```
pub mod cli;

/// All families, each in id order.
///
/// ```
/// use fipe_base::error;
/// assert!(error::families().contains(&error::lex::ALL));
/// ```
#[must_use]
pub const fn families() -> &'static [&'static [&'static Entry]] {
    &[
        lex::ALL,
        syn::ALL,
        doc::ALL,
        wrn::ALL,
        chk::ALL,
        res::ALL,
        typ::ALL,
        dcl::ALL,
        adm::ALL,
        run::ALL,
        lib::ALL,
        art::ALL,
        hst::ALL,
        ana::ALL,
        rep::ALL,
        nat::ALL,
        cli::ALL,
    ]
}

/// Look up an exact id or dotted code.
///
/// ```
/// use fipe_base::error::{find, lex};
/// assert_eq!(find("LEX004"), Some(&lex::STRAY));
/// assert_eq!(find("lex.stray"), Some(&lex::STRAY));
/// assert_eq!(find("LEX000"), None);
/// ```
#[must_use]
pub fn find(key: &str) -> Option<&'static Entry> {
    families()
        .iter()
        .flat_map(|family| family.iter().copied())
        .find(|entry| entry.id == key || entry.code == key)
}

#[cfg(test)]
mod tests;
