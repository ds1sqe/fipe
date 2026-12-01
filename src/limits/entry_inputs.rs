use super::{
    annotated_bindings, call_head, has_limits, last_value, own_limits, Entry,
    EntryInput, ExprId, ExprKind, ItemKind, Limit, Module, Origin, Pass, Span,
    Target, Type, TypeId, TypeKind, TypeName, Vec,
};
use crate::typed::known::{self, Known};
use crate::typed::plan::{Phase, Place};
impl Pass<'_> {
    pub(super) fn entries(&mut self, entries: &[EntryInput]) {
        let module = self.module;
        let branches: Vec<_> = entries
            .iter()
            .filter(|(id, ..)| {
                matches!(module.expressions[id.0].kind, ExprKind::If { .. })
            })
            .collect();
        let bound = annotated_bindings(module);
        let entry = (self.entry_phase, self.entry_ready);
        for (id, ty, place, place_kind, variable, receiving_call) in entries {
            // Each entry sets these from its own value; none sees the last.
            (self.entry_phase, self.entry_ready) = entry;
            let (ref id, payload) = self.supplied_value(*id, *receiving_call);
            let (received, value_ty) =
                self.receiving_fact(*id, *receiving_call);
            if !has_limits(ty)
                && !value_ty.as_ref().is_some_and(has_limits)
                && (bound.get(&id.0) == Some(&false) || !received.carries())
            {
                continue;
            }
            // A function value at a type variable is what is known there
            // (07-checks §What is known 8): it meets nothing but itself.
            if *variable && matches!(ty, Type::Function { .. }) {
                self.variable_function(
                    *id,
                    ty,
                    *place,
                    place_kind,
                    *receiving_call,
                );
                continue;
            }
            let expr = &module.expressions[id.0];
            if self.typed.expr(*id) == Some(ty) && call_head(module, *id).is_some_and(|callee| matches!(self.resolved.expr(callee), Some(Target::Type { .. })) || matches!(self.resolved.expr(callee), Some(Target::Value { origin: Origin::Prelude, name }) if name == "to")) { continue; }

            // A group, block or `with` enters by its last value and a
            // tuple by its parts, unless the whole is cast: then the
            // cast value enters, known by its meaning alone.
            let cast = self.typed.casts.get(id.0).is_some_and(Option::is_some);
            if !cast
                && !payload
                && matches!(
                    expr.kind,
                    ExprKind::Group(_)
                        | ExprKind::Block(_)
                        | ExprKind::Tuple(_)
                        | ExprKind::With { .. }
                )
            {
                continue;
            }
            if branches.iter().copied().any(
                |(outer, outer_ty, outer_place, ..)| {
                    let parent = &module.expressions[outer.0];
                    *outer != *id
                        && outer_place == place
                        && outer_ty == ty
                        && matches!(parent.kind, ExprKind::If { .. })
                        && parent.span.start <= expr.span.start
                        && expr.span.end <= parent.span.end
                },
            ) {
                continue;
            }
            if matches!(expr.kind, ExprKind::Arms(_))
                && bound.get(&id.0) == Some(&true)
            {
                continue;
            }
            if matches!(expr.kind, ExprKind::List(_))
                && (matches!(ty, Type::Array { .. })
                    || matches!(ty, Type::Named { name, .. } if name.origin == Origin::Prelude && matches!(name.name.as_str(), "Vec" | "Deque")))
            {
                continue;
            }
            let mut fact = received;
            if !cast && matches!(expr.kind, ExprKind::List(_)) {
                fact.demanded = true;
            }
            self.place_kind = place_kind.clone();
            self.entry_of(&fact);
            let start = self.typed.checks.len();
            self.value_ty = value_ty;
            let takes = self.takes.get(&id.0).cloned();
            self.enter_value(
                ty,
                &fact,
                *place,
                self.frequency(expr.span),
                takes.as_deref(),
            );
            self.value_ty = None;
            // A field default's open entries are listed per construction
            // site, not at the declaration; what the declaration decides
            // it has reported.
            if self
                .field_default_of(expr.span)
                .is_some_and(|default| self.instance != Some(default))
            {
                self.typed.checks.truncate(start);
                continue;
            }
            for check in &mut self.typed.checks[start..] {
                check.value = Some(*id);
                check.receiving_call = *receiving_call;
            }
        }
        (self.entry_phase, self.entry_ready) = entry;
    }

    /// The value a supply enters by, and whether it is a marked
    /// payload. A checked group, block or `with` checks its own last
    /// value; one supplied already typed, as a pipe's left side, has no
    /// such check, so its last value enters here, unless the whole is
    /// cast or a marked payload.
    fn supplied_value(
        &self,
        id: ExprId,
        receiving: Option<Span>,
    ) -> (ExprId, bool) {
        if receiving.is_none() {
            return (id, false);
        }
        if self.marked_payload(id, receiving).is_some() {
            return (id, true);
        }
        let mut id = id;
        while self.typed.casts.get(id.0).is_none_or(Option::is_none) {
            let next = match &self.module.expressions[id.0].kind {
                ExprKind::Group(ids) | ExprKind::Block(ids) => ids.last(),
                ExprKind::With { body, .. } => Some(body),
                _ => None,
            };
            let Some(next) = next else { break };
            id = *next;
        }
        (id, false)
    }

    /// Enter values known as `fact` from here on: in the compile phase
    /// when demanded, or exact and ready then. Returns what it replaced.
    pub(super) fn entry_of(&mut self, fact: &Known) -> (Option<Phase>, bool) {
        let ready = fact.demanded || fact.phase == Phase::Compile;
        let phase = (fact.demanded || (fact.is_exact() && ready))
            .then_some(Phase::Compile);
        (
            core::mem::replace(&mut self.entry_phase, phase),
            core::mem::replace(&mut self.entry_ready, ready),
        )
    }

    /// A function value entering a type variable, which drops its
    /// parameter limits from its type: proved when its knowledge comes
    /// out as the call's result, so later calls test by it (07-checks
    /// §What is known 6, 8); otherwise its limits are an open entry,
    /// tested on each call of the value.
    fn variable_function(
        &mut self,
        id: ExprId,
        ty: &Type,
        place: Span,
        place_kind: &Place,
        receiving_call: Option<Span>,
    ) {
        let (known, value_ty) = self.receiving_fact(id, receiving_call);
        let opens: Vec<_> = own_limits(&known, value_ty.as_ref())
            .into_iter()
            .enumerate()
            .filter_map(|(i, limit)| Some((i, limit?)))
            .collect();
        if opens.is_empty() || self.carried(id) {
            return;
        }
        self.place_kind = place_kind.clone();
        let start = self.typed.checks.len();
        let frequency = self.frequency(self.module.expressions[id.0].span);
        self.open_function(ty, &opens, &known, place, frequency);
        for check in &mut self.typed.checks[start..] {
            check.value = Some(id);
            check.receiving_call = receiving_call;
        }
    }
    /// Whether a value is an argument of a full call whose result is the
    /// type variable it goes in at: the result is then known by it.
    fn carried(&self, value: ExprId) -> bool {
        // ponytail: a scan of the later expressions per such entry; index
        // arguments by call if a long file slows.
        (value.0 + 1..self.module.expressions.len()).any(|index| {
            let call = ExprId(index);
            let Some(callee) = call_head(self.module, call) else {
                return false;
            };
            let Some(feeds) = self.typed.known[callee.0]
                .function
                .as_deref()
                .and_then(|f| f.feeds.as_ref())
            else {
                return false;
            };
            let Some(bound) = self
                .binding_stage(call)
                .and_then(|s| self.typed.bound.get(&(s.start, s.end)))
            else {
                return false;
            };
            bound.open.is_empty()
                && bound.supplies.iter().any(|(spot, _)| {
                    self.argument(call, bound, *spot)
                        .map(|a| last_value(self.module, a))
                        == Some(value)
                        && feeds.contains(&known::Feed::Value(*spot))
                })
        })
    }
    pub(super) fn owner(&self, origin: &Origin) -> Option<&Module> {
        match origin {
            Origin::This => Some(self.module),
            Origin::Prelude => Some(&self.declarations.prelude.module),
            Origin::Commands => {
                self.declarations.commands.as_ref().map(|n| &n.module)
            }
            Origin::Host(name) => {
                self.declarations.get_module(name).map(|n| &n.module)
            }
            Origin::File(name) => {
                self.files.iter().find(|(n, _)| n == name).map(|(_, m)| m)
            }
            Origin::Line(_) => self.frame?.accepted.module(origin),
        }
    }
    pub(super) fn declaration(
        &self,
        name: &TypeName,
    ) -> Option<(&Module, Option<TypeId>, &[Limit])> {
        let module = self.owner(&name.origin)?;
        let index = *self.declarations_by_name().get(name)?;
        let Entry::Item(item) = &module.entries[index] else {
            return None;
        };
        let ItemKind::Type { base, limits, .. } = &item.kind else {
            return None;
        };
        Some((module, *base, limits.as_slice()))
    }

    pub(super) fn type_name(
        &self,
        module: &Module,
        origin: &Origin,
        id: TypeId,
    ) -> Option<TypeName> {
        if core::ptr::eq(module, self.module) {
            if let Some(Target::Type { origin, name }) = self.resolved.ty(id) {
                return Some(TypeName {
                    origin: origin.clone(),
                    name: name.clone(),
                });
            }
        }
        if let Origin::File(stem) = origin {
            if let Some(Target::Type {
                origin: target_origin,
                name,
            }) = self
                .cache
                .files
                .borrow()
                .get(stem)
                .and_then(|c| c.resolved.ty(id))
            {
                return Some(TypeName {
                    origin: if *target_origin == Origin::This {
                        origin.clone()
                    } else {
                        target_origin.clone()
                    },
                    name: name.clone(),
                });
            }
        }
        if let Origin::Line(index) = origin {
            if let Some(Target::Type {
                origin: target_origin,
                name,
            }) = self
                .frame
                .and_then(|f| f.lines().get(*index))
                .and_then(|l| l.resolved.ty(id))
            {
                return Some(TypeName {
                    origin: if *target_origin == Origin::This {
                        origin.clone()
                    } else {
                        target_origin.clone()
                    },
                    name: name.clone(),
                });
            }
        }
        let TypeKind::Named { name, .. } = &module.types[id.0].kind else {
            return None;
        };
        let name = name.segments.last()?.clone();
        let local = self.declarations_by_name().contains_key(&TypeName {
            origin: origin.clone(),
            name: name.clone(),
        });
        Some(TypeName {
            origin: if local {
                origin.clone()
            } else {
                Origin::Prelude
            },
            name,
        })
    }
    pub(super) fn negated_gate(&self, ty: &Type, gates: &[TypeName]) -> bool {
        match ty {
            Type::Not(inner) => {
                matches!(&**inner, Type::Named { name, .. } if gates.contains(name))
            }
            Type::Both(parts) => {
                parts.iter().any(|p| self.negated_gate(p, gates))
                    && parts.iter().all(|p| {
                        if matches!(p, Type::Not(_)) {
                            return true;
                        }
                        let Type::Named { name, .. } = p else {
                            return false;
                        };
                        self.declaration(name).is_some_and(
                            |(module, base, limits)| {
                                let meaning = self.declarations_by_name().get(name)
                                    .is_some_and(|index| matches!(&module.entries[*index], Entry::Item(item) if matches!(item.kind, ItemKind::Type { members: Some(_), .. })));
                                (base.is_none() || meaning) && limits.is_empty()
                            },
                        )
                    })
            }
            _ => false,
        }
    }
    pub(super) fn seed(&mut self, id: ExprId) {
        let ExprKind::Bind { value, .. } = self.module.expressions[id.0].kind
        else {
            return;
        };
        if self.typed.binding(id).is_none() {
            return;
        }
        self.seed_arm_parameters(value);
    }
}
