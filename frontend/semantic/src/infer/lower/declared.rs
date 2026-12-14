//! Lower prelude, command and host declarations into callees.

use super::{Infer, Scope, SelfKind, Vars};
use crate::infer::{Callee, Slot};
use crate::{
    ast::{Entry, ItemKind, Module, TypeId},
    decl::Kind,
    resolve::Origin,
    token::Span,
    types::{Obligation, Type},
};
use alloc::{string::String, vec::Vec};

impl Infer<'_> {
    /// A declared value of the prelude, the commands or a host module.
    pub(in super::super) fn declared_value(
        &mut self,
        origin: &Origin,
        name: &str,
        span: Span,
    ) -> Callee {
        let (Some(namespace), Some(scope)) =
            (self.namespace(origin), self.scope(origin))
        else {
            return Callee::plain(self.fresh());
        };
        let Some(declared) = namespace.value(name) else {
            return Callee::plain(self.fresh());
        };
        match &declared.kind {
            Kind::Function { .. } | Kind::Value { .. } => {
                let Some(ty) = declare_item(&namespace.module, name) else {
                    return Callee::plain(self.fresh());
                };
                let mut vars = Vars::new(SelfKind::None);
                let (slots, result, self_slot) =
                    self.signature(&scope, ty, &mut vars);
                // `to<T>` and `try<T>` name their target first.
                if *origin == Origin::Prelude && matches!(name, "to" | "try") {
                    if let Some(index) =
                        vars.names.iter().position(|(n, _)| n == "b")
                    {
                        let target = vars.names.remove(index);
                        vars.names.insert(0, target);
                    }
                }
                let source_contract = self.original_signature(
                    crate::typed::contract::Member {
                        origin: origin.clone(),
                        owner: None,
                        name: name.into(),
                        declaration: declared.span,
                        claim: None,
                        provider: true,
                    },
                    &slots,
                    &result,
                    self_slot,
                    &vars,
                );
                let owed = self.state.obligations.len();
                let mut callee = self.finish_declared_callee(
                    slots,
                    result,
                    self_slot,
                    vars,
                    span,
                    source_contract,
                );
                if *origin == Origin::Prelude {
                    for owed in &mut self.state.obligations[owed..] {
                        owed.prelude_word = Some(name.into());
                    }
                }
                callee.home = Some(origin.clone());
                callee.selected = Some(crate::typed::Selected::Declared {
                    origin: origin.clone(),
                    site: declared.span,
                });
                if *origin == Origin::Prelude && matches!(name, "to" | "try") {
                    let target = callee.parameters[0].clone();
                    callee.conversion = Some((target, String::from(name)));
                }
                callee
            }
            Kind::Binding { annotation } => {
                self.declared_binding(origin, name, *annotation, span)
            }
            Kind::Type { .. } => Callee::plain(self.fresh()),
        }
    }

    /// Use the current checked group before consulting a raw declared cache.
    fn local_declared_binding(
        &mut self,
        home: &Origin,
        name: &str,
        span: Span,
    ) -> Option<Callee> {
        if self.declared_home.as_ref() == Some(home) {
            if let Some(index) =
                self.item_index(&super::Key::Binding(name.into()))
            {
                let recursive_callable = matches!(
                    self.items[index].body,
                    Some(super::Body::Value(value))
                        if matches!(self.module.expressions[value.0].kind, crate::ast::ExprKind::Arms(_))
                );
                if matches!(self.state.status[index], super::Status::Typing)
                    && !recursive_callable
                {
                    self.error(
                        span,
                        super::Reason::DeclarationValue {
                            name: name.into(),
                            origin: home.clone(),
                            declaration: self.items[index].site,
                        },
                    );
                    return Some(Callee::plain(self.fresh()));
                }
                return Some(self.item_callee(index, span));
            }
        }
        None
    }

    fn declared_binding(
        &mut self,
        home: &Origin,
        name: &str,
        annotation: Option<TypeId>,
        span: Span,
    ) -> Callee {
        use crate::typed::files::DeclaredValue;
        if let Some(callee) = self.local_declared_binding(home, name, span) {
            return callee;
        }
        let key = (home.clone(), String::from(name));
        let Some(module) = self.owner(home) else {
            return Callee::plain(self.fresh());
        };
        let binding = module.entries.iter().rev().find_map(|entry| {
            let Entry::Line(id) = entry else { return None };
            let crate::ast::ExprKind::Bind { pattern, value, .. } = module.expressions[id.0].kind else { return None };
            matches!(&module.patterns[pattern.0].kind, crate::ast::PatternKind::Name(n) if super::last(n) == name).then_some((value, module.patterns[pattern.0].span))
        });
        let Some((value, site)) = binding else {
            return Callee::plain(self.fresh());
        };
        let cached = self.file_cache.values.borrow().get(&key).cloned();
        match cached {
            Some(DeclaredValue::Typed(scheme)) => {
                return self.declared_reference(
                    home,
                    (name, site, value, annotation),
                    &scheme,
                    span,
                )
            }
            Some(DeclaredValue::Failed) => return Callee::plain(self.fresh()),
            Some(DeclaredValue::Checking) => {
                self.error(
                    span,
                    super::Reason::DeclarationValue {
                        name: name.into(),
                        origin: home.clone(),
                        declaration: span,
                    },
                );
                return Callee::plain(self.fresh());
            }
            None => {}
        }
        let ty = match annotation {
            Some(id) => self.lower(
                &Scope::Declared {
                    module,
                    origin: home.clone(),
                },
                id,
                &mut Vars::new(SelfKind::None),
            ),
            None => self.fresh(),
        };
        self.file_cache
            .values
            .borrow_mut()
            .insert(key.clone(), DeclaredValue::Checking);
        let slot = Slot {
            place_kind: crate::typed::Place::Binding(name.into()),
            name: Some(name.into()),
            ty,
            default: false,
            value: Some(value),
            site,
        };
        let (scheme, valid) =
            self.declared_expression(home, &slot, &[], span, false);
        let valid = valid.is_ok();
        let cached = if valid {
            DeclaredValue::Typed(scheme.clone())
        } else {
            DeclaredValue::Failed
        };
        self.file_cache.values.borrow_mut().insert(key, cached);
        if !valid {
            self.error(
                span,
                super::Reason::DeclarationValue {
                    name: name.into(),
                    origin: home.clone(),
                    declaration: site,
                },
            );
        }
        self.declared_reference(
            home,
            (name, site, value, annotation),
            &scheme,
            span,
        )
    }

    fn declared_reference(
        &mut self,
        home: &Origin,
        binding: (&str, Span, crate::ast::ExprId, Option<TypeId>),
        scheme: &crate::types::Scheme,
        span: Span,
    ) -> Callee {
        let (name, site, value, annotation) = binding;
        let source_contract =
            self.original_written(home, name, site, value, scheme, None);
        let (ty, meanings) = self.instantiate_with_meanings(scheme, span);
        let mut callee = Callee::plain(ty);
        if let (Some(annotation), Some(module)) = (annotation, self.owner(home))
        {
            if let crate::ast::ExprKind::Arms(arms) =
                &module.expressions[value.0].kind
            {
                let heads = super::arms::heads_in(module, arms);
                callee = self.with_heads(callee.whole(), Some(&heads));
            }
            self.overlay_declared_signature(
                &mut callee,
                module,
                annotation,
                home,
                (name, site),
                span,
            );
        }
        callee.meanings = meanings;
        callee.source_contract = source_contract;
        callee.selected = Some(crate::typed::Selected::Value {
            origin: home.clone(),
            site,
        });
        callee
    }

    pub(in super::super) fn finish_declared_callee(
        &mut self,
        slots: Vec<Slot>,
        result: Type,
        self_slot: Option<usize>,
        vars: Vars,
        span: Span,
        source: Option<alloc::rc::Rc<crate::typed::contract::SourceContract>>,
    ) -> Callee {
        let meanings = source.as_ref().map_or_else(Vec::new, |source| {
            self.declared_source_arguments(source, &vars)
                .unwrap_or_else(|| {
                    self.error(
                        span,
                        super::Reason::DeclarationValue {
                            name: source.member.name.clone(),
                            origin: source.member.origin.clone(),
                            declaration: source.member.declaration,
                        },
                    );
                    Vec::new()
                })
        });
        let mut callee =
            self.finish_callee(slots, result, self_slot, vars, span);
        callee.meanings = meanings;
        callee.source_contract = source;
        callee
    }

    pub(in super::super) fn finish_callee(
        &mut self,
        slots: Vec<Slot>,
        result: Type,
        self_slot: Option<usize>,
        vars: Vars,
        span: Span,
    ) -> Callee {
        for mut obligation in vars.obligations {
            let (Obligation::Member { dot, .. }
            | Obligation::Claim { dot, .. }) = &mut obligation;
            *dot = span;
            self.push_owed(super::Owed::new(obligation, span));
        }

        let mut callee = Callee::plain(result);
        callee.parameters = vars.names.into_iter().map(|(_, ty)| ty).collect();
        if !slots.is_empty() {
            callee.spots = Some(slots);
            callee.self_slot = self_slot;
        }
        callee
    }
}

fn declare_item(module: &Module, name: &str) -> Option<TypeId> {
    module.entries.iter().find_map(|entry| match entry {
        Entry::Item(item) => match &item.kind {
            ItemKind::Declare { name: n, ty } if super::last(n) == name => {
                Some(*ty)
            }
            _ => None,
        },
        Entry::Line(_) => None,
    })
}
