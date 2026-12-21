#![deny(clippy::wildcard_enum_match_arm)]

use super::{facade_import, Error, Source};
use crate::{check, decl, resolve::Origin, token};
use alloc::{format, string::String, vec::Vec};
use fipe_base::error::{lib, Entry, Kind};

impl Error {
    /// The entry for the first cause. A caller can also inspect each
    /// error in a syntax or check list. An empty list has no cause.
    ///
    /// ```
    /// use fipe_library::library::Error;
    /// let error = Error::Missing("shapes".into());
    /// assert_eq!(error.entry().unwrap().id, "LIB003");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> Option<&'static Entry> {
        match self {
            Self::InvalidName(_) => Some(&lib::INVALID_NAME),
            Self::Duplicate(_) => Some(&lib::DUPLICATE),
            Self::Missing(_) => Some(&lib::MISSING),
            Self::Cycle(_) => Some(&lib::CYCLE),
            Self::Binding { reason, .. } => Some(reason.entry()),
            Self::Collision(_) => Some(&lib::COLLISION),
            Self::ModuleLimit => Some(&lib::MODULE_LIMIT),
            Self::SourceByteLimit => Some(&lib::SOURCE_BYTE_LIMIT),
            Self::Dependencies { .. } => Some(&lib::DEPENDENCIES),
            Self::Syntax { errors, .. } => match errors.as_slice().first() {
                Some(error) => Some(error.reason.entry()),
                None => None,
            },
            Self::Check { errors, .. } => match errors.as_slice().first() {
                Some(error) => Some(error.entry()),
                None => None,
            },
            Self::Artifact(error) => Some(error.entry()),
            Self::Pair(error) => Some(error.entry()),
        }
    }

    /// The kind of the first cause, if present.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_library::library::Error;
    /// assert_eq!(Error::ModuleLimit.kind(), Some(Kind::Limit));
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Option<Kind> {
        match self.entry() {
            Some(entry) => Some(entry.kind),
            None => None,
        }
    }

    /// One labelled line per cause, in preparation order. Supply the
    /// original library sources and one (name, text) pair for each
    /// available host declaration source, including `commands` and
    /// `prelude` when used. Supply the exact prelude used for checking.
    /// A missing text leaves the line and column out. The library
    /// recreates the generated import for a check's `Origin::This` site.
    ///
    /// ```
    /// use fipe_library::library::Error;
    /// let error = Error::Missing("shapes".into());
    /// assert_eq!(error.diagnostic(&[], &[]),
    ///     "error[LIB003] library.missing: missing library source 'shapes'");
    /// ```
    #[must_use]
    pub fn diagnostic(
        &self,
        sources: &[Source<'_>],
        host: &[(&str, &str)],
    ) -> String {
        let detail = match self {
            Self::InvalidName(name) => {
                format!("invalid library source name '{}'", name.escape_debug())
            }
            Self::Duplicate(name) => {
                format!("repeated library source '{}'", name.escape_debug())
            }
            Self::Missing(name) => {
                format!("missing library source '{}'", name.escape_debug())
            }
            Self::Cycle(name) => {
                format!("dependency cycle through '{}'", name.escape_debug())
            }
            Self::Binding {
                owner,
                local,
                target,
                reason,
            } => format!(
                "{} (owner '{}', local '{}', target '{}')",
                reason.detail(),
                owner.escape_debug(),
                local.escape_debug(),
                target.escape_debug()
            ),
            Self::Collision(name) => format!(
                "library source '{}' has the name of a host module",
                name.escape_debug()
            ),
            Self::ModuleLimit => String::from("library module limit exceeded"),
            Self::SourceByteLimit => {
                String::from("library source byte limit exceeded")
            }
            Self::Dependencies {
                name,
                declared,
                actual,
            } => format!(
                "source '{}' declares {} but imports {}",
                name.escape_debug(),
                names(declared),
                names(actual)
            ),
            Self::Syntax { name, errors } if !errors.is_empty() => {
                let text = source(sources, name);
                return errors
                    .iter()
                    .map(|error| {
                        let reason = &error.reason;
                        let message =
                            format!("{}: {reason}", reason.entry().label());
                        located(name, text, error.span, &message)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            Self::Check { name, errors } if !errors.is_empty() => {
                return errors
                    .iter()
                    .map(|error| checked(error, name, sources, host))
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            Self::Artifact(error) => format!("{error}"),
            Self::Pair(error) => format!("{error}"),
            Self::Syntax { name, .. } => {
                format!("no syntax diagnostics for '{}'", name.escape_debug())
            }
            Self::Check { name, .. } => {
                format!("no check diagnostics for '{}'", name.escape_debug())
            }
        };
        match self.entry() {
            Some(entry) => format!("{}: {detail}", entry.label()),
            None => detail,
        }
    }
}

fn names(list: &[String]) -> String {
    let items = list
        .iter()
        .map(|name| format!("'{}'", name.escape_debug()))
        .collect::<Vec<_>>();
    format!("[{}]", items.join(", "))
}

fn source<'a>(sources: &[Source<'a>], name: &str) -> Option<&'a str> {
    sources.iter().find(|s| s.name == name).map(|s| s.text)
}

fn checked(
    error: &check::Error,
    name: &str,
    sources: &[Source<'_>],
    host: &[(&str, &str)],
) -> String {
    let (origin, span, message) = error.diagnostic();
    let declaration = |key: &str| {
        host.iter()
            .find(|(name, _)| *name == key)
            .map(|(_, text)| *text)
    };
    match &origin {
        Origin::This => {
            // Preparation checks the generated import, with the library
            // bodies supplied as file modules.
            let (_, import) = facade_import(name);
            let title = format!("generated import for {name} ({import})");
            located(&title, Some(&import), span, &message)
        }
        Origin::File(stem) => {
            located(stem, source(sources, stem), span, &message)
        }
        Origin::Host(module) => {
            located(module, declaration(module), span, &message)
        }
        Origin::Commands => {
            located("commands", declaration("commands"), span, &message)
        }
        Origin::Prelude => {
            located("prelude", declaration("prelude"), span, &message)
        }
        Origin::Line(index) => {
            let line = format!("session line {}", index.saturating_add(1));
            located(&line, None, span, &message)
        }
    }
}

fn located(
    name: &str,
    text: Option<&str>,
    span: token::Span,
    message: &str,
) -> String {
    let name = name.escape_debug();
    let message = decl::visible(message);
    let Some(text) = text else {
        return format!("{name}: {message}");
    };
    let (line, column) = token::Source::new(text).line_col(span.start);
    format!("{name}:{line}:{column}: {message}")
}

#[cfg(test)]
#[path = "catalogue_tests.rs"]
mod tests;
