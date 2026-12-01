//! Immutable source routing, retained with its original bodies and declarations.
use crate::{ast::Module, decl::Declarations, resolve::Origin};
use alloc::{rc::Rc, string::String, vec::Vec};

/// An import-only fallback for one original source owner.
#[derive(Clone, Copy, Debug)]
pub struct Binding<'a> {
    pub owner: &'a str,
    pub local: &'a str,
    pub target: &'a str,
}

#[derive(Debug)]
pub struct OwnedSource {
    pub name: String,
    pub text: String,
    pub dependencies: Vec<String>,
}

#[derive(Debug)]
pub struct OwnedBinding {
    pub owner: String,
    pub local: String,
    pub target: String,
}

#[derive(Debug)]
pub struct Data {
    pub modules: Vec<(String, Module)>,
    pub sources: Vec<OwnedSource>,
    pub bindings: Vec<OwnedBinding>,
    pub declarations: Declarations,
}

/// Selected original source bodies, provenance and import bindings together.
///
/// Clones share the immutable input. Checking uses the declarations supplied to
/// preparation; changing declarations, bodies or rows requires new preparation.
/// The checked script and session constructors retain the original source context.
///
/// ```
/// use fipe::{admission::{CheckedSession, Executable}, library::Prepared};
/// fn check(input: Prepared) -> Result<(), fipe::admission::PrepareError> {
///     Executable::check_prepared_script("1", "main", vec![], &input,
///         Default::default(), Default::default(), Default::default())?;
///     CheckedSession::with_prepared(input, Default::default(),
///         Default::default(), Default::default())?;
///     Ok(())
/// }
/// ```
///
/// The raw script checker expects source texts in its third argument.
///
/// ```compile_fail,E0308
/// use fipe::{admission::Executable, decl::Declarations, library::Prepared};
/// fn check(input: Prepared) {
///     let _ = Executable::check_script("1", "main", input, &Declarations::new(),
///         Default::default(), Default::default(), Default::default());
/// }
/// ```
///
/// The raw session constructor expects declarations in its first argument.
///
/// ```compile_fail,E0308
/// use fipe::{admission::CheckedSession, library::Prepared};
/// fn session(input: Prepared) {
///     let _ = CheckedSession::new(input, Default::default(),
///         Default::default(), Default::default());
/// }
/// ```
#[derive(Clone, Debug)]
pub struct Prepared(pub(crate) Rc<Data>);

impl Prepared {
    /// Original selected descriptors, including their exact source bytes.
    pub fn sources(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .sources
            .iter()
            .map(|source| (source.name.as_str(), source.text.as_str()))
    }

    /// Exact declared dependencies of one selected original source.
    #[must_use]
    pub fn dependencies(
        &self,
        name: &str,
    ) -> Option<impl Iterator<Item = &str>> {
        self.0
            .sources
            .iter()
            .find(|source| source.name == name)
            .map(|source| source.dependencies.iter().map(String::as_str))
    }

    /// Inspect the explicit retained rows without granting lexical names.
    pub fn bindings(&self) -> impl Iterator<Item = Binding<'_>> {
        self.0.bindings.iter().map(|row| Binding {
            owner: &row.owner,
            local: &row.local,
            target: &row.target,
        })
    }

    pub(crate) fn modules(&self) -> &[(String, Module)] {
        &self.0.modules
    }
    pub(crate) fn declarations(&self) -> &Declarations {
        &self.0.declarations
    }
    pub(crate) fn context(&self) -> SourceContext<'_> {
        SourceContext::new(self.modules(), Some(self))
    }
}

/// One borrowed view of a unit's original prepared input and adjacent raw files.
/// Raw entry points construct an empty-binding view through the same internals.
#[derive(Clone, Copy)]
pub struct SourceContext<'a> {
    pub files: &'a [(String, Module)],
    pub prepared: Option<&'a Prepared>,
}

impl<'a> SourceContext<'a> {
    pub const fn new(
        files: &'a [(String, Module)],
        prepared: Option<&'a Prepared>,
    ) -> Self {
        Self { files, prepared }
    }
    pub const fn raw(files: &'a [(String, Module)]) -> Self {
        Self::new(files, None)
    }
    /// Only a module owning a retained row may change a raw-path decision.
    /// Carry this context through non-owners unchanged for downstream owners.
    pub fn owns_row(self, owner: Option<&str>) -> bool {
        owner.is_some_and(|owner| {
            self.prepared.is_some_and(|prepared| {
                prepared.bindings().any(|row| row.owner == owner)
            })
        })
    }

    pub fn binding(self, owner: Option<&str>, local: &str) -> Option<Origin> {
        let owner = owner?;
        self.prepared?
            .bindings()
            .find(|row| row.owner == owner && row.local == local)
            .map(|row| Origin::File(String::from(row.target)))
    }
}

#[cfg(test)]
#[path = "sources_tests.rs"]
mod tests;
