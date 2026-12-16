//! Offline source snapshots and transport-neutral checking diagnostics.
mod diagnostics;

use crate::{
    ast::Module, check, decl::Declarations, resolve, token::Span, typed,
};
use alloc::{string::String, vec::Vec};
use core::fmt;
use fipe_base::error::{ana, Entry, Kind};

/// An index in the caller's source-text slice; not a path or wire identity.
pub type SourceId = usize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub source: SourceId,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Information,
    Hint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Related {
    pub location: Location,
    pub message: String,
}

/// A located finding with a catalogue entry and a message for this occurrence.
///
/// ```
/// use fipe_analysis::analysis::{Diagnostic, Location, Severity};
/// use fipe_base::{error::typ, token::Span};
///
/// // The span covers `True` in `x: Integer = True`.
/// let diagnostic = Diagnostic {
///     location: Location { source: 0, span: Span { start: 13, end: 17 } },
///     severity: Severity::Error,
///     entry: &typ::MISMATCH,
///     message: "expected Integer, found Bool".into(),
///     related: Vec::new(),
/// };
/// assert_eq!(diagnostic.entry.code, "type.mismatch");
/// assert_eq!(diagnostic.entry.id, "TYP004");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub location: Location,
    pub severity: Severity,
    /// Catalogue identity and explanation shared by diagnostics of this cause.
    pub entry: &'static Entry,
    pub message: String,
    pub related: Vec<Related>,
}

/// Exact texts corresponding to the already parsed modules and declarations.
#[derive(Clone, Copy)]
pub struct Sources<'a> {
    pub texts: &'a [&'a str],
    pub current: SourceId,
    pub origins: &'a [(resolve::Origin, SourceId)],
    /// Host-supplied file identity for `self.child` lookup and recursive imports.
    pub current_file: Option<&'a str>,
}

/// Opt-in input admission bounds; these do not bound inference work or time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    pub max_source_bytes: Option<usize>,
    pub max_total_bytes: Option<usize>,
    pub max_sources: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub checking: check::Options,
    pub limits: Limits,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputError {
    InvalidSourceMap,
    SourceLimit { source: SourceId },
    TotalLimit,
    SourceCountLimit,
}

#[deny(clippy::wildcard_enum_match_arm)]
impl InputError {
    /// The source or limit check that refused this snapshot.
    ///
    /// ```
    /// use fipe_analysis::analysis::InputError;
    /// assert_eq!(InputError::InvalidSourceMap.entry().code, "analysis.input");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::InvalidSourceMap => &ana::INPUT,
            Self::SourceLimit { .. } => &ana::SOURCE_LIMIT,
            Self::TotalLimit => &ana::TOTAL_LIMIT,
            Self::SourceCountLimit => &ana::SOURCE_COUNT_LIMIT,
        }
    }

    /// The catalogue kind of this input error.
    ///
    /// ```
    /// use fipe_analysis::analysis::InputError;
    /// use fipe_base::error::Kind;
    /// assert_eq!(InputError::TotalLimit.kind(), Kind::Limit);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }

    /// The catalogue label followed by the detail from `Display`.
    ///
    /// ```
    /// use fipe_analysis::analysis::InputError;
    /// let error = InputError::SourceCountLimit;
    /// assert_eq!(error.diagnostic().to_string(),
    ///     "error[ANA004] analysis.source-count-limit: too many analysis sources");
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}: {self}", self.entry().label()))
    }
}

#[deny(clippy::wildcard_enum_match_arm)]
impl fmt::Display for InputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSourceMap => {
                formatter.write_str("invalid analysis source map")
            }
            Self::SourceLimit { source } => write!(
                formatter,
                "analysis source {source} exceeds its byte limit"
            ),
            Self::TotalLimit => formatter
                .write_str("analysis sources exceed the total byte limit"),
            Self::SourceCountLimit => {
                formatter.write_str("too many analysis sources")
            }
        }
    }
}

impl core::error::Error for InputError {}

/// Partial stages survive ordinary checking errors; no executable unit is issued.
pub struct Snapshot {
    pub resolved: resolve::Resolved,
    pub typed: typed::Typed,
    pub diagnostics: Vec<Diagnostic>,
}

impl Limits {
    fn add_source(
        &self,
        source: SourceId,
        total: usize,
        bytes: usize,
    ) -> Result<usize, InputError> {
        if self.max_source_bytes.is_some_and(|limit| bytes > limit) {
            return Err(InputError::SourceLimit { source });
        }
        total.checked_add(bytes).ok_or(InputError::TotalLimit)
    }
}

impl Sources<'_> {
    fn source(&self, origin: &resolve::Origin) -> Result<SourceId, InputError> {
        if *origin == resolve::Origin::This {
            return Ok(self.current);
        }
        if matches!(origin, resolve::Origin::File(stem)
            if self.current_file == Some(stem.as_str()))
        {
            return Ok(self.current);
        }
        self.origins
            .iter()
            .find(|(known, _)| known == origin)
            .map(|(_, source)| *source)
            .ok_or(InputError::InvalidSourceMap)
    }

    fn location(
        &self,
        origin: &resolve::Origin,
        span: Span,
    ) -> Result<Location, InputError> {
        let source = self.source(origin)?;
        let text =
            self.texts.get(source).ok_or(InputError::InvalidSourceMap)?;
        if span.start > span.end || text.get(span.start..span.end).is_none() {
            return Err(InputError::InvalidSourceMap);
        }
        Ok(Location { source, span })
    }

    fn validate(
        &self,
        files: &[(String, Module)],
        limits: Limits,
    ) -> Result<(), InputError> {
        if limits
            .max_sources
            .is_some_and(|limit| self.texts.len() > limit)
        {
            return Err(InputError::SourceCountLimit);
        }
        let mut total = 0usize;
        for (source, text) in self.texts.iter().enumerate() {
            total = limits.add_source(source, total, text.len())?;
        }
        if limits.max_total_bytes.is_some_and(|limit| total > limit) {
            return Err(InputError::TotalLimit);
        }
        if self.current >= self.texts.len() {
            return Err(InputError::InvalidSourceMap);
        }
        for (index, (origin, source)) in self.origins.iter().enumerate() {
            if *source >= self.texts.len()
                || self.origins[..index]
                    .iter()
                    .any(|(known, _)| known == origin)
                || matches!(origin, resolve::Origin::This)
                    && *source != self.current
            {
                return Err(InputError::InvalidSourceMap);
            }
            if matches!(origin, resolve::Origin::File(stem)
                if self.current_file == Some(stem.as_str()))
                && self.texts[*source] != self.texts[self.current]
            {
                return Err(InputError::InvalidSourceMap);
            }
        }
        for (index, (stem, _)) in files.iter().enumerate() {
            if files[..index].iter().any(|(known, _)| known == stem) {
                return Err(InputError::InvalidSourceMap);
            }
            self.source(&resolve::Origin::File(stem.clone()))?;
        }
        Ok(())
    }
}

/// Analyze exact caller-supplied modules without loading files or invoking a Host.
///
/// This retains the existing tooling pipeline: partial resolution/inference for
/// useful stages, followed by one authoritative check. Limits apply to supplied
/// text, not allocations already made by the caller or total checker work.
/// An input error is not an empty successful diagnostic set. Callers must keep
/// revision identities and never present an older snapshot as current.
///
/// # Errors
/// Invalid source mappings, non-byte-boundary locations or input admission limits.
pub fn analyze(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
    sources: Sources<'_>,
    options: Options,
) -> Result<Snapshot, InputError> {
    sources.validate(files, options.limits)?;
    sources.location(&resolve::Origin::This, module.span)?;
    let (resolved, _) = resolve::resolve_partial_at(
        module,
        declarations,
        files,
        sources.current_file,
    );
    let (typed, _) =
        crate::infer::infer_partial(module, &resolved, declarations, files);
    let mut diagnostics = Vec::new();
    if let Err(errors) = check::check_at(
        module,
        declarations,
        files,
        options.checking,
        sources.current_file,
    ) {
        for error in &errors {
            let mut diagnostic = diagnostics::checked(error, sources)?;
            diagnostics::imports(
                &mut diagnostic,
                module,
                files,
                declarations,
                sources,
            )?;
            diagnostics.push(diagnostic);
        }
    }
    for (origin, documented) in
        core::iter::once((resolve::Origin::This, module)).chain(
            files.iter().map(|(name, module)| {
                (resolve::Origin::File(name.clone()), module)
            }),
        )
    {
        for issue in documented.documentation_issues() {
            diagnostics.push(Diagnostic {
                location: sources.location(&origin, issue.span)?,
                severity: Severity::Warning,
                entry: issue.reason.entry(),
                message: alloc::format!("{}", issue.reason),
                related: Vec::new(),
            });
        }
    }
    for warning in &typed.warnings {
        diagnostics.push(diagnostics::warning(warning, sources)?);
    }
    Ok(Snapshot {
        resolved,
        typed,
        diagnostics,
    })
}

#[cfg(test)]
mod tests;
