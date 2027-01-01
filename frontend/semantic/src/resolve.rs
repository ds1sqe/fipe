//! Name resolution: every name in a module bound to what it means, every
//! dot classified, items collected, with located diagnostics. Nothing
//! here infers a type or reads a spot list.

mod catalogue;
#[cfg(test)]
use crate::ast::{Entry, ExprKind};
use crate::{
    ast::{ExprId, Module, Name, PatternId, TypeId, TypeKind},
    decl::Declarations,
    token::Span,
};
#[cfg(test)]
use alloc::vec;
use alloc::{boxed::Box, string::String, vec::Vec};

pub(crate) mod accepted;
mod bindings;
mod declared;
mod documentation;
mod exports;
mod imports;
mod members;
pub(crate) mod phase;
mod references;
mod scope;
#[doc(hidden)]
pub mod sources;
mod targets;
mod transfer;
mod walk;

#[doc(hidden)]
pub use crate::decl::bytes;
#[doc(no_inline)]
pub use crate::decl::{Origin, Unchecked};
pub(crate) use bindings::declared_pattern_scope;
#[cfg(test)]
use declared::resolve_declared_expression;
pub use declared::resolve_declared_source;
pub(crate) use declared::{
    declared_overlay, resolve_declared_catalog,
    resolve_declared_expression_in_sources, resolve_declared_source_in_sources,
    resolve_original_context_catalog, resolve_original_context_source,
};
pub(crate) use exports::{exported, public_impl_member};
pub(crate) use imports::{declared_path, DeclaredNames};
pub use imports::{
    imported_modules, imported_modules_after, imported_modules_sources,
    module_key,
};
pub use scope::timing;
use transfer::Targets;

/// What a name means.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    /// A lexical binding: the span of the pattern name that bound it.
    Local {
        site: Span,
    },
    /// A declared value.
    Value {
        origin: Origin,
        name: String,
    },
    Constructor {
        origin: Origin,
        ty: String,
        name: String,
    },
    Type {
        origin: Origin,
        name: String,
    },
    Module(Origin),
    /// A lowercase name in a type, or a `type` item's own parameter: a
    /// type variable.
    Variable(String),
    /// `Self` inside a `type` or `impl` body.
    SelfType,
    /// `x.a.b`: members of a value, each a field or a `self` call for
    /// the checker to tell apart.
    Members {
        head: Box<Self>,
        members: Vec<String>,
    },
    /// `X.a`: a member of a type's namespace.
    TypeMember {
        ty: Box<Self>,
        member: String,
    },
    /// An unbound name in an argument position: text.
    Word,
}

/// A module with every name bound; targets are indexed like the arenas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// Only this fragment may access the original file owner privately.
    pub(crate) context_owner: Option<String>,
    /// Documentation links and their separate, non-program diagnostics.
    pub documentation_links: Vec<DocumentationLink>,
    /// Exact name segments and their source binding, independent of runtime identity.
    pub references: Vec<Reference>,
    expressions: Targets,
    patterns: Targets,
    types: Targets,
    pub exports: Vec<Export>,
    /// Each name of the module's `use` items whose module resolved, in
    /// source order.
    pub imports: Vec<Import>,
    /// What the module defines at its top level, in order: a later
    /// definition of a name shadows an earlier one.
    pub(crate) definitions: Vec<Definition>,
}

/// A documentation symbol link in original source coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentationLink {
    pub span: Span,
    pub name_span: Span,
    pub target: Option<Target>,
    /// Link failures never become program resolution errors.
    pub errors: Vec<Error>,
}

/// An explicit import alias, identified by its owner and declaration site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alias {
    pub origin: Origin,
    pub site: Span,
}

/// One source name segment. An alias retains the target's runtime identity,
/// while `alias` distinguishes the name that an editor can rename.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub span: Span,
    pub target: Target,
    pub alias: Option<Alias>,
}

#[derive(Clone)]
struct Binding {
    target: Target,
    alias: Option<Alias>,
}

impl Binding {
    const fn direct(target: Target) -> Self {
        Self {
            target,
            alias: None,
        }
    }
}

/// A top-level name a module defines, in the type namespace or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Definition {
    pub name: String,
    pub ty: bool,
    pub target: Target,
    pub site: Span,
}

impl Resolved {
    #[must_use]
    pub fn expr(&self, id: ExprId) -> Option<&Target> {
        self.expressions.get(id.0).and_then(Option::as_ref)
    }

    #[must_use]
    pub fn pattern(&self, id: PatternId) -> Option<&Target> {
        self.patterns.get(id.0).and_then(Option::as_ref)
    }

    #[must_use]
    pub fn ty(&self, id: TypeId) -> Option<&Target> {
        self.types.get(id.0).and_then(Option::as_ref)
    }

    /// Every resolved expression node with its target, in arena order.
    pub fn expressions(&self) -> impl Iterator<Item = (ExprId, &Target)> {
        self.expressions
            .iter()
            .enumerate()
            .filter_map(|(index, target)| {
                Some((ExprId(index), target.as_ref()?))
            })
    }

    /// Where `target` is defined in this module: a binding's pattern
    /// name, or the name of an item the module declares; `None` for a
    /// target of another origin, which that module's resolution answers.
    /// Of two top-level definitions of one item name, the later one.
    #[must_use]
    pub fn site(&self, target: &Target) -> Option<Span> {
        if let Target::Local { site } = target {
            return Some(*site);
        }
        self.definitions
            .iter()
            .rev()
            .find(|definition| definition.target == *target)
            .map(|definition| definition.site)
    }

    /// Every node naming `target`, in arena order (expressions, then
    /// patterns, then types): a node resolved to it, or a member chain
    /// or type member whose head it is.
    pub fn uses<'a>(
        &'a self,
        target: &'a Target,
    ) -> impl Iterator<Item = crate::ast::Node> + 'a {
        let names = move |found: &Option<Target>| {
            found.as_ref().is_some_and(|found| names(found, target))
        };
        let expressions = self.expressions.iter().enumerate().filter_map(
            move |(index, found)| {
                names(found).then_some(crate::ast::Node::Expr(ExprId(index)))
            },
        );
        let patterns = self.patterns.iter().enumerate().filter_map(
            move |(index, found)| {
                names(found)
                    .then_some(crate::ast::Node::Pattern(PatternId(index)))
            },
        );
        let types =
            self.types
                .iter()
                .enumerate()
                .filter_map(move |(index, found)| {
                    names(found)
                        .then_some(crate::ast::Node::Type(TypeId(index)))
                });
        expressions.chain(patterns).chain(types)
    }
}

/// Whether `found` names `target`, itself or as the head of a chain.
fn names(found: &Target, target: &Target) -> bool {
    found == target
        || match found {
            Target::Members { head, .. } => names(head, target),
            Target::TypeMember { ty, .. } => names(ty, target),
            _ => false,
        }
}

/// One `use` path: its module prefix and optional imported export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    /// Original dependency before following public child-module bindings.
    pub root: Origin,
    /// The used module.
    pub module: Origin,
    /// The span of the module path, including any submodules.
    pub module_span: Span,
    /// Exact module segments, which may be separated by a selection group.
    pub module_spans: Vec<Span>,
    /// The span of the imported name's segment, for `use m.name`.
    pub name_span: Option<Span>,
    /// The alias spelling, when the import introduces a different local name.
    pub alias_span: Option<Span>,
    /// What the imported name names in each namespace it is exported
    /// in (a type and its constructor share a name); empty for
    /// `use m`, or when `m` does not export it.
    pub targets: Vec<Target>,
}

/// A public type, binding or imported name of the module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    pub name: String,
    pub target: Target,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub span: Span,
    pub reason: Reason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A default reads a local outside its earlier spots.
    DefaultScope,
    /// A default names the binding it belongs to.
    SelfDefault,
    UnknownName,
    /// An unqualified name a used module exports: `use m` then `name`.
    UnknownNameIn {
        module: String,
        name: String,
    },
    /// A type without a test cannot be called as a gate.
    NoGate {
        name: String,
    },
    /// A timing name used outside its one-operand form.
    TimingForm,
    UnknownType,
    /// A declared type or constructor is uppercase; a
    /// binding, field, parameter or member is not.
    CaseRule {
        uppercase: bool,
    },
    Duplicate {
        first: Span,
    },
    /// A prelude or host form in a program: type parameters, constraints,
    /// a signature-only declaration, a labeled parameter, an opaque type.
    DeclarationForm,
    SelfOutsideBody,
    /// `use x` names neither a host module nor a supplied file module.
    UnknownModule,
    /// `use m.n`: `m` has no public `n`.
    NotExported,
    /// `m.n` or `T.n`: no such member of the module or type namespace.
    UnknownMember,
    /// `impl T` where `T` is not a type of this module: `Self` is local.
    ImplOutsideModule,
    LimitedImpl,
    /// A record form names a field the type does not declare.
    UnknownField,
    /// A private field supplied, read or matched outside its module.
    PrivateField {
        field: String,
    },
    /// A non-`pub` impl member of a type, reached through `T.a` or
    /// `m.T.a` from another module.
    PrivateMember {
        member: String,
    },
    /// A `use` that reaches its own module again, at the `use` that
    /// closes the cycle; from [`resolve`], at the module's `use` that
    /// reaches the cycle.
    ImportCycle,
    /// A top-level line of a used module that is neither an item nor a
    /// binding: a used module has no main. From [`resolve`], at the
    /// module's `use` that reaches that module.
    NoMain,
    /// A form the parser accepts that the checker does not check yet.
    NotYetChecked {
        form: Unchecked,
    },
    /// A lowercase name in a type that spells an old numeric type, such
    /// as `i64`: the numeric types are uppercase, `upper`.
    NumericName {
        upper: String,
    },
}

/// Resolve one module against the prelude, the host's declarations and
/// the file modules its `use` lines may name.
///
/// The names a `use` brings
/// are visible from its line onward, like a binding's. The file modules
/// a `use` reaches, directly or through theirs, must hold items and
/// bindings only and form no cycle; each fault is reported once, at the
/// first `use` of this module that reaches it.
///
/// # Errors
/// Every located failure; the walk continues past each one.
pub fn resolve(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
) -> Result<Resolved, Vec<Error>> {
    resolve_sources(module, declarations, sources::SourceContext::raw(files))
}

pub(crate) fn resolve_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: sources::SourceContext<'a>,
) -> Result<Resolved, Vec<Error>> {
    let mut unit = Resolver::new(module, declarations, sources.files);
    unit.sources = sources;
    unit.mode = ImportMode::Unit;
    let (resolved, errors) = unit.run();
    if errors.is_empty() {
        Ok(resolved)
    } else {
        Err(errors)
    }
}

/// [`resolve`] without its checks of the used modules, keeping what it
/// resolved beside its errors: a name that failed has no target. A
/// malformed entry ([`Module::malformed`]) binds nothing.
#[must_use]
pub fn resolve_partial(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
) -> (Resolved, Vec<Error>) {
    resolve_in(module, declarations, files, None)
}

/// [`resolve_partial`] after the definitions of a session's accepted
/// lines, which a name of the module finds after its own and before the
/// prelude's.
pub(crate) fn resolve_in(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
    frame: Option<&accepted::Accepted>,
) -> (Resolved, Vec<Error>) {
    resolve_in_at(module, declarations, files, frame, None)
}

pub(crate) fn resolve_in_at<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    files: &'a [(String, Module)],
    frame: Option<&'a accepted::Accepted>,
    home: Option<&'a str>,
) -> (Resolved, Vec<Error>) {
    resolve_in_sources(
        module,
        declarations,
        sources::SourceContext::raw(files),
        frame,
        home,
    )
}

#[doc(hidden)]
#[must_use]
pub fn resolve_in_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: sources::SourceContext<'a>,
    frame: Option<&'a accepted::Accepted>,
    home: Option<&'a str>,
) -> (Resolved, Vec<Error>) {
    let mut resolver = Resolver::new(module, declarations, sources.files);
    resolver.sources = sources;
    resolver.frame_in = frame;
    resolver.lookup_home = home;
    resolver.run()
}

#[doc(hidden)]
#[must_use]
pub fn resolve_context_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: sources::SourceContext<'a>,
    stem: &'a str,
    owner: &'a Resolved,
) -> (Resolved, Vec<Error>) {
    let mut resolver = Resolver::new(module, declarations, sources.files);
    resolver.sources = sources;
    resolver.lookup_home = Some(stem);
    resolver.context = Some((stem, owner));
    resolver.resolved.context_owner = Some(String::from(stem));
    resolver.run()
}

/// Partial resolution with a Host-supplied identity for the current file.
#[must_use]
pub fn resolve_partial_at(
    module: &Module,
    declarations: &Declarations,
    files: &[(String, Module)],
    home: Option<&str>,
) -> (Resolved, Vec<Error>) {
    resolve_in_at(module, declarations, files, None, home)
}

#[doc(hidden)]
#[must_use]
pub fn resolve_used_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: sources::SourceContext<'a>,
    stem: &'a str,
) -> (Resolved, Vec<Error>) {
    let mut resolver = Resolver::new(module, declarations, sources.files);
    resolver.sources = sources;
    resolver.own = Some(stem);
    resolver.run()
}

/// Resolve one selected original file with its explicit import context.
/// An arbitrary main body cannot acquire owner bindings through a home string.
#[must_use]
pub fn resolve_prepared_file(
    prepared: &sources::Prepared,
    stem: &str,
) -> Option<(Resolved, Vec<Error>)> {
    let (name, module) =
        prepared.modules().iter().find(|(name, _)| name == stem)?;
    Some(resolve_used_sources(
        module,
        prepared.declarations(),
        prepared.context(),
        name,
    ))
}

/// Which namespace a frame entry belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Space {
    Value,
    Type,
}

/// Whether a type's namespace has a member, and whether it is visible
/// from outside its module.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Membership {
    Absent,
    Private,
    Visible,
}

/// Where an expression stands, for the text rule of `host.md`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Argument,
    Other,
}

/// One module-frame entry, with its definition site for duplicates.
struct Defined {
    alias: Option<Alias>,
    name: String,
    space: Space,
    target: Target,
    site: Span,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportMode {
    Partial,
    Unit,
    Scan,
}

#[doc(hidden)]
pub struct Resolver<'a> {
    module: &'a Module,
    declarations: &'a Declarations,
    files: &'a [(String, Module)],
    pub sources: sources::SourceContext<'a>,
    resolved: Resolved,
    /// The module frame: items and imports.
    frame: Vec<Defined>,
    frame_index: [alloc::collections::BTreeMap<String, usize>; 2],
    /// A session's accepted lines, after the module frame.
    frame_in: Option<&'a accepted::Accepted>,
    context: Option<(&'a str, &'a Resolved)>,
    /// The file-level bindings after the walk.
    top: Vec<(String, Target)>,
    /// The stem of a used module being checked as one.
    pub own: Option<&'a str>,
    lookup_home: Option<&'a str>,
    /// Checking a whole unit: the file modules its `use` lines reach are
    /// checked as used modules, reported at those lines.
    mode: ImportMode,
    /// The file modules already checked for [`Self::unit`].
    reached: Vec<String>,
    /// Lexical scopes, innermost last; a file-level binding after its
    /// line lives in the first one.
    scopes: Vec<Vec<(String, Target)>>,
    self_type: Option<String>,
    /// Only private original Prelude projection has structural Self owners.
    structural_self: bool,
    /// The type parameters of the `type` item being walked.
    parameters: Vec<String>,
    /// Every impl member of this module, by (type, name), for coherence.
    members: alloc::collections::BTreeMap<(String, String), (Span, bool)>,
    /// The arm binding whose heads are being bound: its defaults may
    /// not name it.
    declaring: Option<Span>,
    errors: Vec<Error>,
    error_sites: alloc::collections::BTreeMap<Span, Vec<usize>>,
    documented: alloc::collections::BTreeSet<usize>,
    /// Host declaration sources may qualify supplied namespace roots directly.
    namespace_roots: bool,
}

/// The fields of a record or of a constructor with fields.
struct Shape {
    fields: Vec<(String, bool)>,
    /// Declared outside the module being resolved.
    foreign: bool,
    /// The type's module writes a constructor, so the derived one's
    /// spots are not its fields.
    written: bool,
}

pub(crate) fn last(name: &Name) -> String {
    name.segments.last().cloned().unwrap_or_default()
}

/// `last(name) == text` without allocating; an empty name's last is `""`.
fn last_is(name: &Name, text: &str) -> bool {
    name.segments.last().map_or("", String::as_str) == text
}

/// The type a `Named` type syntax names, for `Self` in an impl.
pub(crate) fn named(module: &Module, id: TypeId) -> Option<String> {
    match &module.types[id.0].kind {
        TypeKind::Named { name, .. } => Some(last(name)),
        _ => None,
    }
}

#[cfg(test)]
mod declared_binding_annotation_tests;

#[cfg(test)]
mod declared_binding_direct_annotation_tests;

#[cfg(test)]
mod declared_signature_label_tests;

#[cfg(test)]
mod original_context_tests;

#[cfg(test)]
mod teardown_tests;

#[cfg(test)]
mod exports_tests;
