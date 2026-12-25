//! Constructors of declared types, their fields and field defaults.

use super::{impls, Field, Infer, SelfKind, Vars};
use crate::{
    ast::{ImplMember, Member, Module, Name},
    infer::{Callee, Slot},
    resolve::Origin,
    token::Span,
    types::Type,
};
use alloc::{string::String, vec::Vec};

impl<'a> Infer<'a> {
    /// The constructor `name` of type `ty`: a sum constructor's fields,
    /// a record's written constructor, or its fields, as the spot list.
    pub(in super::super) fn constructor(
        &mut self,
        origin: &Origin,
        ty: &str,
        name: &str,
    ) -> Callee {
        self.constructor_kind(origin, ty, name, false)
    }

    pub(in super::super) fn constructor_kind(
        &mut self,
        origin: &Origin,
        ty: &str,
        name: &str,
        raw: bool,
    ) -> Callee {
        self.constructor_fields_kind(origin, ty, name, raw, false)
    }

    pub(in super::super) fn constructor_fields_kind(
        &mut self,
        origin: &Origin,
        ty: &str,
        name: &str,
        raw: bool,
        private: bool,
    ) -> Callee {
        let (Some(module), Some(scope)) =
            (self.owner(origin), self.scope(origin))
        else {
            return Callee::plain(self.fresh());
        };
        let Some((parameters, members)) = self.type_item(module, ty) else {
            return Callee::plain(self.fresh());
        };
        let mut vars = Vars::new(SelfKind::None);
        for parameter in parameters {
            let fresh = self.fresh();
            vars.names.push((super::last(&parameter.name), fresh));
        }
        let arguments: Vec<Type> =
            vars.names.iter().map(|(_, t)| t.clone()).collect();
        let result = Type::named(origin.clone(), ty, arguments.clone());
        vars.self_kind = SelfKind::Type(result.clone());
        let members = members.map_or(&[][..], Vec::as_slice);
        let sum = members.iter().find_map(|member| match member {
            Member::Constructor {
                name: c, fields, ..
            } if super::last(c) == name => Some(fields),
            _ => None,
        });
        let inside = private
            || self.private_owner(origin)
            || core::ptr::eq(module, self.module)
            || matches!(origin, Origin::This | Origin::Line(_));
        let fields: Vec<&crate::ast::Field> = if let Some(fields) = sum {
            fields.iter().collect()
        } else {
            if !raw {
                if let Some(callee) = self.written(origin, ty, module) {
                    return callee;
                }
            }
            members
                .iter()
                .filter_map(|member| match member {
                    Member::Field(field) => Some(field),
                    Member::Constructor { .. } => None,
                })
                .collect()
        };
        let mut slots = Vec::new();
        let mut sealed = None;
        for field in fields {
            let field_ty = self.lower(&scope, field.ty, &mut vars);
            let default = field.default.is_some()
                || (sum.is_none() && self.default_available(&field_ty));
            // A private field outside its module is no spot: it takes
            // its default, and without one the derived constructor does
            // not exist there.
            if sum.is_none() && !inside && !field.public {
                if !default && sealed.is_none() {
                    sealed = Some(super::last(&field.name));
                }
                continue;
            }
            slots.push(Slot {
                place_kind: if sum.is_some() {
                    crate::typed::Place::Payload
                } else {
                    crate::typed::Place::Field {
                        owner: ty.into(),
                        name: super::last(&field.name),
                    }
                },
                name: Some(super::last(&field.name)),
                ty: field_ty,
                default,
                value: field.default,
                site: field.name.span,
            });
        }
        self.parameter_claims(&result, &mut vars, Span::default());
        for obligation in vars.obligations {
            self.push_owed(super::Owed::new(obligation, Span::default()));
        }
        let mut callee = Callee::plain(result.clone());
        callee.selected = Some(crate::typed::Selected::Constructor {
            ty: result,
            name: String::from(name),
        });
        callee.spots = Some(slots);
        callee.parameters = arguments;
        callee.home = Some(origin.clone()).filter(|o| *o != Origin::This);
        callee.sealed = sealed;
        callee
    }

    /// A written constructor's checked definition in its owning source.
    fn written(
        &mut self,
        origin: &Origin,
        ty: &str,
        module: &'a Module,
    ) -> Option<Callee> {
        let key = super::Key::Constructor(String::from(ty));
        if *origin == Origin::This {
            let index = self.item_index(&key)?;
            return Some(self.item_callee(index, Span::default()));
        }
        if let Origin::Line(line) = origin {
            // Written here, or by an accepted line.
            if let Some(index) = self.item_index(&key) {
                return Some(self.item_callee(index, Span::default()));
            }
            let key = (*line, String::from(ty));
            let (start, end) = *self.frame?.accepted.constructors.get(&key)?;
            return Some(self.local(Span { start, end }, Span::default()));
        }
        let arms: Vec<_> = impls(module, ty)
            .flatten()
            .filter_map(|member| match member {
                ImplMember::Constructor { arm, .. } => Some(arm.clone()),
                ImplMember::Named { .. } => None,
            })
            .collect();
        if arms.is_empty() {
            return None;
        }
        let site = arms[0].span;
        if core::ptr::eq(module, self.module) {
            if let Some(index) = self.item_index(&key) {
                return Some(self.item_callee(index, site));
            }
        }
        let local = if let Origin::File(stem) = origin {
            let Some(checked) = self.checked_file(stem) else {
                self.constructor_error(origin, ty, site);
                return Some(Callee::plain(self.fresh()));
            };
            if !checked.resolve_errors.is_empty()
                || !checked.type_errors.is_empty()
            {
                self.constructor_error(origin, ty, site);
                return Some(Callee::plain(self.fresh()));
            }
            let Some((_, local)) = checked
                .typed
                .frozen
                .iter()
                .find(|(at, _)| *at == (site.start, site.end))
            else {
                self.constructor_error(origin, ty, site);
                return Some(Callee::plain(self.fresh()));
            };
            let mut local = local.clone();
            local.scheme = local.scheme.rehome(origin);
            local
        } else {
            let Some(local) =
                self.supplied_constructor(origin, ty, module, site)
            else {
                return Some(Callee::plain(self.fresh()));
            };
            local
        };
        let (ty, meanings) =
            self.instantiate_with_meanings(&local.scheme, self.module.span);
        let mut callee = self.with_heads(ty, local.heads.as_deref());
        callee.meanings = meanings;
        callee.home = Some(origin.clone());
        callee.selected = Some(crate::typed::Selected::Value {
            origin: origin.clone(),
            site,
        });
        Some(callee)
    }

    /// The fields of a record type, lowered at its arguments; `None` for
    /// a sum, an opaque type or anything else.
    pub(in super::super) fn fields(&mut self, ty: &Type) -> Option<Vec<Field>> {
        self.lower_fields(ty, true)
    }

    /// As [`Self::fields`]. Without `derived`, a field's `default` says only
    /// whether one is written: finding the default of a field's type reads
    /// that type's fields in turn.
    pub(in super::super) fn lower_fields(
        &mut self,
        ty: &Type,
        derived: bool,
    ) -> Option<Vec<Field>> {
        let Type::Named { name, arguments } = ty else {
            return None;
        };
        let module = self.owner(&name.origin)?;
        let scope = self.scope(&name.origin)?;
        let (parameters, members) = self.type_item(module, &name.name)?;
        let members = members?;
        if members
            .iter()
            .any(|m| matches!(m, Member::Constructor { .. }))
        {
            return None;
        }
        let mut vars = Vars::new(SelfKind::Type(ty.clone()));
        for (parameter, argument) in parameters.iter().zip(arguments) {
            vars.names
                .push((super::last(&parameter.name), argument.clone()));
        }
        let mut fields = Vec::new();
        for member in members {
            if let Member::Field(field) = member {
                let ty = self.lower(&scope, field.ty, &mut vars);
                let default = field.default.is_some()
                    || (derived && self.default_available(&ty));
                fields.push(Field {
                    name: super::last(&field.name),
                    ty,
                    public: field.public
                        || self.private_owner(&name.origin)
                        || core::ptr::eq(module, self.module)
                        || matches!(
                            name.origin,
                            Origin::This | Origin::Line(_)
                        ),
                    default,
                });
            }
        }
        Some(fields)
    }

    /// A sum constructor's fields with the constructor's result type.
    pub(in super::super) fn constructor_fields(
        &mut self,
        origin: &Origin,
        ty: &str,
        name: &str,
    ) -> (Type, Vec<Field>) {
        let callee = self.constructor(origin, ty, name);
        let fields = callee
            .spots
            .unwrap_or_default()
            .into_iter()
            .map(|slot| Field {
                name: slot.name.unwrap_or_default(),
                ty: slot.ty,
                public: true,
                default: slot.default,
            })
            .collect();
        (callee.ty, fields)
    }

    /// Record and sum constructor field defaults, checked against their
    /// field's type with the fields before them in scope.
    pub(in super::super) fn field_defaults(
        &mut self,
        name: &Name,
        members: Option<&[Member]>,
    ) {
        let ty = Type::named(Origin::This, &super::last(name), Vec::new());
        self.self_type = Some(ty);
        for member in members.unwrap_or_default() {
            match member {
                Member::Field(field) => {
                    let place = crate::typed::Place::Field {
                        owner: super::last(name),
                        name: super::last(&field.name),
                    };
                    self.field_default(field, place);
                }
                // Locals are keyed by span, so one constructor's fields
                // stay out of another's defaults.
                Member::Constructor { fields, .. } => {
                    for field in fields {
                        self.field_default(field, crate::typed::Place::Payload);
                    }
                }
            }
        }
        self.self_type = None;
    }

    /// Type one field's default at `place`, then bring the field into
    /// scope for the defaults after it.
    fn field_default(
        &mut self,
        field: &crate::ast::Field,
        place: crate::typed::Place,
    ) {
        let field_ty = self.lower_here(field.ty);
        if let Some(default) = field.default {
            let expected =
                super::Expected::new(field_ty.clone(), field.name.span)
                    .at(place);
            self.expr(default, Some(&expected));
        }
        self.bind_local(&field.name, field_ty);
    }

    /// `Self`, or a type name in value position: its record constructor.
    pub(in super::super) fn self_constructor(&mut self) -> Callee {
        match self.self_type.clone() {
            Some(Type::Named { name, .. }) => {
                self.constructor(&name.origin, &name.name, &name.name)
            }
            _ => Callee::plain(self.fresh()),
        }
    }
}
