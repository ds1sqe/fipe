//! Declared types into [`Type`]s. The prelude, the commands and host
//! modules, and file modules are parsed but not resolved, so their type
//! names are looked up here: the file's own types, then the prelude,
//! then the commands. The module being inferred uses its resolved
//! targets instead.
//!
//! A declaration's lowercase names are its quantified variables, fresh
//! at each lowering, so lowering a reference is instantiation (VAR).

mod constructors;
mod declared;
mod names;

use super::{
    arms, last, Body, Expected, Infer, Key, Owed, Reason, Slot, Status,
};
use crate::limits::{meanings, modifier};
use crate::{
    ast::{
        Constraint, ConstraintKind, Entry, ImplMember, ItemKind, Member,
        Module, TypeId, TypeKind, TypeParameter,
    },
    decl::Namespace,
    resolve::{Origin, Resolved},
    token::Span,
    types::{Obligation, Type},
};
use alloc::{string::String, vec::Vec};

/// Where a type's names are looked up.
#[derive(Clone)]
pub(super) enum Scope<'m> {
    /// The module being inferred, through its resolved targets.
    This,
    /// A declaration or file module, by name.
    Declared { module: &'m Module, origin: Origin },
    /// A session's accepted line, through its resolved targets.
    Line {
        module: &'m Module,
        resolved: &'m Resolved,
        index: usize,
    },
}

impl<'m> Scope<'m> {
    /// The module whose syntax the scope reads; `this` for [`Self::This`].
    pub(super) const fn module(&self, this: &'m Module) -> &'m Module {
        match self {
            Self::This => this,
            Self::Declared { module, .. } | Self::Line { module, .. } => module,
        }
    }
}

/// What `Self` means while lowering.
#[derive(Clone)]
pub(super) enum SelfKind {
    None,
    /// Inside an impl or type body: that type.
    Type(Type),
}

/// The names bound while lowering one declaration.
pub(super) struct Vars {
    /// Type parameters and quantified variables, in order of binding.
    pub names: Vec<(String, Type)>,
    pub self_kind: SelfKind,
    pub obligations: Vec<Obligation>,
    rigid: bool,
    kinds: Vec<(String, bool)>,
}

impl Vars {
    pub const fn new(self_kind: SelfKind) -> Self {
        Self {
            names: Vec::new(),
            self_kind,
            obligations: Vec::new(),
            rigid: false,
            kinds: Vec::new(),
        }
    }
}

/// A record field, lowered.
pub(super) struct Field {
    pub name: String,
    pub ty: Type,
    pub public: bool,
    pub default: bool,
}

impl<'a> Infer<'a> {
    /// The module that declares names of `origin`.
    pub(super) fn owner(&self, origin: &Origin) -> Option<&'a Module> {
        match origin {
            Origin::This => Some(self.module),
            Origin::File(stem) => self
                .files
                .iter()
                .find(|(file, _)| file == stem)
                .map(|(_, module)| module),
            Origin::Line(_) => self.frame?.accepted.module(origin),
            _ => self.namespace(origin).map(|namespace| &namespace.module),
        }
    }

    pub(super) fn namespace(&self, origin: &Origin) -> Option<&'a Namespace> {
        let declarations = self.declarations;
        match origin {
            Origin::Prelude => Some(&declarations.prelude),
            Origin::Commands => declarations.commands.as_ref(),
            Origin::Host(name) => declarations.get_module(name),
            Origin::This | Origin::File(_) | Origin::Line(_) => None,
        }
    }

    pub(super) fn scope(&self, origin: &Origin) -> Option<Scope<'a>> {
        if *origin == Origin::This {
            return Some(Scope::This);
        }
        if let Origin::Line(index) = origin {
            let line = self.frame?.lines().get(*index)?;
            return Some(Scope::Line {
                module: &self.frame?.accepted.modules()[*index],
                resolved: &line.resolved,
                index: *index,
            });
        }
        Some(Scope::Declared {
            module: self.owner(origin)?,
            origin: origin.clone(),
        })
    }

    /// A type written in the module being inferred; its lowercase names
    /// are rigid.
    pub(super) fn lower_here(&mut self, id: TypeId) -> Type {
        let self_kind = self
            .self_type
            .clone()
            .map_or(SelfKind::None, SelfKind::Type);
        let mut vars = Vars::new(self_kind);
        vars.rigid = true;
        if let Some(Type::Named { name, arguments }) = &self.self_type {
            if let Some((parameters, _)) = self
                .owner(&name.origin)
                .and_then(|m| self.type_item(m, &name.name))
            {
                for (index, parameter) in parameters.iter().enumerate() {
                    let name = super::last(&parameter.name);
                    vars.kinds
                        .push((name.clone(), !parameter.name.is_uppercase()));
                    vars.names.push((
                        name.clone(),
                        arguments
                            .get(index)
                            .cloned()
                            .unwrap_or(Type::Rigid(name)),
                    ));
                }
            }
        }
        let ty = self.lower(&Scope::This, id, &mut vars);
        for obligation in vars.obligations {
            if let Obligation::Claim { head, class, dot } = &obligation {
                if !super::dot::contains_type(&ty, head) {
                    self.error(
                        *dot,
                        super::Reason::Ambiguous {
                            class: alloc::format!("{class}"),
                        },
                    );
                }
            }
            let mut owed =
                super::Owed::new(obligation, self.module.types[id.0].span);
            let assumed = matches!(
                owed.obligation.subject(),
                Type::Rigid(_) | Type::Var(_)
            );
            owed.solved = assumed;
            owed.assumed = assumed;
            self.push_owed(owed);
        }
        ty
    }

    pub(super) fn lower(
        &mut self,
        scope: &Scope<'a>,
        id: TypeId,
        vars: &mut Vars,
    ) -> Type {
        let before = self.state.errors.len();
        let ty = self.lower_type(scope, id, vars);
        if self.state.errors.len() > before {
            if let Scope::Declared { module, origin } = scope {
                if !core::ptr::eq(*module, self.module) {
                    if let Some(claim) = &mut self.declared_claim {
                        claim.record(
                            module,
                            origin,
                            before,
                            &self.state.errors[before..],
                        );
                    }
                }
            }
        }
        ty
    }

    fn lower_type(
        &mut self,
        scope: &Scope<'a>,
        id: TypeId,
        vars: &mut Vars,
    ) -> Type {
        let module = scope.module(self.module);
        let Some(node) = module.ty(id) else {
            return self.fresh();
        };
        Self::impl_parameters(module, node.span, vars);
        match &node.kind {
            TypeKind::Unit => Type::Unit,
            TypeKind::Named { .. } => self.lower_name(scope, id, vars),
            TypeKind::Array { element, length } => Type::Array {
                element: alloc::boxed::Box::new(
                    self.lower(scope, *element, vars),
                ),
                length: alloc::boxed::Box::new(
                    self.lower_number(scope, *length, vars),
                ),
            },
            TypeKind::Sum(_) => self.lower_number(scope, id, vars),
            TypeKind::Number(n) => Type::Number(n.clone()),
            TypeKind::Tuple(parts) => Type::Tuple(
                parts.iter().map(|p| self.lower(scope, *p, vars)).collect(),
            ),
            TypeKind::Not(inner) => {
                let inner = self.lower(scope, *inner, vars);
                // Reading member limits lowers types, which can come
                // back here through `!` without end.
                let reading = matches!(
                    &inner,
                    Type::Named { name, .. }
                        if self.state.limiting.contains(name)
                );
                if !reading
                    && !self
                        .member_limits(
                            &inner,
                            &inner,
                            node.span,
                            &mut Vec::new(),
                        )
                        .is_empty()
                {
                    self.error(
                        node.span,
                        super::Reason::Limit {
                            message: String::from("negation of a member limit"),
                        },
                    );
                }
                Type::Limited {
                    meaning: alloc::boxed::Box::new(
                        meanings::meaning(&inner).clone(),
                    ),
                    name: alloc::boxed::Box::new(Type::Not(
                        alloc::boxed::Box::new(inner),
                    )),
                }
            }
            TypeKind::Both(parts) | TypeKind::Either(parts) => {
                let parts: Vec<_> =
                    parts.iter().map(|p| self.lower(scope, *p, vars)).collect();
                let Some(first) = parts.iter().find(|p| !modifier(p)) else {
                    return self.fresh();
                };
                let meaning = meanings::meaning(first).clone();
                let same = parts
                    .iter()
                    .all(|p| modifier(p) || meanings::meaning(p) == &meaning);
                if same {
                    let name = if matches!(node.kind, TypeKind::Both(_)) {
                        Type::Both(parts)
                    } else {
                        Type::Either(parts)
                    };
                    Type::Limited {
                        name: alloc::boxed::Box::new(name),
                        meaning: alloc::boxed::Box::new(meaning),
                    }
                } else if matches!(node.kind, TypeKind::Either(_)) {
                    Type::Either(parts)
                } else {
                    self.error(
                        node.span,
                        super::Reason::Limit {
                            message: String::from(
                                "intersection requires one meaning",
                            ),
                        },
                    );
                    self.fresh()
                }
            }
            TypeKind::Function { parameter, result } => {
                let parameter = self.lower(scope, *parameter, vars);
                Type::function(parameter, self.lower(scope, *result, vars))
            }
            TypeKind::Qualified { constraints, ty } => {
                self.constraints(scope, constraints, vars);
                self.lower(scope, *ty, vars)
            }
            TypeKind::Labeled { ty, .. } => self.lower(scope, *ty, vars),
        }
    }

    pub(super) fn limited(&mut self, ty: Type) -> Type {
        let Type::Named { name, arguments } = &ty else {
            return ty;
        };
        if arguments.is_empty() {
            if let Some(lowered) = self.state.lowered.get(name) {
                return lowered.clone();
            }
        }
        if self.state.lowering.contains(name) {
            return ty;
        }
        let (Some(module), Some(scope)) =
            (self.owner(&name.origin), self.scope(&name.origin))
        else {
            return ty;
        };
        let declaration = self
            .type_entries(module, &name.name)
            .into_iter()
            .find_map(|e| match e {
                Entry::Item(item) => match &item.kind {
                    ItemKind::Type {
                        resource: _,
                        name: n,
                        parameters,
                        base: Some(base),
                        members: None,
                        limits,
                    } if super::last(n) == name.name
                        && !limits.iter().any(|l| {
                            matches!(l, crate::ast::Limit::Member { .. })
                        }) =>
                    {
                        Some((parameters, *base, !limits.is_empty()))
                    }
                    _ => None,
                },
                Entry::Line(_) => None,
            });
        let Some((parameters, base, tested)) = declaration else {
            return ty;
        };
        self.state.lowering.push(name.clone());
        let mut vars = Vars::new(SelfKind::None);
        for (parameter, argument) in parameters.iter().zip(arguments) {
            vars.names
                .push((super::last(&parameter.name), argument.clone()));
        }
        let parts = match &module.types[base.0].kind {
            TypeKind::Both(parts) => parts.clone(),
            _ => alloc::vec![base],
        };
        for part in parts {
            let base = self.lower(&scope, part, &mut vars);
            if modifier(&base) {
                continue;
            }
            // A base of member limits names a combination the type
            // claims, unless the type tests it: then the base is a
            // packed meaning and the type narrows it (06-limits
            // §Declaration).
            let limits = self.member_limits(
                &base,
                &base,
                Span::default(),
                &mut Vec::new(),
            );
            if !limits.is_empty() && !tested {
                continue;
            }
            let meaning = match base {
                Type::Limited { meaning, .. } => *meaning,
                other => other,
            };
            // A base that names no type, as a host's or a used file's can,
            // is a new variable here. As a meaning it would come to hold
            // the type itself, so the type stays as written.
            if vars.names.iter().any(|(_, variable)| *variable == meaning)
                && !arguments.contains(&meaning)
            {
                continue;
            }
            self.state.lowering.pop();
            let result = Type::Limited {
                name: alloc::boxed::Box::new(ty.clone()),
                meaning: alloc::boxed::Box::new(meaning),
            };
            if arguments.is_empty() {
                self.insert(|s| &mut s.lowered, name.clone(), result.clone());
            }
            return result;
        }
        self.state.lowering.pop();
        if arguments.is_empty() {
            self.insert(|s| &mut s.lowered, name.clone(), ty.clone());
        }
        ty
    }

    fn constraints(
        &mut self,
        scope: &Scope<'a>,
        constraints: &[Constraint],
        vars: &mut Vars,
    ) {
        for constraint in constraints {
            match &constraint.kind {
                ConstraintKind::Named { class, variable } => {
                    let head = self.variable(&super::last(variable), vars);
                    let class = self.lower(scope, *class, vars);
                    if self
                        .member_limits(
                            &class,
                            &head,
                            constraint.span,
                            &mut Vec::new(),
                        )
                        .is_empty()
                    {
                        self.error(
                            constraint.span,
                            super::Reason::ClaimBlock {
                                claim: class.clone(),
                                problem: String::from("is not a member limit"),
                            },
                        );
                    }
                    vars.obligations.push(Obligation::Claim {
                        head,
                        class,
                        dot: constraint.span,
                    });
                }
                ConstraintKind::Member { member, ty } => {
                    let head = self.variable(&member.segments[0], vars);
                    let ty = self.lower(scope, *ty, vars);
                    vars.obligations.push(Obligation::Member {
                        head,
                        name: super::last(member),
                        ty,
                        dot: constraint.span,
                    });
                }
            }
        }
    }

    pub(super) fn member_limits(
        &mut self,
        class: &Type,
        head: &Type,
        dot: Span,
        visiting: &mut Vec<crate::types::TypeName>,
    ) -> Vec<Obligation> {
        let Type::Named { name, arguments } = class else {
            return Vec::new();
        };
        if visiting.contains(name) || self.state.lowering.contains(name) {
            return Vec::new();
        }
        let (Some(module), Some(scope)) =
            (self.owner(&name.origin), self.scope(&name.origin))
        else {
            return Vec::new();
        };
        let declaration = self
            .type_entries(module, &name.name)
            .into_iter()
            .find_map(|entry| match entry {
                Entry::Item(item) => match &item.kind {
                    ItemKind::Type {
                        resource: _,
                        name: n,
                        parameters,
                        base,
                        limits,
                        members: None,
                    } if super::last(n) == name.name => {
                        Some((parameters, base, limits))
                    }
                    _ => None,
                },
                Entry::Line(_) => None,
            });
        let Some((parameters, base, limits)) = declaration else {
            return Vec::new();
        };
        visiting.push(name.clone());
        self.state.limiting.push(name.clone());
        let mut vars = Vars::new(SelfKind::Type(head.clone()));
        for (index, parameter) in parameters.iter().enumerate() {
            let argument =
                arguments.get(index).cloned().unwrap_or_else(
                    || match parameter.default {
                        Some(default) => self.lower(&scope, default, &mut vars),
                        None => self.fresh(),
                    },
                );
            vars.names.push((super::last(&parameter.name), argument));
        }
        let mut result = Vec::new();
        if let Some(base) = base {
            let bases = match &module.types[base.0].kind {
                TypeKind::Both(parts) => parts.clone(),
                _ => alloc::vec![*base],
            };
            for base in bases {
                let base = self.lower(&scope, base, &mut vars);
                result.extend(self.member_limits(&base, head, dot, visiting));
            }
        }
        for limit in limits {
            if let crate::ast::Limit::Member { name, ty, .. } = limit {
                let ty = self.lower(&scope, *ty, &mut vars);
                result.push(Obligation::Member {
                    head: head.clone(),
                    name: super::last(name),
                    ty,
                    dot,
                });
            }
        }
        visiting.pop();
        self.state.limiting.pop();
        result
    }

    fn impl_parameters(module: &Module, span: Span, vars: &mut Vars) {
        let SelfKind::Type(Type::Named { arguments, .. }) = &vars.self_kind
        else {
            return;
        };
        if arguments.is_empty() {
            return;
        }
        for entry in &module.entries {
            let Entry::Item(item) = entry else { continue };
            let ItemKind::Impl { target, .. } = &item.kind else {
                continue;
            };
            if item.span.start > span.start || item.span.end < span.end {
                continue;
            }
            let TypeKind::Named {
                arguments: names, ..
            } = &module.types[target.0].kind
            else {
                continue;
            };
            for (id, ty) in names.iter().zip(arguments) {
                if let TypeKind::Named { name, arguments } =
                    &module.types[id.0].kind
                {
                    let name = super::last(name);
                    if arguments.is_empty()
                        && !vars.names.iter().any(|(n, _)| *n == name)
                    {
                        vars.names.push((name, ty.clone()));
                    }
                }
            }
            break;
        }
    }

    fn variable(&mut self, name: &str, vars: &mut Vars) -> Type {
        if let Some((_, ty)) = vars.names.iter().find(|(n, _)| n == name) {
            return ty.clone();
        }
        let ty = if vars.rigid {
            Type::Rigid(String::from(name))
        } else {
            self.fresh()
        };
        vars.names.push((String::from(name), ty.clone()));
        ty
    }

    /// `A -> (b: B = v) -> C`: its spots and result.
    pub(super) fn signature(
        &mut self,
        scope: &Scope<'a>,
        id: TypeId,
        vars: &mut Vars,
    ) -> (Vec<Slot>, Type, Option<usize>) {
        let module = scope.module(self.module);
        let mut current = id;
        if let Some(TypeKind::Qualified { constraints, ty }) =
            module.ty(current).map(|node| &node.kind)
        {
            self.constraints(scope, constraints, vars);
            current = *ty;
        }
        let mut slots = Vec::new();
        let mut self_slot = None;
        while let Some(TypeKind::Function { parameter, result }) =
            module.ty(current).map(|node| &node.kind)
        {
            let (name, value, site) =
                match &module.ty(*parameter).map(|n| &n.kind) {
                    Some(TypeKind::Labeled { name, default, .. }) => {
                        (Some(super::last(name)), *default, name.span)
                    }
                    _ => (None, None, Span::default()),
                };
            if name.as_deref() == Some("self") {
                self_slot = Some(slots.len());
            }
            let ty = self.lower(scope, *parameter, vars);
            slots.push(Slot {
                place_kind: crate::typed::Place::Parameter(name.clone()),
                name,
                ty,
                default: value.is_some(),
                value,
                site,
            });
            current = *result;
        }
        let result = self.lower(scope, current, vars);
        (slots, result, self_slot)
    }
}

/// The last segment of a named type syntax.
pub(super) fn named(module: &Module, id: TypeId) -> Option<String> {
    match &module.ty(id)?.kind {
        TypeKind::Named { name, .. } => Some(super::last(name)),
        _ => None,
    }
}

impl Infer<'_> {
    pub(super) fn type_item<'m>(
        &self,
        module: &'m Module,
        name: &str,
    ) -> Option<(&'m [TypeParameter], Option<&'m Vec<Member>>)> {
        self.type_entries(module, name).into_iter().find_map(
            |entry| match entry {
                Entry::Item(item) => match &item.kind {
                    ItemKind::Type {
                        name: n,
                        parameters,
                        members,
                        ..
                    } if n.segments.last().map_or("", String::as_str)
                        == name =>
                    {
                        Some((parameters.as_slice(), members.as_ref()))
                    }
                    _ => None,
                },
                Entry::Line(_) => None,
            },
        )
    }
}

/// The members of every impl of type `ty` in `module`.
pub(super) fn impls<'m>(
    module: &'m Module,
    ty: &'m str,
) -> impl Iterator<Item = &'m [ImplMember]> + 'm {
    module.entries.iter().filter_map(move |entry| match entry {
        Entry::Item(item) => match &item.kind {
            ItemKind::Impl {
                target, members, ..
            } if named(module, *target).as_deref() == Some(ty) => {
                Some(members.as_slice())
            }
            _ => None,
        },
        Entry::Line(_) => None,
    })
}
