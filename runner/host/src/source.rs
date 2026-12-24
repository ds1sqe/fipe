#![deny(clippy::wildcard_enum_match_arm)]

use fipe_admit::admit::{check_cached, Limits, Store};
use fipe_ast::ast;
use fipe_host::SourceProfile;
use fipe_host_contract::CheckedDeclarations;
use fipe_lex::lex;
use fipe_library::library::{self, Binding, Prepared, Source};
use fipe_parse::parse;
use std::cell::OnceCell;

const STANDARD_SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.path\npub use self.codec\npub use self.env\npub use self.time",
        dependencies: &["std.path", "std.codec", "std.env", "std.time"],
    },
    library::path::PATH,
    library::json::CODEC,
    library::json::JSON,
    library::json::TYPES,
    library::json::SCAN,
    library::json::PARSER,
    library::json::ENCODER,
    library::json::NUMBERS,
    library::env::ENV,
    library::time::TIME,
];

thread_local! {
    // A `Prepared` shares its data through an `Rc`, so each thread
    // prepares its own and none leaves it.
    static PREPARED: [OnceCell<Prepared>; 2] =
        const { [OnceCell::new(), OnceCell::new()] };
}

/// Prepare the library and check declarations for a script.
/// Only [`SourceProfile`] implements this trait.
///
/// ```
/// use fipe_host::SourceProfile;
/// use fipe_host_runner::PrepareProfile;
///
/// fn modules(profile: impl PrepareProfile) -> usize {
///     profile.library_modules().len()
/// }
/// assert!(modules(SourceProfile::Standard) > 0);
/// ```
pub trait PrepareProfile: crate::sealed::SourceProfile {
    /// The library prepared over [`SourceProfile::declarations`], once per thread;
    /// Legacy has none. Its sources are parsed and their types are not
    /// checked here: the check of a script covers the ones it uses.
    ///
    /// # Panics
    /// When the compiled library does not prepare, a defect the tests
    /// catch.
    ///
    /// ```
    /// use fipe_host::SourceProfile;
    /// use fipe_host_runner::PrepareProfile;
    ///
    /// assert!(SourceProfile::Legacy.prepared().is_none());
    /// assert!(SourceProfile::Standard.prepared().is_some());
    /// ```
    #[must_use]
    fn prepared(self) -> Option<Prepared>;

    /// The prepared library's sources parsed as file modules, in
    /// prepared order, for a tool that resolves a graph file against
    /// them; Legacy has none.
    ///
    /// # Panics
    /// When a compiled library source does not parse, a defect the tests
    /// catch.
    ///
    /// ```
    /// use fipe_host::SourceProfile;
    /// use fipe_host_runner::PrepareProfile;
    ///
    /// let modules = SourceProfile::Standard.library_modules();
    /// assert!(modules.iter().any(|(name, _)| name == "std"));
    /// ```
    #[must_use]
    fn library_modules(self) -> Vec<(String, ast::Module)>;

    /// The checked declarations for [`fipe_host::Host::offers`]. Reuse
    /// the result in `store` when it has an entry for this build.
    ///
    /// # Panics
    /// Panics if the built-in declarations fail to check.
    ///
    /// ```
    /// use fipe_host::{Host, SourceProfile};
    /// use fipe_host_runner::PrepareProfile;
    ///
    /// let checked_declarations = SourceProfile::Legacy.checked_declarations(None);
    /// assert!(Host::offers(checked_declarations).is_ok());
    /// ```
    #[must_use]
    fn checked_declarations(
        self,
        store: Option<&dyn Store>,
    ) -> CheckedDeclarations;
}

pub const fn profile_name(profile: SourceProfile) -> &'static str {
    match profile {
        SourceProfile::Legacy => "Legacy",
        SourceProfile::Standard => "Standard",
        SourceProfile::None => "None",
    }
}

fn library_error(
    profile: SourceProfile,
    sources: &[Source<'_>],
    error: &library::Error,
) -> String {
    let mut host = profile.declaration_sources().to_vec();
    host.push(("prelude", fipe_semantic::decl::prelude_source()));
    let message = error.diagnostic(sources, &host);
    format!("the {} library: {message}", profile_name(profile))
}

/// The compiled-in library of `profile`: its sources and bindings.
const fn compiled(
    profile: SourceProfile,
) -> Option<(&'static [Source<'static>], &'static [Binding<'static>])> {
    match profile {
        SourceProfile::Legacy => None,
        SourceProfile::Standard => {
            Some((STANDARD_SOURCES, library::env::BINDINGS))
        }
        SourceProfile::None => Some((library::SOURCES, &[])),
    }
}

impl PrepareProfile for SourceProfile {
    fn prepared(self) -> Option<Prepared> {
        let (sources, bindings) = compiled(self)?;
        Some(PREPARED.with(|cells| {
            cells[usize::from(self == Self::None)]
                .get_or_init(|| {
                    // The sources are compiled in and trusted, so only
                    // their own size bounds them, and a test checks each
                    // of them alone.
                    let limits = library::Limits {
                        modules: sources.len(),
                        source_bytes: usize::MAX,
                    };
                    library::prepare_compiled(
                        sources,
                        &["std"],
                        &self.declarations(),
                        limits,
                        bindings,
                    )
                    .unwrap_or_else(|error| {
                        panic!("{}", library_error(self, sources, &error))
                    })
                })
                .clone()
        }))
    }

    fn library_modules(self) -> Vec<(String, ast::Module)> {
        self.prepared().map_or_else(Vec::new, |prepared| {
            prepared
                .sources()
                .map(|(name, text)| {
                    let module =
                        parse::parse(lex::lex(text)).unwrap_or_else(|errors| {
                            let source = Source {
                                name,
                                text,
                                dependencies: &[],
                            };
                            let error = library::Error::Syntax {
                                name: name.into(),
                                errors,
                            };
                            panic!("{}", library_error(self, &[source], &error))
                        });
                    (name.to_owned(), module)
                })
                .collect()
        })
    }

    fn checked_declarations(
        self,
        store: Option<&dyn Store>,
    ) -> CheckedDeclarations {
        let declarations = self.declarations();
        let limits = Limits::default();
        store
            .map_or_else(
                || CheckedDeclarations::check(&declarations, &[], limits),
                |store| check_cached(&declarations, &[], limits, store),
            )
            .unwrap_or_else(|error| {
                panic!(
                    "the {} declarations: {}",
                    profile_name(self),
                    error.diagnostic()
                )
            })
    }
}

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;
