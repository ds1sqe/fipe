//! Resolve callees, recover their spot lists and apply written calls.

use super::{is_prelude, prelude, Callee, Infer, Key, Reason, Slot};
use crate::{
    ast::{Argument, ArgumentKind, ExprId, ExprKind},
    limits::meanings::meaning,
    resolve::{Origin, Target},
    token::Span,
    typed::{binding::Head, contract::UseSite},
    types::Type,
};
use alloc::{vec, vec::Vec};

impl Infer<'_> {
    /// The callee at `id`, with its spot list when it has one.
    pub(in super::super) fn callee(&mut self, id: ExprId) -> Callee {
        self.callee_expected(id, None)
    }

    pub(in super::super) fn callee_expected(
        &mut self,
        id: ExprId,
        expected: Option<&Type>,
    ) -> Callee {
        let module = self.module;
        let span = self.span(id);
        let callee = match &module.expressions[id.0].kind {
            ExprKind::Name(_) => match self.resolved.expr(id) {
                Some(Target::TypeMember { ty, member })
                    if member == "default" && expected.is_some() =>
                {
                    self.type_member_expected(ty, member, span, expected)
                }
                Some(target) => self.target(target, span),
                None => Callee::plain(self.fresh()),
            },
            ExprKind::Instance { arguments, .. } => {
                let mut callee = match self.resolved.expr(id) {
                    Some(target) => self.target(target, span),
                    None => Callee::plain(self.fresh()),
                };
                let mut written = Vec::new();
                for (parameter, argument) in
                    callee.parameters.iter().zip(arguments)
                {
                    let ty = self.lower_here(*argument);
                    if let Type::Var(var) = parameter {
                        written.push((*var, ty.clone()));
                    }
                    self.unify(parameter, &ty, span, span);
                }
                callee.ty = crate::types::replace(&callee.ty, &written);
                callee.owner = callee
                    .owner
                    .as_ref()
                    .map(|owner| crate::types::replace(owner, &written));
                for meaning in &mut callee.meanings {
                    *meaning = crate::types::replace(meaning, &written);
                }
                for slot in callee.spots.iter_mut().flatten() {
                    slot.ty = crate::types::replace(&slot.ty, &written);
                }
                if let Some((target, _)) = &mut callee.conversion {
                    *target = crate::types::replace(target, &written);
                }
                callee
            }
            ExprKind::Field { value, field } => {
                let head = self.expr(*value, None);
                self.members(head, &field.segments, span)
            }
            _ => return Callee::plain(self.expr(id, None)),
        };
        self.record_callee(&callee, span);
        self.set_type(id.0, callee.whole());
        callee
    }

    /// What a resolved name means as a value.
    pub(in super::super) fn target(
        &mut self,
        target: &Target,
        span: Span,
    ) -> Callee {
        match target {
            Target::Local { site } => self.local(*site, span),
            Target::Value {
                origin: Origin::This,
                name,
            } => match self.item_index(&Key::Binding(name.clone())) {
                Some(index) => self.item_callee(index, span),
                // A method of a trait this module declares: 06's.
                None => Callee::plain(self.fresh()),
            },
            Target::Value {
                origin: Origin::File(stem),
                name,
            } => self.file_value(stem, name, span),
            // A method of a trait an accepted line declares: 06's.
            Target::Value {
                origin: Origin::Line(_),
                ..
            } => Callee::plain(self.fresh()),
            Target::Value { origin, name } => {
                self.declared_value(origin, name, span)
            }
            Target::Constructor { origin, ty, name } => {
                let callee = self.constructor(origin, ty, name);
                if let Some(field) = callee.sealed.clone() {
                    self.error(span, Reason::NoConstructor { field });
                }
                callee
            }
            Target::SelfType => self.self_constructor(),
            Target::Members { head, members } => {
                let root = matches!(
                    **head,
                    Target::TypeMember { .. } | Target::Constructor { .. }
                );
                let head = self.target(head, span);
                let Some(mut saved) =
                    head.selected.clone().filter(|_| root).map(|selected| {
                        super::SavedRoot {
                            root: crate::typed::Root {
                                selected,
                                meanings: head.meanings.clone(),
                                bound: None,
                            },
                            callee: head.whole(),
                            owner: head.owner.clone(),
                        }
                    })
                else {
                    let value = self.apply_callee(head, &[], None, span, None);
                    return self.members(value, members, span);
                };
                let (value, bound) = self.apply_link(head, span);
                // The head's own binding belongs to the root, not to the
                // site the whole chain shares. An open spot stays at the
                // site, where it is refused.
                if let Some(bound) = bound.filter(|b| b.open.is_empty()) {
                    let key = (span.start, span.end);
                    self.journal_key(|s| &mut s.bound, key);
                    self.state.bound.remove(&key);
                    saved.root.bound = Some(bound);
                }
                self.insert(|s| &mut s.roots, (span.start, span.end), saved);
                self.members(value, members, span)
            }
            Target::TypeMember { ty, member } => {
                self.type_member(ty, member, span)
            }
            Target::Word => Callee::plain(prelude("String")),
            Target::Type { origin, name } => {
                // Each parameter is fresh, as a record constructor's is.
                let arity = self
                    .owner(origin)
                    .and_then(|module| self.type_item(module, name))
                    .map_or(0, |(parameters, _)| parameters.len());
                let arguments = (0..arity).map(|_| self.fresh()).collect();
                let limited =
                    self.limited(Type::named(origin.clone(), name, arguments));
                let from = meaning(&limited).clone();
                self.insert(
                    |s| &mut s.conversions,
                    (span.start, span.end),
                    crate::typed::Conversion {
                        mode: crate::hir::ConversionMode::Check,
                        from: from.clone(),
                        parameter: from.clone(),
                        to: limited.clone(),
                        result: limited.clone(),
                    },
                );
                Callee::plain(Type::function(from, limited))
            }
            Target::Module(_) | Target::Variable(_) => {
                self.error(span, Reason::NotAFunction);
                Callee::plain(self.fresh())
            }
        }
    }

    /// A binding's type with the spot list of its arm heads.
    pub(in super::super) fn with_heads(
        &mut self,
        ty: Type,
        heads: Option<&[Head]>,
    ) -> Callee {
        let Some(heads) = heads else {
            return Callee::plain(ty);
        };
        let Some((parameters, result)) = self.peel(&ty, heads.len()) else {
            return Callee::plain(ty);
        };
        let slots = heads
            .iter()
            .zip(parameters)
            .map(|(head, ty)| Slot {
                place_kind: crate::typed::Place::Parameter(head.name.clone()),
                name: head.name.clone(),
                ty,
                default: head.default,
                value: head.value,
                site: head.site,
            })
            .collect::<Vec<_>>();
        let mut callee = Callee::plain(result);
        callee.self_slot = heads
            .iter()
            .position(|head| head.name.as_deref() == Some("self"));
        callee.spots = Some(slots);
        callee
    }

    pub(in super::super) fn overlay_declared_signature(
        &mut self,
        callee: &mut Callee,
        module: &crate::ast::Module,
        annotation: crate::ast::TypeId,
        home: &Origin,
        definition: (&str, Span),
        span: Span,
    ) {
        use crate::ast::TypeKind;
        let mut current = annotation;
        if let TypeKind::Qualified { ty, .. } = &module.types[current.0].kind {
            current = *ty;
        }
        let mut parameters = Vec::new();
        while let TypeKind::Function { parameter, result } =
            &module.types[current.0].kind
        {
            parameters.push(*parameter);
            current = *result;
        }
        if parameters.is_empty() {
            return;
        }
        // Checked written heads own the raw body boundary. Remaining arrows
        // describe its returned value, not additional arguments to this body.
        if let Some(spots) = &callee.spots {
            parameters.truncate(spots.len());
        }
        let prior = callee.spots.as_deref().unwrap_or(&[]);
        let mut actual = callee.whole();
        let mut slots = Vec::new();
        for (index, parameter) in parameters.iter().enumerate() {
            let Type::Function {
                parameter: ty,
                result,
            } = self.apply(&actual)
            else {
                self.error(
                    span,
                    Reason::DeclarationValue {
                        name: definition.0.into(),
                        origin: home.clone(),
                        declaration: definition.1,
                    },
                );
                return;
            };
            let mut slot = prior.get(index).cloned().unwrap_or_else(|| Slot {
                place_kind: crate::typed::Place::Parameter(None),
                name: None,
                ty: (*ty).clone(),
                default: false,
                value: None,
                site: module.types[parameter.0].span,
            });
            slot.ty = *ty;
            if let TypeKind::Labeled { name, default, .. } =
                &module.types[parameter.0].kind
            {
                slot.name = Some(super::last(name));
                slot.place_kind =
                    crate::typed::Place::Parameter(slot.name.clone());
                slot.default = default.is_some();
                slot.value = *default;
                slot.site = name.span;
            }
            slots.push(slot);
            actual = *result;
        }
        callee.self_slot = callee.self_slot.or_else(|| {
            slots
                .iter()
                .position(|slot| slot.name.as_deref() == Some("self"))
        });
        callee.ty = actual;
        callee.spots = Some(slots);
        callee.home = Some(home.clone());
    }

    pub(in super::super) fn declared_item_annotation(
        &self,
        site: Span,
    ) -> Option<crate::ast::TypeId> {
        self.module.entries.iter().find_map(|entry| match entry {
            crate::ast::Entry::Line(id) => {
                let crate::ast::ExprKind::Bind {
                    pattern,
                    annotation,
                    ..
                } = &self.module.expressions[id.0].kind
                else {
                    return None;
                };
                (self.module.patterns[pattern.0].span == site)
                    .then_some(*annotation)
                    .flatten()
            }
            crate::ast::Entry::Item(item) => {
                let crate::ast::ItemKind::Impl { members, .. } = &item.kind
                else {
                    return None;
                };
                members.iter().find_map(|member| match member {
                    crate::ast::ImplMember::Named {
                        name, annotation, ..
                    } if name.span == site => *annotation,
                    _ => None,
                })
            }
        })
    }

    /// The first `count` parameter types of a function type.
    pub(in super::super) fn peel(
        &mut self,
        ty: &Type,
        count: usize,
    ) -> Option<(Vec<Type>, Type)> {
        let mut parameters = Vec::new();
        let mut current = ty.clone();
        for _ in 0..count {
            match self.apply(&current) {
                Type::Function { parameter, result } => {
                    parameters.push(*parameter);
                    current = *result;
                }
                Type::Var(_) => {
                    let (parameter, result) = (self.fresh(), self.fresh());
                    let function =
                        Type::function(parameter.clone(), result.clone());
                    self.hint(&current, &function);
                    parameters.push(parameter);
                    current = result;
                }
                _ => return None,
            }
        }
        Some((parameters, current))
    }

    pub(in super::super) fn record_callee(
        &mut self,
        callee: &Callee,
        stage: Span,
    ) {
        self.record_host_use(UseSite::Callee(stage), callee);
        let key = (stage.start, stage.end);
        self.set_contract_stage(key, callee.contract_binding.clone());
        self.insert(
            |s| &mut s.callee_types,
            (stage.start, stage.end),
            callee.whole(),
        );
        self.set_meaning_arguments(
            (stage.start, stage.end),
            callee.meanings.clone(),
        );
        if let Some(selected) = &callee.selected {
            self.select((stage.start, stage.end), selected.clone());
        }
    }

    /// Apply a callee to written arguments and an optional piped input.
    pub(in super::super) fn apply_callee(
        &mut self,
        mut callee: Callee,
        arguments: &[Argument],
        pipe: Option<(Type, Span)>,
        stage: Span,
        expected: Option<&Type>,
    ) -> Type {
        self.record_callee(&callee, stage);
        if callee.spots.is_none() {
            let mut ty = self.apply(&callee.ty);
            let mut slots = Vec::new();
            while let Type::Function { parameter, result } = ty {
                slots.push(Slot {
                    place_kind: crate::typed::Place::Parameter(None),
                    name: None,
                    ty: *parameter,
                    default: false,
                    value: None,
                    site: stage,
                });
                ty = *result;
            }
            let supplied = arguments.len() + usize::from(pipe.is_some());
            if !slots.is_empty()
                && (!matches!(ty, Type::Var(_))
                    || supplied <= slots.len()
                    || slots
                        .last()
                        .is_some_and(|s| is_prelude(&self.apply(&s.ty), "Vec")))
            {
                callee.spots = Some(slots);
                callee.ty = ty;
            }
        }
        if callee.spots.is_none() {
            let ty = self.curried(&callee.ty, arguments, pipe, stage);
            self.dots();
            return ty;
        }
        self.bind_spots(callee, arguments, pipe, stage, expected)
    }

    pub(in super::super) fn written_call(
        &mut self,
        callee: Callee,
        arguments: &[Argument],
        style: crate::ast::CallStyle,
        pipe: Option<(Type, Span)>,
        stage: Span,
        expected: Option<&Type>,
    ) -> Type {
        use crate::ast::CallStyle;
        let alternative = match (style, arguments) {
            (
                CallStyle::Space,
                [Argument {
                    kind: ArgumentKind::Positional(id),
                    ..
                }],
            ) => match &self.module.expressions[id.0].kind {
                ExprKind::Tuple(parts) => Some((parts.clone(), false)),
                _ => None,
            },
            (CallStyle::Parenthesized, args) if args.len() >= 2 => args
                .iter()
                .map(|a| match a.kind {
                    ArgumentKind::Positional(id) => Some(id),
                    ArgumentKind::Flag { .. } => None,
                })
                .collect::<Option<Vec<_>>>()
                .map(|ids| (ids, true)),
            _ => None,
        };
        let snapshot = alternative
            .as_ref()
            .and_then(|_| callee.spots.clone())
            .map(|slots| {
                (slots, self.state.subst.clone(), callee.supplied.clone())
            });
        let error_start = self.state.errors.len();
        let result =
            self.apply_callee(callee, arguments, pipe.clone(), stage, expected);
        if let (Some((ids, tuple)), Some((slots, mut trial, supplied))) =
            (alternative, snapshot)
        {
            while trial.count() < self.state.subst.count() {
                trial.fresh();
            }
            let mut types: Vec<_> = ids
                .iter()
                .filter_map(|id| {
                    self.state.types[id.0].as_ref().map(|t| self.apply(t))
                })
                .collect();
            if types.len() != ids.len() {
                return result;
            }
            // Argument inference may have joined its variables to the written
            // spots. Freshen them together before trying different spots.
            let mut variables = Vec::new();
            for ty in &types {
                ty.variables(&mut variables);
            }
            let fresh: Vec<_> = variables
                .into_iter()
                .map(|v| (v, Type::Var(trial.fresh())))
                .collect();
            types = types
                .iter()
                .map(|t| crate::types::replace(t, &fresh))
                .collect();
            if tuple {
                types = vec![Type::Tuple(types)];
            }
            let mut filled = vec![false; slots.len()];
            let mut binds = true;
            if let Some((index, ty, _)) = supplied {
                filled[index] = true;
                binds &= trial.unify(&slots[index].ty, &ty).is_ok();
            }
            for ty in types {
                if let Some(index) =
                    slots.iter().enumerate().position(|(i, slot)| {
                        !filled[i]
                            && !is_prelude(&trial.apply(&slot.ty), "Bool")
                    })
                {
                    filled[index] = true;
                    binds &= trial.unify(&slots[index].ty, &ty).is_ok();
                } else {
                    binds = false;
                }
            }
            if let Some((ty, _)) = pipe {
                if let Some(index) = filled.iter().rposition(|v| !v) {
                    binds &= trial.unify(&slots[index].ty, &ty).is_ok();
                } else {
                    binds = false;
                }
            }
            if binds {
                if self.state.errors.len() == error_start {
                    self.state
                        .warnings
                        .push(crate::typed::Warning { span: stage, style });
                } else {
                    self.error(stage, Reason::CallReading { style });
                }
            }
        }
        result
    }
}
