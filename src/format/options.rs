//! Explicit layouts. Preserve variants retain the pre-Foundations entry point.

pub(super) const MAX_WIDTH: usize = 4096;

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
    /// # Errors
    /// An unknown option/style or a width outside 1 through 4096.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), &'static str> {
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
                let width = value
                    .parse()
                    .ok()
                    .filter(|width| (1..=MAX_WIDTH).contains(width))
                    .ok_or(
                        "format width must be an integer between 1 and 4096",
                    )?;
                self.width = width;
            }
            _ => return Err("unknown formatting option or style"),
        }
        Ok(())
    }

    pub(super) const fn active(self) -> bool {
        !matches!(self.signature, SignatureStyle::Preserve)
            || !matches!(self.fields, FieldStyle::Preserve)
            || !matches!(self.body, BodyStyle::Preserve)
            || !matches!(self.pipes, PipeStyle::Preserve)
    }
}
