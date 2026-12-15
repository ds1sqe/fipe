#![deny(clippy::wildcard_enum_match_arm)]

use super::Warning;
use crate::ast::CallStyle;
use fipe_base::error::{wrn, Entry, Kind};

impl Warning {
    /// The catalogue entry for either reading of an ambiguous call.
    ///
    /// ```
    /// use fipe_semantic::typed::Warning;
    /// use fipe_ast::ast::CallStyle;
    /// let warning = Warning { span: Default::default(), style: CallStyle::Space };
    /// assert_eq!(warning.entry().code, "warning.ambiguous-call");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self.style {
            CallStyle::Space | CallStyle::Parenthesized => &wrn::AMBIGUOUS_CALL,
        }
    }

    /// The diagnostic kind of this warning.
    ///
    /// ```
    /// use fipe_semantic::typed::Warning;
    /// use fipe_base::error::Kind;
    /// use fipe_ast::ast::CallStyle;
    /// let warning = Warning { span: Default::default(), style: CallStyle::Space };
    /// assert_eq!(warning.kind(), Kind::Usage);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}
