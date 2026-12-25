//! Preserve checked type layouts before source references become IR indices.

mod apply;
mod operations;

use super::lower::{SelfKind, Vars};
use super::{bind, Callee, Infer, Key, Slot};
use crate::hir::Derived;
use crate::{
    ast::{Entry, ItemKind, Member},
    typed::{ConstructorShape, DefaultValue, FieldShape, Shape},
    types::Type,
};
use alloc::vec::Vec;
pub(super) use apply::{
    apply_bound_preserving, apply_default_preserving,
    apply_recorded_preserving, replace_bound, replace_default,
    replace_recorded, replace_typed,
};

impl Infer<'_> {
    pub(super) fn record_shapes(&mut self) -> Vec<Shape> {
        if !self.state.errors.is_empty() {
            return Vec::new();
        }
        let mut pending: Vec<_> = self
            .state
            .types
            .iter()
            .flatten()
            .map(|t| self.apply(t))
            .collect();
        pending.extend(
            self.state.locals.values().map(|l| self.apply(&l.scheme.ty)),
        );
        pending
            .extend(self.state.callee_types.values().map(|ty| self.apply(ty)));
        // A literal pattern's equality is no expression, yet a backend
        // switches on its Bool, so the unit carries that layout too.
        pending.extend(
            self.state
                .pattern_equals
                .values()
                .map(|comparison| self.apply(&comparison.ty)),
        );
        for cast in self.state.casts.iter().flatten() {
            pending.push(self.apply(&cast.from));
            pending.push(self.apply(&cast.to));
            if let Some(operation) = &cast.operation {
                pending.push(self.apply(&operation.ty));
            }
        }
        // Keep existing layout indices; only missing dispatched receivers follow.
        let heads: Vec<_> = self
            .state
            .accesses
            .values()
            .flatten()
            .filter_map(|access| match &access.selected {
                crate::typed::Selected::Member { .. }
                | crate::typed::Selected::Static { .. } => {
                    Some((self.apply(&access.head), None))
                }
                crate::typed::Selected::Derived {
                    kind: kind @ (Derived::Default | Derived::Show),
                    ..
                } => Some((self.apply(&access.head), Some(*kind))),
                _ => None,
            })
            .chain(self.state.roots.values().filter_map(|root| {
                if let crate::typed::Selected::Derived {
                    kind: Derived::Default,
                    ty,
                } = &root.root.selected
                {
                    Some((self.apply(ty), Some(Derived::Default)))
                } else {
                    None
                }
            }))
            .filter(|(head, _)| !pending.contains(head))
            .collect();
        let mut shapes = self.record_shapes_from(pending);
        let mut seen = Vec::new();
        for (head, kind) in heads {
            if matches!(&head, Type::Named { name, arguments } if arguments.is_empty()
                && shapes.iter().any(|shape| matches!(&shape.ty, Type::Named { name: known, .. } if name == known)))
            {
                continue;
            }
            if seen.contains(&(head.clone(), kind)) {
                continue;
            }
            seen.push((head.clone(), kind));
            let mut extra = self.record_shapes_from(alloc::vec![head]);
            extra.retain(|shape| {
                !shapes.iter().any(|known| match (&known.ty, &shape.ty) {
                    (
                        Type::Named { name: a, .. },
                        Type::Named { name: b, .. },
                    ) => a == b,
                    _ => known.ty == shape.ty,
                })
            });
            if let Some(kind) = kind.filter(|kind| *kind != Derived::Default) {
                let (name, receiverless) =
                    super::dispatch::derived_member(kind);
                // These walkers dispatch only written members of their parts;
                // their own structural fallback needs no new row or layout.
                extra.retain(|shape| {
                    self.dispatch_rows(&shape.ty, &name, receiverless)
                        .iter()
                        .any(|row| {
                            !matches!(
                                row.selected,
                                crate::typed::Selected::Derived { .. }
                            )
                        })
                });
            }
            shapes.extend(extra);
        }
        shapes
    }

    pub(super) fn record_shapes_from(
        &mut self,
        pending: Vec<Type>,
    ) -> Vec<Shape> {
        self.walk_shapes(pending, false)
    }

    pub(super) fn original_shapes_from(
        &mut self,
        pending: Vec<Type>,
    ) -> Vec<Shape> {
        self.walk_shapes(pending, true)
    }

    fn walk_shapes(
        &mut self,
        mut pending: Vec<Type>,
        original: bool,
    ) -> Vec<Shape> {
        let mut shapes: Vec<Shape> = Vec::new();
        while let Some(ty) = pending.pop() {
            match &ty {
                Type::Named { name, arguments } => {
                    pending.extend(arguments.iter().cloned());
                    // ponytail: linear layout interning; index it if units carry many distinct instantiations.
                    if shapes.iter().any(|shape| matches!(&shape.ty, Type::Named { name: existing, .. } if existing == name)) {
                        continue;
                    }
                    // The caller records its own layouts; looked up here,
                    // its `This` name would find this module's namesake.
                    if self.caller_this
                        && name.origin == crate::resolve::Origin::This
                    {
                        continue;
                    }
                    let declared = self
                        .owner(&name.origin)
                        .and_then(|module| self.type_item(module, &name.name));
                    let arity = if original {
                        declared.map_or(arguments.len(), |(parameters, _)| {
                            parameters.len()
                        })
                    } else {
                        arguments.len()
                    };
                    // Ordinary references may omit defaulted arguments, just as
                    // shape_constructors maps only the supplied ordinal prefix.
                    let parameter_kinds = declared.map(|(parameters, _)| {
                        parameters
                            .iter()
                            .take(arity)
                            .map(|parameter| parameter.name.is_uppercase())
                            .collect::<Vec<_>>()
                    });
                    let parameters = (0..arity).map(|_| self.fresh()).collect();
                    let template = Type::Named {
                        name: name.clone(),
                        arguments: parameters,
                    };
                    let Type::Named { arguments, .. } = &template else {
                        unreachable!()
                    };
                    let Some(constructors) =
                        self.shape_constructors(&template, name, arguments)
                    else {
                        continue;
                    };
                    for constructor in &constructors {
                        pending.extend(
                            constructor.fields.iter().map(|f| f.ty.clone()),
                        );
                    }
                    let bases = self.shape_bases(&template, name, arguments);
                    pending.extend(bases.iter().cloned());
                    let resource = self.resource(&template);
                    let parameter_kinds = parameter_kinds.expect(
                        "shape constructors have an original type declaration",
                    );
                    if parameter_kinds.len() != arity {
                        // Lowering a type records this error, but a value of
                        // a file module brings its type without lowering.
                        if self.state.errors.is_empty() {
                            self.error(
                                self.module.span,
                                super::Reason::TooManyTypeArguments {
                                    ty: ty.clone(),
                                },
                            );
                        }
                        continue;
                    }
                    shapes.push(Shape {
                        resource,
                        parameter_kinds,
                        ty: template,
                        bases,
                        constructors,
                    });
                }
                Type::Array { element, length }
                | Type::Function {
                    parameter: element,
                    result: length,
                } => {
                    pending.push((**element).clone());
                    pending.push((**length).clone());
                }
                Type::Tuple(parts)
                | Type::Either(parts)
                | Type::Both(parts)
                | Type::Sum(parts) => pending.extend(parts.iter().cloned()),
                Type::Not(inner) => pending.push((**inner).clone()),
                Type::Limited { name, meaning } => {
                    pending.push((**name).clone());
                    pending.push((**meaning).clone());
                }
                Type::Unit
                | Type::Number(_)
                | Type::Var(_)
                | Type::Rigid(_) => (),
            }
        }
        shapes
    }

    fn shape_bases(
        &mut self,
        ty: &Type,
        name: &crate::types::TypeName,
        arguments: &[Type],
    ) -> Vec<Type> {
        let Some(module) = self.owner(&name.origin) else {
            return Vec::new();
        };
        let Some(scope) = self.scope(&name.origin) else {
            return Vec::new();
        };
        let Some((parameters, base)) =
            module.entries.iter().find_map(|entry| {
                let Entry::Item(item) = entry else {
                    return None;
                };
                let ItemKind::Type {
                    name: declared,
                    parameters,
                    base,
                    ..
                } = &item.kind
                else {
                    return None;
                };
                (super::last(declared) == name.name)
                    .then_some((parameters, base))
            })
        else {
            return Vec::new();
        };
        let Some(base) = base else { return Vec::new() };
        let mut vars = Vars::new(SelfKind::Type(ty.clone()));
        vars.names.extend(parameters.iter().zip(arguments).map(
            |(parameter, argument)| {
                (super::last(&parameter.name), argument.clone())
            },
        ));
        let parts = match &module.types[base.0].kind {
            crate::ast::TypeKind::Both(parts) => parts.clone(),
            _ => alloc::vec![*base],
        };
        parts
            .iter()
            .map(|part| self.lower(&scope, *part, &mut vars))
            .collect()
    }
    fn shape_constructors(
        &mut self,
        ty: &Type,
        name: &crate::types::TypeName,
        arguments: &[Type],
    ) -> Option<Vec<ConstructorShape>> {
        let module = self.owner(&name.origin)?;
        let scope = self.scope(&name.origin)?;
        let (parameters, members) = self.type_item(module, &name.name)?;
        let mut vars = Vars::new(SelfKind::Type(ty.clone()));
        vars.names.extend(
            parameters
                .iter()
                .zip(arguments)
                .map(|(p, t)| (super::last(&p.name), t.clone())),
        );
        let mut constructors = Vec::new();
        let field =
            |this: &mut Self, f: &crate::ast::Field, vars: &mut Vars| {
                let field_ty = this.lower(&scope, f.ty, vars);
                let default = f.default.map(|value| DefaultValue::Declared {
                    origin: name.origin.clone(),
                    value,
                });
                FieldShape {
                    name: super::last(&f.name),
                    ty: field_ty,
                    default,
                    public: f.public,
                }
            };
        let members = members.map_or(&[][..], Vec::as_slice);
        if members.iter().any(|m| matches!(m, Member::Constructor { .. })) {
                        for member in members {
                            if let Member::Constructor { name, fields, .. } = member {
                                constructors.push(ConstructorShape {
                                    name: super::last(name),
                                    fields: fields.iter().map(|f| field(self,f,&mut vars)).collect(),
                                });
                            }
                        }
                    } else if !members.is_empty() || module.entries.iter().any(|entry| matches!(entry,Entry::Item(item) if matches!(&item.kind,ItemKind::Type { name: n,members: Some(_),.. } if super::last(n)==name.name))) {
                        constructors.push(ConstructorShape {
                            name: name.name.clone(),
                            fields: members.iter().filter_map(|m| match m { Member::Field(f) => Some(field(self,f,&mut vars)), Member::Constructor { .. } => None }).collect(),
                        });
                    }
        Some(constructors)
    }
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod pending_access_tests;
