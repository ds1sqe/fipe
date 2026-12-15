//! Conversion candidates, conflicting declarations and meaning selection.
use super::{Callee, Infer, Key, Reason, Slot};
use crate::hir::ConversionMode;
use crate::limits::meanings::meaning;
use crate::{resolve::Origin, token::Span, types::Type};
use alloc::{string::String, vec, vec::Vec};

impl Infer<'_> {
    pub(super) fn check_conversions(&mut self) {
        let mut seen: Vec<(String, Type)> = Vec::new();
        for index in 0..self.items.len() {
            let site = self.items[index].site;
            if !self.module.entries.iter().any(|e| matches!(e, crate::ast::Entry::Item(item) if matches!(item.kind,crate::ast::ItemKind::Impl { claim: Some(_), .. }) && item.span.start <= site.start && site.end <= item.span.end)) { continue; }
            let Key::Member(owner, member) = &self.items[index].key else {
                continue;
            };
            if !matches!(member.as_str(), "from" | "try_from") {
                continue;
            }
            let Type::Function { parameter, .. } =
                self.apply(&self.items[index].ty)
            else {
                continue;
            };
            let pair = (owner.clone(), meaning(&parameter).clone());
            let target = self.groups[self.items[index].group].self_type.clone();
            let prior = self.prior_conversion(index, target, &pair.1);
            if prior || seen.contains(&pair) {
                self.error(
                    self.items[index].site,
                    Reason::ConflictingConversion,
                );
            } else {
                seen.push(pair);
            }
        }
    }

    /// Check both conversion members of an earlier line for this source.
    fn prior_conversion(
        &mut self,
        index: usize,
        target: Option<Type>,
        source: &Type,
    ) -> bool {
        let mut prior = false;
        if let Some(target @ Type::Named { .. }) = target {
            let Type::Named { name, .. } = &target else {
                unreachable!()
            };
            if !matches!(name.origin, Origin::Line(_)) {
                return false;
            }
            for member in ["from", "try_from"] {
                for callee in self.conversion_members(
                    &name.origin,
                    &name.name,
                    &target,
                    member,
                    self.items[index].site,
                ) {
                    if let Type::Function { parameter, .. } = callee.whole() {
                        prior |= meaning(&parameter) == source;
                    }
                }
            }
        }
        prior
    }

    pub(super) fn conversion_callee(
        &mut self,
        target: Type,
        kind: &str,
    ) -> Callee {
        let result = if kind == "try_from" {
            super::prelude_of("Result", vec![target.clone(), self.fresh()])
        } else {
            target.clone()
        };
        let mut callee = Callee::plain(result);
        callee.spots = Some(vec![Slot {
            place_kind: crate::typed::Place::Parameter(None),
            name: None,
            ty: self.fresh(),
            default: false,
            value: None,
            site: Span::default(),
        }]);
        callee.conversion = Some((target, String::from(kind)));
        callee
    }

    pub(super) fn convert(
        &mut self,
        target: &Type,
        kind: &str,
        source: &Type,
        span: Span,
    ) -> Type {
        let source = self.conversion_source(source);
        let target = self.apply(target);
        let Type::Named { name, .. } = meaning(&target) else {
            self.error(
                span,
                Reason::Conversion {
                    source: Some(source),
                    target: target.clone(),
                    candidates: Vec::new(),
                },
            );
            return self.fresh();
        };
        if !matches!(kind, "from" | "try_from" | "to" | "try") {
            return match self.select_member(&target, kind, &source, span) {
                Type::Function { result, .. } => *result,
                other => other,
            };
        }
        if let Some(result) = limited_conversion(&target, &source, kind) {
            self.insert(
                |s| &mut s.conversions,
                (span.start, span.end),
                crate::typed::Conversion {
                    result: result.clone(),
                    mode: if kind == "try" {
                        ConversionMode::TryCheck
                    } else {
                        ConversionMode::Check
                    },
                    from: source,
                    parameter: target.clone(),
                    to: target,
                },
            );
            return result;
        }
        let candidates = self.conversion_candidates(&target, name, kind, span);
        let mut selected = Vec::new();
        let mut sources = Vec::new();
        for (member, callee) in candidates {
            if let Type::Function { parameter, result } =
                self.apply(&callee.whole())
            {
                let claimed = self.claims(&target, true).iter().any(|class| matches!(class, Type::Named { name, arguments } if name.origin == Origin::Prelude && name.name == (if member == "from" { "From" } else { "TryFrom" }) && arguments.first().is_some_and(|a| self.same_source(a, &parameter))));
                if !claimed {
                    continue;
                }
                sources.push((*parameter).clone());
                if !matches!(source, Type::Var(_) | Type::Rigid(_))
                    && self.same_source(&parameter, &source)
                {
                    self.unify(&parameter, &source, span, span);
                    selected.push((member, *result, callee));
                }
            }
        }
        if self
            .choose_meaning(&source, &sources, &target, span)
            .is_none()
        {
            return self.fresh();
        }
        let [(member, result, callee)] = selected.as_slice() else {
            return self.fresh();
        };
        self.record_conversion(
            callee,
            (member, kind),
            source,
            &target,
            result,
            span,
        );
        if *member == "try_from" {
            if let Type::Named { name, arguments } = result {
                if name.origin == Origin::Prelude
                    && name.name == "Result"
                    && arguments.len() == 2
                {
                    self.unify(&target, &arguments[0], span, span);
                    return if kind == "to" { target } else { result.clone() };
                }
            }
            self.error(span, Reason::NotAFunction);
            self.fresh()
        } else {
            self.unify(&target, result, span, span);
            if kind == "try" {
                super::prelude_of(
                    "Result",
                    vec![target, super::prelude("LimitError")],
                )
            } else {
                target
            }
        }
    }
    fn record_conversion(
        &mut self,
        callee: &Callee,
        (member, kind): (&str, &str),
        source: Type,
        target: &Type,
        result: &Type,
        span: Span,
    ) {
        self.record_callee(callee, span);
        let mode = match (member, kind) {
            ("try_from", "to") => ConversionMode::Unwrap,
            ("from", "try") => ConversionMode::Wrap,
            _ => ConversionMode::Direct,
        };
        let Type::Function { parameter, .. } = callee.whole() else {
            unreachable!("conversion input")
        };
        self.insert(
            |s| &mut s.conversions,
            (span.start, span.end),
            crate::typed::Conversion {
                result: if kind == "to" {
                    target.clone()
                } else if mode == ConversionMode::Wrap {
                    super::prelude_of(
                        "Result",
                        vec![target.clone(), super::prelude("LimitError")],
                    )
                } else {
                    result.clone()
                },
                mode,
                from: source,
                to: target.clone(),
                parameter: *parameter,
            },
        );
    }

    fn conversion_candidates(
        &mut self,
        target: &Type,
        name: &crate::types::TypeName,
        kind: &str,
        span: Span,
    ) -> Vec<(&'static str, Callee)> {
        let mut candidates = Vec::new();
        for member in ["from", "try_from"] {
            if (kind == "from" || kind == "try_from") && member != kind {
                continue;
            }
            if matches!(name.origin, Origin::This | Origin::Line(_)) {
                let key = Key::Member(name.name.clone(), String::from(member));
                let indices: Vec<_> = self
                    .items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, item)| (item.key == key).then_some(i))
                    .collect();
                for index in indices {
                    let callee = self.item_callee(index, span);
                    candidates.push((member, callee));
                }
            }
            for callee in self.conversion_members(
                &name.origin,
                &name.name,
                target,
                member,
                span,
            ) {
                candidates.push((member, callee));
            }
        }
        candidates
    }
}

impl Infer<'_> {
    pub(super) fn same_source(&self, a: &Type, b: &Type) -> bool {
        self.state
            .subst
            .clone()
            .unify(meaning(a), meaning(b))
            .is_ok()
    }

    fn conversion_source(&mut self, source: &Type) -> Type {
        let source = self.apply(source);
        if matches!(source, Type::Var(_)) {
            let mut env = Vec::new();
            for owed in &self.state.obligations {
                let ty = self.apply(owed.obligation.subject());
                if ty != source {
                    ty.variables(&mut env);
                }
            }
            self.default_literals(0, &env, &[]);
        }
        self.apply(&source)
    }

    /// Overloads are selected by a known argument meaning in every spelling.
    pub(super) fn choose_meaning(
        &mut self,
        source: &Type,
        candidates: &[Type],
        target: &Type,
        span: Span,
    ) -> Option<usize> {
        let source = self.apply(source);
        let matching: Vec<_> = candidates
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                (!matches!(source, Type::Var(_) | Type::Rigid(_))
                    && self.same_source(c, &source))
                .then_some(i)
            })
            .collect();
        if let [index] = matching.as_slice() {
            Some(*index)
        } else {
            self.error(
                span,
                Reason::Conversion {
                    source: Some(source),
                    target: target.clone(),
                    candidates: candidates.to_vec(),
                },
            );
            None
        }
    }
}

/// A numeric meaning: the number row converts between any two.
pub(super) fn numeric(ty: &Type) -> bool {
    matches!(ty, Type::Named { name, .. } if name.origin == Origin::Prelude && matches!(name.name.as_str(), "Integer" | "F32" | "F64"))
}

fn limited_conversion(
    target: &Type,
    source: &Type,
    kind: &str,
) -> Option<Type> {
    if matches!(kind, "to" | "try") && matches!(target, Type::Limited { .. }) {
        let target_meaning = meaning(target);
        let source_meaning = meaning(source);
        if target_meaning == source_meaning
            || (numeric(target_meaning) && numeric(source_meaning))
        {
            return Some(if kind == "try" {
                super::prelude_of(
                    "Result",
                    vec![target.clone(), super::prelude("LimitError")],
                )
            } else {
                target.clone()
            });
        }
    }
    None
}
