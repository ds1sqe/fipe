//! Track member contracts through bindings and refine supplied arguments.

use super::{Callee, Infer};
use crate::{
    ast::{ExprId, ExprKind},
    resolve::{Origin, Target},
    token::Span,
    typed::{binding::SpotSupply, bindings::Bindings},
    types::Type,
};
use alloc::vec::Vec;

impl Infer<'_> {
    pub(in super::super) fn attach_contract_binding(
        &mut self,
        mark: usize,
        binding: &super::ContractBindingUse,
    ) {
        let reads = match &binding.origin {
            Origin::This => self
                .state
                .member_contract_reads
                .get(&(binding.site.start, binding.site.end))
                .cloned(),
            Origin::Line(index) => self
                .frame
                .and_then(|frame| frame.lines().get(*index))
                .and_then(|line| {
                    line.typed
                        .member_contract_reads
                        .get(&(binding.site.start, binding.site.end))
                })
                .cloned(),
            _ => None,
        };
        let Some(reads) = reads else {
            return;
        };
        self.journal_list(|s| &mut s.obligations);
        for owed in &mut self.state.obligations[mark..] {
            let Some(ordinal) = owed.contract_ordinal else {
                continue;
            };
            if !matches!(
                owed.obligation,
                crate::types::Obligation::Member { .. }
            ) {
                continue;
            }
            owed.contract_use = Some(crate::typed::MemberContractUse {
                origin: binding.origin.clone(),
                binding: binding.site,
                at: binding.at,
                obligation: ordinal,
            });
            owed.contract_reads =
                reads.get(ordinal).cloned().unwrap_or_default();
        }
    }

    pub(in super::super) fn local_contract_view(
        &self,
        site: Span,
        callee: &mut Callee,
    ) {
        if callee.spots.is_some() || crate::limits::has_limits(&callee.whole())
        {
            return;
        }
        let Some(value) = Bindings::of(self.module).site(site) else {
            return;
        };
        if let Some(ty) = self.contract_of_value(value, &mut Vec::new()) {
            callee.ty = ty;
        }
    }

    fn contract_of_value(
        &self,
        value: ExprId,
        visited: &mut Vec<ExprId>,
    ) -> Option<Type> {
        if visited.contains(&value) {
            // A recursive source supplies no declaration-contract evidence.
            return None;
        }
        visited.push(value);
        let result = match &self.module.expressions[value.0].kind {
            ExprKind::Name(_) => match self.resolved.expr(value) {
                Some(Target::Local { site }) => Bindings::of(self.module)
                    .site(*site)
                    .and_then(|value| self.contract_of_value(value, visited)),
                _ => None,
            },
            ExprKind::Group(parts) => parts
                .last()
                .and_then(|value| self.contract_of_value(*value, visited)),
            ExprKind::Block(lines) => lines
                .last()
                .and_then(|value| self.contract_of_value(*value, visited)),
            ExprKind::Call { .. } => {
                let span = self.span(value);
                self.state
                    .contract_stages
                    .get(&(span.start, span.end))
                    .and_then(|binding| {
                        self.contract_of_result(binding, span, visited)
                    })
            }
            _ => None,
        };
        visited.pop();
        result
    }

    fn contract_of_result(
        &self,
        binding: &super::ContractBindingUse,
        stage: Span,
        visited: &mut Vec<ExprId>,
    ) -> Option<Type> {
        if binding.origin != Origin::This {
            return None;
        }
        let bound = self.state.bound.get(&(stage.start, stage.end))?;
        if !bound.open.is_empty() || !bound.applied.is_empty() {
            return None;
        }
        let source = Bindings::of(self.module).site(binding.site)?;
        let ExprKind::Arms(arms) = &self.module.expressions[source.0].kind
        else {
            return None;
        };
        let [arm] = arms.as_slice() else {
            return None;
        };
        if bound.spots.len() != arm.patterns.len() {
            return None;
        }
        self.contract_of_returned_read(binding, arm.body, visited)
    }

    fn contract_of_returned_read(
        &self,
        binding: &super::ContractBindingUse,
        value: ExprId,
        visited: &mut Vec<ExprId>,
    ) -> Option<Type> {
        if visited.contains(&value) {
            return None;
        }
        visited.push(value);
        let result = match &self.module.expressions[value.0].kind {
            ExprKind::Group(parts) => parts.last().and_then(|value| {
                self.contract_of_returned_read(binding, *value, visited)
            }),
            ExprKind::Block(lines) => lines.last().and_then(|value| {
                self.contract_of_returned_read(binding, *value, visited)
            }),
            ExprKind::Name(_) => match self.resolved.expr(value) {
                Some(Target::Local { site }) => {
                    Bindings::of(self.module).site(*site).and_then(|value| {
                        self.contract_of_returned_read(binding, value, visited)
                    })
                }
                Some(Target::Members { .. }) => self
                    .final_member_read(value, &mut Vec::new())
                    .and_then(|read| self.contract_at_read(binding, &read)),
                _ => None,
            },
            ExprKind::Field { .. } => self
                .final_member_read(value, &mut Vec::new())
                .and_then(|read| self.contract_at_read(binding, &read)),
            _ => None,
        };
        visited.pop();
        result
    }

    fn contract_at_read(
        &self,
        binding: &super::ContractBindingUse,
        read: &crate::typed::MemberContractRead,
    ) -> Option<Type> {
        let mut contracts = self
            .state
            .member_contracts
            .iter()
            .filter(|(key, contract)| {
                (&key.origin, key.binding, key.at)
                    == (&binding.origin, binding.site, binding.at)
                    && contract.reads.contains(read)
            })
            .map(|(_, contract)| self.apply(&contract.callable));
        let first = contracts.next();
        first.filter(|first| {
            matches!(first, Type::Function { .. })
                && contracts.all(|other| other == *first)
        })
    }

    fn final_member_read(
        &self,
        value: ExprId,
        visited: &mut Vec<ExprId>,
    ) -> Option<crate::typed::MemberContractRead> {
        if visited.contains(&value) {
            return None;
        }
        visited.push(value);
        let result = (|| {
            let step = match &self.module.expressions[value.0].kind {
                ExprKind::Group(parts) | ExprKind::Block(parts) => {
                    return parts.last().and_then(|value| {
                        self.final_member_read(*value, visited)
                    });
                }
                ExprKind::Field { field, .. } => {
                    field.segments.len().checked_sub(1)?
                }
                ExprKind::Name(_) => match self.resolved.expr(value) {
                    Some(Target::Members { members, .. }) => {
                        members.len().checked_sub(1)?
                    }
                    Some(Target::Local { site }) => {
                        let value = Bindings::of(self.module).site(*site)?;
                        return self.final_member_read(value, visited);
                    }
                    _ => return None,
                },
                _ => return None,
            };
            Some(crate::typed::MemberContractRead {
                span: self.span(value),
                step,
            })
        })();
        visited.pop();
        result
    }

    fn contract_formal(
        &self,
        binding: Span,
        argument: ExprId,
        visited: &mut Vec<ExprId>,
    ) -> Option<usize> {
        if visited.contains(&argument) {
            return None;
        }
        visited.push(argument);
        let result = (|| {
            let value = Bindings::of(self.module).site(binding)?;
            let ExprKind::Arms(arms) = &self.module.expressions[value.0].kind
            else {
                return None;
            };
            let [arm] = arms.as_slice() else {
                return None;
            };
            match &self.module.expressions[argument.0].kind {
                ExprKind::Group(parts) => parts
                    .last()
                    .and_then(|value| self.contract_formal(binding, *value, visited)),
                ExprKind::Name(_) => match self.resolved.expr(argument) {
                    Some(Target::Local { site }) => arm
                        .patterns
                        .iter()
                        .position(|pattern| {
                            matches!(&self.module.patterns[pattern.0].kind,
                                crate::ast::PatternKind::Name(name) if name.span == *site)
                        })
                        .or_else(|| {
                            Bindings::of(self.module)
                                .site(*site)
                                .and_then(|value| self.contract_formal(binding, value, visited))
                        }),
                    _ => None,
                },
                _ => None,
            }
        })();
        visited.pop();
        result
    }

    pub(super) fn refine_member_arguments(
        &mut self,
        binding: Option<&super::ContractBindingUse>,
        slots: &[super::Slot],
        filled: &[Option<SpotSupply>],
        stage: Span,
    ) {
        if self.state.solving_dots {
            return;
        }
        let Some(binding) =
            binding.filter(|binding| binding.origin == Origin::This)
        else {
            return;
        };
        let contracts: Vec<_> = self
            .state
            .member_contracts
            .iter()
            .filter(|(key, _)| {
                (&key.origin, key.binding, key.at)
                    == (&binding.origin, binding.site, binding.at)
            })
            .map(|(key, contract)| (key.clone(), contract.clone()))
            .collect();
        for (key, contract) in contracts {
            self.refine_contract_arguments(
                binding, &key, &contract, slots, filled, stage,
            );
        }
    }

    fn refine_contract_arguments(
        &mut self,
        binding: &super::ContractBindingUse,
        key: &crate::typed::MemberContractUse,
        contract: &crate::typed::MemberContract,
        slots: &[super::Slot],
        filled: &[Option<SpotSupply>],
        stage: Span,
    ) {
        for read in &contract.reads {
            let calls: Vec<_> = self
                .module
                .expressions
                .iter()
                .enumerate()
                .filter_map(|(index, expression)| {
                    let ExprKind::Call { callee, .. } = &expression.kind else {
                        return None;
                    };
                    (self.final_member_read(*callee, &mut Vec::new()).as_ref()
                        == Some(read))
                    .then_some(ExprId(index))
                })
                .collect();
            for call in calls {
                let body_stage = self.span(call);
                let Some(bound) = self
                    .state
                    .bound
                    .get(&(body_stage.start, body_stage.end))
                    .cloned()
                else {
                    continue;
                };
                for (spot, supply) in &bound.supplies {
                    let crate::typed::Supply::Expression(argument) = supply
                    else {
                        continue;
                    };
                    let Some(formal) = self.contract_formal(
                        binding.site,
                        *argument,
                        &mut Vec::new(),
                    ) else {
                        continue;
                    };
                    let Some(target) = self
                        .limited_contract_parameter(&contract.callable, *spot)
                    else {
                        continue;
                    };
                    let Some(Some(SpotSupply::Expr(value))) =
                        filled.get(formal)
                    else {
                        continue;
                    };
                    let value = *value;
                    let refinement =
                        (key.clone(), stage, body_stage, read.step, *spot);
                    if self
                        .state
                        .contract_refinements
                        .get(&refinement)
                        .is_some_and(|saved| {
                            self.apply(saved) == self.apply(&target)
                        })
                    {
                        continue;
                    }
                    // Mark before existing expected-type retyping can revisit a source stage.
                    self.set_contract_refinement(refinement, target.clone());
                    let actual = self.state.types[value.0]
                        .as_ref()
                        .map(|ty| self.apply(ty));
                    if let (Some(actual), Some(slot)) =
                        (actual, slots.get(formal))
                    {
                        // Each use adds its own entry; the meaning Bound never chooses one contract over another.
                        self.enter(
                            &target,
                            &actual,
                            self.span(value),
                            stage,
                            slot.place_kind.clone(),
                            false,
                        );
                    }
                }
            }
        }
    }

    /// Find the parameter at this spot if the contract limits its type.
    fn limited_contract_parameter(
        &self,
        callable: &Type,
        spot: usize,
    ) -> Option<Type> {
        let mut expected = self.apply(callable);
        for _ in 0..spot {
            let Type::Function { result, .. } = expected else {
                break;
            };
            expected = *result;
        }
        let Type::Function { parameter, .. } = expected else {
            return None;
        };
        let target = *parameter;
        crate::limits::has_limits(&target).then_some(target)
    }
}
