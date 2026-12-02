use super::{form, hir, Index, Origin, Rc, Scope, Source, Type, Vec};
use crate::typed::lowering::ConversionMode as C;

/// A literal's form; a fraction the checker read as an integer is handed
/// over as that integer.
fn literal_form(
    source: &Source<'_>,
    id: crate::ast::ExprId,
    literal: &crate::ast::Literal,
) -> hir::Form {
    let integer = source.typed.expr(id).is_some_and(|ty| {
        matches!(crate::limits::meanings::meaning(ty), Type::Named { name, .. }
            if name.origin == Origin::Prelude && name.name == "Integer")
    });
    let whole = match literal {
        crate::ast::Literal::Float(text) if integer => {
            crate::token::Magnitude::whole_of_fraction(text)
        }
        _ => None,
    };
    whole.map_or_else(
        || form(literal),
        |(negative, magnitude)| hir::Form::Whole {
            negative,
            digits: alloc::format!("{magnitude}").len(),
            magnitude,
            radix: 10,
        },
    )
}

impl Index {
    /// A bracket at a place whose type claims `Sequence` by a program's
    /// member: the array, handed to that `sequence`.
    fn written_sequence(
        &mut self,
        source: &Source<'_>,
        span: crate::token::Span,
        array: hir::Kind,
    ) -> hir::Kind {
        let callee = self.chosen(source, span, None);
        let Type::Function { parameter, .. } =
            &source.typed.callee_types[&(span.start, span.end)]
        else {
            unreachable!("a sequence member takes the array")
        };
        let value = self.source_node(source, span, parameter, array);
        let ty = self.source_ty(source, parameter);
        let slot = self.store.push_slot(hir::Slot {
            ty,
            parameters: Vec::new(),
            hidden: Vec::new(),
            definition: None,
            name: None,
        });
        hir::Kind::Call {
            callee,
            slots: alloc::vec![slot],
            supplies: alloc::vec![hir::Supply {
                spot: 0,
                value,
                element: false,
            }],
            defaults: Vec::new(),
            open: Vec::new(),
        }
    }

    pub(super) fn expression(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        id: crate::ast::ExprId,
    ) -> hir::Kind {
        use crate::ast::ExprKind as E;
        let expression = &source.module.expressions[id.0];
        let span = expression.span;
        let site = (span.start, span.end);
        match &expression.kind {
            E::Literal(literal) => {
                let reader = source
                    .typed
                    .selected
                    .contains_key(&site)
                    .then(|| self.chosen(source, span, None));
                hir::Kind::Literal {
                    form: literal_form(source, id, literal),
                    reader,
                }
            }
            E::Word(text) | E::Path(text) => hir::Kind::Literal {
                form: hir::Form::Text(text.clone()),
                reader: None,
            },
            E::Group(parts) | E::Block(parts) => {
                self.sequence(source, scope, parts)
            }
            E::Tuple(parts) => hir::Kind::Tuple(
                parts.iter().map(|id| scope.expression(*id)).collect(),
            ),
            E::List(parts) => self.list_expression(source, scope, span, parts),
            E::Bind { pattern, value, .. } => hir::Kind::Bind {
                pattern: self.pattern(source, scope, *pattern),
                value: scope.expression(*value),
            },
            E::If { .. } => self.conditional(source, scope, id),
            E::Arms(arms) => self.function(source, scope, arms),
            E::With { .. } => self.with(source, scope, id),
            E::Selector(_) => self.selector(source, scope, id),
            E::Name(name)
                if source.resolved.expr(id)
                    == Some(&crate::resolve::Target::Word) =>
            {
                hir::Kind::Literal {
                    form: hir::Form::Text(name.segments.join(".")),
                    reader: None,
                }
            }
            E::Name(_) | E::Instance { .. } => self.name(source, scope, id),
            E::Call {
                callee, arguments, ..
            } => self.call_expression(source, scope, span, *callee, arguments),
            E::Not { .. } | E::Binary { .. } => {
                self.operator(source, scope, id)
            }
            E::Field { value, .. } => {
                let receiver = scope.expression(*value);
                if let Some(steps) = source.typed.accesses.get(&site) {
                    if let Some(kind) = self.member_steps(
                        source,
                        scope,
                        scope.expression(id),
                        span,
                        steps,
                        receiver,
                    ) {
                        return kind;
                    }
                }
                scope.receivers.borrow_mut().insert(span, receiver);
                if let Some(bound) = source.typed.bound.get(&site) {
                    let callee = self.chosen(source, span, Some(receiver));
                    self.call(
                        source,
                        scope,
                        span,
                        callee,
                        bound,
                        Some(receiver),
                    )
                } else {
                    self.chosen_kind(
                        source,
                        scope.expression(id),
                        span,
                        Some(receiver),
                    )
                }
            }
            E::Pipe { .. } => self.pipe(source, scope, id),
            E::Outcome { .. } => self.outcome(source, scope, id),
            E::Record { .. } => {
                let callee = self.chosen(source, span, None);
                self.call(
                    source,
                    scope,
                    span,
                    callee,
                    &source.typed.bound[&site],
                    None,
                )
            }
        }
    }

    fn list_expression(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        span: crate::token::Span,
        parts: &[crate::ast::ExprId],
    ) -> hir::Kind {
        let site = (span.start, span.end);
        let array = hir::Kind::Array(
            parts.iter().map(|id| scope.expression(*id)).collect(),
        );
        match source.typed.selected.get(&site) {
            None
            | Some(crate::typed::Selected::Declared {
                origin: Origin::Prelude,
                ..
            }) => array,
            Some(_) => self.written_sequence(source, span, array),
        }
    }

    fn call_expression(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        span: crate::token::Span,
        callee: crate::ast::ExprId,
        arguments: &[crate::ast::Argument],
    ) -> hir::Kind {
        let site = (span.start, span.end);

        if let Some(phase) =
            crate::resolve::timing(source.resolved.expr(callee))
        {
            let [crate::ast::Argument {
                kind: crate::ast::ArgumentKind::Positional(value),
                ..
            }] = arguments
            else {
                unreachable!("checked timing operand")
            };
            return hir::Kind::Timing {
                phase: if phase == crate::typed::Phase::Compile {
                    hir::Phase::Compile
                } else {
                    hir::Phase::Init
                },
                value: scope.expression(*value),
            };
        }
        let callee = if source.typed.conversions.contains_key(&site) {
            self.chosen(source, span, None)
        } else {
            scope.expression(callee)
        };
        self.call(
            source,
            scope,
            span,
            callee,
            &source.typed.bound[&site],
            None,
        )
    }

    pub(super) fn name(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        id: crate::ast::ExprId,
    ) -> hir::Kind {
        use crate::ast::ExprKind as E;
        let expression = &source.module.expressions[id.0];
        let span = expression.span;
        let site = (span.start, span.end);
        match &expression.kind {
            E::Name(_) | E::Instance { .. } => {
                if let Some(kind) = self.member_name(source, scope, id) {
                    return kind;
                }
                if let Some(crate::resolve::Target::Local { site: binding }) =
                    source.resolved.expr(id)
                {
                    let slot = scope.slots[binding];
                    let (definition, count) = {
                        let tables = self.store.tables();
                        let signature = &tables.slots[slot];
                        (signature.definition, signature.hidden.len())
                    };
                    let arguments = source
                        .typed
                        .meaning_arguments
                        .get(&site)
                        .map_or(&[][..], Vec::as_slice);
                    let meanings = (0..count)
                        .map(|position| {
                            let position = {
                                let tables = self.store.tables();
                                let signature = &tables.slots[slot];
                                let hidden = signature.hidden[position];
                                signature
                                    .parameters
                                    .iter()
                                    .position(|parameter| *parameter == hidden)
                                    .expect("hidden parameter")
                            };
                            self.source_ty(source, &arguments[position])
                        })
                        .collect();
                    let kind = if let Some(index) = definition {
                        hir::Kind::Definition { index, meanings }
                    } else {
                        hir::Kind::Local { slot, meanings }
                    };
                    let target = definition.map_or(
                        hir::InstantiationTarget::Slot(slot),
                        hir::InstantiationTarget::Definition,
                    );
                    let evidence =
                        self.instantiation(source, target, arguments);
                    if let Some(bound) =
                        source.typed.bound.get(&site).filter(|bound| {
                            !bound.defaults.is_empty()
                                || !bound.supplies.is_empty()
                        })
                    {
                        let callee = self.instantiated_node(
                            source,
                            span,
                            &source.typed.callee_types[&site],
                            kind,
                            evidence,
                        );
                        return self
                            .call(source, scope, span, callee, bound, None);
                    }
                    self.record_instantiation(scope.expression(id), evidence);
                    return kind;
                }
                if let Some(bound) = source.typed.bound.get(&site) {
                    let chosen = self.chosen(source, span, None);
                    self.call(source, scope, span, chosen, bound, None)
                } else {
                    self.chosen_kind(source, scope.expression(id), span, None)
                }
            }
            _ => unreachable!("name expression"),
        }
    }

    fn member_name(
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

    fn member_steps(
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
                    kind: crate::typed::lowering::Derived::Default,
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
                let origin = super::home_origin(&source.home, origin);
                let index =
                    self.definitions.iter().find_map(|((home, _), index)| {
                        (*home == origin
                            && self.store.tables().definitions[*index].label
                                == *name)
                            .then_some(*index)
                    });
                let Some(index) = index else {
                    let module = super::owner(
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

    pub(super) fn selector(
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

    pub(super) fn operator(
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

    pub(super) fn pipe(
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

    pub(super) fn outcome(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        id: crate::ast::ExprId,
    ) -> hir::Kind {
        use crate::ast::ExprKind as E;
        let expression = &source.module.expressions[id.0];
        let ty = source.typed.expr(id).expect("checked expression");
        match &expression.kind {
            E::Outcome { good, payload } => {
                let hir::Type::Meaning { index: meaning, .. } =
                    self.source_ty(source, ty)
                else {
                    unreachable!("outcome meaning")
                };
                let label =
                    if self.store.tables().meanings[meaning].label == "Maybe" {
                        if *good {
                            "Just"
                        } else {
                            "Nothing"
                        }
                    } else if *good {
                        "Ok"
                    } else {
                        "Err"
                    };
                let constructor = self.constructor_index(meaning, label);
                let fields = if let Some(payload) = payload {
                    alloc::vec![scope.expression(*payload)]
                } else if self.store.tables().meanings[meaning].constructors
                    [constructor]
                    .fields
                    .is_empty()
                {
                    Vec::new()
                } else {
                    alloc::vec![self.source_node(
                        source,
                        expression.span,
                        &Type::Unit,
                        hir::Kind::Literal {
                            form: hir::Form::Unit,
                            reader: None
                        }
                    )]
                };
                hir::Kind::Construct {
                    meaning,
                    constructor,
                    fields,
                }
            }
            _ => unreachable!("outcome expression"),
        }
    }

    pub(super) fn with(
        &self,
        source: &Source<'_>,
        scope: &Scope,
        id: crate::ast::ExprId,
    ) -> hir::Kind {
        use crate::ast::ExprKind as E;
        let expression = &source.module.expressions[id.0];
        match &expression.kind {
            E::With { key, value, body } => {
                let label = key.segments.join(".");
                let existing = self
                    .store
                    .tables()
                    .keys
                    .iter()
                    .position(|key| key == &label);
                let key =
                    existing.unwrap_or_else(|| self.store.push_key(label));
                hir::Kind::With {
                    key,
                    value: scope.expression(*value),
                    body: scope.expression(*body),
                }
            }
            _ => unreachable!("with expression"),
        }
    }

    pub(super) fn conditional(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        id: crate::ast::ExprId,
    ) -> hir::Kind {
        use crate::ast::ExprKind as E;
        let expression = &source.module.expressions[id.0];
        let span = expression.span;
        match &expression.kind {
            E::If {
                condition,
                then_body,
                else_body,
            } => {
                let else_body = else_body.map_or_else(
                    || {
                        self.source_node(
                            source,
                            span,
                            &Type::Unit,
                            hir::Kind::Literal {
                                form: hir::Form::Unit,
                                reader: None,
                            },
                        )
                    },
                    |id| scope.expression(id),
                );
                hir::Kind::If {
                    condition: scope.expression(*condition),
                    then_body: scope.expression(*then_body),
                    else_body,
                }
            }
            _ => unreachable!("conditional expression"),
        }
    }

    pub(super) fn function(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        arms: &[crate::ast::Arm],
    ) -> hir::Kind {
        let arms = arms
            .iter()
            .map(|arm| hir::Arm {
                span: arm.span,
                patterns: arm
                    .patterns
                    .iter()
                    .map(|pattern| self.pattern(source, scope, *pattern))
                    .collect(),
                guard: arm.guard.map(|guard| scope.expression(guard)),
                body: scope.expression(arm.body),
            })
            .collect();
        hir::Kind::Function {
            parameters: Vec::new(),
            hidden: Vec::new(),
            captures: Vec::new(),
            arms,
        }
    }

    pub(super) fn boolean(
        &mut self,
        source: &Source<'_>,
        span: crate::token::Span,
        value: bool,
    ) -> usize {
        let ty = Type::named(Origin::Prelude, "Bool", Vec::new());
        let hir::Type::Meaning { index: meaning, .. } =
            self.source_ty(source, &ty)
        else {
            unreachable!()
        };
        let constructor = self
            .constructor_index(meaning, if value { "True" } else { "False" });
        self.source_node(
            source,
            span,
            &ty,
            hir::Kind::Construct {
                meaning,
                constructor,
                fields: Vec::new(),
            },
        )
    }

    /// The chosen callable's operation, for an expression that is that
    /// callable itself: its own node holds it, with no copy beside.
    pub(super) fn chosen_kind(
        &mut self,
        source: &Source<'_>,
        target_node: usize,
        span: crate::token::Span,
        receiver: Option<usize>,
    ) -> hir::Kind {
        let site = (span.start, span.end);
        if source.typed.derived_defaults.contains_key(&site)
            || source.typed.conversions.contains_key(&site)
        {
            let node = self.chosen(source, span, receiver);
            let tables = self.store.tables();
            let scanned =
                self.instantiation_meter.as_ref().map_or(Ok(()), |meter| {
                    meter.work(
                        u64::try_from(tables.instantiations.len())
                            .unwrap_or(u64::MAX),
                    )
                });
            let evidence = if scanned.is_ok() {
                tables
                    .instantiations
                    .iter()
                    .find(|record| record.node == node)
                    .map(|record| (record.target, Rc::clone(&record.bindings)))
            } else {
                None
            };
            let kind = tables.nodes[node].kind.clone();
            drop(tables);
            self.record_instantiation(target_node, evidence);
            return kind;
        }
        let (kind, evidence) = self.selected_kind(
            source,
            source
                .typed
                .selected
                .get(&site)
                .expect("checked callable selection"),
            source
                .typed
                .meaning_arguments
                .get(&site)
                .map_or(&[], Vec::as_slice),
            &source.typed.callee_types[&site],
            receiver,
        );
        self.record_instantiation(target_node, evidence);
        kind
    }

    pub(super) fn chosen(
        &mut self,
        source: &Source<'_>,
        span: crate::token::Span,
        receiver: Option<usize>,
    ) -> usize {
        let site = (span.start, span.end);
        if let Some(value) = source.typed.derived_defaults.get(&site) {
            return self.default_node(source, span, value, &[], 0, false);
        }

        let conversion = source.typed.conversions.get(&site);
        let limited = conversion.is_some_and(|conversion| {
            matches!(conversion.mode, C::Check | C::TryCheck)
        });
        let callee = (!limited).then(|| {
            self.selected(
                source,
                span,
                source
                    .typed
                    .selected
                    .get(&site)
                    .expect("checked callable selection"),
                source
                    .typed
                    .meaning_arguments
                    .get(&site)
                    .map_or(&[], Vec::as_slice),
                &source.typed.callee_types[&site],
                receiver,
            )
        });
        conversion.map_or_else(
            || callee.expect("ordinary callable"),
            |conversion| {
                let from = self.source_ty(source, &conversion.from);
                let to = self.source_ty(source, &conversion.to);
                let parameter = self.source_predicate(
                    source,
                    &conversion.parameter,
                    &mut Vec::new(),
                );
                let target = self.source_predicate(
                    source,
                    &conversion.to,
                    &mut Vec::new(),
                );
                let kind = hir::Kind::Convert {
                    callee,
                    mode: conversion.mode,
                    from,
                    to,
                    parameter,
                    target,
                };
                self.source_node(
                    source,
                    span,
                    &Type::function(
                        conversion.from.clone(),
                        conversion.result.clone(),
                    ),
                    kind,
                )
            },
        )
    }
}
