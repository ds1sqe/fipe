//! Calls: the node a call lowers to, with its slots, supplies, defaults
//! and applied operands.
mod dispatch;
mod selection;

use super::{hir, Index, Origin, Scope, Source, String, Type, TypeName, Vec};

impl Index {
    pub(super) fn call(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        span: crate::token::Span,
        callee: usize,
        bound: &crate::typed::Bound,
        receiver: Option<usize>,
    ) -> hir::Kind {
        let callee = self.constructor_call(source, span, callee, bound);
        let slots: Vec<_> = bound
            .spots
            .iter()
            .map(|(_, ty)| {
                let ty = self.source_ty(source, ty);
                self.store.push_slot(hir::Slot {
                    ty,
                    parameters: Vec::new(),
                    hidden: Vec::new(),
                    definition: None,
                    name: None,
                })
            })
            .collect();
        let supplies = bound
            .supplies
            .iter()
            .map(|(spot, supply)| {
                let value = match supply {
                    crate::typed::Supply::Expression(id)
                    | crate::typed::Supply::Element(id) => {
                        scope.expression(*id)
                    }
                    crate::typed::Supply::Head(site) => receiver
                        .or_else(|| scope.receivers.borrow().get(site).copied())
                        .unwrap_or_else(|| {
                            panic!(
                                "receiver {site:?} at {span:?} in {:?}",
                                source.home
                            )
                        }),
                    crate::typed::Supply::Pipe(site) => {
                        self.pipe_supply(source, scope, span, *site)
                    }
                    crate::typed::Supply::Flag(site) => {
                        let meaning = self.meaning(
                            &source.home,
                            &TypeName {
                                origin: Origin::Prelude,
                                name: String::from("Bool"),
                            },
                        );
                        let constructor =
                            self.constructor_index(meaning, "True");
                        self.source_node(
                            source,
                            *site,
                            &Type::named(Origin::Prelude, "Bool", Vec::new()),
                            hir::Kind::Construct {
                                meaning,
                                constructor,
                                fields: Vec::new(),
                            },
                        )
                    }
                };
                hir::Supply {
                    spot: *spot,
                    value,
                    element: matches!(supply, crate::typed::Supply::Element(_)),
                }
            })
            .collect();
        let defaults = self.defaults(source, bound, &slots, span);
        let call = hir::Kind::Call {
            callee,
            slots,
            supplies,
            defaults,
            open: bound.open.clone(),
        };
        if bound.applied.is_empty() {
            return call;
        }
        let operator_result = source.module.expressions.iter().any(|expression| {
            matches!(expression.kind, crate::ast::ExprKind::Binary { operator, .. } | crate::ast::ExprKind::Pipe { operator, .. } | crate::ast::ExprKind::Not { operator, .. } if operator == span)
        }).then(|| {
            let mut ty = &source.typed.callee_types[&(span.start, span.end)];
            for _ in &bound.spots {
                let Type::Function { result, .. } = ty else { unreachable!("checked formal protocol") };
                ty = result;
            }
            ty.clone()
        });
        self.applied(
            source,
            scope,
            span,
            call,
            &bound.applied,
            operator_result.as_ref(),
        )
    }

    fn pipe_supply(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        span: crate::token::Span,
        site: crate::token::Span,
    ) -> usize {
        let id = source
            .module
            .expressions
            .iter()
            .position(|expr| expr.span == site)
            .expect("pipe source");
        let value = scope.expression(crate::ast::ExprId(id));
        if scope
            .payload_casts
            .get(&id)
            .is_some_and(|(stage, _)| *stage == span)
            && source.typed.casts[id].is_some()
        {
            let cast = source.typed.casts[id].as_ref().expect("payload cast");
            let (ty, kind) = self.cast_adapter(source, id, cast, value);
            let namespace = self.namespace(&source.home);
            self.store.push_node(hir::Node {
                namespace,
                span: site,
                ty,
                kind,
            })
        } else {
            value
        }
    }

    /// The operands past a spot list apply to the bound result: the bound
    /// call is a node of its own, a function, and the stage's node applies
    /// it to the operands as a call with one spot each.
    fn applied(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        span: crate::token::Span,
        call: hir::Kind,
        applied: &[(Type, crate::ast::ExprId)],
        operator_result: Option<&Type>,
    ) -> hir::Kind {
        let function = operator_result.cloned().unwrap_or_else(|| {
            let id = source
                .module
                .expressions
                .iter()
                .position(|expression| expression.span == span)
                .expect("stage expression");
            let result = source
                .typed
                .expr(crate::ast::ExprId(id))
                .expect("stage type")
                .clone();
            applied.iter().rev().fold(result, |result, (ty, _)| {
                Type::function(ty.clone(), result)
            })
        });
        let callee = self.source_node(source, span, &function, call);
        scope.receiving_calls.borrow_mut().insert(span, callee);
        let slots = applied
            .iter()
            .map(|(ty, _)| {
                let ty = self.source_ty(source, ty);
                self.store.push_slot(hir::Slot {
                    ty,
                    parameters: Vec::new(),
                    hidden: Vec::new(),
                    definition: None,
                    name: None,
                })
            })
            .collect();
        let supplies = applied
            .iter()
            .enumerate()
            .map(|(spot, (_, id))| hir::Supply {
                spot,
                value: scope.expression(*id),
                element: false,
            })
            .collect();
        hir::Kind::Call {
            callee,
            slots,
            supplies,
            defaults: Vec::new(),
            open: Vec::new(),
        }
    }

    fn constructor_call(
        &mut self,
        source: &Source<'_>,
        span: crate::token::Span,
        callee: usize,
        bound: &crate::typed::Bound,
    ) -> usize {
        let Some(fields) =
            source.typed.constructor_fields.get(&(span.start, span.end))
        else {
            return callee;
        };
        let original = self.store.tables().nodes[callee].clone();
        let hir::Kind::Constructor {
            meaning,
            constructor,
            ..
        } = original.kind
        else {
            return callee;
        };
        let mut result = original.ty;
        while let hir::Type::Function { result: next, .. } = result {
            result = *next;
        }
        let signature =
            bound
                .spots
                .iter()
                .rev()
                .fold(result, |result, (_, parameter)| hir::Type::Function {
                    parameter: alloc::boxed::Box::new(
                        self.source_ty(source, parameter),
                    ),
                    result: alloc::boxed::Box::new(result),
                });
        // The callee node is this call's own: it takes the fields in
        // place rather than leaving an unused copy beside it.
        *self.store.node_mut(callee) = hir::Node {
            ty: signature,
            kind: hir::Kind::Constructor {
                meaning,
                constructor,
                fields: fields.clone(),
            },
            ..original
        };
        callee
    }
}
