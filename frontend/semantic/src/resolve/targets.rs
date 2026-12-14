//! Target lookup, shape and name resolution in value and type positions.
use super::{
    last, last_is, named, scope::test_chain, Defined, Membership, Origin,
    Position, Reason, Resolver, Shape, Space, Target,
};
use crate::{
    ast::{
        Entry, ImplMember, ItemKind, Member, Module, Name, TypeId, TypeKind,
    },
    decl::{Kind, Namespace},
};
use alloc::{
    boxed::Box,
    string::{String, ToString},
    vec::Vec,
};

impl Resolver<'_> {
    // ---- lookup -----------------------------------------------------

    pub(super) fn lookup_value(&self, name: &str) -> Option<Target> {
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

    pub(super) fn global_value(&self, name: &str) -> Option<Target> {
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

    pub(super) fn defined(&self, name: &str, space: Space) -> Option<&Defined> {
        self.frame_index[space as usize]
            .get(name)
            .map(|i| &self.frame[*i])
    }

    pub(super) fn lookup_type(&self, name: &str) -> Option<Target> {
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

    /// The declared fields behind a record type, `Self`, or a
    /// constructor, when its module is one we can read.
    pub(super) fn shape(&self, target: &Target) -> Option<Shape> {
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
    pub(super) fn owner(&self, origin: &Origin) -> Option<(&Module, bool)> {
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

    pub(super) fn value_name(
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

    pub(super) fn value_name_target(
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
    pub(super) fn record_name(&mut self, name: &Name) -> Option<Target> {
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
    pub(super) fn type_name(&mut self, name: &Name) -> Option<Target> {
        let target = self.type_name_target(name);
        if target.is_some() {
            self.reference_name(name, Space::Type);
        }
        target
    }

    pub(super) fn type_name_target(&mut self, name: &Name) -> Option<Target> {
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

    pub(super) fn declared_signature(&mut self, id: TypeId) {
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

    pub(super) fn signature_constraints(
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

/// A declared function, binding, or constructor of a namespace.
pub(super) fn namespace_value(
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

pub(super) fn namespace_type(
    namespace: &Namespace,
    origin: Origin,
    name: &str,
) -> Option<Target> {
    namespace.ty(name).map(|_| Target::Type {
        origin,
        name: name.to_string(),
    })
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
