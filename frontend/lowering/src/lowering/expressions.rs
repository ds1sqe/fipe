//! Lowering expressions to node kinds, including names, blocks, calls
//! and the callable a site chose.
mod members;
mod operators;

use super::{form, hir, Index, Origin, Rc, Scope, Source, Type, Vec};
use crate::hir::ConversionMode as C;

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

    pub(super) fn sequence(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        lines: &[crate::ast::ExprId],
    ) -> hir::Kind {
        let mut parts = Vec::new();
        for (index, id) in lines.iter().enumerate() {
            if let crate::ast::ExprKind::Bind { pattern, value, .. } =
                source.module.expressions[id.0].kind
            {
                let span = source.module.patterns[pattern.0].span;
                let site = (span.start, span.end);
                if let Some(rebuild) = source.typed.rebuilds.get(&site) {
                    let remainder =
                        self.sequence(source, scope, &lines[index + 1..]);
                    let hir::Kind::Block(tail) = &remainder else {
                        unreachable!("sequence is a block")
                    };
                    let ty = tail.last().map_or(hir::Type::Unit, |node| {
                        self.store.tables().nodes[*node].ty.clone()
                    });
                    let body =
                        self.source_node(source, span, &Type::Unit, remainder);
                    self.store.node_mut(body).ty = ty;
                    let pattern = self.pattern(source, scope, pattern);
                    let kind = hir::Kind::Lift {
                        pattern,
                        value: scope.expression(value),
                        body,
                        rebuild: *rebuild,
                    };
                    let ty = &source.typed.rebuild_types[&site];
                    parts.push(self.source_node(source, span, ty, kind));
                    break;
                }
            }
            parts.push(scope.expression(*id));
        }
        hir::Kind::Block(parts)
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
