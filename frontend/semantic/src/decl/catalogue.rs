#![deny(clippy::wildcard_enum_match_arm)]

use super::{Error, Reason};
use crate::token::{Source, Span};
use alloc::{
    borrow::Cow,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt::Write as _;
use fipe_base::error::{dcl, needs_field_escape, Entry, Kind};

/// A name or location on one diagnostic line. Show controls and line
/// separators as escapes, as in the REPL's diagnostic rows.
///
/// ```
/// use fipe_semantic::decl::visible;
/// assert_eq!(visible("a\nb"), "a\\nb");
/// assert_eq!(visible("a\u{2029}b"), r"a\u{2029}b");
/// ```
#[must_use]
pub fn visible(name: &str) -> Cow<'_, str> {
    if !name.chars().any(needs_field_escape) {
        return Cow::Borrowed(name);
    }
    let mut line = String::new();
    for ch in name.chars() {
        if needs_field_escape(ch) {
            line.extend(ch.escape_default());
        } else {
            line.push(ch);
        }
    }
    Cow::Owned(line)
}

/// One line per declaration error, with a source name and any recorded site.
///
/// ```
/// use fipe_semantic::decl::{diagnostics, Declarations};
/// let errors = Declarations::new().module("fs", "1").unwrap_err();
/// assert!(diagnostics("fs", "1", &errors).starts_with("fs:1:1: error[DCL006]"));
/// ```
#[must_use]
pub fn diagnostics(name: &str, text: &str, errors: &[Error]) -> String {
    let name = visible(name);
    errors
        .iter()
        .map(|error| {
            let (site, message) = error.diagnostic(text);
            site.map_or_else(
                || format!("{name}: {message}"),
                |span| {
                    let (line, column) = Source::new(text).line_col(span.start);
                    format!("{name}:{line}:{column}: {message}")
                },
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl Error {
    pub(crate) const fn site(&self) -> Option<Span> {
        match &self.reason {
            Reason::ModuleName { .. } | Reason::ModuleConflict { .. } => None,
            Reason::Duplicate { .. }
            | Reason::ConstructorCollision { .. }
            | Reason::Spots { .. }
            | Reason::ClaimBlock { .. }
            | Reason::UnknownDocSpot { .. }
            | Reason::Syntax(_)
            | Reason::NotDeclaration
            | Reason::ResourceForm
            | Reason::NotYetChecked { .. } => Some(self.span),
        }
    }

    /// The site and labelled message in the declaration file `text`.
    /// Module names and namespace conflicts have no source site. A parser
    /// can point at the end of a file even when its span has length zero.
    ///
    /// ```
    /// use fipe_semantic::decl::Declarations;
    /// let text = "x = 1\nx = 2";
    /// let errors = Declarations::new().module("fs", text).unwrap_err();
    /// let (site, message) = errors[0].diagnostic(text);
    /// assert_eq!(site.unwrap().start, 6);
    /// assert_eq!(message, "error[DCL008] decl.duplicate: already declared: first declared at 1:1");
    /// ```
    #[must_use]
    pub fn diagnostic(&self, text: &str) -> (Option<Span>, String) {
        let label = self.reason.entry().label();
        let mut message =
            format!("{label}: {}", visible(&self.reason.to_string()));
        if let Reason::Duplicate { first }
        | Reason::ConstructorCollision { first, .. } = &self.reason
        {
            let (line, column) = Source::new(text).line_col(first.start);
            let _ = write!(message, ": first declared at {line}:{column}");
        }
        (self.site(), message)
    }
}

impl Reason {
    /// The catalogue entry shared by all instances of this reason.
    ///
    /// ```
    /// use fipe_semantic::decl::Reason;
    /// assert_eq!(Reason::ResourceForm.entry().code, "decl.resource-form");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::ModuleName { .. } => &dcl::MODULE_NAME,
            Self::ModuleConflict { .. } => &dcl::MODULE_CONFLICT,
            Self::Spots { .. } => &dcl::SPOTS,
            Self::ClaimBlock { .. } => &dcl::CLAIM_BLOCK,
            Self::UnknownDocSpot { .. } => &dcl::UNKNOWN_DOC_SPOT,
            Self::Syntax(inner) => inner.entry(),
            Self::NotDeclaration => &dcl::NOT_DECLARATION,
            Self::ResourceForm => &dcl::RESOURCE_FORM,
            Self::Duplicate { .. } => &dcl::DUPLICATE,
            Self::ConstructorCollision { .. } => &dcl::CONSTRUCTOR_COLLISION,
            Self::NotYetChecked { .. } => &dcl::NOT_YET_CHECKED,
        }
    }

    /// The diagnostic kind of this reason.
    ///
    /// ```
    /// use fipe_semantic::decl::Reason;
    /// use fipe_base::error::Kind;
    /// assert_eq!(Reason::ResourceForm.kind(), Kind::Type);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

#[cfg(test)]
#[path = "catalogue_tests.rs"]
mod tests;
