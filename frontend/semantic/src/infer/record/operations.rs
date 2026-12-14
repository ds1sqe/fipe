//! Record the implementations, operations and readers selected at checked sites.

use super::Infer;
use crate::{limits::meanings::meaning, types::Type};
use alloc::vec::Vec;

impl Infer<'_> {
    pub(in super::super) fn record_operations(&mut self) {
        self.record_implementations();
        self.record_operator_operands();
        self.record_readers();
        self.record_pattern_equals();
        self.record_cast_operations();
        self.record_constructors();
        self.record_defaults();
    }
}

impl Infer<'_> {
    pub(in super::super) fn record_implementations(&mut self) {
        if !self.state.errors.is_empty() {
            return;
        }
        let uses: Vec<_> = self
            .state
            .selected
            .iter()
            .filter_map(|(site, selected)| {
                let crate::typed::Selected::Member {
                    head,
                    name,
                    argument,
                } = selected
                else {
                    return None;
                };
                Some((
                    *site,
                    self.apply(head),
                    name.clone(),
                    argument.as_ref().map(|ty| self.apply(ty)),
                ))
            })
            .collect();
        for (site, head, name, argument) in uses {
            let head = meaning(&head);
            if matches!(head, Type::Var(_) | Type::Rigid(_)) {
                continue;
            }
            let span = crate::token::Span {
                start: site.0,
                end: site.1,
            };
            let Some(mut callee) = self.self_function(&name, head, span) else {
                continue;
            };
            if callee.conversion.is_some() {
                let Some(source) = argument.as_ref() else {
                    continue;
                };
                let Some(chosen) =
                    self.record_overload(head, &name, source, span)
                else {
                    continue;
                };
                callee = chosen;
            }
            if callee.selected.is_none() {
                continue;
            }
            if let Some(spots) = &callee.spots {
                for (index, slot) in spots.iter().enumerate() {
                    let supplied = if Some(index) == callee.self_slot {
                        Some(head)
                    } else {
                        argument.as_ref()
                    };
                    if let Some(ty) = supplied {
                        self.unify(&slot.ty, ty, span, span);
                    }
                }
            }
            self.record_callee(&callee, span);
            self.record_operator_binding(&callee, span);
        }
    }
}

impl Infer<'_> {
    fn record_overload(
        &mut self,
        head: &Type,
        member: &str,
        source: &Type,
        span: crate::token::Span,
    ) -> Option<super::Callee> {
        let Type::Named { name, .. } = head else {
            return None;
        };
        let key = super::Key::Member(
            name.name.clone(),
            alloc::string::String::from(member),
        );
        let indices: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| (item.key == key).then_some(i))
            .collect();
        let mut choices = Vec::new();
        if name.origin == crate::resolve::Origin::This {
            for index in indices {
                choices.push(self.item_callee(index, span));
            }
        }
        choices.extend(self.conversion_members(
            &name.origin,
            &name.name,
            head,
            member,
            span,
        ));
        let mut matched = choices.into_iter().filter(|callee| {
            callee.spots.as_ref().is_some_and(|spots| {
                spots
                    .iter()
                    .enumerate()
                    .find(|(index, _)| Some(*index) != callee.self_slot)
                    .is_some_and(|(_, spot)| self.same_source(&spot.ty, source))
            })
        });
        let selected = matched.next()?;
        if matched.next().is_some() {
            None
        } else {
            Some(selected)
        }
    }
}

impl Infer<'_> {
    pub(in super::super) fn record_operation(
        &mut self,
        span: crate::token::Span,
        head: Type,
        name: &str,
        argument: Option<Type>,
        result: Type,
    ) {
        let selected = crate::typed::Selected::Member {
            head: head.clone(),
            name: alloc::string::String::from(name),
            argument: argument.clone(),
        };
        let mut spots = Vec::new();
        for ty in argument.into_iter().chain(core::iter::once(head)) {
            spots.push(super::Slot {
                place_kind: crate::typed::Place::Parameter(None),
                name: None,
                ty,
                default: false,
                value: None,
                site: span,
            });
        }
        let self_slot = Some(spots.len() - 1);
        let mut callee = super::Callee::plain(result);
        callee.selected = Some(selected);
        callee.spots = Some(spots);
        callee.self_slot = self_slot;
        self.record_callee(&callee, span);
        self.record_operator_binding(&callee, span);
    }
}

impl Infer<'_> {
    pub(in super::super) fn record_readers(&mut self) {
        if !self.state.errors.is_empty() {
            return;
        }
        let readers: Vec<_> = self
            .state
            .selected
            .iter()
            .filter_map(|(site, selected)| {
                let crate::typed::Selected::Static { head, name } = selected
                else {
                    return None;
                };
                Some((*site, self.apply(head), name.clone()))
            })
            .collect();
        for (site, head, member) in readers {
            let Type::Named { name, .. } = meaning(&head) else {
                continue;
            };
            let span = crate::token::Span {
                start: site.0,
                end: site.1,
            };
            let target = crate::resolve::Target::Type {
                origin: name.origin.clone(),
                name: name.name.clone(),
            };
            let callee = self.type_member(&target, &member, span);
            self.unify(&callee.ty, &head, span, span);
            self.record_callee(&callee, span);
        }
    }
}

impl Infer<'_> {
    /// An operator supplies both its operands. A literal operand's member
    /// resolution can record the operator's site as a member access with
    /// its argument open, as `"a" ++ "b"` did; the right operand fills
    /// that spot here.
    fn record_operator_operands(&mut self) {
        use crate::ast::ExprKind;
        let operators: Vec<_> = self
            .module
            .expressions
            .iter()
            .filter_map(|expr| match expr.kind {
                ExprKind::Binary {
                    operator,
                    left,
                    right,
                    ..
                } => Some(((operator.start, operator.end), left, right)),
                _ => None,
            })
            .collect();
        for (site, left, right) in operators {
            let Some(bound) = self.state.bound.get(&site) else {
                continue;
            };
            // A concrete self-only protocol returns a function which consumes
            // the RHS. Its member-access binding may replace the earlier
            // synthetic operator binding, so retain the surplus here, last.
            let receiver_only = bound.spots.len() == 1
                && bound.open.is_empty()
                && bound.defaults.is_empty()
                && bound.applied.is_empty()
                && (matches!(bound.supplies.as_slice(), [(0, crate::typed::Supply::Expression(value))] if *value == left)
                    || matches!(bound.supplies.as_slice(), [(0, crate::typed::Supply::Head(span))] if (span.start, span.end) == site));
            if receiver_only {
                let mut bound = bound.clone();
                let ty = self.state.types[right.0]
                    .as_ref()
                    .expect("checked operator operand");
                bound.applied.push((self.apply(ty), right));
                self.insert(|s| &mut s.bound, site, bound);
                continue;
            }
            let [spot] = bound.open.as_slice() else {
                continue;
            };
            if bound.supplies.len() != 1 {
                continue;
            }
            let mut bound = bound.clone();
            bound
                .supplies
                .push((*spot, crate::typed::Supply::Expression(right)));
            bound.open.clear();
            self.insert(|s| &mut s.bound, site, bound);
        }
    }

    fn record_operator_binding(
        &mut self,
        callee: &super::Callee,
        span: crate::token::Span,
    ) {
        let operands = self.operators.get(&span).copied();
        let (Some((left, right)), Some(spots), Some(receiver)) =
            (operands, &callee.spots, callee.self_slot)
        else {
            return;
        };
        let mut supplies =
            alloc::vec![(receiver, crate::typed::Supply::Expression(left))];
        if let Some(right) = right {
            if let Some(argument) =
                (0..spots.len()).find(|index| *index != receiver)
            {
                supplies
                    .push((argument, crate::typed::Supply::Expression(right)));
            }
        }
        self.insert(
            |s| &mut s.bound,
            (span.start, span.end),
            crate::typed::Bound {
                spots: spots
                    .iter()
                    .map(|slot| (slot.site, slot.ty.clone()))
                    .collect(),
                supplies,
                defaults: Vec::new(),
                open: Vec::new(),
                applied: Vec::new(),
            },
        );
    }
}
