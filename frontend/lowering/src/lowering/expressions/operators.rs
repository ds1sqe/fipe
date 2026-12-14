//! Lowering operators, including ordering and inequality,
//! and applying pipe stages.
use super::super::{hir, Index, Origin, Scope, Source, Type, Vec};

impl Index {
    fn generic_operator_call(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        operator: crate::token::Span,
        value: crate::ast::ExprId,
        kind: &crate::ast::ExprKind,
    ) -> hir::Kind {
        use crate::ast::ExprKind as E;
        let site = (operator.start, operator.end);
        let receiver = scope.expression(value);
        let bound = &source.typed.bound[&site];
        let mut result = &source.typed.callee_types[&site];
        for _ in &bound.spots {
            let Type::Function { result: next, .. } = result else {
                unreachable!("synthetic operator formal")
            };
            result = next;
        }
        let right = if let E::Binary { right, .. } = *kind {
            Some(right)
        } else {
            None
        };
        let read_type = right.map_or_else(
            || result.clone(),
            |_| Type::function(bound.spots[0].1.clone(), result.clone()),
        );
        let callee = self.selected(
            source,
            operator,
            &source.typed.selected[&site],
            source
                .typed
                .meaning_arguments
                .get(&site)
                .map_or(&[], Vec::as_slice),
            &read_type,
            Some(receiver),
        );
        if let Some(right) = right {
            let applied = crate::typed::Bound {
                spots: alloc::vec![bound.spots[0].clone()],
                supplies: alloc::vec![(
                    0,
                    crate::typed::Supply::Expression(right)
                )],
                ..crate::typed::Bound::default()
            };
            self.call(source, scope, operator, callee, &applied, None)
        } else {
            self.store.tables().nodes[callee].kind.clone()
        }
    }

    pub(in super::super) fn operator(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        id: crate::ast::ExprId,
    ) -> hir::Kind {
        use crate::ast::ExprKind as E;
        let expression = &source.module.expressions[id.0];
        let span = expression.span;
        let ty = source.typed.expr(id).expect("checked expression");
        match &expression.kind {
            E::Not { operator, value }
            | E::Binary {
                operator,
                left: value,
                ..
            } => {
                let site = (operator.start, operator.end);
                let generic =
                    matches!(
                        source.typed.selected.get(&site),
                        Some(crate::typed::Selected::Member { .. })
                    ) && !source.typed.derived_defaults.contains_key(&site)
                        && !source.typed.conversions.contains_key(&site);
                let call = if generic {
                    self.generic_operator_call(
                        source,
                        scope,
                        *operator,
                        *value,
                        &expression.kind,
                    )
                } else {
                    let callee = self.chosen(
                        source,
                        *operator,
                        Some(scope.expression(*value)),
                    );
                    self.call(
                        source,
                        scope,
                        *operator,
                        callee,
                        &source.typed.bound[&(operator.start, operator.end)],
                        Some(scope.expression(*value)),
                    )
                };
                if let E::Binary { op, .. } = expression.kind {
                    use crate::ast::BinaryOp;
                    let labels: &[&str] = match op {
                        BinaryOp::Less => &["Less"],
                        BinaryOp::LessEqual => &["Less", "Equal"],
                        BinaryOp::Greater => &["Greater"],
                        BinaryOp::GreaterEqual => &["Greater", "Equal"],
                        _ => &[],
                    };
                    if !labels.is_empty() {
                        let ordering = Type::named(
                            Origin::Prelude,
                            "Ordering",
                            Vec::new(),
                        );
                        let hir::Type::Meaning { index, .. } =
                            self.source_ty(source, &ordering)
                        else {
                            unreachable!()
                        };
                        let accepted = labels
                            .iter()
                            .map(|label| self.constructor_index(index, label))
                            .collect();
                        let value =
                            self.source_node(source, span, &ordering, call);
                        return hir::Kind::Ordering { value, accepted };
                    }
                    if op == BinaryOp::NotEqual {
                        let condition =
                            self.source_node(source, span, ty, call);
                        let then_body = self.boolean(source, span, false);
                        let else_body = self.boolean(source, span, true);
                        return hir::Kind::If {
                            condition,
                            then_body,
                            else_body,
                        };
                    }
                }
                call
            }
            _ => unreachable!("operator expression"),
        }
    }

    pub(in super::super) fn pipe(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        id: crate::ast::ExprId,
    ) -> hir::Kind {
        use crate::ast::{ExprKind as E, PipeOp};
        let expression = &source.module.expressions[id.0];
        match &expression.kind {
            E::Pipe {
                op,
                operator,
                left,
                right,
            } => {
                let stage = *right;
                let stage_span = source.module.expressions[right.0].span;
                let stage_site = (stage_span.start, stage_span.end);
                let left = scope.expression(*left);
                let right = scope.expression(*right);
                let site = (operator.start, operator.end);
                match op {
                    PipeOp::Plain
                        if !source.module.expressions[stage.0]
                            .kind
                            .supplies_piped_value() =>
                    {
                        self.applied_stage(source, stage, left, right)
                    }
                    PipeOp::Plain => hir::Kind::Pipe { left, stage: right },
                    PipeOp::Good | PipeOp::Bad => hir::Kind::Marked {
                        good: *op == PipeOp::Good,
                        left,
                        stage: right,
                        rebuild: source.typed.rebuilds[&stage_site],
                    },
                    PipeOp::Or => hir::Kind::Or {
                        mode: source.typed.modes[&site],
                        left,
                        right,
                    },
                    PipeOp::And => hir::Kind::And {
                        mode: source.typed.modes[&site],
                        rebuild: source
                            .typed
                            .rebuilds
                            .get(&stage_site)
                            .copied(),
                        left,
                        right,
                    },
                }
            }
            _ => unreachable!("pipe expression"),
        }
    }

    /// A stage that is a function value, applied to the piped value:
    /// a call of the stage's node with the input as its one spot.
    fn applied_stage(
        &mut self,
        source: &Source<'_>,
        stage: crate::ast::ExprId,
        input: usize,
        function: usize,
    ) -> hir::Kind {
        let Some(Type::Function { parameter, .. }) = source.typed.expr(stage)
        else {
            unreachable!("a stage of a function type")
        };
        let ty = self.source_ty(source, parameter);
        let slot = self.store.push_slot(hir::Slot {
            ty,
            parameters: Vec::new(),
            hidden: Vec::new(),
            definition: None,
            name: None,
        });
        hir::Kind::Call {
            callee: function,
            slots: alloc::vec![slot],
            supplies: alloc::vec![hir::Supply {
                spot: 0,
                value: input,
                element: false,
            }],
            defaults: Vec::new(),
            open: Vec::new(),
        }
    }
}
