//! Execution environment declarations and source profiles for supplied handlers.

use super::{path, Binding, Source};

/// Register the environment namespace with [`crate::decl::Declarations::module`]
/// before preparing either source profile.
pub const DECLARATIONS: &[(&str, &str)] = &[(
    "environment",
    "pub type Error: Eq & Show {
    Unavailable, Denied, InvalidName, InvalidText,
    InvalidPath, LimitExceeded, ProviderFailure
}
pub args: () -> Result<Vec<String>, Error>
pub get: String -> Result<Maybe<String>, Error>
pub vars: () -> Result<Vec<String * String>, Error>
pub cwd: () -> Result<String, Error>",
)];

/// The environment facade, including the wrapper that parses the supplied cwd.
pub const ENV: Source<'static> = Source {
    name: "std.env",
    text: include_str!("../../library/std/env.fipe"),
    dependencies: &["std.path"],
};

/// Owner-local import of the original portable path module by [`ENV`].
pub const BINDINGS: &[Binding<'static>] = &[Binding {
    owner: "std.env",
    local: "path",
    target: "std.path",
}];

/// Prepare the `std` root with [`super::prepare_bound`] and [`BINDINGS`].
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.path\npub use self.env",
        dependencies: &["std.path", "std.env"],
    },
    path::PATH,
    ENV,
];

/// Path-free facade for embedders supplying only `args`, `get` and `vars`.
/// Prepare the `std` root with [`super::prepare_bound`] and an empty binding slice.
pub const SOURCES_NO_CWD: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.env",
        dependencies: &["std.env"],
    },
    Source {
        name: "std.env",
        text: "pub use environment.[Error, Unavailable, Denied, InvalidName, InvalidText, InvalidPath, LimitExceeded, ProviderFailure, args, get, vars]",
        dependencies: &[],
    },
];
