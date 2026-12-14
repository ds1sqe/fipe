//! Member chains and selectors, from a chain's root through its access steps
//! to a selector function.
use super::super::{hir, Index, Scope, Source, Type, Vec};

impl Index {
    pub(super) fn member_name(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        id: crate::ast::ExprId,
    ) -> Option<hir::Kind> {
        let span = source.module.expressions[id.0].span;
        let site = (span.start, span.end);
        if let Some(steps) = source.typed.accesses.get(&site) {
            if let Some(crate::resolve::Target::Members { head, .. }) =
                source.resolved.expr(id)
            {
                let receiver =
                    self.member_root(source, scope, head, &steps[0].head, span);
                return self.member_steps(
                    source,
                    scope,
                    scope.expression(id),
                    span,
                    steps,
                    receiver,
                );
            }
        }
        None
    }

    pub(super) fn member_steps(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        node: usize,
        span: crate::token::Span,
        steps: &[crate::typed::Access],
        mut receiver: usize,
    ) -> Option<hir::Kind> {
        let site = (span.start, span.end);
        let outer = source
            .typed
            .bound
            .get(&site)
            .filter(|bound| !bound.spots.is_empty());
        for (index, step) in steps.iter().enumerate() {
            let last = index + 1 == steps.len();
            scope.receivers.borrow_mut().insert(span, receiver);
            let ty = if last {
                source.typed.callee_types.get(&site).unwrap_or(&step.callee)
            } else {
                &step.callee
            };
            let own = match &step.selected {
                crate::typed::Selected::Derived {
                    kind: crate::hir::Derived::Default,
                    ty,
                } => self.own_test_default(source, span, ty),
                _ => None,
            };
            let (kind, mut evidence) = own.map_or_else(
                || {
                    self.selected_kind(
                        source,
                        &step.selected,
                        &step.meanings,
                        ty,
                        Some(receiver),
                    )
                },
                |kind| (kind, None),
            );
            let (kind, ty) = match &step.bound {
                Some(bound) => {
                    let callee = self.instantiated_node(
                        source,
                        span,
                        ty,
                        kind,
                        evidence.take(),
                    );
                    let kind = self.call(
                        source,
                        scope,
                        span,
                        callee,
                        bound,
                        Some(receiver),
                    );
                    (kind, &step.result)
                }
                None => (kind, ty),
            };
            // The last step is the expression's own node; an
            // earlier one is the receiver of the next.
            if !last {
                receiver = self.instantiated_node(
                    source,
                    span,
                    ty,
                    kind,
                    evidence.take(),
                );
                continue;
            }
            let Some(bound) = outer else {
                self.record_instantiation(node, evidence);
                return Some(kind);
            };
            let callee =
                self.instantiated_node(source, span, ty, kind, evidence.take());
            return Some(self.call(
                source,
                scope,
                span,
                callee,
                bound,
                scope.receivers.borrow().get(&span).copied(),
            ));
        }
        None
    }

    fn member_root(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        head: &crate::resolve::Target,
        ty: &Type,
        span: crate::token::Span,
    ) -> usize {
        let kind = match head {
            crate::resolve::Target::Local { site } => {
                let slot = scope.slots[site];
                // A top-level binding is read as its definition, as a bare
                // name is; a Local here would become a capture of a slot
                // no closure supplies.
                self.store.tables().slots[slot].definition.map_or_else(
                    || hir::Kind::Local {
                        slot,
                        meanings: Vec::new(),
                    },
                    |index| hir::Kind::Definition {
                        index,
                        meanings: Vec::new(),
                    },
                )
            }
            crate::resolve::Target::Value { origin, name } => {
                let origin = super::super::home_origin(&source.home, origin);
                let index =
                    self.definitions.iter().find_map(|((home, _), index)| {
                        (*home == origin
                            && self.store.tables().definitions[*index].label
                                == *name)
                            .then_some(*index)
                    });
                let Some(index) = index else {
                    let module = super::super::owner(
                        source.declarations,
                        source.files,
                        &origin,
                    );
                    let site = module
                        .entries
                        .iter()
                        .find_map(|entry| {
                            let crate::ast::Entry::Item(item) = entry else {
                                return None;
                            };
                            let crate::ast::ItemKind::Declare {
                                name: declared,
                                ..
                            } = &item.kind
                            else {
                                return None;
                            };
                            (declared.segments.join(".") == *name)
                                .then_some(declared.span)
                        })
                        .expect("declared member receiver");
                    return self.selected(
                        source,
                        span,
                        &crate::typed::Selected::Declared { origin, site },
                        &[],
                        ty,
                        None,
                    );
                };
                hir::Kind::Definition {
                    index,
                    meanings: Vec::new(),
                }
            }
            crate::resolve::Target::TypeMember { .. }
            | crate::resolve::Target::Constructor { .. } => {
                return self.chain_root(source, scope, ty, span);
            }
            // The resolver reads `X.a` of a type `X` as a `TypeMember`,
            // walks through modules, and never heads a chain otherwise.
            crate::resolve::Target::Type { .. }
            | crate::resolve::Target::Module(_)
            | crate::resolve::Target::Variable(_)
            | crate::resolve::Target::SelfType
            | crate::resolve::Target::Members { .. }
            | crate::resolve::Target::Word => {
                unreachable!("resolved member chain head")
            }
        };
        self.source_node(source, span, ty, kind)
    }

    /// The type's member or the constructor a chain starts from, applied
    /// when its defaults fill every spot.
    fn chain_root(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        ty: &Type,
        span: crate::token::Span,
    ) -> usize {
        let root = &source.typed.roots[&(span.start, span.end)];
        let Some(bound) =
            root.bound.as_ref().filter(|bound| !bound.spots.is_empty())
        else {
            return self.selected(
                source,
                span,
                &root.selected,
                &root.meanings,
                ty,
                None,
            );
        };
        let callee_ty = bound
            .spots
            .iter()
            .rev()
            .fold(ty.clone(), |result, (_, spot)| {
                Type::function(spot.clone(), result)
            });
        let callee = self.selected(
            source,
            span,
            &root.selected,
            &root.meanings,
            &callee_ty,
            None,
        );
        let kind = self.call(source, scope, span, callee, bound, None);
        self.source_node(source, span, ty, kind)
    }

    pub(in super::super) fn selector(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        id: crate::ast::ExprId,
    ) -> hir::Kind {
        use crate::ast::ExprKind as E;
        let expression = &source.module.expressions[id.0];
        let span = expression.span;
        let site = (span.start, span.end);
        let ty = source.typed.expr(id).expect("checked expression");
        match &expression.kind {
            E::Selector(_) => {
                let Type::Function { parameter, result } = ty else {
                    unreachable!("selector function")
                };
                let input = self.source_ty(source, parameter);
                let slot = self.store.push_slot(hir::Slot {
                    ty: input,
                    parameters: Vec::new(),
                    hidden: Vec::new(),
                    definition: None,
                    name: None,
                });
                let mut receiver = self.source_node(
                    source,
                    span,
                    parameter,
                    hir::Kind::Local {
                        slot,
                        meanings: Vec::new(),
                    },
                );
                let steps = &source.typed.accesses[&site];
                for (index, step) in steps.iter().enumerate() {
                    let callee = self.selected(
                        source,
                        span,
                        &step.selected,
                        &step.meanings,
                        if index + 1 == steps.len() {
                            source
                                .typed
                                .callee_types
                                .get(&site)
                                .unwrap_or(&step.callee)
                        } else {
                            &step.callee
                        },
                        Some(receiver),
                    );
                    let bound = step.bound.as_ref().or_else(|| {
                        (index + 1 == steps.len())
                            .then(|| source.typed.bound.get(&site))
                            .flatten()
                    });
                    receiver = bound
                        .filter(|bound| !bound.spots.is_empty())
                        .map_or(callee, |bound| {
                            let kind = self.call(
                                source,
                                scope,
                                span,
                                callee,
                                bound,
                                Some(receiver),
                            );
                            self.source_node(source, span, result, kind)
                        });
                }
                hir::Kind::Function {
                    parameters: Vec::new(),
                    hidden: Vec::new(),
                    captures: Vec::new(),
                    arms: alloc::vec![hir::Arm {
                        span,
                        patterns: alloc::vec![hir::Pattern {
                            span,
                            kind: hir::PatternKind::Slot(slot)
                        }],
                        guard: None,
                        body: receiver
                    }],
                }
            }
            _ => unreachable!("selector expression"),
        }
    }
}
