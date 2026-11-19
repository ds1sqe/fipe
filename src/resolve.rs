//! Name resolution: every name in a module bound to what it means, every
//! dot classified, items collected, with located diagnostics. Nothing
//! here infers a type or reads a spot list.

use crate::{
    ast::{
        Arm, Entry, ExprId, ExprKind, ImplMember, ImportName, ItemKind,
        Literal, Member, Module, Name, PatternId, PatternKind, TypeId,
        TypeKind,
    },
    decl::{Declarations, Kind, Namespace},
    frame::Frame,
    token::Span,
};
use alloc::{
    boxed::Box,
    string::{String, ToString},
    vec,
    vec::Vec,
};

mod bindings;
mod documentation;
mod imports;
mod references;
mod unchecked;
pub(crate) use imports::imported_modules_in;
pub use imports::{imported_modules, imported_modules_after, module_key};

pub use unchecked::Unchecked;
pub(crate) use unchecked::{bytes, scan};

/// Where a declaration lives.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// The module being resolved.
    This,
    Prelude,
    /// The host's command namespace.
    Commands,
    /// A host module, by name.
    Host(String),
    /// A file module supplied to `resolve`, by stem.
    File(String),
    /// A declaration of a session's accepted line, by its index.
    Line(usize),
}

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

impl Resolved {
    /// Only the authenticated transfer snapshot may copy these checked arenas.
    /// This copies original resolution; it does not resolve new source or mint
    /// checked authority from caller-supplied fields.
    #[expect(
        clippy::too_many_lines,
        reason = "explicit bounded copy of each private resolution arena"
    )]
    pub(crate) fn transfer_copy(
        &self,
        meter: &mut crate::admission::transfer::Meter,
    ) -> Result<Self, crate::admission::TransferError> {
        use crate::admission::TransferBound;
        meter.node()?;
        meter.add(TransferBound::Bytes, 1)?;
        let mut staged = TransferResolution(Some(Self {
            context_owner: self
                .context_owner
                .as_deref()
                .map(|name| meter.text(name))
                .transpose()?,
            documentation_links: Vec::new(),
            references: Vec::new(),
            expressions: Targets(Vec::new()),
            patterns: Targets(Vec::new()),
            types: Targets(Vec::new()),
            exports: Vec::new(),
            imports: Vec::new(),
            definitions: Vec::new(),
        }));
        let copied = staged.0.as_mut().expect("staged resolution");
        for (source, target) in [
            (&self.expressions.0, &mut copied.expressions.0),
            (&self.patterns.0, &mut copied.patterns.0),
            (&self.types.0, &mut copied.types.0),
        ] {
            meter.payload::<Option<Target>>(source.len())?;
            meter.add(TransferBound::Bytes, 8)?;
            meter.grow(target, source.len())?;
            for entry in source {
                meter.work(1)?;
                meter.add(TransferBound::Bytes, 1)?;
                target.push(
                    entry
                        .as_ref()
                        .map(|target| transfer_target(target, meter))
                        .transpose()?,
                );
            }
        }
        meter.grow(
            &mut copied.documentation_links,
            self.documentation_links.len(),
        )?;
        meter.payload::<DocumentationLink>(self.documentation_links.len())?;
        for link in &self.documentation_links {
            meter.node()?;
            meter.add(TransferBound::Bytes, 33)?;
            let mut errors = Vec::new();
            meter.payload::<Error>(link.errors.len())?;
            meter.grow(&mut errors, link.errors.len())?;
            for error in &link.errors {
                errors.push(transfer_error(error, meter)?);
            }
            copied.documentation_links.push(DocumentationLink {
                span: link.span,
                name_span: link.name_span,
                target: link
                    .target
                    .as_ref()
                    .map(|target| transfer_target(target, meter))
                    .transpose()?,
                errors,
            });
        }
        meter.payload::<Reference>(self.references.len())?;
        meter.grow(&mut copied.references, self.references.len())?;
        for reference in &self.references {
            meter.node()?;
            meter.add(TransferBound::Bytes, 17)?;
            copied.references.push(Reference {
                span: reference.span,
                target: transfer_target(&reference.target, meter)?,
                alias: reference
                    .alias
                    .as_ref()
                    .map(|alias| {
                        meter.add(TransferBound::Bytes, 16)?;
                        Ok::<_, crate::admission::TransferError>(Alias {
                            origin: meter.origin(&alias.origin)?,
                            site: alias.site,
                        })
                    })
                    .transpose()?,
            });
        }
        meter.payload::<Export>(self.exports.len())?;
        meter.grow(&mut copied.exports, self.exports.len())?;
        for export in &self.exports {
            meter.node()?;
            meter.add(TransferBound::Bytes, 16)?;
            copied.exports.push(Export {
                name: meter.text(&export.name)?,
                target: transfer_target(&export.target, meter)?,
                span: export.span,
            });
        }
        meter.payload::<Import>(self.imports.len())?;
        meter.grow(&mut copied.imports, self.imports.len())?;
        for import in &self.imports {
            meter.node()?;
            meter.add(
                TransferBound::Bytes,
                34 + usize::from(import.name_span.is_some()) * 16
                    + usize::from(import.alias_span.is_some()) * 16,
            )?;
            let mut spans = Vec::new();
            meter.payload::<Span>(import.module_spans.len())?;
            meter.grow(&mut spans, import.module_spans.len())?;
            for span in &import.module_spans {
                meter.work(1)?;
                meter.add(TransferBound::Bytes, 16)?;
                spans.push(*span);
            }
            copied.imports.push(Import {
                root: meter.origin(&import.root)?,
                module: meter.origin(&import.module)?,
                module_span: import.module_span,
                module_spans: spans,
                name_span: import.name_span,
                alias_span: import.alias_span,
                targets: Vec::new(),
            });
            let targets =
                &mut copied.imports.last_mut().expect("copied import").targets;
            meter.payload::<Target>(import.targets.len())?;
            meter.grow(targets, import.targets.len())?;
            for target in &import.targets {
                targets.push(transfer_target(target, meter)?);
            }
        }
        meter.payload::<Definition>(self.definitions.len())?;
        meter.grow(&mut copied.definitions, self.definitions.len())?;
        for definition in &self.definitions {
            meter.node()?;
            meter.add(TransferBound::Bytes, 17)?;
            copied.definitions.push(Definition {
                name: meter.text(&definition.name)?,
                ty: definition.ty,
                target: transfer_target(&definition.target, meter)?,
                site: definition.site,
            });
        }
        Ok(staged.0.take().expect("staged resolution"))
    }

    /// Release only a private copied product, including the non-arena target
    /// chains which otherwise have an ordinary recursive field destructor.
    pub(crate) fn transfer_release(mut self) {
        for link in &mut self.documentation_links {
            if let Some(target) = link.target.take() {
                drain_target(target);
            }
        }
        for reference in &mut self.references {
            drain_target(core::mem::replace(
                &mut reference.target,
                Target::Word,
            ));
        }
        for export in &mut self.exports {
            drain_target(core::mem::replace(&mut export.target, Target::Word));
        }
        for import in &mut self.imports {
            for target in import.targets.drain(..) {
                drain_target(target);
            }
        }
    }
}

struct TransferResolution(Option<Resolved>);
impl Drop for TransferResolution {
    fn drop(&mut self) {
        if let Some(resolved) = self.0.take() {
            resolved.transfer_release();
        }
    }
}

struct TransferTarget(Option<Target>);
impl Drop for TransferTarget {
    fn drop(&mut self) {
        if let Some(target) = self.0.take() {
            drain_target(target);
        }
    }
}

fn transfer_target(
    source: &Target,
    meter: &mut crate::admission::transfer::Meter,
) -> Result<Target, crate::admission::TransferError> {
    use crate::admission::{TransferBound, TransferError};
    let mut source = source;
    let mut chain = Vec::new();
    loop {
        meter.node()?;
        meter.depth(chain.len().checked_add(1).ok_or_else(|| {
            TransferError::LimitExceeded {
                bound: TransferBound::Depth,
                at: crate::admission::Locator::default(),
            }
        })?)?;
        meter.add(TransferBound::Bytes, 1)?;
        let next = match source {
            Target::Members { head, .. } => head,
            Target::TypeMember { ty, .. } => ty,
            _ => break,
        };
        meter.grow(&mut chain, 1)?;
        chain.push(source);
        source = next;
    }
    let mut copied = TransferTarget(Some(match source {
        Target::Local { site } => {
            meter.add(TransferBound::Bytes, 16)?;
            Target::Local { site: *site }
        }
        Target::Value { origin, name } => Target::Value {
            origin: meter.origin(origin)?,
            name: meter.text(name)?,
        },
        Target::Type { origin, name } => Target::Type {
            origin: meter.origin(origin)?,
            name: meter.text(name)?,
        },
        Target::Constructor { origin, ty, name } => Target::Constructor {
            origin: meter.origin(origin)?,
            ty: meter.text(ty)?,
            name: meter.text(name)?,
        },
        Target::Module(origin) => Target::Module(meter.origin(origin)?),
        Target::Variable(name) => Target::Variable(meter.text(name)?),
        Target::Word => Target::Word,
        Target::SelfType => Target::SelfType,
        Target::Members { .. } | Target::TypeMember { .. } => {
            unreachable!("chain stopped at leaf")
        }
    }));
    while let Some(parent) = chain.pop() {
        meter.payload::<Target>(1)?;
        meter.allocation::<Target>(1)?;
        let target = match parent {
            Target::Members { members, .. } => {
                let mut names = Vec::new();
                meter.payload::<String>(members.len())?;
                meter.add(TransferBound::Bytes, 8)?;
                meter.grow(&mut names, members.len())?;
                for member in members {
                    names.push(meter.text(member)?);
                }
                Target::Members {
                    head: Box::new(copied.0.take().expect("child")),
                    members: names,
                }
            }
            Target::TypeMember { member, .. } => Target::TypeMember {
                member: meter.text(member)?,
                ty: Box::new(copied.0.take().expect("child")),
            },
            _ => unreachable!("chain contains links"),
        };
        copied.0 = Some(target);
    }
    Ok(copied.0.take().expect("copied target"))
}

fn transfer_error(
    source: &Error,
    meter: &mut crate::admission::transfer::Meter,
) -> Result<Error, crate::admission::TransferError> {
    meter.node()?;
    meter.add(crate::admission::TransferBound::Bytes, 17)?;
    let reason = match &source.reason {
        Reason::UnknownNameIn { module, name } => Reason::UnknownNameIn {
            module: meter.text(module)?,
            name: meter.text(name)?,
        },
        Reason::NoGate { name } => Reason::NoGate {
            name: meter.text(name)?,
        },
        Reason::PrivateField { field } => Reason::PrivateField {
            field: meter.text(field)?,
        },
        Reason::PrivateMember { member } => Reason::PrivateMember {
            member: meter.text(member)?,
        },
        Reason::NumericName { upper } => Reason::NumericName {
            upper: meter.text(upper)?,
        },
        Reason::CaseRule { uppercase } => {
            meter.add(crate::admission::TransferBound::Bytes, 1)?;
            Reason::CaseRule {
                uppercase: *uppercase,
            }
        }
        Reason::Duplicate { first } => {
            meter.add(crate::admission::TransferBound::Bytes, 16)?;
            Reason::Duplicate { first: *first }
        }
        Reason::DefaultScope => Reason::DefaultScope,
        Reason::SelfDefault => Reason::SelfDefault,
        Reason::UnknownName => Reason::UnknownName,
        Reason::TimingForm => Reason::TimingForm,
        Reason::UnknownType => Reason::UnknownType,
        Reason::DeclarationForm => Reason::DeclarationForm,
        Reason::SelfOutsideBody => Reason::SelfOutsideBody,
        Reason::UnknownModule => Reason::UnknownModule,
        Reason::NotExported => Reason::NotExported,
        Reason::UnknownMember => Reason::UnknownMember,
        Reason::ImplOutsideModule => Reason::ImplOutsideModule,
        Reason::LimitedImpl => Reason::LimitedImpl,
        Reason::UnknownField => Reason::UnknownField,
        Reason::ImportCycle => Reason::ImportCycle,
        Reason::NoMain => Reason::NoMain,
        Reason::NotYetChecked { form } => {
            meter.add(crate::admission::TransferBound::Bytes, 1)?;
            Reason::NotYetChecked { form: *form }
        }
    };
    Ok(Error {
        span: source.span,
        reason,
    })
}

#[cfg(test)]
mod transfer_resolved_tests {
    use super::*;
    use crate::admission::{
        transfer::Meter, CheckedSession, Limits, ProducerLimits, RunBound,
        RunError, TransferError, TransferLimits,
    };

    #[test]
    fn checked_resolution_copy_pays_exact_and_one_less() {
        let mut session = CheckedSession::new(
            Declarations::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let crate::embed::Outcome::Done(report) = session
            .line("identity: Integer -> Integer = value => value\nidentity")
        else {
            panic!("no files")
        };
        let report = report.unwrap();
        let source = report.resolved().expect("original checked resolution");
        let mut measured = Meter::new(TransferLimits::default()).unwrap();
        assert_eq!(source.transfer_copy(&mut measured).unwrap(), *source);
        let required = measured.finish().run.nodes;
        assert!(required > 0);
        for nodes in [required, required - 1] {
            let mut limits = TransferLimits::default();
            limits.run.nodes = nodes;
            let mut meter = Meter::new(limits).unwrap();
            let result = source.transfer_copy(&mut meter);
            if nodes == required {
                assert_eq!(result.unwrap(), *source);
            } else {
                assert!(matches!(
                    result,
                    Err(TransferError::Run(RunError::LimitExceeded {
                        bound: RunBound::Nodes,
                        ..
                    }))
                ));
            }
        }
    }
}
/// The resolved node arenas: the private owner of node targets.
///
/// `Resolved` keeps no `Drop`, so its public fields can still be moved
/// out; this storage drains its member chains iteratively instead.
#[derive(Clone, PartialEq, Eq)]
struct Targets(Vec<Option<Target>>);
impl core::ops::Deref for Targets {
    type Target = Vec<Option<Target>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl core::ops::DerefMut for Targets {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl core::fmt::Debug for Targets {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&self.0, f)
    }
}
impl Drop for Targets {
    fn drop(&mut self) {
        for target in self.0.drain(..).flatten() {
            drain_target(target);
        }
    }
}
fn drain_target(mut target: Target) {
    loop {
        target = match target {
            Target::Members { head, .. } => *head,
            Target::TypeMember { ty, .. } => *ty,
            _ => break,
        };
    }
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
    resolve_sources(
        module,
        declarations,
        crate::library::SourceContext::raw(files),
    )
}

pub(crate) fn resolve_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: crate::library::SourceContext<'a>,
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
    frame: Option<&Frame>,
) -> (Resolved, Vec<Error>) {
    resolve_in_at(module, declarations, files, frame, None)
}

pub(crate) fn resolve_in_at<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    files: &'a [(String, Module)],
    frame: Option<&'a Frame>,
    home: Option<&'a str>,
) -> (Resolved, Vec<Error>) {
    resolve_in_sources(
        module,
        declarations,
        crate::library::SourceContext::raw(files),
        frame,
        home,
    )
}

pub(crate) fn resolve_in_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: crate::library::SourceContext<'a>,
    frame: Option<&'a Frame>,
    home: Option<&'a str>,
) -> (Resolved, Vec<Error>) {
    let mut resolver = Resolver::new(module, declarations, sources.files);
    resolver.sources = sources;
    resolver.frame_in = frame;
    resolver.lookup_home = home;
    resolver.run()
}

pub(crate) fn resolve_context_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: crate::library::SourceContext<'a>,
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

pub(crate) fn resolve_used_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: crate::library::SourceContext<'a>,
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
    prepared: &crate::library::Prepared,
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

pub(crate) fn imported_modules_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: crate::library::SourceContext<'a>,
    home: Option<&'a str>,
    frame: Option<&'a Frame>,
) -> Vec<(String, Span)> {
    if !sources.owns_row(home) {
        return imported_modules_in(module, frame);
    }
    let mut resolver = Resolver::new(module, declarations, sources.files);
    resolver.sources = sources;
    resolver.own = home;
    resolver.frame_in = frame;
    resolver.mode = ImportMode::Scan;
    resolver.scopes.push(Vec::new());
    let mut found = Vec::new();
    for entry in &module.entries {
        match entry {
            Entry::Item(item) => {
                if let ItemKind::Use { names } = &item.kind {
                    for name in names {
                        let (root, _) = imports::import_root(name);
                        let selected = resolver.select_import(&root);
                        let missing = selected.origin.as_ref().is_some_and(|origin| {
                            matches!(origin, Origin::File(key) if resolver.file(key).is_none())
                        });
                        // A row may change only an import that selects it.
                        // Every other edge uses the original raw scanner below.
                        found.push(if selected.bound {
                            match &selected.origin {
                                Some(Origin::File(target)) => {
                                    Some(target.clone())
                                }
                                _ => None,
                            }
                        } else {
                            None
                        });
                        resolver.import(name, item.public);
                        if missing {
                            // Discovery retains the root until its raw file reply;
                            // no exports or checked targets are inferred here.
                            resolver.scopes[0].push((
                                String::from(name.local()),
                                Target::Module(
                                    selected.origin.expect("missing file root"),
                                ),
                            ));
                        }
                    }
                }
            }
            Entry::Line(id) => {
                if let ExprKind::Bind { pattern, .. } =
                    module.expressions[id.0].kind
                {
                    let mut roots = alloc::collections::BTreeMap::new();
                    imports::shadow(module, pattern, &mut roots);
                    for name in roots.into_keys() {
                        resolver.scopes[0].push((
                            name,
                            Target::Local {
                                site: module.expressions[id.0].span,
                            },
                        ));
                    }
                }
            }
        }
    }
    imports::imported_modules_bound(module, frame, &found)
}

pub(crate) fn imported_type_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: crate::library::SourceContext<'a>,
    home: &'a Origin,
    name: &Name,
) -> Option<Target> {
    let mut resolver = Resolver::new(module, declarations, sources.files);
    resolver.sources = sources;
    resolver.namespace_roots =
        matches!(home, Origin::Prelude | Origin::Commands | Origin::Host(_));
    if let Origin::File(key) = home {
        resolver.own = Some(key);
    }
    resolver.collect();
    for entry in &module.entries {
        if let Entry::Item(crate::ast::Item {
            kind: ItemKind::Use { names },
            public,
            ..
        }) = entry
        {
            for name in names {
                resolver.import(name, *public);
            }
        }
    }
    resolver.type_name(name)
}

impl Resolver<'_> {
    fn run(mut self) -> (Resolved, Vec<Error>) {
        self.collect();
        self.walk();
        self.timing_forms();
        let mut definitions: Vec<Definition> = self
            .frame
            .iter()
            .map(|defined| Definition {
                name: defined.name.clone(),
                ty: defined.space == Space::Type,
                target: defined.target.clone(),
                site: defined.site,
            })
            .collect();
        definitions.extend(self.top.iter().filter_map(|(name, target)| {
            let Target::Local { site } = target else {
                return None;
            };
            Some(Definition {
                name: name.clone(),
                ty: false,
                target: target.clone(),
                site: *site,
            })
        }));
        self.resolved.definitions = definitions;
        self.export_bindings();
        self.resolved
            .documentation_links
            .sort_by_key(|link| link.span.start);
        (self.resolved, self.errors)
    }

    fn timing_forms(&mut self) {
        let mut allowed = Vec::new();
        for expression in &self.module.expressions {
            if let ExprKind::Call {
                callee, arguments, ..
            } = &expression.kind
            {
                if timing(self.resolved.expr(*callee)).is_some()
                    && matches!(arguments.as_slice(), [crate::ast::Argument { kind: crate::ast::ArgumentKind::Positional(_), .. }])
                    && !self.module.expressions.iter().any(|parent| matches!(parent.kind, ExprKind::Pipe { right, .. } if self.module.expressions[right.0].span == expression.span))
                { allowed.push(*callee); }
            }
        }
        for (index, target) in self.resolved.expressions.iter().enumerate() {
            if timing(target.as_ref()).is_some()
                && !allowed.contains(&ExprId(index))
            {
                self.errors.push(Error {
                    span: self.module.expressions[index].span,
                    reason: Reason::TimingForm,
                });
            }
        }
        for (index, target) in self.resolved.patterns.iter().enumerate() {
            if timing(target.as_ref()).is_some() {
                self.errors.push(Error {
                    span: self.module.patterns[index].span,
                    reason: Reason::TimingForm,
                });
            }
        }
    }

    /// A module exports its final bindings: a name whose final
    /// file-level binding is `pub`.
    fn export_bindings(&mut self) {
        let mut finals = alloc::collections::BTreeMap::new();
        for (index, (name, public, site)) in
            top_bindings(self.module).enumerate()
        {
            finals.insert(name, (index, public, site));
        }
        let mut finals: Vec<_> = finals.into_iter().collect();
        finals.sort_unstable_by_key(|(_, (index, _, _))| *index);
        for (name, (_, public, span)) in finals {
            self.resolved.exports.retain(|export| export.name != name);
            if public {
                self.resolved.exports.push(Export {
                    target: Target::Value {
                        origin: Origin::This,
                        name: name.clone(),
                    },
                    name,
                    span,
                });
            }
        }
    }
}

fn declared_resolver<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    home: &'a Origin,
    owner: Option<&str>,
    sources: crate::library::SourceContext<'a>,
) -> Resolver<'a> {
    let mut resolver = Resolver::new(module, declarations, sources.files);
    resolver.sources = sources;
    if let Origin::File(stem) = home {
        if sources.owns_row(Some(stem)) {
            resolver.own = Some(stem);
        }
    }
    resolver.namespace_roots = true;
    resolver.self_type = owner.map(String::from);
    if let Some(owner) = owner {
        resolver.parameters = module
            .entries
            .iter()
            .find_map(|entry| {
                let Entry::Item(item) = entry else {
                    return None;
                };
                let ItemKind::Type {
                    name, parameters, ..
                } = &item.kind
                else {
                    return None;
                };
                (last(name) == owner).then(|| {
                    parameters
                        .iter()
                        .map(|parameter| last(&parameter.name))
                        .collect()
                })
            })
            .unwrap_or_default();
    }
    let namespace = match home {
        Origin::Prelude => Some(&declarations.prelude),
        Origin::Commands => declarations.commands.as_ref(),
        Origin::Host(name) => declarations.get_module(name),
        _ => None,
    };
    if let Some(namespace) = namespace {
        for declaration in &namespace.types {
            let name = Name {
                segments: vec![declaration.name.clone()],
                span: declaration.span,
            };
            if let Some(target) =
                namespace_type(namespace, home.clone(), &declaration.name)
            {
                resolver.define(&name, Space::Type, target, false);
            }
            if let Kind::Type { constructors, .. } = &declaration.kind {
                for constructor in constructors {
                    if let Some(target) =
                        namespace_value(namespace, home.clone(), constructor)
                    {
                        let name = Name {
                            segments: vec![constructor.clone()],
                            span: declaration.span,
                        };
                        resolver.define(&name, Space::Value, target, false);
                    }
                }
            }
        }
        for declaration in &namespace.values {
            let name = Name {
                segments: vec![declaration.name.clone()],
                span: declaration.span,
            };
            if let Some(target) =
                namespace_value(namespace, home.clone(), &declaration.name)
            {
                resolver.define(&name, Space::Value, target, false);
            }
        }
    }
    for entry in &module.entries {
        if let Entry::Item(crate::ast::Item {
            kind: ItemKind::Use { names, .. },
            public,
            ..
        }) = entry
        {
            for name in names {
                resolver.import(name, *public);
            }
        }
    }

    resolver
}

/// Resolve a declaration source in its supplied namespace, retaining lazy-group errors.
///
/// `module` must be the actual source AST admitted in `declarations` at `home`
/// (`Origin::Prelude`, `Origin::Commands` or `Origin::Host`). Documentation links
/// retain that namespace and each type/impl's `Self` scope; their errors remain
/// separate from program errors. This performs no I/O or evaluation.
#[must_use]
pub fn resolve_declared_source(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
) -> (Resolved, Vec<(Span, Vec<Error>)>) {
    resolve_declared_source_in(module, declarations, home, &[])
}

pub(crate) fn resolve_declared_source_in(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    files: &[(String, Module)],
) -> (Resolved, Vec<(Span, Vec<Error>)>) {
    resolve_declared_source_in_sources(
        module,
        declarations,
        home,
        crate::library::SourceContext::raw(files),
    )
}

pub(crate) fn resolve_declared_source_in_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    home: &Origin,
    sources: crate::library::SourceContext<'a>,
) -> (Resolved, Vec<(Span, Vec<Error>)>) {
    resolve_declared_source_mode(module, declarations, home, sources, false)
}

pub(crate) fn resolve_original_context_source(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    sources: crate::library::SourceContext<'_>,
) -> (Resolved, Vec<(Span, Vec<Error>)>) {
    resolve_declared_source_mode(
        module,
        declarations,
        home,
        sources,
        *home == Origin::Prelude,
    )
}

fn resolve_declared_source_mode<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    home: &Origin,
    sources: crate::library::SourceContext<'a>,
    structural: bool,
) -> (Resolved, Vec<(Span, Vec<Error>)>) {
    let mut resolver =
        declared_resolver(module, declarations, home, None, sources);
    let mut errors = Vec::new();
    for entry in &module.entries {
        let before = resolver.errors.len();
        let span = match entry {
            Entry::Item(item) => {
                let ItemKind::Impl {
                    target,
                    claim,
                    members,
                } = &item.kind
                else {
                    continue;
                };
                let bodies: Vec<_> = members
                    .iter()
                    .filter(|m| {
                        !matches!(m, ImplMember::Named { value: None, .. })
                    })
                    .cloned()
                    .collect();
                if structural {
                    resolver.structural_parameters(*target);
                }
                resolver.walk_impl(
                    *target,
                    *claim,
                    &bodies,
                    true,
                    item.doc.as_ref(),
                );
                resolver.structural_self = false;
                item.span
            }
            Entry::Line(id) => {
                let crate::ast::ExprKind::Bind {
                    annotation, value, ..
                } = module.expressions[id.0].kind
                else {
                    continue;
                };
                if let Some(annotation) = annotation {
                    resolver.declared_signature(annotation);
                }
                resolver.expr(value, Position::Other);
                module.expressions[id.0].span
            }
        };
        errors.push((span, resolver.errors.split_off(before)));
    }
    resolver.documentation_declarations();
    (resolver.resolved, errors)
}

/// Check schema names without resolving or consuming lazy expression defaults.
pub(crate) fn resolve_declared_catalog(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    sources: crate::library::SourceContext<'_>,
) -> Vec<Error> {
    resolve_declared_catalog_mode(module, declarations, home, sources, false)
}

pub(crate) fn resolve_original_context_catalog(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    sources: crate::library::SourceContext<'_>,
) -> Vec<Error> {
    resolve_declared_catalog_mode(
        module,
        declarations,
        home,
        sources,
        *home == Origin::Prelude,
    )
}

fn resolve_declared_catalog_mode(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    sources: crate::library::SourceContext<'_>,
    structural: bool,
) -> Vec<Error> {
    let mut resolver =
        declared_resolver(module, declarations, home, None, sources);
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        match &item.kind {
            ItemKind::Declare { ty, .. } => resolver.declared_signature(*ty),
            ItemKind::Type {
                name,
                parameters,
                base,
                members,
                limits,
                ..
            } => {
                resolver.self_type = Some(last(name));
                resolver.parameters =
                    parameters.iter().map(|p| last(&p.name)).collect();
                for p in parameters {
                    if let Some(id) = p.bound {
                        resolver.ty(id);
                    }
                    if let Some(id) = p.default {
                        resolver.ty(id);
                    }
                }
                if let Some(id) = base {
                    resolver.ty(*id);
                }
                for member in members.iter().flatten() {
                    match member {
                        Member::Field(field) => resolver.ty(field.ty),
                        Member::Constructor { fields, .. } => {
                            for field in fields {
                                resolver.ty(field.ty);
                            }
                        }
                    }
                }
                for limit in limits {
                    if let crate::ast::Limit::Member { ty, .. } = limit {
                        resolver.ty(*ty);
                    }
                }
                resolver.self_type = None;
                resolver.parameters.clear();
            }
            ItemKind::Impl {
                target,
                claim,
                members,
            } => {
                if let TypeKind::Named { arguments, .. } =
                    &module.types[target.0].kind
                {
                    resolver.parameters = arguments
                        .iter()
                        .filter_map(|id| match &module.types[id.0].kind {
                            TypeKind::Named { name, arguments }
                                if arguments.is_empty()
                                    && name.segments.len() == 1 =>
                            {
                                Some(last(name))
                            }
                            _ => None,
                        })
                        .collect();
                }
                if structural {
                    resolver.structural_parameters(*target);
                }
                resolver.ty(*target);
                resolver.self_type = named(module, *target);
                if let Some(id) = claim {
                    resolver.ty(*id);
                }
                for member in members {
                    if let ImplMember::Named {
                        annotation: Some(id),
                        ..
                    } = member
                    {
                        resolver.declared_signature(*id);
                    }
                }
                resolver.self_type = None;
                resolver.parameters.clear();
                resolver.structural_self = false;
            }
            ItemKind::Use { .. } => {}
        }
    }
    resolver.errors
}

/// Overlay one actual default's earlier-spot scope onto the same source AST.
pub(crate) fn declared_overlay(base: &Resolved, extra: &Resolved) -> Resolved {
    let mut result = base.clone();
    for (target, added) in
        result.expressions.iter_mut().zip(extra.expressions.iter())
    {
        if added.is_some() {
            target.clone_from(added);
        }
    }
    for (target, added) in result.patterns.iter_mut().zip(extra.patterns.iter())
    {
        if added.is_some() {
            target.clone_from(added);
        }
    }
    for (target, added) in result.types.iter_mut().zip(extra.types.iter()) {
        if added.is_some() {
            target.clone_from(added);
        }
    }
    result
}

/// Resolve one declared spot default of a declaration module, with the
/// spots before it in scope by name and site. Its other names are the
/// prelude's and the commands'; what does not resolve stays unresolved.
#[cfg(test)]
fn resolve_declared_expression(
    module: &Module,
    declarations: &Declarations,
    home: &Origin,
    value: ExprId,
    spots: &[(String, Span)],
    owner: Option<&str>,
) -> (Resolved, Vec<Error>) {
    resolve_declared_expression_in_sources(
        module,
        declarations,
        home,
        value,
        spots,
        owner,
        crate::library::SourceContext::raw(&[]),
    )
}

pub(crate) fn resolve_declared_expression_in_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    home: &Origin,
    value: ExprId,
    spots: &[(String, Span)],
    owner: Option<&str>,
    sources: crate::library::SourceContext<'a>,
) -> (Resolved, Vec<Error>) {
    let mut resolver =
        declared_resolver(module, declarations, home, owner, sources);
    let scope = spots
        .iter()
        .map(|(name, site)| (name.clone(), Target::Local { site: *site }))
        .collect();
    resolver.scopes.push(scope);
    // A written binding owns its annotation; other declared expressions
    // (including signature defaults) do not reach unrelated bindings.
    let annotation = module.entries.iter().find_map(|entry| {
        let Entry::Line(id) = entry else { return None };
        let ExprKind::Bind {
            annotation,
            value: body,
            ..
        } = module.expressions[id.0].kind
        else {
            return None;
        };
        (body == value).then_some(annotation).flatten()
    });
    if let Some(annotation) = annotation {
        resolver.declared_signature(annotation);
    }
    resolver.expr(value, Position::Other);
    (resolver.resolved, resolver.errors)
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

struct Resolver<'a> {
    module: &'a Module,
    declarations: &'a Declarations,
    files: &'a [(String, Module)],
    sources: crate::library::SourceContext<'a>,
    resolved: Resolved,
    /// The module frame: items and imports.
    frame: Vec<Defined>,
    frame_index: [alloc::collections::BTreeMap<String, usize>; 2],
    /// A session's accepted lines, after the module frame.
    frame_in: Option<&'a Frame>,
    context: Option<(&'a str, &'a Resolved)>,
    /// The file-level bindings after the walk.
    top: Vec<(String, Target)>,
    /// The stem of a used module being checked as one.
    own: Option<&'a str>,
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

impl<'a> Resolver<'a> {
    fn new(
        module: &'a Module,
        declarations: &'a Declarations,
        files: &'a [(String, Module)],
    ) -> Self {
        Self {
            module,
            declarations,
            files,
            sources: crate::library::SourceContext::raw(files),
            resolved: Resolved {
                context_owner: None,
                documentation_links: Vec::new(),
                references: Vec::new(),
                expressions: Targets(vec![None; module.expressions.len()]),
                patterns: Targets(vec![None; module.patterns.len()]),
                types: Targets(vec![None; module.types.len()]),
                exports: Vec::new(),
                imports: Vec::new(),
                definitions: Vec::new(),
            },
            frame: Vec::new(),
            frame_index: [
                alloc::collections::BTreeMap::new(),
                alloc::collections::BTreeMap::new(),
            ],
            frame_in: None,
            context: None,
            top: Vec::new(),
            own: None,
            lookup_home: None,
            mode: ImportMode::Partial,
            reached: Vec::new(),
            scopes: Vec::new(),
            self_type: None,
            structural_self: false,
            parameters: Vec::new(),
            members: alloc::collections::BTreeMap::new(),
            errors: Vec::new(),
            declaring: None,
            error_sites: alloc::collections::BTreeMap::new(),
            documented: alloc::collections::BTreeSet::new(),
            namespace_roots: false,
        }
    }

    /// Record an error once: a record type and its constructor share a
    /// name, so a duplicate type is found twice at one site.
    fn error(&mut self, span: Span, reason: Reason) {
        let error = Error { span, reason };
        let earlier = self.error_sites.entry(span).or_default();
        if !earlier.iter().any(|index| self.errors[*index] == error) {
            earlier.push(self.errors.len());
            self.errors.push(error);
        }
    }

    fn unchecked(&mut self, span: Span, form: Unchecked) {
        self.error(span, Reason::NotYetChecked { form });
    }

    // ---- the module frame -------------------------------------------

    fn collect(&mut self) {
        for entry in &self.module.entries {
            match entry {
                Entry::Item(item) => match &item.kind {
                    // A `use` is sequential: the walk brings its names.
                    ItemKind::Impl { .. } | ItemKind::Use { .. } => {}
                    ItemKind::Type {
                        name,
                        base,
                        members,
                        limits,
                        ..
                    } => {
                        if matches!(
                            &item.kind,
                            ItemKind::Type { resource: true, .. }
                        ) {
                            self.error(name.span, Reason::DeclarationForm);
                            continue;
                        }
                        self.case(name, true);
                        let limited = base.is_some() || !limits.is_empty();
                        if !limited && members.is_none() {
                            self.error(name.span, Reason::DeclarationForm);
                            continue;
                        }
                        self.define(
                            name,
                            Space::Type,
                            Target::Type {
                                origin: Origin::This,
                                name: last(name),
                            },
                            item.public,
                        );
                        if let Some(members) = members {
                            self.constructors(name, members, item.public);
                        } else if limits.iter().any(|limit| {
                            matches!(limit, crate::ast::Limit::Test(_))
                        }) || base.is_some_and(|id| {
                            test_base(
                                self.module,
                                &self.declarations.prelude.module,
                                id,
                                0,
                            ) || self.base_gate(id)
                        }) {
                            self.define(
                                name,
                                Space::Value,
                                Target::Type {
                                    origin: Origin::This,
                                    name: last(name),
                                },
                                item.public,
                            );
                        }
                    }
                    ItemKind::Declare { name, .. } => {
                        self.error(name.span, Reason::DeclarationForm);
                    }
                },
                Entry::Line(id) => self.main_line(*id),
            }
        }
        for entry in &self.module.entries {
            if let Entry::Item(item) = entry {
                if let ItemKind::Impl {
                    target,
                    claim,
                    members,
                } = &item.kind
                {
                    self.impl_item(*target, members, claim.is_some());
                }
            }
        }
    }

    /// Follow submodules, then import the final module or exported name.
    fn import(&mut self, name: &ImportName, public: bool) {
        let binding = Name {
            segments: vec![String::from(name.local())],
            span: name.binding_span(),
        };
        let (module, mut consumed) = imports::import_root(name);
        let origin = self.import_origin(&module);
        let Some(mut origin) = origin else {
            self.error(name.span, Reason::UnknownModule);
            return;
        };
        if let Origin::File(stem) = &origin {
            if self.mode != ImportMode::Scan && self.cycle(stem) {
                self.error(name.span, Reason::ImportCycle);
            }
            if self.mode == ImportMode::Unit {
                self.used_faults(name.span, stem);
            }
        }
        self.reference_import(name, Space::Value);
        self.reference_import(name, Space::Type);
        let root = origin.clone();
        while let Some(member) = name.segments.get(consumed) {
            let Some(Target::Module(child)) =
                self.exported(&origin, member, Space::Value)
            else {
                break;
            };
            origin = child;
            consumed += 1;
        }
        let mut import = Import {
            root,
            module: origin.clone(),
            module_span: Span {
                start: name
                    .parts
                    .first()
                    .map_or(name.span.start, |span| span.start),
                end: name
                    .parts
                    .get(consumed - 1)
                    .map_or(name.span.end, |span| span.end),
            },
            module_spans: name.parts
                [usize::from(module.starts_with("self."))..consumed]
                .to_vec(),
            name_span: None,
            alias_span: name.alias.as_ref().map(|alias| alias.span),
            targets: Vec::new(),
        };
        if consumed == name.segments.len() {
            self.resolved.imports.push(import);
            self.case(&binding, false);
            self.define_import(
                name,
                &binding,
                Space::Value,
                Target::Module(origin),
                public,
            );
            return;
        }
        let member = &name.segments[consumed];
        import.name_span = name.parts.get(consumed).map(|first| Span {
            start: first.start,
            end: name.span.end,
        });
        if consumed + 1 == name.segments.len() {
            for space in [Space::Type, Space::Value] {
                if let Some(target) = self.exported(&origin, member, space) {
                    if import.targets.is_empty() {
                        self.case(
                            &binding,
                            matches!(
                                target,
                                Target::Type { .. }
                                    | Target::Constructor { .. }
                            ),
                        );
                    }
                    import.targets.push(target.clone());
                    self.define_import(name, &binding, space, target, public);
                }
            }
        }
        if import.targets.is_empty() {
            self.error(name.span, Reason::NotExported);
        }
        self.resolved.imports.push(import);
    }

    fn import_origin(&self, root: &str) -> Option<Origin> {
        self.select_import(root)
            .origin
            .filter(|origin| match origin {
                Origin::File(key) => self.file(key).is_some(),
                _ => true,
            })
    }

    fn select_import(&self, root: &str) -> imports::Selection {
        imports::select(
            root,
            self.lookup_value(root),
            self.own.or(self.lookup_home),
            self.own.or_else(|| self.context.map(|(stem, _)| stem)),
            self.sources,
        )
    }

    /// Whether `use stem` in the used module being checked closes an
    /// import cycle: it names that module, or a module loaded before it
    /// whose `use` lines reach it.
    fn cycle(&self, stem: &str) -> bool {
        let Some(own) = self.own else { return false };
        if stem == own {
            return true;
        }
        let position =
            |name: &str| self.files.iter().position(|(s, _)| s == name);
        if position(stem) >= position(own) {
            return false;
        }
        let mut seen = Vec::new();
        let mut pending = alloc::vec![String::from(stem)];
        while let Some(next) = pending.pop() {
            if next == own {
                return true;
            }
            if seen.contains(&next) {
                continue;
            }
            if let Some(module) = self.file(&next) {
                pending.extend(self.used(module, &next));
            }
            seen.push(next);
        }
        false
    }

    /// Report at `span` a cycle among, or a bare line in, the file
    /// modules `use stem` reaches that no earlier `use` reached.
    fn used_faults(&mut self, span: Span, stem: &str) {
        let mut reached = core::mem::take(&mut self.reached);
        let (cycle, main) = self.reach(stem, &mut Vec::new(), &mut reached);
        self.reached = reached;
        if cycle {
            self.error(span, Reason::ImportCycle);
        }
        if main {
            self.error(span, Reason::NoMain);
        }
    }

    /// Whether the file modules from `stem` on, past those `reached`,
    /// return to one on the `path` of uses that led here, and whether one
    /// has a line that is neither an item nor a binding.
    fn reach(
        &self,
        stem: &str,
        path: &mut Vec<String>,
        reached: &mut Vec<String>,
    ) -> (bool, bool) {
        if path.iter().any(|item| item == stem) {
            return (true, false);
        }
        if reached.iter().any(|r| r == stem) {
            return (false, false);
        }
        let Some(module) = self.file(stem) else {
            return (false, false);
        };
        let mut main = module.entries.iter().any(|entry| {
            matches!(entry, Entry::Line(id)
                if !matches!(module.expressions[id.0].kind, ExprKind::Bind { .. }))
        });
        let mut cycle = false;
        path.push(String::from(stem));
        for next in self.used(module, stem) {
            let (c, m) = self.reach(&next, path, reached);
            cycle |= c;
            main |= m;
        }
        path.pop();
        reached.push(String::from(stem));
        (cycle, main)
    }

    /// A host module or a supplied file module, by name.
    fn module_origin(&self, name: &str) -> Option<Origin> {
        self.module_origin_at(name, self.own.or(self.lookup_home))
    }

    fn module_origin_at(
        &self,
        name: &str,
        home: Option<&str>,
    ) -> Option<Origin> {
        if name != "self"
            && !name.starts_with("self.")
            && self.declarations.get_module(name).is_some()
        {
            return Some(Origin::Host(String::from(name)));
        }
        module_key(home, name)
            .filter(|key| self.file(key).is_some())
            .map(Origin::File)
    }

    fn used(&self, module: &Module, home: &str) -> Vec<String> {
        imported_modules_sources(
            module,
            self.declarations,
            self.sources,
            Some(home),
            None,
        )
        .into_iter()
        .filter_map(|(root, _)| {
            match self.module_origin_at(&root, Some(home)) {
                Some(Origin::File(key)) => Some(key),
                _ => None,
            }
        })
        .collect()
    }

    fn file(&self, name: &str) -> Option<&Module> {
        self.files
            .iter()
            .find(|(stem, _)| stem == name)
            .map(|(_, module)| module)
    }

    /// A public name of a host or file module.
    fn exported(
        &self,
        origin: &Origin,
        name: &str,
        space: Space,
    ) -> Option<Target> {
        self.exported_binding(origin, name, space)
            .map(|binding| binding.target)
    }

    fn exported_binding(
        &self,
        origin: &Origin,
        name: &str,
        space: Space,
    ) -> Option<Binding> {
        self.exported_path(origin, name, space, &mut Vec::new())
    }

    /// Follow public imports without changing the original declaration identity.
    fn exported_path(
        &self,
        origin: &Origin,
        name: &str,
        space: Space,
        seen: &mut Vec<(Origin, String, Space)>,
    ) -> Option<Binding> {
        let key = (origin.clone(), String::from(name), space);
        if seen.contains(&key) {
            return None;
        }
        seen.push(key);
        let found = (|| match origin {
            Origin::Host(module) => {
                if space == Space::Value {
                    let child = alloc::format!("{module}.{name}");
                    if self.declarations.get_module(&child).is_some() {
                        return Some(Binding::direct(Target::Module(
                            Origin::Host(child),
                        )));
                    }
                }
                let namespace = self.declarations.get_module(module)?;
                let direct = match space {
                    Space::Value => {
                        namespace_value(namespace, origin.clone(), name).filter(
                            |_| namespace.value(name).is_none_or(|d| d.public),
                        )
                    }
                    Space::Type => namespace
                        .ty(name)
                        .filter(|declared| declared.public)
                        .and_then(|_| {
                            namespace_type(namespace, origin.clone(), name)
                        }),
                };
                let declared = match space {
                    Space::Value => namespace.value(name).is_some(),
                    Space::Type => namespace.ty(name).is_some(),
                };
                let direct = direct.map(Binding::direct);
                if declared {
                    direct
                } else {
                    direct.or_else(|| {
                        self.reexported(
                            &namespace.module,
                            origin,
                            name,
                            space,
                            seen,
                        )
                    })
                }
            }
            Origin::File(stem) => {
                let module = self.file(stem)?;
                if module.resource_declarations() {
                    return None;
                }
                file_export(
                    module,
                    &self.declarations.prelude.module,
                    origin,
                    name,
                    space,
                )
                .map(Binding::direct)
                .or_else(|| {
                    if space == Space::Value
                        && top_bindings(module)
                            .any(|(bound, _, _)| bound == name)
                    {
                        None
                    } else {
                        self.reexported(module, origin, name, space, seen)
                    }
                })
            }
            _ => None,
        })();
        seen.pop();
        found
    }

    /// Replay import bindings in their own module's source order.
    #[allow(
        clippy::too_many_lines,
        reason = "ordered replay preserves raw diagnostics and bound-owner shadows"
    )]
    fn reexported(
        &self,
        module: &Module,
        owner: &Origin,
        name: &str,
        space: Space,
        seen: &mut Vec<(Origin, String, Space)>,
    ) -> Option<Binding> {
        let home = match owner {
            Origin::File(key) => Some(key.as_str()),
            _ => None,
        };
        let bound_owner = self.sources.owns_row(home);
        let mut roots =
            alloc::collections::BTreeMap::<String, Option<Binding>>::new();
        for entry in &module.entries {
            let Entry::Item(item) = entry else {
                if bound_owner {
                    if let Entry::Line(id) = entry {
                        if let ExprKind::Bind { pattern, .. } =
                            module.expressions[id.0].kind
                        {
                            let mut shadows =
                                alloc::collections::BTreeMap::new();
                            imports::shadow(module, pattern, &mut shadows);
                            for local in shadows.into_keys() {
                                roots.insert(local, None);
                            }
                        }
                    }
                }
                continue;
            };
            let ItemKind::Use { names } = &item.kind else {
                continue;
            };
            for path in names {
                let exported = item.public && path.local() == name;
                let (first, consumed) = imports::import_root(path);
                let binding = if !bound_owner {
                    roots.get(&first).cloned().flatten().or_else(|| {
                        self.module_origin_at(&first, home).map(|origin| {
                            Binding::direct(Target::Module(origin))
                        })
                    })
                } else if first == "self" || first.starts_with("self.") {
                    imports::select(&first, None, home, home, self.sources)
                        .origin
                        .map(|origin| Binding::direct(Target::Module(origin)))
                } else if let Some(binding) = roots.get(&first) {
                    binding.clone()
                } else {
                    imports::select(
                        &first,
                        self.global_value(&first),
                        home,
                        home,
                        self.sources,
                    )
                    .origin
                    .map(|origin| Binding::direct(Target::Module(origin)))
                };
                let Some(binding) = binding else { continue };
                if bound_owner
                    && matches!(&binding.target, Target::Module(Origin::File(key)) if self.file(key).is_none())
                {
                    continue;
                }
                let mut target = Some(binding);
                for (index, segment) in
                    path.segments[consumed..].iter().enumerate()
                {
                    let Some(Binding {
                        target: Target::Module(module),
                        ..
                    }) = target
                    else {
                        target = None;
                        break;
                    };
                    let member_space = if exported
                        && index + consumed + 1 == path.segments.len()
                    {
                        space
                    } else {
                        Space::Value
                    };
                    target = self.exported_path(
                        &module,
                        segment,
                        member_space,
                        seen,
                    );
                }
                let Some(mut target) = target else { continue };
                if let Some(alias) = &path.alias {
                    target.alias = Some(Alias {
                        origin: owner.clone(),
                        site: alias.span,
                    });
                }
                if bound_owner || matches!(&target.target, Target::Module(_)) {
                    roots.insert(
                        String::from(path.local()),
                        matches!(&target.target, Target::Module(_))
                            .then(|| target.clone()),
                    );
                }
                if exported
                    && (space == Space::Value
                        || !matches!(target.target, Target::Module(_)))
                {
                    return Some(target);
                }
            }
        }
        None
    }

    /// Whether `ty`'s namespace has `member`: an impl member of the
    /// type in its owning module. `None` when we cannot read that module.
    fn has_member(&self, ty: &Target, member: &str) -> Option<Membership> {
        if let Target::Type {
            origin: Origin::Line(line),
            name,
        } = ty
        {
            // Its impls are in this module or in accepted lines.
            let frame = self.frame_in?;
            let lines = frame.impls.get(&(*line, name.clone()));
            let found = core::iter::once(self.module)
                .chain(frame.lines.get(*line).map(|l| &l.module))
                .chain(lines.into_iter().flatten().filter_map(|index| {
                    frame.lines.get(*index).map(|line| &line.module)
                }))
                .map(|module| self.impl_has(module, name, member, false))
                .find(|membership| *membership != Membership::Absent)
                .unwrap_or(Membership::Absent);
            return Some(found);
        }
        let (module, name) = match ty {
            Target::Type {
                origin: Origin::This,
                name,
            } => (self.module, name),
            Target::Type {
                origin: Origin::Prelude,
                name,
            } => (&self.declarations.prelude.module, name),
            Target::Type {
                origin: Origin::Commands,
                name,
            } => (&self.declarations.commands.as_ref()?.module, name),
            Target::Type {
                origin: Origin::Host(host),
                name,
            } => (&self.declarations.get_module(host)?.module, name),
            Target::Type {
                origin: Origin::File(stem),
                name,
            } => {
                // Another file module's inherent member must be `pub`.
                return Some(self.impl_has(
                    self.file(stem)?,
                    name,
                    member,
                    self.resolved.context_owner.as_deref() != Some(stem),
                ));
            }
            _ => return None,
        };
        Some(self.impl_has(module, name, member, false))
    }

    /// Whether an impl of the type `name` in `module` has `member`; with
    /// `public`, an inherent member that is not `pub` is [`Membership::
    /// Private`] rather than visible.
    fn impl_has(
        &self,
        module: &Module,
        name: &str,
        member: &str,
        public: bool,
    ) -> Membership {
        let mut hidden = false;
        for entry in &module.entries {
            let Entry::Item(item) = entry else { continue };
            let ItemKind::Impl {
                target, members, ..
            } = &item.kind
            else {
                continue;
            };
            if named(module, *target).as_deref() != Some(name) {
                continue;
            }
            for entry in members {
                if let ImplMember::Named {
                    name,
                    public: visible,
                    ..
                } = entry
                {
                    if last(name) == member {
                        if *visible || !public || module.claim_member(name.span)
                        {
                            return Membership::Visible;
                        }
                        hidden = true;
                    }
                }
            }
        }
        if hidden {
            return Membership::Private;
        }
        if matches!(member, "eq" | "cmp" | "show" | "default") && module.entries.iter().any(|entry| matches!(entry,
            Entry::Item(crate::ast::Item { kind: ItemKind::Type { name: n, members: Some(_), .. }, .. }) if last(n) == name)) {
            return Membership::Visible;
        }
        for entry in &module.entries {
            if let Entry::Item(crate::ast::Item {
                kind:
                    ItemKind::Type {
                        name: n,
                        base: Some(base),
                        members: Some(_),
                        ..
                    },
                ..
            }) = entry
            {
                if last(n) == name
                    && self.claim_member(module, *base, member, &mut Vec::new())
                {
                    return Membership::Visible;
                }
            }
        }
        Membership::Absent
    }

    fn claim_member(
        &self,
        module: &Module,
        id: TypeId,
        member: &str,
        visiting: &mut Vec<String>,
    ) -> bool {
        match &module.types[id.0].kind {
            TypeKind::Both(parts) => parts
                .iter()
                .any(|p| self.claim_member(module, *p, member, visiting)),
            TypeKind::Named { name, .. } => {
                let text = name.segments.join(".");
                if visiting.contains(&text) {
                    return false;
                }
                visiting.push(text);
                let candidates = [module, &self.declarations.prelude.module];
                let found = candidates.iter().find_map(|m| {
                    m.entries.iter().find_map(|e| match e {
                        Entry::Item(crate::ast::Item {
                            kind:
                                ItemKind::Type {
                                    name: n,
                                    base,
                                    limits,
                                    members: None,
                                    ..
                                },
                            ..
                        }) if last(n) == last(name) => Some((*m, base, limits)),
                        _ => None,
                    })
                });
                let result = found.is_some_and(|(m,base,limits)| limits.iter().any(|l| matches!(l,crate::ast::Limit::Member { name, .. } if last(name) == member)) || base.is_some_and(|b| self.claim_member(m,b,member,visiting)));
                visiting.pop();
                result
            }
            _ => false,
        }
    }

    /// A record's constructor is the type's name; a sum's are its members.
    fn constructors(&mut self, ty: &Name, members: &[Member], public: bool) {
        let mut sum = false;
        let mut seen: Vec<&Name> = Vec::new();
        for member in members {
            match member {
                Member::Field(field) => {
                    self.case(&field.name, false);
                    self.field_once(&mut seen, &field.name);
                }
                Member::Constructor { name, fields, .. } => {
                    sum = true;
                    self.case(name, true);
                    let mut own: Vec<&Name> = Vec::new();
                    for field in fields {
                        self.case(&field.name, false);
                        self.field_once(&mut own, &field.name);
                    }
                    self.define(
                        name,
                        Space::Value,
                        Target::Constructor {
                            origin: Origin::This,
                            ty: last(ty),
                            name: last(name),
                        },
                        public,
                    );
                }
            }
        }
        if !sum {
            self.define(
                ty,
                Space::Value,
                Target::Constructor {
                    origin: Origin::This,
                    ty: last(ty),
                    name: last(ty),
                },
                public,
            );
        }
    }

    /// One field per name in a record or a constructor.
    fn field_once<'n>(&mut self, seen: &mut Vec<&'n Name>, name: &'n Name) {
        let text = last(name);
        if let Some(first) = seen.iter().find(|n| last(n) == text) {
            let first = first.span;
            self.error(name.span, Reason::Duplicate { first });
        } else {
            seen.push(name);
        }
    }

    /// `impl T` belongs to the module declaring T and supplies its members.
    fn impl_item(
        &mut self,
        target: TypeId,
        members: &[ImplMember],
        claimed: bool,
    ) {
        let span = self.module.types[target.0].span;
        if let Some(name) = named(self.module, target) {
            if let Some(Target::Type { origin, name }) = self.lookup_type(&name)
            {
                if self.owner(&origin).is_some_and(|(module, _)| module.entries.iter().any(|entry| matches!(entry,
                    Entry::Item(crate::ast::Item { kind: ItemKind::Type { name: n, base, members: None, limits, .. }, .. })
                        if last(n) == name && (base.is_some() || !limits.is_empty())))) {
                    self.error(span, Reason::LimitedImpl);
                    return;
                }
            }
        }
        // An accepted line's type is the session's own.
        let local = named(self.module, target).is_some_and(|name| {
            self.defined(&name, Space::Type).map_or_else(
                || {
                    self.frame_in.and_then(|f| f.types.get(&name)).is_some_and(
                        |target| {
                            matches!(
                                target,
                                Target::Type {
                                    origin: Origin::Line(_),
                                    ..
                                }
                            )
                        },
                    )
                },
                |defined| matches!(defined.target, Target::Type { .. }),
            )
        });
        if !local
            && named(self.module, target)
                .is_some_and(|name| self.lookup_type(&name).is_some())
        {
            self.error(span, Reason::ImplOutsideModule);
        }
        let ty = named(self.module, target).unwrap_or_default();
        for member in members {
            let ImplMember::Named { name, .. } = member else {
                continue;
            };
            self.case(name, false);
            if let (
                Some(frame),
                Some(Target::Type {
                    origin: Origin::Line(line),
                    name: owner,
                }),
            ) = (self.frame_in, self.lookup_type(&ty))
            {
                if let Some(first) =
                    frame.members.get(&((line, owner), last(name)))
                {
                    let first = Span {
                        start: first.0,
                        end: first.1,
                    };
                    if !claimed || !self.claim_site(first) {
                        self.error(name.span, Reason::Duplicate { first });
                        continue;
                    }
                }
            }
            // One definition per (type, name), owned by the meaning.
            let text = last(name);
            let key = (ty.clone(), text);
            if let Some((first, prior_claim)) = self.members.get(&key) {
                if !(claimed && *prior_claim) {
                    let first = *first;
                    self.error(name.span, Reason::Duplicate { first });
                    continue;
                }
            }
            self.members.entry(key).or_insert((name.span, claimed));
        }
    }

    fn claim_site(&self, site: Span) -> bool {
        core::iter::once(self.module).chain(self.frame_in.into_iter().flat_map(|f| f.lines.iter().map(|l| &l.module))).any(|module| module.entries.iter().any(|e| matches!(e,Entry::Item(item) if matches!(item.kind,ItemKind::Impl { claim: Some(_), .. }) && item.span.start <= site.start && site.end <= item.span.end)))
    }

    /// A used module holds items and bindings only.
    fn main_line(&mut self, id: ExprId) {
        let expr = &self.module.expressions[id.0];
        if self.own.is_some() && !matches!(expr.kind, ExprKind::Bind { .. }) {
            self.error(expr.span, Reason::NoMain);
        }
    }

    fn define(
        &mut self,
        name: &Name,
        space: Space,
        target: Target,
        public: bool,
    ) {
        let text = last(name);
        if let Some(first) = self.defined(&text, space) {
            let first = first.site;
            self.error(name.span, Reason::Duplicate { first });
            return;
        }
        if matches!(
            (&target, self.lookup_value(&text)),
            (Target::Constructor { .. }, Some(Target::Type { .. }))
                | (Target::Type { .. }, Some(Target::Constructor { .. }))
        ) && matches!(space, Space::Value)
        {
            self.error(name.span, Reason::Duplicate { first: name.span });
            return;
        }
        if public {
            self.resolved.exports.push(Export {
                name: text.clone(),
                target: target.clone(),
                span: name.span,
            });
        }
        self.frame_index[space as usize].insert(text.clone(), self.frame.len());
        self.frame.push(Defined {
            alias: None,
            name: text,
            space,
            target,
            site: name.span,
        });
    }

    fn case(&mut self, name: &Name, uppercase: bool) {
        if name.is_uppercase() != uppercase {
            self.error(name.span, Reason::CaseRule { uppercase });
        }
    }

    // ---- lookup -----------------------------------------------------

    fn lookup_value(&self, name: &str) -> Option<Target> {
        for scope in self.scopes.iter().rev() {
            if let Some((_, target)) =
                scope.iter().rev().find(|(n, _)| n == name)
            {
                return Some(target.clone());
            }
        }
        if let Some(defined) = self.defined(name, Space::Value) {
            return Some(defined.target.clone());
        }
        if let Some(target) = self.frame_in.and_then(|f| f.values.get(name)) {
            return Some(target.clone());
        }
        if let Some(target) = self.contextual(name, false) {
            return Some(target);
        }
        self.global_value(name)
    }

    fn global_value(&self, name: &str) -> Option<Target> {
        let declarations = self.declarations;
        namespace_value(&declarations.prelude, Origin::Prelude, name)
            .or_else(|| {
                declarations
                    .get_module(name)
                    .map(|_| Target::Module(Origin::Host(name.to_string())))
            })
            .or_else(|| {
                declarations.commands.as_ref().and_then(|commands| {
                    namespace_value(commands, Origin::Commands, name)
                })
            })
    }

    fn defined(&self, name: &str, space: Space) -> Option<&Defined> {
        self.frame_index[space as usize]
            .get(name)
            .map(|i| &self.frame[*i])
    }

    fn lookup_type(&self, name: &str) -> Option<Target> {
        if let Some(defined) = self.defined(name, Space::Type) {
            return Some(defined.target.clone());
        }
        if let Some(target) = self.frame_in.and_then(|f| f.types.get(name)) {
            return Some(target.clone());
        }
        if let Some(target) = self.contextual(name, true) {
            return Some(target);
        }
        let declarations = self.declarations;
        namespace_type(&declarations.prelude, Origin::Prelude, name).or_else(
            || {
                declarations.commands.as_ref().and_then(|commands| {
                    namespace_type(commands, Origin::Commands, name)
                })
            },
        )
    }

    fn contextual(&self, name: &str, ty: bool) -> Option<Target> {
        let (stem, owner) = self.context?;
        let definition = owner.definitions.iter().rev().find(|definition| {
            definition.name == name && definition.ty == ty
        })?;
        let origin = Origin::File(String::from(stem));
        Some(match &definition.target {
            Target::Local { .. } => Target::Value {
                origin,
                name: String::from(name),
            },
            target => contextual_target(target, &origin),
        })
    }

    // ---- the walk ---------------------------------------------------

    fn walk(&mut self) {
        self.scopes.push(Vec::new());
        for entry in &self.module.entries {
            match entry {
                Entry::Item(item) => match &item.kind {
                    ItemKind::Use { names, .. } => {
                        for name in names {
                            self.import(name, item.public);
                        }
                    }
                    ItemKind::Declare { .. } => {
                        self.documentation(item.doc.as_ref());
                    }
                    ItemKind::Type {
                        resource: _,
                        name,
                        parameters,
                        members,
                        base,
                        limits,
                    } => {
                        self.self_type = Some(last(name));
                        self.parameters =
                            parameters.iter().map(|p| last(&p.name)).collect();
                        self.documentation(item.doc.as_ref());
                        for parameter in parameters {
                            if let Some(bound) = parameter.bound {
                                self.ty(bound);
                            }
                            if let Some(default) = parameter.default {
                                self.ty(default);
                            }
                        }
                        if let Some(base) = base {
                            match &self.module.types[base.0].kind {
                                TypeKind::Both(parts) => {
                                    for part in parts {
                                        self.ty(*part);
                                    }
                                }
                                _ => self.ty(*base),
                            }
                        }
                        for limit in limits {
                            match limit {
                                crate::ast::Limit::Member { ty, .. } => {
                                    self.ty(*ty);
                                }
                                crate::ast::Limit::Test(id) => {
                                    self.scopes.push(vec![(
                                        String::from("self"),
                                        Target::Local { site: name.span },
                                    )]);
                                    self.expr(*id, Position::Other);
                                    self.scopes.pop();
                                }
                            }
                        }
                        self.walk_type_members(
                            members.as_deref().unwrap_or(&[]),
                        );
                        self.self_type = None;
                        self.parameters.clear();
                    }
                    ItemKind::Impl {
                        target,
                        claim,
                        members,
                    } => {
                        self.walk_impl(
                            *target,
                            *claim,
                            members,
                            false,
                            item.doc.as_ref(),
                        );
                    }
                },
                Entry::Line(id) => self.line(*id),
            }
        }
        if let Some(text) = self.module.doc.as_ref() {
            self.documentation_body(text);
        }
        self.top = self.scopes.pop().unwrap_or_default();
    }

    fn walk_type_members(&mut self, members: &[Member]) {
        let mut fields = Vec::new();
        for member in members {
            match member {
                Member::Field(field) => {
                    self.documentation(field.doc.as_ref());
                    self.ty(field.ty);
                    if let Some(default) = field.default {
                        self.scopes.push(fields.clone());
                        self.default_expression(default);
                        self.scopes.pop();
                    }
                    fields.push((
                        last(&field.name),
                        Target::Local {
                            site: field.name.span,
                        },
                    ));
                }
                Member::Constructor { fields, doc, .. } => {
                    self.documentation(doc.as_ref());
                    for field in fields {
                        self.documentation(field.doc.as_ref());
                        self.ty(field.ty);
                    }
                }
            }
        }
    }

    fn structural_parameters(&mut self, target: TypeId) {
        let TypeKind::Array { element, length } =
            &self.module.types[target.0].kind
        else {
            return;
        };
        self.structural_self = true;
        self.parameters.clear();
        for id in [element, length] {
            if let TypeKind::Named { name, arguments } =
                &self.module.types[id.0].kind
            {
                if arguments.is_empty() && name.segments.len() == 1 {
                    self.parameters.push(last(name));
                }
            }
        }
    }

    fn walk_impl(
        &mut self,
        target: TypeId,
        claim: Option<TypeId>,
        members: &[ImplMember],
        declared_signatures: bool,
        doc: Option<&crate::documentation::Text>,
    ) {
        if let TypeKind::Named { arguments, .. } =
            &self.module.types[target.0].kind
        {
            self.parameters = arguments
                .iter()
                .filter_map(|id| match &self.module.types[id.0].kind {
                    TypeKind::Named { name, arguments }
                        if arguments.is_empty() && name.segments.len() == 1 =>
                    {
                        Some(last(name))
                    }
                    _ => None,
                })
                .collect();
        }
        self.ty(target);
        self.self_type = named(self.module, target);
        self.documentation(doc);
        if let Some(claim) = claim {
            self.ty(claim);
        }
        for member in members {
            match member {
                ImplMember::Named {
                    name,
                    annotation,
                    value,
                    doc,
                    ..
                } => {
                    self.documentation(doc.as_ref());
                    if let Some(annotation) = annotation {
                        if declared_signatures {
                            self.declared_signature(*annotation);
                        } else {
                            self.ty(*annotation);
                        }
                    }
                    match value {
                        Some(value) => {
                            self.expr(*value, Position::Other);
                        }
                        None => self.error(name.span, Reason::DeclarationForm),
                    }
                }
                ImplMember::Constructor { arm, doc } => {
                    self.documentation(doc.as_ref());
                    self.arm(arm);
                }
            }
        }
        self.self_type = None;
        self.parameters.clear();
    }

    /// A line of a file, block or group: a binding is visible after it.
    fn line(&mut self, id: ExprId) {
        let ExprKind::Bind {
            pattern,
            annotation,
            value,
            doc,
            ..
        } = &self.module.expressions[id.0].kind
        else {
            self.expr(id, Position::Other);
            return;
        };
        if let Some(annotation) = annotation {
            self.ty(*annotation);
        }
        // An arm binding's own name is in scope in its arms.
        let recursive = self.recursive(*pattern, *value);
        if let Some(name) = recursive {
            self.local(name);
        }
        self.arms_of(recursive, *value);
        match &self.module.patterns[pattern.0].kind {
            // `Nothing = e` is a binding pattern on a constructor;
            // another uppercase name is a binding against the case rule.
            PatternKind::Name(name)
                if name.is_uppercase()
                    && !matches!(
                        self.lookup_value(&name.segments[0]),
                        Some(Target::Constructor { .. })
                    ) =>
            {
                self.error(name.span, Reason::CaseRule { uppercase: false });
            }
            _ if recursive.is_some() => {}
            _ => self.bind(*pattern),
        }
        self.documentation(doc.as_ref());
    }

    /// The name of a binding `name = arms`, which its arms may call.
    fn recursive(&self, pattern: PatternId, value: ExprId) -> Option<&'a Name> {
        let module = self.module;
        match (
            &module.patterns[pattern.0].kind,
            &module.expressions[value.0].kind,
        ) {
            (PatternKind::Name(name), ExprKind::Arms(_))
                if !name.is_uppercase() =>
            {
                Some(name)
            }
            _ => None,
        }
    }

    fn expr(&mut self, id: ExprId, position: Position) {
        let expr = &self.module.expressions[id.0];
        match &expr.kind {
            ExprKind::Literal(Literal::Affixed(affixed))
                if bytes(affixed).is_none() =>
            {
                self.unchecked(expr.span, Unchecked::Affix);
            }
            ExprKind::Literal(_)
            | ExprKind::Word(_)
            | ExprKind::Path(_)
            | ExprKind::Selector(_) => {}
            ExprKind::Name(name) => {
                let target = self.value_name(name, position);
                self.resolved.expressions[id.0] = target;
            }
            ExprKind::Instance { name, arguments } => {
                let target = self.value_name(name, Position::Other);
                self.resolved.expressions[id.0] = target;
                for argument in arguments {
                    self.ty(*argument);
                }
            }
            ExprKind::Record { name, fields } => {
                let target = self.record_name(name);
                let names: Vec<_> = fields.iter().map(|f| &f.name).collect();
                self.fields(target.as_ref(), &names);
                self.resolved.expressions[id.0] = target;
                for field in fields {
                    self.expr(field.value, Position::Other);
                }
            }
            ExprKind::Call {
                callee, arguments, ..
            } => self.call(*callee, arguments),
            ExprKind::Field { value, .. } | ExprKind::Not { value, .. } => {
                self.expr(*value, Position::Other);
            }
            ExprKind::Group(lines) | ExprKind::Block(lines) => {
                self.scopes.push(Vec::new());
                for line in lines {
                    self.line(*line);
                }
                self.scopes.pop();
            }
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                for item in items {
                    self.expr(*item, Position::Other);
                }
            }
            ExprKind::Outcome { payload, .. } => {
                if let Some(payload) = payload {
                    self.expr(*payload, Position::Other);
                }
            }
            ExprKind::Binary { .. } | ExprKind::Pipe { .. } => self.chain(id),
            ExprKind::Bind {
                pattern,
                annotation,
                value,
                doc,
                ..
            } => {
                self.inner_binding(*pattern, *annotation, *value, doc.as_ref());
            }
            ExprKind::With { value, body, .. } => {
                self.expr(*value, Position::Other);
                self.expr(*body, Position::Other);
            }
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                self.expr(*condition, Position::Other);
                self.expr(*then_body, Position::Other);
                if let Some(else_body) = else_body {
                    self.expr(*else_body, Position::Other);
                }
            }
            ExprKind::Arms(arms) => {
                for arm in arms {
                    self.arm(arm);
                }
            }
        }
    }

    /// A flat chain nests to the left: walk its spine without a frame
    /// per operator, in source order.
    fn chain(&mut self, id: ExprId) {
        let mut rights = Vec::new();
        let mut node = id;
        while let ExprKind::Binary { left, right, .. }
        | ExprKind::Pipe { left, right, .. } =
            &self.module.expressions[node.0].kind
        {
            rights.push(*right);
            node = *left;
        }
        self.expr(node, Position::Other);
        for right in rights.into_iter().rev() {
            self.expr(right, Position::Other);
        }
    }

    /// A binding as an arm body or a `with` body binds nothing visible
    /// after it; an arm binding still sees itself.
    fn inner_binding(
        &mut self,
        pattern: PatternId,
        annotation: Option<TypeId>,
        value: ExprId,
        doc: Option<&crate::documentation::Text>,
    ) {
        if let Some(annotation) = annotation {
            self.ty(annotation);
        }
        self.scopes.push(Vec::new());
        let recursive = self.recursive(pattern, value);
        if let Some(name) = recursive {
            self.local(name);
        }
        self.arms_of(recursive, value);
        if recursive.is_none() {
            self.bind(pattern);
        }
        self.documentation(doc);
        self.scopes.pop();
    }

    /// The value of a binding; an arm binding's arms know their binding
    /// while their heads are bound.
    fn arms_of(&mut self, recursive: Option<&'a Name>, value: ExprId) {
        let outer = self.declaring;
        self.declaring = recursive.map(|name| name.span);
        self.expr(value, Position::Other);
        self.declaring = outer;
    }

    /// A callee stands in value position; an argument may be text.
    fn call(&mut self, callee: ExprId, arguments: &[crate::ast::Argument]) {
        self.expr(callee, Position::Other);
        // A derived constructor called from outside its module has only
        // the public fields as spots.
        let shape = self.resolved.expressions[callee.0]
            .as_ref()
            .filter(|t| matches!(t, Target::Constructor { .. }))
            .and_then(|t| self.shape(t))
            .filter(|shape| shape.foreign && !shape.written);
        let public = shape
            .as_ref()
            .map_or(usize::MAX, |s| s.fields.iter().filter(|f| f.1).count());
        let private_flag = arguments.iter().any(|argument| matches!(&argument.kind, crate::ast::ArgumentKind::Flag { name, .. } if shape.as_ref().is_some_and(|s| s.fields.iter().any(|f| f.0 == *name && !f.1))));
        let mut positional = 0;
        for argument in arguments {
            match &argument.kind {
                crate::ast::ArgumentKind::Positional(value) => {
                    self.expr(*value, Position::Argument);
                    if positional == public && !private_flag {
                        let field = shape.as_ref().and_then(|s| {
                            s.fields.iter().find(|f| !f.1).map(|f| f.0.clone())
                        });
                        if let Some(field) = field {
                            self.error(
                                argument.span,
                                Reason::PrivateField { field },
                            );
                        }
                    }
                    positional += 1;
                }
                crate::ast::ArgumentKind::Flag { name, value } => {
                    if let Some(value) = value {
                        self.expr(*value, Position::Argument);
                    }
                    let private = shape.as_ref().is_some_and(|s| {
                        s.fields.iter().any(|f| f.0 == *name && !f.1)
                    });
                    if private {
                        self.error(
                            argument.span,
                            Reason::PrivateField {
                                field: name.clone(),
                            },
                        );
                    }
                }
            }
        }
    }

    /// The fields a record form names must exist and, outside the
    /// type's module, be public.
    fn fields(&mut self, target: Option<&Target>, names: &[&Name]) {
        let Some(shape) = target.and_then(|t| self.shape(t)) else {
            return;
        };
        for name in names {
            let text = last(name);
            match shape.fields.iter().find(|f| f.0 == text) {
                None => self.error(name.span, Reason::UnknownField),
                Some((_, false)) if shape.foreign => {
                    self.error(name.span, Reason::PrivateField { field: text });
                }
                Some(_) => {}
            }
        }
    }

    /// The declared fields behind a record type, `Self`, or a
    /// constructor, when its module is one we can read.
    fn shape(&self, target: &Target) -> Option<Shape> {
        let (module, foreign, ty, constructor) = match target {
            Target::SelfType => {
                (self.module, false, self.self_type.clone()?, None)
            }
            Target::Type { origin, name } => {
                let (module, foreign) = self.owner(origin)?;
                (module, foreign, name.clone(), None)
            }
            Target::Constructor { origin, ty, name } => {
                let (module, foreign) = self.owner(origin)?;
                (module, foreign, ty.clone(), Some(name.clone()))
            }
            _ => return None,
        };
        let members = module.entries.iter().find_map(|entry| match entry {
            Entry::Item(item) => match &item.kind {
                ItemKind::Type { name, members, .. } if last(name) == ty => {
                    members.as_ref()
                }
                _ => None,
            },
            Entry::Line(_) => None,
        })?;
        let fields: Vec<(String, bool)> = match constructor {
            // A sum constructor's fields are its payload, always visible.
            Some(name) if name != ty => members
                .iter()
                .find_map(|member| match member {
                    Member::Constructor {
                        name: c, fields, ..
                    } if last(c) == name => Some(fields),
                    _ => None,
                })?
                .iter()
                .map(|f| (last(&f.name), true))
                .collect(),
            _ => members
                .iter()
                .filter_map(|member| match member {
                    Member::Field(f) => Some((last(&f.name), f.public)),
                    Member::Constructor { .. } => None,
                })
                .collect(),
        };
        let written = module.entries.iter().any(|entry| match entry {
            Entry::Item(item) => match &item.kind {
                ItemKind::Impl {
                    target, members, ..
                } => {
                    named(module, *target).as_deref() == Some(&ty)
                        && members.iter().any(|m| {
                            matches!(m, ImplMember::Constructor { .. })
                        })
                }
                _ => false,
            },
            Entry::Line(_) => false,
        });
        Some(Shape {
            fields,
            foreign,
            written,
        })
    }

    /// The module that owns a declaration, and whether it is another one.
    fn owner(&self, origin: &Origin) -> Option<(&Module, bool)> {
        let (module, foreign) = match origin {
            Origin::This => (self.module, false),
            Origin::Prelude => (&self.declarations.prelude.module, true),
            Origin::Commands => {
                (&self.declarations.commands.as_ref()?.module, true)
            }
            Origin::Host(host) => {
                (&self.declarations.get_module(host)?.module, true)
            }
            Origin::File(stem) => (self.file(stem)?, true),
            // The session is one module for privacy.
            Origin::Line(_) => (self.frame_in?.module(origin)?, false),
        };
        let contextual = matches!(origin, Origin::File(stem)
            if self.resolved.context_owner.as_deref() == Some(stem));
        Some((
            module,
            foreign && !contextual && !core::ptr::eq(module, self.module),
        ))
    }

    /// A head binds its parameters in order; a default sees the earlier
    /// ones; the guard and body see them all.
    fn arm(&mut self, arm: &Arm) {
        for documentation in &arm.documentation {
            self.documentation_body(&documentation.text);
        }
        self.scopes.push(Vec::new());
        for pattern in &arm.patterns {
            self.bind(*pattern);
        }
        // The body may name its binding; a default of a function written
        // in it belongs to that function.
        let declaring = self.declaring.take();
        if let Some(guard) = arm.guard {
            self.expr(guard, Position::Other);
        }
        self.expr(arm.body, Position::Other);
        self.declaring = declaring;
        self.scopes.pop();
    }

    /// Bind a pattern's names in the innermost scope; constructor and
    /// type names in it resolve.
    fn bind(&mut self, id: PatternId) {
        let module = self.module;
        bindings::walk(module, id, &mut |site| match site {
            bindings::Site::Shorthand(name) => self.local(name),
            bindings::Site::Pattern(id) => self.bind_node(id),
        });
    }

    fn bind_node(&mut self, id: PatternId) {
        let pattern = &self.module.patterns[id.0];
        match &pattern.kind {
            PatternKind::Literal(Literal::Affixed(affixed))
                if bytes(affixed).is_none() =>
            {
                self.unchecked(pattern.span, Unchecked::Affix);
            }
            PatternKind::Name(name) => {
                if name.is_uppercase() {
                    let target = self.value_name(name, Position::Other);
                    self.resolved.patterns[id.0] = target;
                } else {
                    self.local(name);
                }
            }
            PatternKind::Constructor { name, .. } => {
                if self.gate(name) {
                    let target = self.lookup_type(&name.segments[0]);
                    self.reference_name(name, Space::Type);
                    self.resolved.patterns[id.0] = target;
                } else {
                    let target = self.value_name(name, Position::Other);
                    self.resolved.patterns[id.0] = target;
                }
            }
            PatternKind::Default { name, value } => {
                self.default_expression(*value);
                self.local(name);
            }
            PatternKind::Record { name, fields, .. } => {
                let target = self.record_name(name);
                let names: Vec<_> = fields.iter().map(|f| &f.name).collect();
                self.fields(target.as_ref(), &names);
                self.resolved.patterns[id.0] = target;
            }
            _ => {}
        }
    }

    fn base_gate(&self, id: TypeId) -> bool {
        match &self.module.types[id.0].kind {
            TypeKind::Named { name, .. } => {
                let Some(Target::Type { origin, name }) =
                    self.lookup_type(&last(name))
                else {
                    return false;
                };
                self.owner(&origin).is_some_and(|(module, _)| {
                    test_chain(
                        module,
                        &self.declarations.prelude.module,
                        &name,
                        0,
                    )
                })
            }
            TypeKind::Both(parts) | TypeKind::Either(parts) => {
                parts.iter().any(|p| self.base_gate(*p))
            }
            TypeKind::Not(inner) => self.base_gate(*inner),
            _ => false,
        }
    }

    /// A pattern head that names a type and no value: a gate.
    fn gate(&self, name: &Name) -> bool {
        let [first] = name.segments.as_slice() else {
            return false;
        };
        (self.lookup_value(first).is_none()
            || matches!(self.lookup_value(first), Some(Target::Type { .. })))
            && self.lookup_type(first).is_some()
    }

    fn local(&mut self, name: &Name) {
        let target = Target::Local { site: name.span };
        if let Some(scope) = self.scopes.last_mut() {
            scope.push((last(name), target));
        }
    }

    /// A name in value position, with its qualified tail as members.
    fn missing_value(&self, name: &str, qualified: bool) -> Reason {
        if !qualified && self.lookup_type(name).is_some() {
            return Reason::NoGate { name: name.into() };
        }
        if !qualified {
            // `use m` brings the module, not its names: say which
            // module in scope exports this one.
            let exporter = self.resolved.imports.iter().find_map(|import| {
                if import.name_span.is_some() {
                    return None;
                }
                let module = match &import.module {
                    Origin::Host(name) | Origin::File(name) => name.clone(),
                    _ => return None,
                };
                self.exported(&import.module, name, Space::Value)
                    .map(|_| module)
            });
            if let Some(module) = exporter {
                return Reason::UnknownNameIn {
                    module,
                    name: name.into(),
                };
            }
        }
        Reason::UnknownName
    }

    fn value_name(
        &mut self,
        name: &Name,
        position: Position,
    ) -> Option<Target> {
        let target = self.value_name_target(name, position);
        if target.is_some() {
            self.reference_name(name, Space::Value);
        }
        target
    }

    fn value_name_target(
        &mut self,
        name: &Name,
        position: Position,
    ) -> Option<Target> {
        let first = &name.segments[0];
        let qualified = name.segments.len() > 1;
        // `X.a`: a type's namespace, when `X` names a type.
        if qualified
            && (first == "Self" || first.starts_with(char::is_uppercase))
        {
            let ty = if first == "Self" {
                if self.self_type.is_none() && !self.structural_self {
                    self.error(name.span, Reason::SelfOutsideBody);
                    return None;
                }
                Some(Target::SelfType)
            } else {
                self.lookup_type(first)
            };
            if let Some(ty) = ty {
                return self.type_member(ty, name, 1);
            }
        }
        let head = if first == "Self" {
            if self.self_type.is_some() || self.structural_self {
                Some(Target::SelfType)
            } else {
                self.error(name.span, Reason::SelfOutsideBody);
                return None;
            }
        } else {
            self.lookup_value(first)
        };
        let Some(head) = head else {
            if !qualified && position == Position::Argument {
                return Some(Target::Word);
            }
            let reason = self.missing_value(first, qualified);
            self.error(name.span, reason);
            return None;
        };
        if !qualified {
            return Some(head);
        }
        // `m.a`: a module's export, which must exist; `m.T.a` reads the
        // namespace of its type `T`, as `T.a` does.
        let mut head = head;
        let mut at = 1;
        while let Target::Module(origin) = &head {
            if at == name.segments.len() {
                return Some(head);
            }
            if let Some(child @ Target::Module(_)) =
                self.exported(origin, &name.segments[at], Space::Value)
            {
                head = child;
                at += 1;
                continue;
            }
            let ty = &name.segments[at];
            if name.segments.len() > at + 1
                && ty.starts_with(char::is_uppercase)
            {
                if let Some(ty) = self.exported(origin, ty, Space::Type) {
                    return self.type_member(ty, name, at + 1);
                }
            }
            let Some(export) =
                self.exported(origin, &name.segments[at], Space::Value)
            else {
                self.error(name.span, Reason::UnknownMember);
                return None;
            };
            return Some(members(export, &name.segments[at + 1..]));
        }
        Some(members(head, &name.segments[at..]))
    }

    /// A type's member, followed by any value-member tail.
    fn type_member(
        &mut self,
        ty: Target,
        name: &Name,
        at: usize,
    ) -> Option<Target> {
        let member = &name.segments[at];
        match self.has_member(&ty, member) {
            Some(Membership::Absent) => {
                self.error(name.span, Reason::UnknownMember);
                return None;
            }
            Some(Membership::Private) => {
                self.error(
                    name.span,
                    Reason::PrivateMember {
                        member: member.clone(),
                    },
                );
                return None;
            }
            Some(Membership::Visible) | None => {}
        }
        let head = Target::TypeMember {
            ty: Box::new(ty),
            member: member.clone(),
        };
        Some(members(head, &name.segments[at + 1..]))
    }

    /// The uppercase name before `{`: a record type, or a sum's
    /// constructor with fields, such as `Rect { w, h }`.
    fn record_name(&mut self, name: &Name) -> Option<Target> {
        let target = self.record_name_target(name);
        if target.is_some() {
            self.reference_name(name, Space::Type);
        }
        target
    }

    fn record_name_target(&mut self, name: &Name) -> Option<Target> {
        if name.segments.len() == 1 && name.segments[0] != "Self" {
            if let Some(ty) = self.lookup_type(&name.segments[0]) {
                return Some(ty);
            }
            if let Some(constructor @ Target::Constructor { .. }) =
                self.lookup_value(&name.segments[0])
            {
                return Some(constructor);
            }
            self.error(name.span, Reason::UnknownType);
            return None;
        }
        self.type_name(name)
    }

    /// A name in type position.
    fn type_name(&mut self, name: &Name) -> Option<Target> {
        let target = self.type_name_target(name);
        if target.is_some() {
            self.reference_name(name, Space::Type);
        }
        target
    }

    fn type_name_target(&mut self, name: &Name) -> Option<Target> {
        let first = &name.segments[0];
        if first == "Self" {
            if self.self_type.is_some() || self.structural_self {
                if name.segments.len() != 1 {
                    self.error(name.span, Reason::UnknownType);
                    return None;
                }
                return Some(Target::SelfType);
            }
            self.error(name.span, Reason::SelfOutsideBody);
            return None;
        }
        if name.segments.len() > 1 {
            let mut origin = match self.lookup_value(first) {
                Some(Target::Module(origin)) => Some(origin),
                None if self.namespace_roots => self.module_origin(first),
                _ => None,
            };
            for (at, member) in name.segments.iter().enumerate().skip(1) {
                let found = origin.as_ref().and_then(|origin| {
                    self.exported(origin, member, Space::Type).or_else(|| {
                        self.exported(origin, member, Space::Value).filter(
                            |target| matches!(target, Target::Module(_)),
                        )
                    })
                });
                if at + 1 == name.segments.len() {
                    if found.is_none() {
                        self.error(name.span, Reason::UnknownType);
                    }
                    return found;
                }
                origin = match found {
                    Some(Target::Module(origin)) => Some(origin),
                    _ => None,
                };
            }
        }
        if name.segments.len() == 1 && self.parameters.contains(first) {
            return Some(Target::Variable(first.clone()));
        }
        if let Some(target) = self.lookup_type(first) {
            return Some(target);
        }
        if name.is_uppercase() {
            self.error(name.span, Reason::UnknownType);
            None
        } else if let Some(Target::Module(origin)) = self.lookup_value(first) {
            // `Rd<fs>`: an API reference.
            Some(Target::Module(origin))
        } else if NUMERIC.contains(&first.as_str()) {
            let upper = first.to_ascii_uppercase();
            self.error(name.span, Reason::NumericName { upper });
            None
        } else {
            Some(Target::Variable(first.clone()))
        }
    }

    fn declared_signature(&mut self, id: TypeId) {
        let mut current = id;
        if let TypeKind::Qualified { constraints, ty } =
            &self.module.types[current.0].kind
        {
            self.signature_constraints(constraints);
            current = *ty;
        }
        while let TypeKind::Function { parameter, result } =
            &self.module.types[current.0].kind
        {
            let parameter = match &self.module.types[parameter.0].kind {
                TypeKind::Labeled { ty, .. } => *ty,
                _ => *parameter,
            };
            self.ty(parameter);
            current = *result;
        }
        self.ty(current);
    }

    fn signature_constraints(
        &mut self,
        constraints: &[crate::ast::Constraint],
    ) {
        for constraint in constraints {
            match &constraint.kind {
                crate::ast::ConstraintKind::Named { class, .. } => {
                    self.ty(*class);
                }
                crate::ast::ConstraintKind::Member { ty, .. } => self.ty(*ty),
            }
        }
    }

    fn ty(&mut self, id: TypeId) {
        let ty = &self.module.types[id.0];
        match &ty.kind {
            TypeKind::Unit => {}
            TypeKind::Named { name, arguments } => {
                let target = self.type_name(name);
                self.resolved.types[id.0] = target;
                for argument in arguments {
                    self.ty(*argument);
                }
            }
            TypeKind::Array { element, length } => {
                self.ty(*element);
                self.ty(*length);
            }
            TypeKind::Number(_) => (),
            TypeKind::Function { parameter, result } => {
                self.ty(*parameter);
                self.ty(*result);
            }
            TypeKind::Sum(parts)
            | TypeKind::Tuple(parts)
            | TypeKind::Both(parts)
            | TypeKind::Either(parts) => {
                for part in parts {
                    self.ty(*part);
                }
            }
            TypeKind::Not(inner) => {
                self.ty(*inner);
            }
            TypeKind::Qualified { constraints, ty } => {
                self.signature_constraints(constraints);
                self.ty(*ty);
            }
            TypeKind::Labeled { .. } => {
                self.error(ty.span, Reason::DeclarationForm);
            }
        }
    }
}

/// The numeric types' spellings before 06, which earn a hint.
const NUMERIC: [&str; 10] = [
    "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "f32", "f64",
];

/// `head.a.b`: the remaining segments as members of the checker's.
fn members(head: Target, rest: &[String]) -> Target {
    if rest.is_empty() {
        head
    } else {
        Target::Members {
            head: Box::new(head),
            members: rest.to_vec(),
        }
    }
}

/// A `pub` name of a file module, read syntactically.
fn file_export(
    module: &Module,
    prelude: &Module,
    origin: &Origin,
    name: &str,
    space: Space,
) -> Option<Target> {
    // Marked types belong only to trusted Host registration. This invalid source
    // module cannot export indirect signatures, constructors or containing types.
    if module.resource_declarations() {
        return None;
    }
    let origin = origin.clone();
    for entry in &module.entries {
        match entry {
            Entry::Item(item) if item.public => match (&item.kind, space) {
                (ItemKind::Type { name: ty, .. }, Space::Type)
                    if last(ty) == name =>
                {
                    return Some(Target::Type {
                        origin,
                        name: name.to_string(),
                    });
                }
                (
                    ItemKind::Type {
                        name: ty, members, ..
                    },
                    Space::Value,
                ) => {
                    if members.is_none() {
                        if last(ty) == name
                            && test_chain(module, prelude, name, 0)
                        {
                            return Some(Target::Type {
                                origin,
                                name: name.to_string(),
                            });
                        }
                        continue;
                    }
                    let sum = members
                        .iter()
                        .flatten()
                        .any(|m| matches!(m, Member::Constructor { .. }));
                    let constructor = if sum {
                        members.iter().flatten().any(
                            |m| matches!(m, Member::Constructor { name: c, .. } if last(c) == name),
                        )
                    } else {
                        last(ty) == name
                    };
                    if constructor {
                        return Some(Target::Constructor {
                            origin,
                            ty: last(ty),
                            name: name.to_string(),
                        });
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    // Its final binding of the name decides.
    let exported = space == Space::Value
        && top_bindings(module)
            .filter(|(bound, _, _)| bound == name)
            .last()
            .is_some_and(|(_, public, _)| public);
    exported.then(|| Target::Value {
        origin,
        name: name.to_string(),
    })
}

/// Bindings before a default in its actual lambda head, including destructuring.
pub(crate) fn declared_pattern_scope(
    module: &Module,
    value: ExprId,
) -> Option<Vec<(String, Span)>> {
    for expression in &module.expressions {
        let ExprKind::Arms(arms) = &expression.kind else {
            continue;
        };
        for arm in arms {
            let mut earlier = Vec::new();
            let mut found = None;
            for pattern in &arm.patterns {
                bindings::walk(module, *pattern, &mut |site| {
                    let name = match site {
                        bindings::Site::Shorthand(name) => Some(name),
                        bindings::Site::Pattern(id) => match &module.patterns
                            [id.0]
                            .kind
                        {
                            PatternKind::Name(name) if !name.is_uppercase() => {
                                Some(name)
                            }
                            PatternKind::Default {
                                name,
                                value: default,
                                ..
                            } => {
                                if *default == value {
                                    found = Some(earlier.clone());
                                }
                                Some(name)
                            }
                            _ => None,
                        },
                    };
                    if let Some(name) = name {
                        earlier.push((last(name), name.span));
                    }
                });
                if found.is_some() {
                    return found;
                }
            }
        }
    }
    None
}

/// Each file-level pattern binding: its name, visibility and exact site,
/// in written order.
fn top_bindings(
    module: &Module,
) -> impl Iterator<Item = (String, bool, Span)> + '_ {
    module.entries.iter().flat_map(|entry| {
        let mut names = Vec::new();
        if let Entry::Line(id) = entry {
            if let ExprKind::Bind {
                public, pattern, ..
            } = &module.expressions[id.0].kind
            {
                bindings::walk(module, *pattern, &mut |site| {
                    let name = match site {
                        bindings::Site::Shorthand(name) => Some(name),
                        bindings::Site::Pattern(id) => match &module.patterns
                            [id.0]
                            .kind
                        {
                            PatternKind::Name(name) if !name.is_uppercase() => {
                                Some(name)
                            }
                            PatternKind::Default { name, .. } => Some(name),
                            _ => None,
                        },
                    };
                    if let Some(name) = name {
                        names.push((last(name), *public, name.span));
                    }
                });
            }
        }
        names
    })
}

fn last(name: &Name) -> String {
    name.segments.last().cloned().unwrap_or_default()
}

/// `last(name) == text` without allocating; an empty name's last is `""`.
fn last_is(name: &Name, text: &str) -> bool {
    name.segments.last().map_or("", String::as_str) == text
}

/// The type a `Named` type syntax names, for `Self` in an impl.
fn named(module: &Module, id: TypeId) -> Option<String> {
    match &module.types[id.0].kind {
        TypeKind::Named { name, .. } => Some(last(name)),
        _ => None,
    }
}

/// A declared function, binding, or constructor of a namespace.
fn namespace_value(
    namespace: &Namespace,
    origin: Origin,
    name: &str,
) -> Option<Target> {
    if origin == Origin::Prelude && matches!(name, "Compile" | "Init") {
        return Some(Target::Type {
            origin,
            name: name.to_string(),
        });
    }
    if namespace.module.entries.iter().any(|e| matches!(e, Entry::Item(item) if matches!(&item.kind, ItemKind::Type { name: n, members: None, .. } if last_is(n, name)))) && test_chain(&namespace.module, &namespace.module, name, 0) {
        return Some(Target::Type { origin, name: name.to_string() });
    }
    if namespace.value(name).is_some() {
        return Some(Target::Value {
            origin,
            name: name.to_string(),
        });
    }
    namespace
        .types
        .iter()
        .find_map(|declared| match &declared.kind {
            Kind::Type { constructors, .. }
                if constructors.iter().any(|c| c == name) =>
            {
                Some(Target::Constructor {
                    origin: origin.clone(),
                    ty: declared.name.clone(),
                    name: name.to_string(),
                })
            }
            _ => None,
        })
}

fn namespace_type(
    namespace: &Namespace,
    origin: Origin,
    name: &str,
) -> Option<Target> {
    namespace.ty(name).map(|_| Target::Type {
        origin,
        name: name.to_string(),
    })
}

fn test_chain(
    module: &Module,
    prelude: &Module,
    name: &str,
    depth: usize,
) -> bool {
    if depth > crate::parse::MAX_NESTING {
        return false;
    }
    let declaration = module.entries.iter().find_map(|entry| {
        let Entry::Item(item) = entry else {
            return None;
        };
        if let ItemKind::Type {
            name: n,
            base,
            limits,
            ..
        } = &item.kind
        {
            if last_is(n, name) {
                return Some((base, limits));
            }
        }
        None
    });
    if let Some((base, limits)) = declaration {
        limits
            .iter()
            .any(|l| matches!(l, crate::ast::Limit::Test(_)))
            || base.is_some_and(|id| test_base(module, prelude, id, depth + 1))
    } else if !core::ptr::eq(module, prelude) {
        test_chain(prelude, prelude, name, depth + 1)
    } else {
        false
    }
}
fn test_base(
    module: &Module,
    prelude: &Module,
    id: TypeId,
    depth: usize,
) -> bool {
    match &module.types[id.0].kind {
        TypeKind::Named { name, .. } => {
            test_chain(module, prelude, &last(name), depth)
        }
        TypeKind::Both(parts) | TypeKind::Either(parts) => {
            parts.iter().any(|p| test_base(module, prelude, *p, depth))
        }
        TypeKind::Not(inner) => test_base(module, prelude, *inner, depth),
        _ => false,
    }
}

/// Timing forms are identified by origin, so user declarations may shadow them.
pub(crate) fn timing(target: Option<&Target>) -> Option<crate::limits::Phase> {
    match target {
        Some(Target::Type {
            origin: Origin::Prelude,
            name,
        }) if name == "Compile" => Some(crate::limits::Phase::Compile),
        Some(Target::Type {
            origin: Origin::Prelude,
            name,
        }) if name == "Init" => Some(crate::limits::Phase::Init),
        _ => None,
    }
}

impl Resolver<'_> {
    fn default_expression(&mut self, value: ExprId) {
        let mut allowed: Vec<_> = self
            .scopes
            .first()
            .into_iter()
            .chain(self.scopes.last())
            .flat_map(|scope| scope.iter().map(|(_, target)| target.clone()))
            .collect();
        if let Some(frame) = self.frame_in {
            allowed.extend(frame.values.values().cloned());
        }
        self.expr(value, Position::Other);
        let span = self.module.expressions[value.0].span;
        let mut errors = Vec::new();
        for (id, target) in self.resolved.expressions() {
            let expression = &self.module.expressions[id.0];
            if expression.span.start < span.start
                || expression.span.end > span.end
            {
                continue;
            }
            let mut root = target;
            while let Target::Members { head, .. } = root {
                root = head;
            }
            let Target::Local { site } = root else {
                continue;
            };
            let own = self.declaring == Some(*site);
            if !own
                && (allowed.contains(root)
                    || (span.start <= site.start && site.end <= span.end))
            {
                continue;
            }
            let mut name = expression.span;
            if let ExprKind::Name(written)
            | ExprKind::Instance { name: written, .. } = &expression.kind
            {
                if let Some(first) = written.segments.first() {
                    name.end = name.start + first.len();
                }
            }
            errors.push((name, own));
        }
        for (span, own) in errors {
            let reason = if own {
                Reason::SelfDefault
            } else {
                Reason::DefaultScope
            };
            self.error(span, reason);
        }
    }
}

#[cfg(test)]
mod declared_binding_annotation_tests {
    use super::*;

    #[test]
    fn declared_binding_annotations_resolve_class_variable_and_qualified_nominal_identity(
    ) {
        let mut declarations = Declarations::new();
        declarations
            .module("types", "pub type Box { pub n: Integer }")
            .expect("types header");
        let text = "pub keep: Eq a => a -> a = x => x\npub typed: types.Box -> types.Box = x => x";
        declarations.module("probe", text).expect("probe header");
        let module = &declarations.get_module("probe").expect("probe").module;
        let (resolved, groups) = resolve_declared_source(
            module,
            &declarations,
            &Origin::Host("probe".into()),
        );
        assert!(
            groups.iter().all(|(_, errors)| errors.is_empty()),
            "{groups:?}"
        );
        let mut eq = 0;
        let mut boxes = 0;
        let mut variables = 0;
        for (index, ty) in module.types.iter().enumerate() {
            let crate::ast::TypeKind::Named { name, .. } = &ty.kind else {
                continue;
            };
            match name.segments.as_slice() {
                [name] if name == "Eq" => {
                    assert_eq!(
                        resolved.ty(TypeId(index)),
                        Some(&Target::Type {
                            origin: Origin::Prelude,
                            name: "Eq".into()
                        })
                    );
                    eq += 1;
                }
                [name] if name == "a" => {
                    assert_eq!(
                        resolved.ty(TypeId(index)),
                        Some(&Target::Variable("a".into()))
                    );
                    variables += 1;
                }
                [owner, name] if owner == "types" && name == "Box" => {
                    assert_eq!(
                        resolved.ty(TypeId(index)),
                        Some(&Target::Type {
                            origin: Origin::Host("types".into()),
                            name: "Box".into()
                        })
                    );
                    boxes += 1;
                }
                _ => (),
            }
        }
        assert_eq!((eq, boxes, variables), (1, 2, 2));
    }

    #[test]
    fn declared_binding_annotations_keep_missing_type_error_in_its_own_group() {
        let text = "pub good: Integer -> Integer = x => x\npub bad: Missing -> Integer = x => 0";
        let module = crate::parse::parse(crate::lex::lex(text))
            .expect("raw declared source");
        let declarations = Declarations::new();
        let (_, groups) = resolve_declared_source(
            &module,
            &declarations,
            &Origin::Host("probe".into()),
        );
        assert_eq!(groups.len(), 2);
        assert!(groups[0].1.is_empty());
        assert_eq!(groups[1].1.len(), 1);
        let error = &groups[1].1[0];
        assert_eq!(error.reason, Reason::UnknownType);
        assert_eq!(
            crate::token::Source::new(text).slice(error.span),
            Some("Missing")
        );
        assert!(
            groups[1].0.start <= error.span.start
                && error.span.end <= groups[1].0.end
        );
    }
}

#[cfg(test)]
mod declared_binding_direct_annotation_tests {
    use super::*;

    fn source() -> (&'static str, Declarations) {
        let text = "pub keep: Eq a => a -> a = x => x\npub bad: Missing -> Integer = x => 0\npub entry: (n: Integer = 7) -> Integer";
        let mut declarations = Declarations::new();
        declarations
            .module("probe", text)
            .expect("declaration source");
        (text, declarations)
    }

    #[test]
    fn declared_binding_annotation_direct_expression_resolves_exact_owner() {
        let (text, declarations) = source();
        let module = &declarations.get_module("probe").expect("probe").module;
        let bindings: Vec<_> = module
            .entries
            .iter()
            .filter_map(|entry| {
                let Entry::Line(id) = entry else { return None };
                let ExprKind::Bind { value, .. } =
                    module.expressions[id.0].kind
                else {
                    return None;
                };
                Some(value)
            })
            .collect();
        assert_eq!(bindings.len(), 2);
        let (resolved, errors) = resolve_declared_expression(
            module,
            &declarations,
            &Origin::Host("probe".into()),
            bindings[0],
            &[],
            None,
        );
        assert!(errors.is_empty(), "{errors:?}");
        let eq = module.types.iter().position(|ty| matches!(&ty.kind, TypeKind::Named { name, .. } if name.segments.as_slice() == ["Eq"])).expect("Eq type node");
        assert_eq!(
            resolved.ty(TypeId(eq)),
            Some(&Target::Type {
                origin: Origin::Prelude,
                name: "Eq".into()
            })
        );
        let (_, errors) = resolve_declared_expression(
            module,
            &declarations,
            &Origin::Host("probe".into()),
            bindings[1],
            &[],
            None,
        );
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].reason, Reason::UnknownType);
        assert_eq!(
            crate::token::Source::new(text).slice(errors[0].span),
            Some("Missing")
        );
    }

    #[test]
    fn declared_binding_annotation_non_binding_default_does_not_resolve_unrelated_annotations(
    ) {
        let (_, declarations) = source();
        let module = &declarations.get_module("probe").expect("probe").module;
        let value = module
            .types
            .iter()
            .find_map(|ty| {
                let TypeKind::Labeled { default, .. } = ty.kind else {
                    return None;
                };
                default
            })
            .expect("actual signature default");
        assert!(!module.entries.iter().any(|entry| matches!(entry, Entry::Line(id) if matches!(module.expressions[id.0].kind, ExprKind::Bind { value: body, .. } if body == value))));
        let (_, errors) = resolve_declared_expression(
            module,
            &declarations,
            &Origin::Host("probe".into()),
            value,
            &[],
            None,
        );
        assert!(
            errors.is_empty(),
            "unrelated Missing annotation is not reached: {errors:?}"
        );
    }
}

#[cfg(test)]
mod declared_signature_label_tests {
    use super::*;

    #[test]
    fn declared_signature_labels_resolve_underlying_types_and_leave_defaults_lazy(
    ) {
        let mut declarations = Declarations::new();
        declarations
            .module("types", "pub type Box { pub n: Integer }")
            .expect("qualified type");
        let text = "pub keep: Eq a => (seed: a) -> (copy: a = seed) -> a = seed copy => copy\npub boxed: (value: types.Box) -> types.Box = value => value\npub unused: (value: Integer = missing) -> Integer = value => value\npub type A { pub n: Integer }\nimpl A { pub own: (self: Self) -> Integer = self => self.n }";
        declarations
            .module("probe", text)
            .expect("declaration grammar");
        let module = &declarations.get_module("probe").expect("probe").module;
        let home = Origin::Host("probe".into());
        let (resolved, groups) =
            resolve_declared_source(module, &declarations, &home);
        assert!(
            groups.iter().all(|(_, errors)| errors.is_empty()),
            "{groups:?}"
        );
        let mut counts = (0, 0, 0);
        let mut prior = None;
        let mut copy = None;
        for (index, node) in module.types.iter().enumerate() {
            match &node.kind {
                TypeKind::Named { name, .. }
                    if name.segments.as_slice() == ["a"] =>
                {
                    assert_eq!(
                        resolved.ty(TypeId(index)),
                        Some(&Target::Variable("a".into()))
                    );
                    counts.0 += 1;
                }
                TypeKind::Named { name, .. }
                    if name.segments.as_slice() == ["types", "Box"] =>
                {
                    assert!(
                        matches!(resolved.ty(TypeId(index)), Some(Target::Type { origin: Origin::Host(owner), name }) if owner == "types" && name == "Box")
                    );
                    counts.1 += 1;
                }
                TypeKind::Named { name, .. }
                    if name.segments.as_slice() == ["Self"] =>
                {
                    assert_eq!(
                        resolved.ty(TypeId(index)),
                        Some(&Target::SelfType)
                    );
                    counts.2 += 1;
                }
                TypeKind::Labeled { name, .. } if last(name) == "seed" => {
                    prior = Some(name.span);
                }
                TypeKind::Labeled {
                    name,
                    default: Some(value),
                    ..
                } if last(name) == "copy" => copy = Some(*value),
                _ => (),
            }
        }
        assert!(counts.0 >= 3 && counts.1 == 2 && counts.2 == 1);
        let value = copy.expect("actual copy default");
        assert_eq!(
            resolved.expr(value),
            None,
            "signature walk does not eagerly resolve defaults"
        );
        let prior = prior.expect("earlier seed label");
        let (extra, errors) = resolve_declared_expression(
            module,
            &declarations,
            &home,
            value,
            &[("seed".into(), prior)],
            None,
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(extra.expr(value), Some(&Target::Local { site: prior }));
        let Entry::Line(body) = module.entries[0] else {
            panic!("binding")
        };
        let ExprKind::Bind { value, .. } = module.expressions[body.0].kind
        else {
            panic!("body")
        };
        let (direct, errors) = resolve_declared_expression(
            module,
            &declarations,
            &home,
            value,
            &[],
            None,
        );
        assert!(errors.is_empty(), "direct owning annotation: {errors:?}");
        assert!(module.types.iter().enumerate().filter(|(_, node)| matches!(&node.kind, TypeKind::Named { name, .. } if name.segments.as_slice() == ["a"])).any(|(index, _)| direct.ty(TypeId(index)) == Some(&Target::Variable("a".into()))));
    }

    #[test]
    fn declared_unknown_labeled_type_stays_in_its_group_and_ordinary_labels_stay_illegal(
    ) {
        let text =
            "pub good: (n: Integer) -> Integer = n => n\npub bad: (n: Missing) -> Integer = n => 0";
        let module = crate::parse::parse(crate::lex::lex(text))
            .expect("raw declaration");
        let declarations = Declarations::new();
        let (_, groups) = resolve_declared_source(
            &module,
            &declarations,
            &Origin::Host("probe".into()),
        );
        assert_eq!(groups.len(), 2);
        assert!(groups[0].1.is_empty());
        assert_eq!(groups[1].1.len(), 1);
        assert_eq!(groups[1].1[0].reason, Reason::UnknownType);
        assert_eq!(
            crate::token::Source::new(text).slice(groups[1].1[0].span),
            Some("Missing")
        );
        let module = crate::parse::parse(crate::lex::lex(
            "f: (n: Integer) -> Integer = n => n",
        ))
        .expect("ordinary annotation");
        let (_, errors) = resolve_partial(&module, &declarations, &[]);
        assert!(
            errors
                .iter()
                .any(|error| error.reason == Reason::DeclarationForm),
            "ordinary annotations do not acquire declaration labels: {errors:?}"
        );
    }
}

fn contextual_target(target: &Target, owner: &Origin) -> Target {
    let origin = |origin: &Origin| {
        if *origin == Origin::This {
            owner.clone()
        } else {
            origin.clone()
        }
    };
    match target {
        Target::Value { origin: at, name } => Target::Value {
            origin: origin(at),
            name: name.clone(),
        },
        Target::Type { origin: at, name } => Target::Type {
            origin: origin(at),
            name: name.clone(),
        },
        Target::Constructor {
            origin: at,
            ty,
            name,
        } => Target::Constructor {
            origin: origin(at),
            ty: ty.clone(),
            name: name.clone(),
        },
        Target::Module(at) => Target::Module(origin(at)),
        Target::Members { head, members } => Target::Members {
            head: Box::new(contextual_target(head, owner)),
            members: members.clone(),
        },
        Target::TypeMember { ty, member } => Target::TypeMember {
            ty: Box::new(contextual_target(ty, owner)),
            member: member.clone(),
        },
        other => other.clone(),
    }
}

#[cfg(test)]
mod original_context_tests {
    use super::*;

    #[test]
    fn private_prelude_structural_binders_preserve_ordinary_mode() {
        let declarations = Declarations::new();
        let module = &declarations.prelude.module;
        let original = resolve_original_context_catalog(
            module,
            &declarations,
            &Origin::Prelude,
            crate::library::SourceContext::raw(&[]),
        );
        assert!(original.is_empty(), "{original:?}");
        let (_, errors) = resolve_original_context_source(
            module,
            &declarations,
            &Origin::Prelude,
            crate::library::SourceContext::raw(&[]),
        );
        assert!(
            errors.iter().all(|(_, errors)| errors.is_empty()),
            "{errors:?}"
        );
        assert!(!resolve_declared_catalog(
            module,
            &declarations,
            &Origin::Prelude,
            crate::library::SourceContext::raw(&[])
        )
        .is_empty());
    }
}

#[cfg(test)]
mod teardown_tests {
    extern crate std;
    use super::*;
    #[test]
    fn public_fields_move_out_of_resolved() {
        // Compiles only while `Resolved` has no `Drop` (E0509 otherwise).
        let module = crate::parse::parse(crate::lex::lex("1")).unwrap();
        let resolved = resolve(&module, &Declarations::new(), &[]).unwrap();
        let Resolved {
            documentation_links,
            references,
            exports,
            imports,
            ..
        } = resolved;
        assert!(documentation_links.is_empty() && imports.is_empty());
        drop((references, exports));
    }
    #[test]
    fn deeply_nested_original_target_storage_drops_with_constant_stack() {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                let mut target = Target::Word;
                for n in 0..20_000 {
                    target = if n % 2 == 0 {
                        Target::TypeMember {
                            ty: Box::new(target),
                            member: String::new(),
                        }
                    } else {
                        Target::Members {
                            head: Box::new(target),
                            members: Vec::new(),
                        }
                    };
                }
                let resolved = Resolved {
                    context_owner: None,
                    documentation_links: Vec::new(),
                    references: Vec::new(),
                    expressions: Targets(vec![Some(target)]),
                    patterns: Targets(Vec::new()),
                    types: Targets(Vec::new()),
                    exports: Vec::new(),
                    imports: Vec::new(),
                    definitions: Vec::new(),
                };
                drop(resolved);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[cfg(test)]
mod nonowner_gates {
    use super::*;
    use crate::library::{self, Binding, Limits, Source};

    #[test]
    fn owner_rows_keep_raw_reach_and_initializer_edges() {
        let declarations = Declarations::new();
        let prepared = library::prepare_bound(
            &[
                Source {
                    name: "client",
                    text: "pub value = 1",
                    dependencies: &[],
                },
                Source {
                    name: "l1",
                    text: "pub value = 1",
                    dependencies: &[],
                },
                Source {
                    name: "target",
                    text: "pub value = 2",
                    dependencies: &[],
                },
            ],
            &["client", "l1"],
            &declarations,
            Limits {
                modules: 8,
                source_bytes: 1024,
            },
            &[
                Binding {
                    owner: "client",
                    local: "zq",
                    target: "target",
                },
                Binding {
                    owner: "l1",
                    local: "zq",
                    target: "target",
                },
            ],
        )
        .unwrap();
        let files: Vec<_> = [
            ("client", "use map.value"),
            ("map", "pub value = 9"),
            ("l1", "use l0.hop as h\nuse h.value as v\npub x = v"),
            ("l0", "pub use real as hop"),
            ("real", "pub value = 1"),
        ]
        .into_iter()
        .map(|(name, text)| {
            (
                String::from(name),
                crate::parse::parse(crate::lex::lex(text)).unwrap(),
            )
        })
        .collect();
        let sources = library::SourceContext::new(&files, Some(&prepared));
        let mut resolver = Resolver::new(&files[0].1, &declarations, &files);
        resolver.sources = sources;
        assert_eq!(resolver.used(&files[0].1, "client"), ["map"]);
        assert_eq!(resolver.used(&files[2].1, "l1"), ["l0", "l0"]);
        let entry = crate::parse::parse(crate::lex::lex("use client")).unwrap();
        let (entry_resolution, _) =
            resolve_partial(&entry, &declarations, &files);
        assert_eq!(
            crate::check::lower::file_order(
                &entry_resolution,
                &declarations,
                sources
            ),
            ["map", "client"]
        );
    }

    #[test]
    fn unrelated_rows_keep_raw_reexport_replay() {
        let declarations = Declarations::new();
        let prepared = library::prepare_bound(
            &[
                Source {
                    name: "authority",
                    text: "pub value = 1",
                    dependencies: &[],
                },
                Source {
                    name: "target",
                    text: "pub value = 2",
                    dependencies: &[],
                },
            ],
            &["authority"],
            &declarations,
            Limits {
                modules: 8,
                source_bytes: 1024,
            },
            &[Binding {
                owner: "authority",
                local: "leaf",
                target: "target",
            }],
        )
        .unwrap();
        let files: Vec<_> = [
            ("a", "use b.value as c\npub use c.value"),
            ("b", "pub value = 2"),
            ("c", "pub value = 99"),
        ]
        .into_iter()
        .map(|(name, text)| {
            (
                String::from(name),
                crate::parse::parse(crate::lex::lex(text)).unwrap(),
            )
        })
        .collect();
        let entry =
            crate::parse::parse(crate::lex::lex("use a.value\nvalue")).unwrap();
        let raw = resolve_partial(&entry, &declarations, &files);
        let bound = resolve_in_sources(
            &entry,
            &declarations,
            library::SourceContext::new(&files, Some(&prepared)),
            None,
            None,
        );
        assert_eq!(alloc::format!("{bound:?}"), alloc::format!("{raw:?}"));
    }

    #[test]
    fn unrelated_rows_keep_raw_reach_and_initializer_edges() {
        let declarations = Declarations::new();
        let prepared = library::prepare_bound(
            &[
                Source {
                    name: "authority",
                    text: "pub value = 1",
                    dependencies: &[],
                },
                Source {
                    name: "target",
                    text: "pub value = 2",
                    dependencies: &[],
                },
            ],
            &["authority"],
            &declarations,
            Limits {
                modules: 8,
                source_bytes: 1024,
            },
            &[Binding {
                owner: "authority",
                local: "leaf",
                target: "target",
            }],
        )
        .unwrap();
        let files: Vec<_> = [
            ("client", "use map.value"),
            ("map", "pub value = 9"),
            ("l1", "use l0.hop as h\nuse h.value as v\npub x = v"),
            ("l0", "pub use real as hop"),
            ("real", "pub value = 1"),
        ]
        .into_iter()
        .map(|(name, text)| {
            (
                String::from(name),
                crate::parse::parse(crate::lex::lex(text)).unwrap(),
            )
        })
        .collect();
        let sources = library::SourceContext::new(&files, Some(&prepared));
        let mut resolver = Resolver::new(&files[0].1, &declarations, &files);
        resolver.sources = sources;
        // The importing resolver owns a row, but the visited module does not.
        resolver.own = Some("authority");
        assert_eq!(resolver.used(&files[0].1, "client"), ["map"]);
        assert_eq!(resolver.used(&files[2].1, "l1"), ["l0", "l0"]);
        let entry = crate::parse::parse(crate::lex::lex("use client")).unwrap();
        let (entry_resolution, _) =
            resolve_partial(&entry, &declarations, &files);
        assert_eq!(
            crate::check::lower::file_order(
                &entry_resolution,
                &declarations,
                sources
            ),
            ["map", "client"]
        );
    }
}
