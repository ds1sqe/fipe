//! Reserving nodes and slots for a source and recording
//! host contract uses on its nodes.
use super::{hir, Contribution, Index, Origin, Scope, Source, Type};
use crate::typed::contract::host::IndexedUse;
use alloc::{collections::BTreeMap, vec::Vec};
use core::cell::RefCell;

impl Index {
    fn slot(
        &mut self,
        source: &Source<'_>,
        site: crate::token::Span,
        scheme: &crate::types::Scheme,
        hidden: &[usize],
        body_parameters: &[Type],
    ) -> usize {
        let replacements: Vec<_> = scheme
            .variables
            .iter()
            .copied()
            .zip(body_parameters.iter().cloned())
            .collect();
        let ty = self.source_ty(
            source,
            &crate::types::replace(&scheme.ty, &replacements),
        );
        let parameters: Vec<_> = body_parameters
            .iter()
            .map(|ty| {
                let hir::Type::Parameter(index) = self.source_ty(source, ty)
                else {
                    unreachable!("generic body parameter")
                };
                index
            })
            .collect();
        let hidden = hidden.iter().map(|index| parameters[*index]).collect();
        let namespace = self.namespace(&source.home);
        self.store.push_slot(hir::Slot {
            ty,
            parameters,
            hidden,
            definition: None,
            name: Some((namespace, site)),
        })
    }

    pub fn reserve(
        &mut self,
        source: &Source<'_>,
        contribution: &Contribution,
        allocated: &BTreeMap<(Origin, crate::token::Span), usize>,
    ) -> Scope {
        let namespace = self.namespace(&source.home);
        self.shapes(&source.type_home, &source.typed.shapes);
        let unused = conversion_heads(source);
        let mut nodes = alloc::vec![None; source.module.expressions.len()];
        for (index, expression) in source.module.expressions.iter().enumerate()
        {
            if unused[index] || !contribution.nodes.expressions.contains(&index)
            {
                continue;
            }
            let Some(ty) = source.typed.expr(crate::ast::ExprId(index)) else {
                continue;
            };
            let ty = self.source_ty(source, ty);
            let node = self.store.push_node(hir::Node {
                namespace,
                span: expression.span,
                ty,
                kind: hir::Kind::Block(Vec::new()),
            });
            self.record_node_contracts(source, expression.span, node);
            nodes[index] = Some(node);
        }
        let mut slots = if contribution.lexical {
            self.store.visible().clone()
        } else {
            BTreeMap::new()
        };
        for ((start, end), scheme) in &source.typed.schemes {
            let site = crate::token::Span {
                start: *start,
                end: *end,
            };
            if !contribution.owned.contains(&site) {
                continue;
            }
            let hidden = source
                .typed
                .hidden
                .get(&(*start, *end))
                .map_or(&[][..], Vec::as_slice);
            let parameters = source
                .typed
                .body_parameters
                .get(&(*start, *end))
                .cloned()
                .unwrap_or_else(|| {
                    scheme.variables.iter().map(|var| Type::Var(*var)).collect()
                });
            let site = crate::token::Span {
                start: *start,
                end: *end,
            };
            let existing = if contribution.replay {
                None
            } else {
                allocated
                    .get(&(source.home.clone(), site))
                    .copied()
                    .or_else(|| {
                        self.store
                            .slots()
                            .get(&(source.home.clone(), site))
                            .copied()
                    })
                    .or_else(|| {
                        contribution
                            .lexical
                            .then(|| self.store.visible().get(&site).copied())
                            .flatten()
                    })
            };
            let slot = existing.unwrap_or_else(|| {
                self.slot(source, site, scheme, hidden, &parameters)
            });
            slots.insert(site, slot);
        }
        let payload_casts = source.module.expressions.iter().filter_map(|expression| {
            let crate::ast::ExprKind::Pipe { op: crate::ast::PipeOp::Good | crate::ast::PipeOp::Bad, left, right, .. } = &expression.kind else { return None };
            let stage = source.module.expressions[right.0].span;
            let bound = source.typed.bound.get(&(stage.start, stage.end))?;
            bound.supplies.iter().any(|(_, supply)| matches!(supply,
                crate::typed::Supply::Pipe(site) if *site == source.module.expressions[left.0].span
            )).then_some((left.0, (stage, *right)))
        }).collect();
        Scope {
            receiving_calls: RefCell::new(BTreeMap::new()),
            payload_casts,
            nodes,
            slots,
            receivers: RefCell::new(BTreeMap::new()),
        }
    }

    pub(super) fn source_node(
        &mut self,
        source: &Source<'_>,
        span: crate::token::Span,
        ty: &Type,
        kind: hir::Kind,
    ) -> usize {
        let namespace = self.namespace(&source.home);
        self.store.capture_checked(&source.typed);
        let ty = self.source_ty(source, ty);
        let node = self.store.push_node(hir::Node {
            namespace,
            span,
            ty,
            kind,
        });
        self.record_node_contracts(source, span, node);
        node
    }
    fn record_node_contracts(
        &mut self,
        source: &Source<'_>,
        span: crate::token::Span,
        node: usize,
    ) {
        self.store.capture_checked(&source.typed);
        for (site, usage) in &source.typed.host_uses {
            if site.span() != span {
                continue;
            }
            self.record_contract_use(source, *site, usage, node);
        }
    }
    pub(super) fn record_contract_use(
        &mut self,
        source: &Source<'_>,
        site: crate::typed::contract::UseSite,
        usage: &crate::typed::contract::ContractUse,
        node: usize,
    ) {
        let mut usage = usage.clone();
        usage.callable = usage.callable.rehome(&source.type_home);
        usage.meanings = usage
            .meanings
            .iter()
            .map(|ty| ty.rehome(&source.type_home))
            .collect();
        usage.receiver = usage
            .receiver
            .as_ref()
            .map(|ty| ty.rehome(&source.type_home));
        let callable = self.source_ty(source, &usage.callable);
        let meanings = usage
            .meanings
            .iter()
            .map(|ty| self.source_ty(source, ty))
            .collect();
        self.store.push_host_use(IndexedUse {
            node,
            origin: source.home.clone(),
            site,
            usage,
            callable,
            meanings,
        });
    }
}

// A conversion call selects its operation after its source supply is known;
// its direct static head has a type, but no independently executable operation.
fn conversion_heads(source: &Source<'_>) -> Vec<bool> {
    use crate::ast::ExprKind;
    let typed = &source.typed;
    let mut unused = alloc::vec![false; source.module.expressions.len()];
    for expression in &source.module.expressions {
        let ExprKind::Call { callee, .. } = &expression.kind else {
            continue;
        };
        let call = (expression.span.start, expression.span.end);
        if !typed.conversions.contains_key(&call)
            || !typed.selected.contains_key(&call)
            || !typed.bound.contains_key(&call)
        {
            continue;
        }
        let head = &source.module.expressions[callee.0];
        if !matches!(head.kind, ExprKind::Name(_) | ExprKind::Instance { .. })
            || !matches!(
                source.resolved.expr(*callee),
                Some(crate::resolve::Target::TypeMember { .. })
            )
        {
            continue;
        }
        let site = (head.span.start, head.span.end);
        if typed.selected.contains_key(&site)
            || typed.conversions.contains_key(&site)
            || typed.bound.contains_key(&site)
            || typed.accesses.contains_key(&site)
            || typed.roots.contains_key(&site)
            || typed.derived_defaults.contains_key(&site)
            || typed.casts[callee.0].is_some()
            || source.roots.contains(callee)
            || typed
                .tests
                .iter()
                .any(|test| test.expression.is_none() && test.value == *callee)
            || typed.checks.iter().any(|check| {
                check.place_origin == Origin::This
                    && check.value.map_or(check.place == head.span, |value| {
                        value == *callee
                    })
            })
        {
            continue;
        }
        unused[callee.0] = true;
    }
    unused
}
