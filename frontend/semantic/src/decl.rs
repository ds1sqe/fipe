//! Declarations: what the checker knows before it types a line. The
//! prelude and every host declaration are Fipe source parsed by the
//! crate's own parser; a host supplies text, never a Rust type.

use crate::{
    ast::{
        syntax, Entry, ExprId, ExprKind, Item, ItemKind, Member, Module, Name,
        PatternKind, TypeId, TypeKind,
    },
    lex::lex,
    token::Span,
};
use alloc::{string::String, vec::Vec};

mod catalogue;
pub use catalogue::{diagnostics, visible};
pub(crate) mod claims;
pub(crate) mod docs;
#[doc(hidden)]
pub mod origin;
pub(crate) mod spots;
pub(crate) mod unchecked;
pub use crate::hir::origin::Origin;
pub use spots::Problem as SpotProblem;
#[doc(hidden)]
pub use unchecked::bytes;
pub use unchecked::Unchecked;

pub(crate) const PRELUDE: &str = include_str!("../prelude/prelude.fipe");

/// The prelude's source, which the spans of its declarations index.
#[must_use]
pub const fn prelude_source() -> &'static str {
    PRELUDE
}

/// The prelude, the host's command namespace and the host's modules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declarations {
    pub prelude: Namespace,
    pub commands: Option<Namespace>,
    pub modules: Vec<Namespace>,
}

impl Declarations {
    pub(crate) fn module_conflict_with_work<E>(
        &self,
        name: &str,
        namespace: &Namespace,
        work: &mut impl FnMut(u64) -> Result<(), E>,
    ) -> Result<Option<String>, E> {
        work(name.len() as u64)?;
        for (at, _) in name.match_indices('.') {
            work(name.len() as u64)?;
            let prefix = &name[..at];
            work(self.modules.len() as u64)?;
            for module in &self.modules {
                work(module.name.len() as u64)?;
                work(prefix.len() as u64)?;
            }
            let Some(parent) = self.get_module(prefix) else {
                continue;
            };
            let child = name[at + 1..].split('.').next().unwrap();
            work(parent.values.len() as u64)?;
            for value in &parent.values {
                work(value.name.len() as u64)?;
                work(child.len() as u64)?;
            }
            if parent.value(child).is_some() {
                let conflict = &name[..at + 1 + child.len()];
                work(1)?;
                work(conflict.len() as u64)?;
                return Ok(Some(String::from(conflict)));
            }
        }
        work(self.modules.len() as u64)?;
        for child in &self.modules {
            work(child.name.len() as u64)?;
            work(name.len() as u64)?;
            let Some((parent, member)) = child.name.rsplit_once('.') else {
                continue;
            };
            if parent != name {
                continue;
            }
            work(namespace.values.len() as u64)?;
            for value in &namespace.values {
                work(value.name.len() as u64)?;
                work(member.len() as u64)?;
            }
            if namespace.value(member).is_some() {
                work(1)?;
                work(child.name.len() as u64)?;
                return Ok(Some(child.name.clone()));
            }
        }
        Ok(None)
    }

    /// Complete classification, independent of which meanings a unit reaches.
    #[doc(hidden)]
    #[must_use]
    pub fn has_resources(&self) -> bool {
        self.commands.iter().chain(&self.modules).any(|namespace| {
            namespace
                .types
                .iter()
                .any(|ty| matches!(ty.kind, Kind::Type { resource: true, .. }))
        })
    }

    /// The immediate host submodules of a namespace.
    pub fn submodules<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Iterator<Item = &'a Namespace> {
        self.modules.iter().filter(move |module| {
            module
                .name
                .rsplit_once('.')
                .is_some_and(|(parent, _)| parent == name)
        })
    }

    #[must_use]
    pub fn get_module(&self, name: &str) -> Option<&Namespace> {
        self.modules.iter().find(|module| module.name == name)
    }
}

/// One declaration file.
///
/// The parsed source's arenas hold every type and default; `types` and
/// `values` are the names it declares, in separate namespaces, so an
/// opaque type and its constructor share a name.
///
/// It also keeps the exact text it was parsed from, empty for a parent
/// namespace made to hold a submodule and for one restored from a
/// transfer. The text is not public; it enters `Debug` and `==`, so two
/// declarations that differ only in a comment are different, even when
/// the comment keeps every span of the later text where it was.
///
/// `Namespace::default()` is empty and unnamed, and holds no text. Named,
/// it equals the namespace parsed from an empty text.
///
/// ```
/// use fipe_semantic::decl::Namespace;
///
/// let mut empty = Namespace::default();
/// assert!(empty.name.is_empty());
/// assert!(empty.types.is_empty() && empty.values.is_empty());
/// empty.name = "x".into();
/// assert_eq!(empty, Namespace::parse("x", "").unwrap());
///
/// let first = Namespace::parse("x", "# aaa\npub f: Integer -> Integer");
/// let second = Namespace::parse("x", "# bbb\npub f: Integer -> Integer");
/// assert_ne!(first.unwrap(), second.unwrap());
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Namespace {
    pub name: String,
    pub module: Module,
    pub types: Vec<Declared>,
    pub values: Vec<Declared>,
    /// The text this namespace was parsed from. It can be `""` while the
    /// namespace has entries: after a transfer restore, in the checking
    /// copy, or when built from `Default` plus the public fields. Empty
    /// text never means "no source".
    text: String,
}

impl Namespace {
    /// A namespace of `module` with nothing collected yet; `text` is what
    /// it was parsed from, or empty when no text stands behind it.
    pub(crate) fn uncollected(name: &str, module: Module, text: &str) -> Self {
        Self {
            name: String::from(name),
            module,
            types: Vec::new(),
            values: Vec::new(),
            text: String::from(text),
        }
    }

    /// The text this namespace was parsed from, byte for byte.
    ///
    /// It can be `""` while the namespace has entries: after a transfer
    /// restore, in the checking copy, or when built from `Default` plus
    /// the public fields. Empty text never means "no source".
    // Nothing outside the tests reads it yet.
    #[cfg(test)]
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// Written signature metadata, including an annotated written-value binding.
    /// Opaque aliases are retained rather than resolved or inferred.
    #[must_use]
    pub fn signature(&self, name: &str) -> Option<Kind> {
        let value = self.value(name)?;
        Some(match value.kind {
            Kind::Binding {
                annotation: Some(ty),
            } => signature(&self.module, ty),
            _ => value.kind.clone(),
        })
    }

    // Rebuild from ASTs so declaration checks never trust public table IDs.
    pub(crate) fn declared_context_with_work<E>(
        &self,
        others: &[(&str, &Module)],
        prepare: &mut impl FnMut(&str, &Module) -> Result<(), E>,
    ) -> Result<(Declarations, Origin), E> {
        let mut supplied = Vec::new();
        for (name, module) in others
            .iter()
            .copied()
            .chain(core::iter::once((self.name.as_str(), &self.module)))
        {
            prepare(name, module)?;
            // A checking copy rebuilt from the tree; no text stands behind it.
            let mut namespace = Self::uncollected(name, module.clone(), "");
            for index in 0..namespace.module.entries.len() {
                let _ = namespace.collect(index);
            }
            supplied.push(namespace);
        }
        let prelude = supplied
            .remove(supplied.iter().position(|n| n.name == "prelude").unwrap());
        let commands = supplied
            .iter()
            .position(|n| n.name == "commands")
            .map(|i| supplied.remove(i));
        let declarations = Declarations {
            prelude,
            commands,
            modules: supplied,
        };
        // Reserve known checker-input and error work before the deferred query.
        for namespace in core::iter::once(&declarations.prelude)
            .chain(declarations.commands.iter())
            .chain(declarations.modules.iter())
        {
            prepare(&namespace.name, &namespace.module)?;
        }
        let origin = match self.name.as_str() {
            "prelude" => Origin::Prelude,
            "commands" => Origin::Commands,
            _ => Origin::Host(self.name.clone()),
        };
        Ok((declarations, origin))
    }

    #[must_use]
    pub fn ty(&self, name: &str) -> Option<&Declared> {
        self.types.iter().find(|declared| declared.name == name)
    }

    #[must_use]
    pub fn value(&self, name: &str) -> Option<&Declared> {
        self.values.iter().find(|declared| declared.name == name)
    }

    pub(crate) fn collect(&mut self, index: usize) -> Result<(), Error> {
        Self::collect_into(
            &self.module,
            index,
            &mut self.types,
            &mut self.values,
        )
    }

    fn collect_into(
        module: &Module,
        index: usize,
        type_table: &mut Vec<Declared>,
        value_table: &mut Vec<Declared>,
    ) -> Result<(), Error> {
        let (types, values) = match &module.entries[index] {
            Entry::Item(item) => item_names(module, item),
            Entry::Line(id) => (Vec::new(), alloc::vec![binding(module, *id)?]),
        };
        for declared in types {
            Self::push(type_table, declared)?;
        }
        for declared in values {
            Self::push(value_table, declared)?;
        }
        Ok(())
    }

    // Validate the declaration tables before the checker relies on them.
    pub(crate) fn metadata_matches_source(&self) -> bool {
        fn matches(expected: &mut [Declared], actual: &[Declared]) -> bool {
            let mut actual: Vec<_> = actual.iter().collect();
            expected.sort_unstable_by(|a, b| a.name.cmp(&b.name));
            actual.sort_unstable_by(|a, b| a.name.cmp(&b.name));
            expected.iter().eq(actual)
        }
        let mut types = Vec::new();
        let mut values = Vec::new();
        for index in 0..self.module.entries.len() {
            if Self::collect_into(&self.module, index, &mut types, &mut values)
                .is_err()
            {
                return false;
            }
        }
        matches(&mut types, &self.types) && matches(&mut values, &self.values)
    }

    fn push(
        table: &mut Vec<Declared>,
        declared: Declared,
    ) -> Result<(), Error> {
        if let Some(first) = table.iter().find(|d| d.name == declared.name) {
            return Err(Error {
                span: declared.span,
                reason: Reason::Duplicate { first: first.span },
            });
        }
        table.push(declared);
        Ok(())
    }
}

/// A name a declaration file puts in scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declared {
    pub name: String,
    pub public: bool,
    pub kind: Kind,
    /// The span of the declared name.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `type Name<params> { … }`; a record's constructor is its own name,
    /// a sum's are its uppercase members, an opaque type has none.
    Type {
        resource: bool,
        parameters: usize,
        opaque: bool,
        constructors: Vec<String>,
    },
    /// `name: A -> B -> C`: one spot per parameter, then the result.
    Function {
        constraints: usize,
        spots: Vec<Spot>,
        result: TypeId,
    },
    /// `name: T` with no parameters.
    Value { ty: TypeId },
    /// `name = value` in a declaration file.
    Binding { annotation: Option<TypeId> },
}

/// One parameter of a declared function; labeled when written
/// `(name: type = default)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub name: Option<String>,
    pub ty: TypeId,
    pub default: Option<ExprId>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub span: Span,
    pub reason: Reason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A host module name is not a dotted path of lowercase names.
    ModuleName {
        name: String,
    },
    /// A submodule and a value would occupy the same namespace member.
    ModuleConflict {
        name: String,
    },
    Spots {
        problem: SpotProblem,
    },
    ClaimBlock {
        problem: String,
    },
    /// A declaration doc names a spot absent from its signature.
    UnknownDocSpot {
        name: String,
    },
    Syntax(syntax::Reason),
    /// A line that is neither an item nor a `name = value` binding.
    NotDeclaration,
    /// A marked resource must be an opaque Host/commands declaration.
    ResourceForm,
    /// A second declaration of a name in the same namespace.
    Duplicate {
        first: Span,
    },
    /// Two types in one declaration namespace declare the same value constructor.
    ConstructorCollision {
        name: String,
        first_type: String,
        second_type: String,
        first: Span,
    },
    /// A form the parser accepts that the checker does not check yet.
    NotYetChecked {
        form: Unchecked,
    },
}

/// Resource headers stay opaque and belong only to Host registration.
pub(crate) fn resource_errors(namespace: &Namespace) -> Vec<Error> {
    let mut errors = Vec::new();
    for entry in &namespace.module.entries {
        if let Entry::Item(Item {
            kind:
                ItemKind::Type {
                    resource: true,
                    name: declared,
                    base,
                    members,
                    limits,
                    ..
                },
            ..
        }) = entry
        {
            if namespace.name == "prelude"
                || base.is_some()
                || members.is_some()
                || !limits.is_empty()
            {
                errors.push(Error {
                    span: declared.span,
                    reason: Reason::ResourceForm,
                });
            }
        }
    }
    errors
}

/// Constructors share a local value namespace, even when their owners are private.
/// Keep this separate from explicit values and from declarations in other sources.
pub(crate) fn constructor_collisions(module: &Module) -> Vec<Error> {
    let mut errors = Vec::new();
    let mut owners = Vec::new();
    let mut seen: Vec<(&Name, &Name)> = Vec::new();
    for entry in &module.entries {
        let Entry::Item(Item {
            kind:
                ItemKind::Type {
                    name: owner,
                    members,
                    ..
                },
            ..
        }) = entry
        else {
            continue;
        };
        let owner_name = last(owner);
        // Existing type-name validation owns duplicate headers.
        if owners.contains(&owner_name) {
            continue;
        }
        owners.push(owner_name);
        let Some(members) = members else { continue };
        let mut names: Vec<_> = members
            .iter()
            .filter_map(|member| match member {
                Member::Constructor { name, .. } => Some(name),
                Member::Field(_) => None,
            })
            .collect();
        if names.is_empty() {
            names.push(owner);
        }
        for name in names {
            if let Some((first_owner, first)) =
                seen.iter().find(|(_, prior)| last(prior) == last(name))
            {
                if last(first_owner) != last(owner) {
                    errors.push(Error {
                        span: name.span,
                        reason: Reason::ConstructorCollision {
                            name: last(name),
                            first_type: last(first_owner),
                            second_type: last(owner),
                            first: first.span,
                        },
                    });
                }
            } else {
                seen.push((owner, name));
            }
        }
    }
    errors
}

/// The types and the values one item declares.
fn item_names(module: &Module, item: &Item) -> (Vec<Declared>, Vec<Declared>) {
    let mut types = Vec::new();
    let mut values = Vec::new();
    match &item.kind {
        ItemKind::Use { .. } | ItemKind::Impl { .. } => {}
        ItemKind::Type {
            resource,
            name,
            parameters,
            base,
            members,
            limits,
        } => types.push(Declared {
            name: last(name),
            public: item.public,
            kind: Kind::Type {
                resource: *resource,
                parameters: parameters.len(),
                opaque: members.is_none()
                    && base.is_none()
                    && limits.is_empty(),
                constructors: members
                    .as_ref()
                    .map_or_else(Vec::new, |members| {
                        constructors(name, members)
                    }),
            },
            span: name.span,
        }),
        ItemKind::Declare { name, ty } => values.push(Declared {
            name: last(name),
            public: item.public,
            kind: signature(module, *ty),
            span: name.span,
        }),
    }
    (types, values)
}

/// A line in a declaration file must be `name = value`.
fn binding(module: &Module, id: ExprId) -> Result<Declared, Error> {
    let expr = &module.expressions[id.0];
    let ExprKind::Bind {
        public,
        pattern,
        annotation,
        ..
    } = &expr.kind
    else {
        return Err(Error {
            span: expr.span,
            reason: Reason::NotDeclaration,
        });
    };
    let pattern = &module.patterns[pattern.0];
    let PatternKind::Name(name) = &pattern.kind else {
        return Err(Error {
            span: pattern.span,
            reason: Reason::NotDeclaration,
        });
    };
    Ok(Declared {
        name: last(name),
        public: *public,
        kind: Kind::Binding {
            annotation: *annotation,
        },
        span: name.span,
    })
}

fn last(name: &Name) -> String {
    name.segments.last().cloned().unwrap_or_default()
}

fn constructors(name: &Name, members: &[Member]) -> Vec<String> {
    let sum: Vec<_> = members
        .iter()
        .filter_map(|member| match member {
            Member::Constructor { name, .. } => Some(last(name)),
            Member::Field(_) => None,
        })
        .collect();
    if sum.is_empty() {
        alloc::vec![last(name)]
    } else {
        sum
    }
}

fn signature(module: &Module, ty: TypeId) -> Kind {
    signature_with_work(module, ty, &mut |_| {
        Ok::<_, core::convert::Infallible>(())
    })
    .unwrap_or_else(|never| match never {})
}

fn signature_with_work<E>(
    module: &Module,
    ty: TypeId,
    work: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<Kind, E> {
    work(1)?;
    let mut current = ty;
    let mut constraints = 0;
    if let Some(TypeKind::Qualified {
        constraints: list,
        ty,
    }) = module.ty(current).map(|ty| &ty.kind)
    {
        constraints = list.len();
        current = *ty;
    }
    let mut spots = Vec::new();
    loop {
        work(1)?;
        let Some(TypeKind::Function { parameter, result }) =
            module.ty(current).map(|ty| &ty.kind)
        else {
            break;
        };
        if let TypeKind::Labeled { name, .. } = &module.types[parameter.0].kind
        {
            work(name.segments.last().map_or(0, String::len) as u64)?;
        }
        work(1)?;
        spots.push(spot(module, *parameter));
        current = *result;
    }
    Ok(if spots.is_empty() && constraints == 0 {
        Kind::Value { ty: current }
    } else {
        Kind::Function {
            constraints,
            spots,
            result: current,
        }
    })
}

fn spot(module: &Module, id: TypeId) -> Spot {
    let node = &module.types[id.0];
    match &node.kind {
        TypeKind::Labeled { name, ty, default } => Spot {
            name: Some(last(name)),
            ty: *ty,
            default: *default,
            span: node.span,
        },
        _ => Spot {
            name: None,
            ty: id,
            default: None,
            span: node.span,
        },
    }
}

/// Registration and declaration preflight use the same grammar.
pub(crate) fn valid_module_name(name: &str) -> bool {
    let named = lex(name);
    named.errors.is_empty()
        && matches!(named.tokens.as_slice(), [token, end]
            if matches!(end.kind, crate::token::Kind::Eof)
                && token.span == (Span { start: 0, end: name.len() })
                && matches!(&token.kind, crate::token::Kind::Name(parts)
                    if parts.iter().all(|part| part.starts_with(char::is_lowercase))))
        && !matches!(name.split('.').next(), Some("prelude" | "commands"))
}
