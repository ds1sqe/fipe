//! Shipped pure UTF-8 text sources without Host or codec dependencies.

use super::Source;

/// The text-only `std` facade and its ordinary Fipe implementation.
///
/// Pass these sources to [`super::prepare`] with the `std` root. The selected
/// closure contains exactly `std` and `std.text`; shipped package assets are
/// unchanged. Bulk operations reuse the prelude through a source facade;
/// `trim` uses Unicode 6.3.0's explicit 25-scalar `White_Space` set and ordinary VM
/// fuel.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.text",
        dependencies: &["std.text"],
    },
    Source {
        name: "std.text",
        text: include_str!("../../library/std/text.fipe"),
        dependencies: &[],
    },
];
