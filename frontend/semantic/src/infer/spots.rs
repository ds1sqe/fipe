//! Application: spots bind first, then APP ([evaluation.md] §Parameter
//! binding, steps 1 to 4). A callee with a spot list is a declared
//! function, a constructor, or a binding whose value is an arm list;
//! anything else applies positionally and curried.
//!
//! [evaluation.md]: https://github.com/ds1sqe/fipe/blob/develop/Documentation/spec/08-evaluation.md

mod callee;
mod contract_binding;
mod declared;
mod record_defaults;
mod source_defaults;
mod source_nodes;
mod supply;

pub use source_nodes::SourceNodes;

use super::{
    bind, casts, conversions, expression_ids, is_prelude, last, operators,
    prelude, record, same_owner, trial, Body, Callee, ContractBindingUse,
    DefaultOwner, Error, Expected, Infer, Key, LexicalContext, LexicalFacts,
    LexicalOwner, Owed, PendingDefault, Reason, SavedRoot, Slot, State, Status,
    Use,
};
use crate::{
    ast::{Argument, ArgumentKind, ExprId, ExprKind},
    limits::meanings::meaning,
    resolve::{Origin, Target},
    token::Span,
    typed::binding::SpotSupply,
    types::Type,
};
use alloc::{vec, vec::Vec};

impl Infer<'_> {
    fn bind_spots(
        &mut self,
        callee: Callee,
        arguments: &[Argument],
        pipe: Option<(Type, Span)>,
        stage: Span,
        expected: Option<&Type>,
    ) -> Type {
        use SpotSupply::Typed;
        let mark = self.state.obligations.len();
        let contract_binding = callee.contract_binding.clone();
        let mut slots = callee.spots.unwrap_or_default();
        let result = callee.ty;
        let mut filled: Vec<Option<SpotSupply>> = vec![None; slots.len()];
        let head_slot = callee.supplied.as_ref().map(|(index, _, _)| *index);
        if let Some((index, ty, span)) = callee.supplied {
            filled[index] = Some(Typed(ty, span));
        }
        let consumed = self.flags(&slots, arguments, &mut filled);
        let extra = self.positional(&slots, arguments, &consumed, &mut filled);
        if let Some((ty, span)) = pipe {
            match filled.iter().rposition(Option::is_none) {
                Some(index) => filled[index] = Some(Typed(ty, span)),
                None => self.error(stage, Reason::FilledSpot),
            }
        }
        // The call's type is the open spots' function only when no operand
        // is left for the result to take; past the spot list, the result
        // is applied first and the caller's check meets what it returns.
        if let Some(expected) = expected.filter(|_| extra.is_empty()) {
            let whole = slots
                .iter()
                .zip(&filled)
                .rev()
                .filter(|(slot, supply)| supply.is_none() && !slot.default)
                .fold(result.clone(), |ty, (slot, _)| {
                    Type::function(slot.ty.clone(), ty)
                });
            self.hint(expected, &whole);
        }
        self.supply(&slots, &mut filled, stage, head_slot);
        if let Some((target, kind)) = &callee.conversion {
            let source_slot = usize::from(
                !conversion_word(kind) && callee.self_slot == Some(0),
            );
            self.convert_supply(
                (target, kind),
                &slots[source_slot].ty,
                filled.get(source_slot).and_then(Option::as_ref),
                &result,
                mark,
                stage,
            );
        }
        let home = callee.home.as_ref().unwrap_or(&Origin::This);
        self.supply_declared_defaults(home, &slots, &filled, stage);
        self.dots();
        self.refine_member_arguments(
            contract_binding.as_ref(),
            &slots,
            &filled,
            stage,
        );
        for (slot, supply) in slots.iter_mut().zip(&mut filled) {
            if supply.is_none()
                && slot.value.is_none()
                && matches!(slot.place_kind, crate::typed::Place::Field { .. })
            {
                if let Some(known) = self.type_default(&self.apply(&slot.ty)) {
                    slot.default = true;
                    *supply = Some(SpotSupply::Default(known));
                }
            }
        }
        let supplied = slots
            .iter()
            .zip(&filled)
            .filter_map(|(slot, value)| {
                let name = slot.name.clone()?;
                let supply = match value {
                    Some(value) => value.clone(),
                    None => SpotSupply::Declared(home.clone(), slot.value?),
                };
                Some((name, supply))
            })
            .collect();
        self.state
            .supplied
            .insert((stage.start, stage.end), supplied);
        self.record_binding(
            &slots,
            &filled,
            head_slot,
            callee.home.as_ref(),
            stage,
        );
        // Step 4: a defaulted spot closes; the rest stay open in order.
        let open = slots
            .iter()
            .zip(&filled)
            .any(|(slot, supply)| supply.is_none() && !slot.default);
        let open_bool = slots.iter().zip(&filled).any(|(slot, supply)| {
            supply.is_none() && !slot.default && self.is_bool(&slot.ty)
        });
        let result = slots
            .iter()
            .zip(&filled)
            .rev()
            .filter(|(slot, supply)| supply.is_none() && !slot.default)
            .fold(result, |ty, (slot, _)| Type::function(slot.ty.clone(), ty));
        self.apply_extra(result, extra, (open, open_bool), stage)
    }

    fn record_binding(
        &mut self,
        slots: &[Slot],
        filled: &[Option<SpotSupply>],
        head: Option<usize>,
        home: Option<&Origin>,
        stage: Span,
    ) {
        use crate::typed::{Bound, DefaultValue, Supply as Source};
        use SpotSupply::{Declared, Default};
        let mut bound = Bound {
            spots: slots
                .iter()
                .map(|slot| (slot.site, slot.ty.clone()))
                .collect(),
            ..Bound::default()
        };
        let mut supplied = Vec::new();
        for (index, (slot, value)) in slots.iter().zip(filled).enumerate() {
            let source = match value {
                Some(SpotSupply::Expr(id)) => {
                    Some((self.span(*id), Source::Expression(*id)))
                }
                Some(SpotSupply::True(span)) => {
                    Some((*span, Source::Flag(*span)))
                }
                Some(SpotSupply::Typed(_, span)) => Some((
                    *span,
                    if head == Some(index) {
                        Source::Head(*span)
                    } else {
                        Source::Pipe(*span)
                    },
                )),
                Some(SpotSupply::Collected(ids)) => {
                    supplied.extend(ids.iter().map(|id| {
                        (self.span(*id).start, index, Source::Element(*id))
                    }));
                    continue;
                }
                None | Some(Default(_) | Declared(..)) => None,
            };
            if let Some((span, source)) = source {
                supplied.push((span.start, index, source));
            } else if slot.default {
                let default = slot.value.map_or_else(
                    || self.default_value(&slot.ty, stage),
                    |value| DefaultValue::Declared {
                        origin: home.cloned().unwrap_or(Origin::This),
                        value,
                    },
                );
                bound.defaults.push((index, default));
            } else {
                bound.open.push(index);
            }
        }
        supplied.sort_by_key(|(start, _, _)| *start);
        bound.supplies = supplied
            .into_iter()
            .map(|(_, index, source)| (index, source))
            .collect();
        self.insert(|s| &mut s.bound, (stage.start, stage.end), bound);
    }

    /// Step 4's tail: the bound result, a function, takes the operands
    /// written past the spot list, as 08-evaluation's APP applies them.
    /// An operand left over while a Bool spot is open was refused by
    /// that spot, which only a flag or the pipe fills.
    fn apply_extra(
        &mut self,
        result: Type,
        extra: Vec<ExprId>,
        (open, open_bool): (bool, bool),
        stage: Span,
    ) -> Type {
        if extra.is_empty() {
            return result;
        }
        // A result still a variable may be a function, unless a claim on
        // it says otherwise: `inc 1 2` has one argument too many.
        let applied = self.apply(&result);
        let function = match &applied {
            Type::Function { .. } => true,
            Type::Var(_) => !self.state.obligations.iter().any(|owed| {
                self.state.subst.apply(owed.obligation.subject()) == applied
            }),
            _ => false,
        };
        let peeled = if open || !function {
            None
        } else {
            self.peel(&result, extra.len())
        };
        let Some((parameters, rest)) = peeled else {
            let reason = if open_bool {
                Reason::PositionalBool
            } else {
                Reason::ExtraArgument
            };
            for operand in extra {
                let span = self.span(operand);
                self.error(span, reason.clone());
                self.expr(operand, None);
            }
            return result;
        };
        for (operand, parameter) in extra.iter().zip(&parameters) {
            let expected = Expected {
                place_kind: crate::typed::Place::Parameter(None),
                ty: parameter.clone(),
                span: self.span(*operand),
                spot: true,
                cast: true,
            };
            self.expr(*operand, Some(&expected));
        }
        self.journal_key(|s| &mut s.bound, (stage.start, stage.end));
        if let Some(bound) = self.state.bound.get_mut(&(stage.start, stage.end))
        {
            bound.applied = parameters.into_iter().zip(extra).collect();
        }
        rest
    }

    /// A value of type `actual`, supplied at `span`, enters a place of
    /// type `target`. A member's `receiver` is supplied at the span of
    /// its access (`a.map`): what enters is the value before the dot.
    fn enter(
        &mut self,
        target: &Type,
        actual: &Type,
        span: Span,
        other: Span,
        place_kind: crate::typed::Place,
        receiver: bool,
    ) {
        let variable = matches!(target, Type::Var(_));
        let target = self.apply(target);
        let supplied = self.expression_ids.get(&span).copied();
        // The expression before the dot is the receiver only in an
        // access of one member; in a longer chain the supply does not
        // say which member it is for. A receiver already has the type
        // that chose its member, so no check is lost there.
        let entering = if receiver {
            supplied.and_then(|index| {
                match &self.module.expressions[index].kind {
                    ExprKind::Field { value, field }
                        if field.segments.len() == 1 =>
                    {
                        Some(value.0)
                    }
                    _ => None,
                }
            })
        } else {
            supplied
        };
        if let Some(index) = supplied.filter(|_| !receiver) {
            if matches!(self.module.expressions[index].kind, ExprKind::List(_))
                && !matches!(
                    meaning(&target),
                    Type::Array { .. } | Type::Var(_) | Type::Rigid(_)
                )
            {
                let expected = Expected::new(target, span).at(place_kind);
                self.expr(ExprId(index), Some(&expected));
                return;
            }
        }
        if crate::limits::has_limits(&target)
            || crate::limits::has_limits(&self.apply(actual))
        {
            if let Some(index) = entering {
                self.state.entries.push((
                    ExprId(index),
                    target.clone(),
                    if receiver {
                        self.span(ExprId(index))
                    } else {
                        span
                    },
                    place_kind,
                    variable,
                    Some(other),
                ));
            }
        }
        let numeric = self.numeric_var(actual);
        let errors = self.state.errors.len();
        let first = self.snapshot();
        self.unify(&target, actual, span, other);
        if numeric {
            self.dots();
        }
        if self.state.errors.len() == errors
            || self.state.errors[errors..]
                .iter()
                .any(|e| super::bind::decided_literal(&e.reason))
        {
            self.keep(first);
            return;
        }
        self.restore(first);
        let second = self.snapshot();
        self.default_entering(actual);
        let source = self.apply(actual);
        if let Some(row) = self.cast_pair(&target, &source, span, other) {
            if let Some(index) = self.expression_ids.get(&span).copied() {
                self.record_cast(ExprId(index), row, source, target);
            }
            self.keep(second);
        } else if self.state.errors[errors..]
            .iter()
            .any(|e| matches!(e.reason, Reason::OutcomeText { .. }))
        {
            self.keep(second);
        } else {
            // Neither fits: the unification against the place reports.
            self.restore(second);
            self.unify(&target, actual, span, other);
            if numeric {
                self.dots();
            }
        }
    }

    /// Positional, curried application of a callee with no spot list.
    fn curried(
        &mut self,
        ty: &Type,
        arguments: &[Argument],
        pipe: Option<(Type, Span)>,
        stage: Span,
    ) -> Type {
        let mut operands = Vec::new();
        for argument in arguments {
            match &argument.kind {
                ArgumentKind::Positional(value) => operands.push(*value),
                ArgumentKind::Flag { name, value } => {
                    let name = name.clone();
                    self.error(argument.span, Reason::UnknownSpot { name });
                    if let Some(value) = value {
                        self.expr(*value, None);
                    }
                }
            }
        }
        let supplied = operands.len() + usize::from(pipe.is_some());
        let mut count = 0;
        let mut tail = self.apply(ty);
        while let Type::Function { result, .. } = tail {
            count += 1;
            tail = *result;
        }
        let count = count.max(supplied);
        let Some((parameters, result)) = self.peel(ty, count) else {
            self.error(stage, Reason::NotAFunction);
            for operand in operands {
                self.expr(operand, None);
            }
            return self.fresh();
        };
        let mut bound = crate::typed::Bound {
            spots: parameters.iter().map(|ty| (stage, ty.clone())).collect(),
            ..crate::typed::Bound::default()
        };
        if let Some((_, span)) = &pipe {
            bound
                .supplies
                .push((count - 1, crate::typed::Supply::Pipe(*span)));
        }
        bound.supplies.extend(
            operands.iter().enumerate().map(|(index, id)| {
                (index, crate::typed::Supply::Expression(*id))
            }),
        );
        let end = count - usize::from(pipe.is_some());
        bound.open.extend(operands.len()..end);
        let result = parameters[operands.len()..end]
            .iter()
            .rev()
            .fold(result, |result, parameter| {
                Type::function(parameter.clone(), result)
            });
        self.insert(|s| &mut s.bound, (stage.start, stage.end), bound);
        // An overload can be chosen only after all this call's operands
        // have entered their spots (including a selector's argument).
        let solving = core::mem::replace(&mut self.state.solving_dots, true);
        if let Some((ty, span)) = pipe {
            self.argument_span(&parameters[count - 1], span);
            self.enter(
                &parameters[count - 1],
                &ty,
                span,
                stage,
                crate::typed::Place::Parameter(None),
                false,
            );
        }
        for (operand, parameter) in operands.into_iter().zip(parameters) {
            let expected = Expected {
                place_kind: crate::typed::Place::Parameter(None),
                ty: parameter,
                span: self.span(operand),
                spot: true,
                cast: true,
            };
            self.expr(operand, Some(&expected));
        }
        self.state.solving_dots = solving;
        result
    }

    /// `input | stage`: the input fills the stage's last open spot.
    pub(super) fn stage(
        &mut self,
        id: ExprId,
        input: Type,
        input_span: Span,
        expected: Option<&Type>,
    ) -> Type {
        let module = self.module;
        let span = self.span(id);
        let pipe = Some((input.clone(), input_span));
        let kind = &module.expressions[id.0].kind;
        if !kind.supplies_piped_value() {
            let result = self.fresh();
            let function = Type::function(input, result.clone());
            self.expr(id, Some(&Expected::new(function, input_span)));
            return result;
        }
        let result = if let ExprKind::Call {
            callee,
            arguments,
            style,
        } = kind
        {
            let callee = self.callee(*callee);
            self.written_call(callee, arguments, *style, pipe, span, expected)
        } else {
            let callee = self.callee(id);
            self.apply_callee(callee, &[], pipe, span, expected)
        };
        // The stage's call lists the piped value among its supplies, so
        // its node is the stage's result, not a function of the input.
        self.set_type(id.0, result.clone());
        result
    }

    pub(super) fn is_bool(&self, ty: &Type) -> bool {
        is_prelude(meaning(&self.apply(ty)), "Bool")
    }
}

impl Infer<'_> {
    pub(super) fn argument_span(&mut self, parameter: &Type, span: Span) {
        let parameter = self.apply(parameter);
        if !matches!(parameter, Type::Var(_)) {
            return;
        }
        for owed in &mut self.state.obligations {
            if !owed.solved
                && owed.literal.is_some()
                && self.state.subst.apply(owed.obligation.subject())
                    == parameter
            {
                owed.span = span;
            }
            if !owed.solved
                && matches!(
                    owed.obligation,
                    crate::types::Obligation::Member { .. }
                )
                && self.state.subst.apply(owed.obligation.subject())
                    == parameter
            {
                owed.span = span;
                match &mut owed.obligation {
                    crate::types::Obligation::Member { dot, .. }
                    | crate::types::Obligation::Claim { dot, .. } => {
                        *dot = span;
                    }
                }
            }
        }
    }
}

impl Infer<'_> {
    pub(super) fn record_fields(
        &mut self,
        id: ExprId,
        fields: &[crate::ast::FieldValue],
        ty: &Type,
        span: Span,
    ) {
        let Type::Named { name, .. } = meaning(ty) else {
            return;
        };
        let label = match self.resolved.expr(id) {
            Some(Target::Constructor { name, .. }) => name.clone(),
            _ => name.name.clone(),
        };
        let callee =
            self.constructor_kind(&name.origin, &name.name, &label, true);
        self.unify(&callee.ty, ty, span, span);
        let Some(slots) = &callee.spots else { return };
        let mut bound = crate::typed::Bound {
            spots: slots
                .iter()
                .map(|slot| (slot.site, slot.ty.clone()))
                .collect(),
            ..Default::default()
        };
        for field in fields {
            if let Some(index) = slots.iter().position(|slot| {
                slot.name.as_deref() == Some(super::last(&field.name).as_str())
            }) {
                bound.supplies.push((
                    index,
                    crate::typed::Supply::Expression(field.value),
                ));
            }
        }
        for (index, slot) in slots.iter().enumerate() {
            if bound.supplies.iter().any(|(spot, _)| *spot == index)
                || !slot.default
            {
                continue;
            }
            let value = match slot.value {
                Some(value) => {
                    self.declared_default(&name.origin, slots, index, span);
                    crate::typed::DefaultValue::Declared {
                        origin: name.origin.clone(),
                        value,
                    }
                }
                None => self.default_value(&slot.ty, span),
            };
            bound.defaults.push((index, value));
        }
        self.record_callee(&callee, span);
        self.insert(|s| &mut s.bound, (span.start, span.end), bound);
    }
}

/// Whether a conversion is one of the words rather than a member.
fn conversion_word(kind: &str) -> bool {
    matches!(kind, "from" | "try_from" | "to" | "try")
}
