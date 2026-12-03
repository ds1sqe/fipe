//! Shipped portable UTF-8 slash path sources, with no filesystem or codec dependency.

use super::Source;

/// The path-only `std` facade and its ordinary Fipe implementation.
///
/// Pass these sources to [`super::prepare`] with the `std` root. The public
/// `std.path.Path` is NUL-free and bounded to 4096 Unicode scalars (at most
/// 16384 UTF-8 bytes); it never grants filesystem permission.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.path",
        dependencies: &["std.path"],
    },
    PATH,
];

/// The original path implementation descriptor, for composing one explicit facade.
pub const PATH: Source<'static> = Source {
    name: "std.path",
    text: include_str!("../../library/std/path.fipe"),
    dependencies: &[],
};
