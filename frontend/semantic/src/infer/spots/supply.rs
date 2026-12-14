//! Match flags and positional operands to spots and type their supplies.

use super::{
    conversion_word, is_prelude, prelude, Expected, Infer, Reason, Slot,
};
use crate::{
    ast::{Argument, ArgumentKind, ExprId, ExprKind},
    limits::meanings::meaning,
    resolve::Origin,
    token::Span,
    typed::binding::SpotSupply,
    types::Type,
};
use alloc::{vec, vec::Vec};

impl Infer<'_> {
    pub(super) fn supply_declared_defaults(
        &mut self,
        home: &Origin,
        slots: &[super::Slot],
        filled: &[Option<SpotSupply>],
        stage: Span,
    ) {
        for (index, supply) in filled.iter().enumerate() {
            if supply.is_none() && slots[index].value.is_some() {
                self.declared_default(home, slots, index, stage);
            }
        }
    }

    /// A conversion's source spot: a supplied value is converted to the
    /// target, with a literal read at the meaning it reaches; an unsupplied
    /// member conversion owes the member on the target.
    pub(super) fn convert_supply(
        &mut self,
        (target, kind): (&Type, &str),
        slot: &Type,
        supply: Option<&SpotSupply>,
        result: &Type,
        mark: usize,
        stage: Span,
    ) {
        if let Some(supply) = supply {
            self.read_literal_at_meaning(target, kind, supply, slot);
            self.default_literals(mark, &[], &[]);
            let source = self.apply(slot);
            let converted = self.convert(target, kind, &source, stage);
            self.unify(result, &converted, stage, stage);
        } else if !conversion_word(kind) {
            self.push_owed(super::Owed::new(
                crate::types::Obligation::Member {
                    head: target.clone(),
                    name: kind.into(),
                    ty: Type::function(slot.clone(), result.clone()),
                    dot: stage,
                },
                stage,
            ));
        }
    }

    /// A numeric literal entering `to<T>` or `try<T>` on a limited
    /// numeric type is read at the meaning it reaches: exact there or a
    /// check error, and the gate then sees its value.
    fn read_literal_at_meaning(
        &mut self,
        target: &Type,
        kind: &str,
        supply: &SpotSupply,
        slot: &Type,
    ) {
        let applied = self.apply(target);
        let literal = match supply {
            SpotSupply::Expr(id) => {
                super::casts::grouped_literal(self.module, *id)
            }
            _ => None,
        };
        if matches!(kind, "to" | "try")
            && matches!(applied, Type::Limited { .. })
            && super::conversions::numeric(meaning(&applied))
            && matches!(
                literal,
                Some(
                    crate::ast::Literal::Int { .. }
                        | crate::ast::Literal::Float(_)
                )
            )
        {
            let meaning = meaning(&applied).clone();
            self.hint(slot, &meaning);
        }
    }

    /// Step 1: named arguments fill their spots.
    pub(super) fn flags(
        &mut self,
        slots: &[Slot],
        arguments: &[Argument],
        filled: &mut [Option<SpotSupply>],
    ) -> Vec<bool> {
        let mut consumed = vec![false; arguments.len()];
        for (index, argument) in arguments.iter().enumerate() {
            let ArgumentKind::Flag { name, value } = &argument.kind else {
                continue;
            };
            let slot = self.flag_slot(slots, name);
            if slot.is_none() && name.chars().count() > 1 {
                let chain = self.flag_chain(slots, name);
                let reason = chain.as_ref().map_or_else(
                    || Some(Reason::UnknownSpot { name: name.clone() }),
                    |chain| {
                        (value.is_some()
                            || chain
                                .iter()
                                .any(|&i| !self.is_bool(&slots[i].ty)))
                        .then_some(Reason::NonBoolChaining)
                    },
                );
                if let Some(reason) = reason {
                    self.error(argument.span, reason);
                    if let Some(value) = value {
                        self.expr(*value, None);
                    }
                    continue;
                }
                for slot in chain.unwrap_or_default() {
                    if filled[slot].is_some() {
                        self.duplicate_supply(&slots[slot], argument.span);
                    } else {
                        filled[slot] = Some(SpotSupply::True(argument.span));
                    }
                }
                continue;
            }
            let supply = match (slot, value) {
                (None, _) => None,
                (Some(_), Some(value)) => Some(SpotSupply::Expr(*value)),
                (Some(slot), None) if self.is_bool(&slots[slot].ty) => {
                    Some(SpotSupply::True(argument.span))
                }
                (Some(_), None) => match arguments.get(index + 1) {
                    Some(Argument {
                        kind: ArgumentKind::Positional(next),
                        ..
                    }) => {
                        consumed[index + 1] = true;
                        Some(SpotSupply::Expr(*next))
                    }
                    _ => None,
                },
            };
            let (Some(slot), Some(supply)) = (slot, supply) else {
                let name = name.clone();
                let reason = if slot.is_some() {
                    Reason::FlagOperand { name }
                } else {
                    Reason::UnknownSpot { name }
                };
                self.error(argument.span, reason);
                if let Some(value) = value {
                    self.expr(*value, None);
                }
                continue;
            };
            if filled[slot].is_some() {
                self.duplicate_supply(&slots[slot], argument.span);
            } else {
                filled[slot] = Some(supply);
            }
        }
        consumed
    }

    /// The spots named by a flag chain, preferring Bool spots for each letter.
    fn flag_chain(&self, slots: &[Slot], name: &str) -> Option<Vec<usize>> {
        name.chars()
            .map(|letter| {
                slots
                    .iter()
                    .enumerate()
                    .find(|(_, slot)| {
                        self.is_bool(&slot.ty)
                            && slot
                                .name
                                .as_ref()
                                .is_some_and(|n| n.starts_with(letter))
                    })
                    .or_else(|| {
                        slots.iter().enumerate().find(|(_, slot)| {
                            slot.name
                                .as_ref()
                                .is_some_and(|n| n.starts_with(letter))
                        })
                    })
                    .map(|(index, _)| index)
            })
            .collect()
    }

    fn duplicate_supply(&mut self, slot: &Slot, span: Span) {
        let name = slot.name.clone().unwrap_or_default();
        self.error(span, Reason::DuplicateSupply { name });
    }

    /// A flag's spot: its name, or the one Bool spot whose name starts
    /// with a one-letter flag.
    fn flag_slot(&self, slots: &[Slot], flag: &str) -> Option<usize> {
        if let Some(index) =
            slots.iter().position(|s| s.name.as_deref() == Some(flag))
        {
            return Some(index);
        }
        let mut letters = flag.chars();
        let (Some(letter), None) = (letters.next(), letters.next()) else {
            return None;
        };
        let matching: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| {
                self.is_bool(&slot.ty)
                    && slot
                        .name
                        .as_ref()
                        .is_some_and(|name| name.starts_with(letter))
            })
            .map(|(index, _)| index)
            .collect();
        match matching.as_slice() {
            [index] => Some(*index),
            _ => None,
        }
    }

    /// Step 2: positional operands fill unfilled non-Bool spots in order;
    /// those past the spot list are returned for the result to take.
    pub(super) fn positional(
        &self,
        slots: &[Slot],
        arguments: &[Argument],
        consumed: &[bool],
        filled: &mut [Option<SpotSupply>],
    ) -> Vec<ExprId> {
        let mut extra = Vec::new();
        let trailing = slots
            .iter()
            .rposition(|slot| !self.is_bool(&slot.ty))
            .filter(|&i| {
                filled[i].is_none()
                    && is_prelude(&self.apply(&slots[i].ty), "Vec")
            });
        let mut next = 0;
        for (index, argument) in arguments.iter().enumerate() {
            let ArgumentKind::Positional(value) = &argument.kind else {
                continue;
            };
            if consumed[index] {
                continue;
            }
            while next < slots.len()
                && ((filled[next].is_some() && trailing != Some(next))
                    || self.is_bool(&slots[next].ty))
            {
                next += 1;
            }
            if next < slots.len() {
                if trailing == Some(next) {
                    if let Some(SpotSupply::Collected(values)) =
                        &mut filled[next]
                    {
                        values.push(*value);
                    } else {
                        filled[next] =
                            Some(SpotSupply::Collected(vec![*value]));
                    }
                } else {
                    filled[next] = Some(SpotSupply::Expr(*value));
                }
            } else {
                extra.push(*value);
            }
        }
        extra
    }

    /// Type every supply against its spot: typed values first, then
    /// operands, arm lists and selectors last so that their parameters
    /// meet known types.
    pub(super) fn supply(
        &mut self,
        slots: &[Slot],
        filled: &mut [Option<SpotSupply>],
        stage: Span,
        receiver: Option<usize>,
    ) {
        for (index, (slot, supply)) in
            slots.iter().zip(filled.iter()).enumerate()
        {
            match supply {
                Some(SpotSupply::Typed(ty, span)) => {
                    self.argument_span(&slot.ty, *span);
                    self.enter(
                        &slot.ty,
                        ty,
                        *span,
                        stage,
                        slot.place_kind.clone(),
                        receiver == Some(index),
                    );
                }
                Some(SpotSupply::True(span)) => {
                    self.unify(&slot.ty, &prelude("Bool"), *span, stage);
                    let ty = self.apply(&slot.ty);
                    if crate::limits::has_limits(&ty) {
                        let (errors, checks) = crate::limits::flag_entry(
                            &self.limit_inputs(),
                            &ty,
                            (*span, slot.place_kind.clone()),
                        );
                        self.state.errors.extend(errors);
                        self.state.checks.extend(checks);
                    }
                }
                _ => {}
            }
        }
        let module = self.module;
        let late = |id: &ExprId| {
            matches!(
                module.expressions[id.0].kind,
                ExprKind::Arms(_) | ExprKind::Selector(_)
            )
        };
        for pass in [false, true] {
            for (slot, supply) in slots.iter().zip(filled.iter_mut()) {
                match supply {
                    Some(SpotSupply::Collected(ids)) if !pass => {
                        if let Some(id) = self.supply_collected(slot, ids) {
                            *supply = Some(SpotSupply::Expr(id));
                        }
                    }
                    Some(SpotSupply::Expr(id)) if late(id) == pass => {
                        let expected = Expected {
                            place_kind: slot.place_kind.clone(),
                            ty: slot.ty.clone(),
                            span: self.span(*id),
                            spot: true,
                            cast: true,
                        };
                        self.expr(*id, Some(&expected));
                    }
                    _ => {}
                }
            }
        }
    }

    /// Return the whole vector operand or type each operand as an element.
    fn supply_collected(
        &mut self,
        slot: &Slot,
        ids: &[ExprId],
    ) -> Option<ExprId> {
        if ids.len() == 1 {
            let errors = self.state.errors.len();
            let whole = self.snapshot();
            let id = ids[0];
            self.expr(
                id,
                Some(&Expected {
                    place_kind: slot.place_kind.clone(),
                    ty: slot.ty.clone(),
                    span: self.span(id),
                    spot: true,
                    cast: true,
                }),
            );
            self.dots();
            if self.state.errors.len() == errors {
                self.keep(whole);
                return Some(id);
            }
            self.restore(whole);
        }
        let Type::Named { arguments, .. } = self.apply(&slot.ty) else {
            unreachable!()
        };
        for id in ids {
            self.expr(
                *id,
                Some(&Expected {
                    place_kind: crate::typed::Place::Element,
                    ty: arguments[0].clone(),
                    span: self.span(*id),
                    spot: true,
                    cast: true,
                }),
            );
        }
        None
    }
}
