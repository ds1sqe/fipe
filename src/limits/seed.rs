use super::{
    bytes_place, call_head, construction_fields, exact, spot_test, BTreeSet,
    Entry, Error, ExprId, ExprKind, ItemKind, Literal, Origin, Pass, PipeOp,
    Span, String, Target, ToString, Type, TypeReason, Vec,
};
use crate::typed::known::{self, Integer, Known, Range};
use crate::typed::plan::{Frequency, Phase, Reason};
impl Pass<'_> {
    pub(super) fn marked_payload(
        &self,
        id: ExprId,
        receiving: Option<Span>,
    ) -> Option<(Type, bool)> {
        for expression in &self.module.expressions {
            let ExprKind::Pipe {
                op: op @ (PipeOp::Good | PipeOp::Bad),
                left,
                right,
                ..
            } = expression.kind
            else {
                continue;
            };
            if left != id {
                continue;
            }
            let stage = self.module.expressions[right.0].span;
            if receiving.is_some_and(|r| r != stage) {
                continue;
            }
            let Some(bound) = self.typed.bound.get(&(stage.start, stage.end))
            else {
                continue;
            };
            if !bound.supplies.iter().any(|(_,s)| matches!(s,crate::typed::Supply::Pipe(site) if *site == self.module.expressions[id.0].span)) { continue; }
            let Type::Named { name, arguments } =
                crate::infer::meaning(self.typed.expr(id)?)
            else {
                continue;
            };
            if name.origin != Origin::Prelude {
                continue;
            }
            let good = op == PipeOp::Good;
            let index = match (name.name.as_str(), good) {
                ("Maybe" | "Result", true) | ("Either", false) => 0,
                ("Result", false) | ("Either", true) => 1,
                _ => continue,
            };
            return Some((arguments.get(index)?.clone(), good));
        }
        None
    }

    pub(super) fn receiving_fact(
        &self,
        id: ExprId,
        receiving: Option<Span>,
    ) -> (Known, Option<Type>) {
        let whole = self.typed.known[id.0].clone();
        let Some((ty, good)) =
            receiving.and_then(|r| self.marked_payload(id, Some(r)))
        else {
            return (whole, self.typed.expr(id).cloned());
        };
        let selected = whole.constructor.as_deref().is_some_and(|label| {
            matches!(label, "Just" | "Ok" | "Right") == good
        });
        let mut fact = if selected && whole.failure.is_none() {
            let field =
                self.typed
                    .expr(id)
                    .and_then(|ty| match crate::infer::meaning(ty) {
                        Type::Named { name, .. } => {
                            self.owner(&name.origin).and_then(|module| {
                                construction_fields(
                                    module,
                                    &name.name,
                                    whole.constructor.as_deref()?,
                                )
                                .first()
                                .and_then(|field| field.name.segments.last())
                                .cloned()
                            })
                        }
                        _ => None,
                    });
            whole
                .parts
                .iter()
                .find(|(name, _)| field.as_ref() == Some(name))
                // Explicit bracket outcomes use the synthetic payload name v.
                .or_else(|| whole.parts.iter().find(|(name, _)| name == "v"))
                .map_or_else(Known::default, |(_, part)| part.clone())
        } else {
            Known::default()
        };
        fact.failure = whole.failure.or(fact.failure);
        fact.phase = fact.phase.max(whole.phase);
        fact.pure &= whole.pure;
        fact.demanded |= selected && whole.demanded;
        if let Some(cast) = self.typed.casts[id.0]
            .as_ref()
            .filter(|c| c.row != crate::typed::CastRow::Pack)
        {
            fact = Known {
                failure: fact.failure,
                phase: fact.phase,
                pure: fact.pure,
                demanded: fact.demanded,
                ..Known::default()
            };
            if let Type::Named { name, .. } = crate::infer::meaning(&cast.to) {
                fact.meaning = Some(name.clone());
            }
            if matches!(
                cast.row,
                crate::typed::CastRow::Bytes | crate::typed::CastRow::Show
            ) && bytes_place(&cast.to)
            {
                fact.element = Some(alloc::boxed::Box::new(self.byte_facts()));
            }
        }
        (fact, Some(ty))
    }

    /// What is known of an expression's value before it enters a place.
    pub(super) fn fact(&mut self, id: ExprId) -> Known {
        // A cast value is known by its target's meaning alone: the
        // facts of the source, its length or exact value, say nothing
        // of the converted value. The Bytes row keeps a text literal's
        // byte length, which is the bytes' length.
        let cast = self
            .typed
            .casts
            .get(id.0)
            .and_then(Option::as_ref)
            .filter(|cast| {
                cast.row != crate::typed::CastRow::Pack
                    && self.marked_payload(id, None).is_none()
            })
            .cloned();
        let mut known = match &cast {
            Some(cast)
                if cast.row == crate::typed::CastRow::Bytes
                    && matches!(
                        self.module.expressions[id.0].kind,
                        ExprKind::Literal(Literal::Str { .. })
                    ) =>
            {
                Known {
                    parts: self.value(id).parts,
                    ..Known::default()
                }
            }
            Some(_) => Known::default(),
            None => self.value(id),
        };
        // Text shown or taken as bytes is `Vec<U8>` by construction, so
        // its elements meet that place; only their count is unknown.
        if cast.as_ref().is_some_and(|cast| {
            matches!(
                cast.row,
                crate::typed::CastRow::Bytes | crate::typed::CastRow::Show
            ) && bytes_place(&cast.to)
        }) {
            known.element = Some(alloc::boxed::Box::new(self.byte_facts()));
        }
        known.pure = self.pure_expression(id);
        known.phase = self.expression_phase(id);
        known.demanded |= call_head(self.module, id).and_then(|callee| {
            crate::resolve::timing(self.resolved.expr(callee))
        }) == Some(Phase::Compile);
        if let Some(ty) = self.typed.expr(id) {
            let ty = cast.as_ref().map_or(ty, |cast| &cast.to);
            if let Type::Named { name, .. } = crate::infer::meaning(ty) {
                known.meaning = Some(name.clone());
            }
            if cast.is_none()
                && (matches!(ty, Type::Array { .. })
                    || matches!(
                        self.module.expressions[id.0].kind,
                        ExprKind::Field { .. }
                    )
                    || matches!(
                        self.resolved.expr(id),
                        Some(Target::Members { .. })
                    ))
                && known.failure != Some(known::Failure::Dependency)
            {
                self.place_facts(ty, &mut known);
            }
            known.holding = self.holding(ty, &mut Vec::new()).or(known.holding);
        }
        known
    }

    pub(super) fn finish_checks(&mut self) {
        let demanded: BTreeSet<_> = self
            .module
            .expressions
            .iter()
            .zip(&self.typed.known)
            .filter_map(|(expression, known)| {
                known.demanded.then_some(expression.span)
            })
            .collect();
        for check in &mut self.typed.checks {
            if check.owner.is_none() {
                check.owner = self
                    .contexts
                    .get(&check.place.start)
                    .and_then(|c| c.2.clone());
            }
            if demanded.contains(&check.place) {
                check.phase = Phase::Compile;
                check.reason = Reason::CompileTimeEvaluation;
            }
        }
    }

    /// A division outside a type item is entered where it stands. In
    /// a type's test it is the test's own fault, never an entry. In a
    /// field default it is entered by the pass that types the default
    /// for a construction, not at the declaration.
    pub(super) fn divisor_entered(&self, span: Span) -> bool {
        let within =
            |outer: Span| outer.start <= span.start && span.end <= outer.end;
        let in_type_item = self.module.entries.iter().any(|entry| {
            let Entry::Item(item) = entry else {
                return false;
            };
            matches!(item.kind, ItemKind::Type { .. }) && within(item.span)
        });
        !in_type_item
            || self
                .field_default_of(span)
                .is_some_and(|default| self.instance == Some(default))
    }

    /// The record field default an expression stands in, if any.
    pub(super) fn field_default_of(&self, span: Span) -> Option<ExprId> {
        let within =
            |outer: Span| outer.start <= span.start && span.end <= outer.end;
        self.module.entries.iter().find_map(|entry| {
            let Entry::Item(item) = entry else {
                return None;
            };
            let ItemKind::Type { members, .. } = &item.kind else {
                return None;
            };
            members.iter().flatten().find_map(|member| {
                let crate::ast::Member::Field(field) = member else {
                    return None;
                };
                field.default.filter(|default| {
                    within(self.module.expressions[default.0].span)
                })
            })
        })
    }

    /// A default's open entries are listed where it is applied: at each
    /// construction or call, with that site's phase and frequency, as
    /// the checker adopted them. The declaration keeps only what it
    /// decides.
    pub(super) fn settle_default_sites(&mut self, id: ExprId) {
        let Some(stage) = self.binding_stage(id) else {
            return;
        };
        let phase = self.site_phase(stage);
        let frequency = self.frequency(stage);
        // The checks at this stage now are the adopted ones: the pass
        // enters the stage's own places after this loop.
        for check in &mut self.typed.checks {
            if check.place != stage || check.phase == Phase::Compile {
                continue;
            }
            check.frequency = frequency;
            check.phase = if frequency == Frequency::PerCall {
                Phase::Eval
            } else {
                phase
            };
        }
    }

    /// The facts a call or construction supplies to each spot by name,
    /// in declaration order; a spot left to its declared default says
    /// what the default says, read with the spots before it.
    pub(super) fn supplied_facts(&self, stage: Span) -> Vec<(String, Known)> {
        let mut parts: Vec<(String, Known)> = Vec::new();
        let Some(values) = self.typed.supplied.get(&(stage.start, stage.end))
        else {
            return parts;
        };
        for (name, supply) in values {
            let fact = match supply {
                crate::infer::Supply::Declared(origin, id) => {
                    self.owner(origin).map_or_else(Known::default, |module| {
                        spot_test(module, *id, &parts)
                    })
                }
                other => self.supply_fact(other),
            };
            parts.push((name.clone(), fact));
        }
        parts
    }

    pub(super) fn supply_fact(&self, supply: &crate::infer::Supply) -> Known {
        let get = |id: ExprId| self.typed.known[id.0].clone();
        match supply {
            crate::infer::Supply::Declared(..) => Known::default(),
            crate::infer::Supply::Expr(id) => get(*id),
            crate::infer::Supply::Collected(ids) => Known {
                parts: core::iter::once((
                    String::from("len"),
                    exact(Integer::from(ids.len() as u64)),
                ))
                .chain(
                    ids.iter()
                        .enumerate()
                        .map(|(i, id)| (i.to_string(), get(*id))),
                )
                .collect(),
                ..Known::default()
            },
            crate::infer::Supply::Default(known) => known.clone(),
            crate::infer::Supply::True(_) => Known {
                boolean: Some(true),
                ..Known::default()
            },
            crate::infer::Supply::Typed(_, span) => self
                .module
                .expressions
                .iter()
                .position(|e| e.span == *span)
                .map_or_else(Known::default, |i| get(ExprId(i))),
        }
    }

    /// The facts of a record written by its fields: each written field
    /// by its value, each other field by its default read with the
    /// fields before it.
    pub(super) fn record_facts(&self, id: ExprId) -> Vec<(String, Known)> {
        let ExprKind::Record { fields, .. } =
            &self.module.expressions[id.0].kind
        else {
            return Vec::new();
        };
        let written = |name: &str| {
            fields
                .iter()
                .find(|f| f.name.segments.last().is_some_and(|n| n == name))
                .map(|f| self.typed.known[f.value.0].clone())
        };
        let declared = self.typed.expr(id).and_then(|ty| {
            let Type::Named { name, .. } = ty else {
                return None;
            };
            let module = self.owner(&name.origin)?;
            Some(
                construction_fields(module, &name.name, &name.name)
                    .into_iter()
                    .map(|field| (field, module))
                    .collect::<Vec<_>>(),
            )
        });
        let Some(declared) = declared.filter(|fields| !fields.is_empty())
        else {
            return fields
                .iter()
                .map(|f| {
                    (
                        f.name.segments.last().cloned().unwrap_or_default(),
                        self.typed.known[f.value.0].clone(),
                    )
                })
                .collect();
        };
        let mut parts: Vec<(String, Known)> = Vec::new();
        for (field, module) in declared {
            let name = field.name.segments.last().cloned().unwrap_or_default();
            let value = written(&name)
                .or_else(|| {
                    field.default.map(|id| spot_test(module, id, &parts))
                })
                .unwrap_or_default();
            parts.push((name, value));
        }
        parts
    }

    /// A default's divisor check, planned where the default was typed,
    /// is settled with what this call or construction supplies: exact
    /// zero refutes it, a range without zero proves it, the rest stays
    /// open with the supplied facts.
    /// The stage an expression binds spots at: a call, a construction,
    /// a pipe's right side, or a bare callable whose spots all default.
    pub(super) fn binding_stage(&self, id: ExprId) -> Option<Span> {
        let expression = &self.module.expressions[id.0];
        match expression.kind {
            ExprKind::Pipe {
                op: PipeOp::Plain,
                right,
                ..
            } => Some(self.module.expressions[right.0].span),
            ExprKind::Call { .. } | ExprKind::Record { .. } => {
                Some(expression.span)
            }
            ExprKind::Name(_)
            | ExprKind::Instance { .. }
            | ExprKind::Field { .. } => self
                .typed
                .supplied
                .contains_key(&(expression.span.start, expression.span.end))
                .then_some(expression.span),
            _ => None,
        }
    }

    pub(super) fn settle_default_divisors(&mut self, id: ExprId) {
        let Some(stage) = self.binding_stage(id) else {
            return;
        };
        let expression = &self.module.expressions[id.0];
        let spots = if matches!(expression.kind, ExprKind::Record { .. }) {
            self.record_facts(id)
        } else {
            self.supplied_facts(stage)
        };
        let mut keep = Vec::new();
        let mut errors = Vec::new();
        for (index, check) in self.typed.checks.iter().enumerate() {
            if check.place != stage || check.target.is_some() {
                continue;
            }
            let Some(value) = check.value else { continue };
            let Some(module) = self.owner(&check.limit_origin) else {
                continue;
            };
            let fact = spot_test(module, value, &spots);
            let range = fact.range.clone().unwrap_or_else(Range::unknown);
            if range == Range::exact(0.into()) {
                errors.push(Error {
                    span: stage,
                    reason: TypeReason::Limit {
                        message: String::from(
                            "division by zero in a default: \
                             the divisor is exact 0",
                        ),
                    },
                });
                keep.push((index, None));
            } else if range.contains_zero() {
                keep.push((index, Some(fact)));
            } else {
                keep.push((index, None));
            }
        }
        self.errors.extend(errors);
        for (index, fact) in keep.into_iter().rev() {
            match fact {
                Some(fact) => self.typed.checks[index].known = fact,
                None => {
                    self.typed.checks.remove(index);
                }
            }
        }
    }
}
