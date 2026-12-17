//! Explicit layouts. Preserve variants retain the pre-Foundations entry point.
#![deny(clippy::wildcard_enum_match_arm)]

use fipe_base::error::{cli, Entry};

const MAX_WIDTH: usize = 4096;
pub(super) const WIDTH: (&Entry, &str) = (
    &cli::FORMAT_WIDTH,
    "format width must be an integer between 1 and 4096",
);

/// Correspondence between annotated inputs and actual lambda parameters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SignatureStyle {
    #[default]
    Preserve,
    Aligned,
    AlignedArrow,
    /// Shared width-fitting columns below the binding name.
    Shared,
    /// Compact parameter rows independent of their authored columns.
    Compact,
}

/// Align names and their types/values within one record field group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldStyle {
    #[default]
    Preserve,
    ValueStart,
    NameEnd,
    ValueEnd,
}

/// Layout of existing bodies; no braces are added or removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BodyStyle {
    #[default]
    Preserve,
    Compact,
    Expanded,
}

/// Layout of existing pipe operators, preserving their order and grouping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PipeStyle {
    #[default]
    Preserve,
    Inline,
    Aligned,
    Indented,
}

/// Shared formatter policy; explicit preserve styles retain authored layouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Explicit parameter documentation placement; `None` preserves its spelling.
    pub docs: Option<crate::documentation::ParameterStyle>,
    pub signature: SignatureStyle,
    pub fields: FieldStyle,
    pub body: BodyStyle,
    pub pipes: PipeStyle,
    /// Character width in 1 through 4096; longer literal forms retain a safe layout.
    pub width: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            docs: Some(crate::documentation::ParameterStyle::StaircaseNamed),
            signature: SignatureStyle::Shared,
            fields: FieldStyle::ValueEnd,
            body: BodyStyle::Expanded,
            pipes: PipeStyle::Indented,
            width: 100,
        }
    }
}

impl Options {
    /// Set a shared CLI/editor option by its documented spelling.
    ///
    /// ```
    /// use fipe_format::format::Options;
    /// let mut options = Options::default();
    /// options.set("width", "72").unwrap();
    /// assert_eq!(options.width, 72);
    /// ```
    ///
    /// # Errors
    /// An unknown option/style or a width outside 1 through 4096.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), &'static str> {
        self.set_with_entry(key, value)
            .map_err(|(_, reason)| reason)
    }

    /// Set an option as in [`Self::set`], keeping the reason's catalogue entry.
    ///
    /// ```
    /// use fipe_format::format::Options;
    /// let mut options = Options::default();
    /// let (entry, reason) = options.set_with_entry("body", "wide").unwrap_err();
    /// assert_eq!(entry.code, "cli.format-body");
    /// assert_eq!(options.set("body", "wide"), Err(reason));
    /// ```
    ///
    /// # Errors
    /// An unknown key or style, or a width outside 1 through 4096.
    pub fn set_with_entry(
        &mut self,
        key: &str,
        value: &str,
    ) -> Result<(), (&'static Entry, &'static str)> {
        use crate::documentation::ParameterStyle;
        match (key, value) {
            ("docs", "preserve") => self.docs = None,
            ("docs", "entries") => self.docs = Some(ParameterStyle::Entries),
            ("docs", "staircase") => {
                self.docs = Some(ParameterStyle::Staircase);
            }
            ("docs", "staircase-named") => {
                self.docs = Some(ParameterStyle::StaircaseNamed);
            }
            ("docs", "beside") => self.docs = Some(ParameterStyle::Beside),
            ("signature", "preserve") => {
                self.signature = SignatureStyle::Preserve;
            }
            ("signature", "shared") => self.signature = SignatureStyle::Shared,
            ("signature", "compact") => {
                self.signature = SignatureStyle::Compact;
            }
            ("signature", "aligned") => {
                self.signature = SignatureStyle::Aligned;
            }
            ("signature", "aligned-arrow") => {
                self.signature = SignatureStyle::AlignedArrow;
            }
            ("fields", "preserve") => self.fields = FieldStyle::Preserve,
            ("fields", "value-start") => self.fields = FieldStyle::ValueStart,
            ("fields", "name-end") => self.fields = FieldStyle::NameEnd,
            ("fields", "value-end") => self.fields = FieldStyle::ValueEnd,
            ("body", "preserve") => self.body = BodyStyle::Preserve,
            ("body", "compact") => self.body = BodyStyle::Compact,
            ("body", "expanded") => self.body = BodyStyle::Expanded,
            ("pipes", "preserve") => self.pipes = PipeStyle::Preserve,
            ("pipes", "inline") => self.pipes = PipeStyle::Inline,
            ("pipes", "aligned") => self.pipes = PipeStyle::Aligned,
            ("pipes", "indented") => self.pipes = PipeStyle::Indented,
            ("width", _) => {
                let Some(width) = value
                    .parse()
                    .ok()
                    .filter(|width| (1..=MAX_WIDTH).contains(width))
                else {
                    return Err(WIDTH);
                };
                self.width = width;
            }
            _ => {
                let entry = match key {
                    "docs" => &cli::FORMAT_DOCS,
                    "signature" => &cli::FORMAT_SIGNATURE,
                    "fields" => &cli::FORMAT_FIELDS,
                    "body" => &cli::FORMAT_BODY,
                    "pipes" => &cli::FORMAT_PIPES,
                    _ => &cli::FORMAT_SETTING,
                };
                return Err((entry, "unknown formatting option or style"));
            }
        }
        Ok(())
    }

    pub(super) fn valid_width(self) -> bool {
        (1..=MAX_WIDTH).contains(&self.width)
    }

    pub(super) const fn active(self) -> bool {
        !matches!(self.signature, SignatureStyle::Preserve)
            || !matches!(self.fields, FieldStyle::Preserve)
            || !matches!(self.body, BodyStyle::Preserve)
            || !matches!(self.pipes, PipeStyle::Preserve)
    }
}
