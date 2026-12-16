#![deny(clippy::wildcard_enum_match_arm)]

use super::InputError;
use fipe_base::error::{run, Entry, Kind};

impl InputError {
    /// The host input diagnostic for any number of open spots.
    ///
    /// ```
    /// use fipe_embed::embed::run::InputError;
    /// assert_eq!(InputError { spots: 2 }.entry().code, "run.input-arity");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        &run::INPUT_ARITY
    }

    /// The diagnostic kind of an invalid host input arity.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_embed::embed::run::InputError;
    /// assert_eq!(InputError { spots: 0 }.kind(), Kind::Usage);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}
