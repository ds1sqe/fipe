//! Immutable source routing, retained with its original bodies and declarations.
use super::Error;
use crate::{ast::Module, decl::Declarations, resolve::Origin};
use alloc::{rc::Rc, string::String, vec::Vec};

/// An import-only fallback for one original source owner.
#[derive(Clone, Copy, Debug)]
pub struct Binding<'a> {
    pub owner: &'a str,
    pub local: &'a str,
    pub target: &'a str,
}

/// Why an explicit source binding was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingError {
    InvalidName,
    Duplicate,
    MissingOwner,
    MissingTarget,
    Collision,
}

#[derive(Debug)]
pub(super) struct OwnedSource {
    pub name: String,
    pub text: String,
    pub dependencies: Vec<String>,
}

#[derive(Debug)]
pub(super) struct OwnedBinding {
    pub owner: String,
    pub local: String,
    pub target: String,
}

#[derive(Debug)]
pub(super) struct Data {
    pub modules: Vec<(String, Module)>,
    pub sources: Vec<OwnedSource>,
    pub bindings: Vec<OwnedBinding>,
    pub declarations: Declarations,
}

/// Selected original source bodies, provenance and import bindings together.
///
/// Clones share the immutable input. Checking uses the declarations supplied to
/// preparation; changing declarations, bodies or rows requires new preparation.
/// There is deliberately no conversion to a modules-only input. The guarded
/// producer's raw `Vec<(String, String)>` and `Declarations` constructors do not
/// accept this type; guarded prepared-source support is a separate capability.
///
/// ```compile_fail
/// use fipe::{admission::*, check, decl::Declarations, library::Prepared};
/// let input: Prepared = unimplemented!();
/// Executable::check_script("", "main", input, &Declarations::new(),
///     check::Options::default(), Limits::default(), ProducerLimits::default());
/// ```
///
/// ```compile_fail
/// use fipe::{admission::*, check, library::Prepared};
/// let input: Prepared = unimplemented!();
/// CheckedSession::new(input, check::Options::default(),
///     Limits::default(), ProducerLimits::default());
/// ```
#[derive(Clone, Debug)]
pub struct Prepared(pub(super) Rc<Data>);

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
    pub(crate) fn fresh_cache(self) -> crate::infer::files::FileCache {
        self.prepared.cloned().map_or_else(
            crate::infer::files::FileCache::new,
            crate::infer::files::FileCache::with_prepared,
        )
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

impl Binding<'_> {
    pub(super) fn error(self, reason: BindingError) -> Error {
        Error::Binding {
            owner: self.owner.into(),
            local: self.local.into(),
            target: self.target.into(),
            reason,
        }
    }
    pub(super) fn bytes(self) -> Option<usize> {
        self.owner
            .len()
            .checked_add(self.local.len())?
            .checked_add(self.target.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decl::Declarations,
        library::{self, Limits, Source},
    };

    #[test]
    fn owns_row_requires_exact_owner_equality() {
        let prepared = library::prepare_bound(
            &[
                Source {
                    name: "owner",
                    text: "pub value = 1",
                    dependencies: &[],
                },
                Source {
                    name: "target",
                    text: "pub value = 2",
                    dependencies: &[],
                },
            ],
            &["owner"],
            &Declarations::new(),
            Limits {
                modules: 2,
                source_bytes: 1024,
            },
            &[Binding {
                owner: "owner",
                local: "leaf",
                target: "target",
            }],
        )
        .unwrap();
        let context = prepared.context();
        assert!(context.owns_row(Some("owner")));
        for owner in [None, Some("owner.child"), Some("ownerx"), Some("own")] {
            assert!(!context.owns_row(owner), "{owner:?}");
        }
    }
}
