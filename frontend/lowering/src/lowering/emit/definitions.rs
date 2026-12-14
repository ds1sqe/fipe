//! The bindings and constructor groups a source defines
//! and their definitions in the emitted unit.
use super::super::{
    hir, pattern_names, Body, DefinitionInput, Index, Scope, Source, String,
    Vec,
};

impl Index {
    pub(in super::super) fn definition_inputs(
        &self,
        source: &Source<'_>,
    ) -> Vec<DefinitionInput> {
        use crate::ast::{Entry, ExprKind, ImplMember, ItemKind};
        let mut inputs = Vec::new();
        for entry in &source.module.entries {
            match entry {
                Entry::Line(id) => {
                    let ExprKind::Bind { pattern, value, .. } =
                        source.module.expressions[id.0].kind
                    else {
                        continue;
                    };
                    if source.typed.expr(value).is_none() {
                        continue;
                    }
                    let mut names = Vec::new();
                    pattern_names(&source.module, pattern, &mut names);
                    let fill = matches!(
                        source.module.patterns[pattern.0].kind,
                        crate::ast::PatternKind::Name(_)
                    );
                    for name in names {
                        if self.scope_has(source, name.span, &[]) {
                            inputs.push(DefinitionInput {
                                site: name.span,
                                body_span: name.span,
                                label: name.segments.join("."),
                                expression: Some(value),
                                arms: Vec::new(),
                                fill,
                            });
                        }
                    }
                }
                Entry::Item(item) => {
                    let ItemKind::Impl { members, .. } = &item.kind else {
                        continue;
                    };
                    let mut arms = Vec::new();
                    for member in members {
                        match member {
                            ImplMember::Named {
                                name,
                                value: Some(value),
                                ..
                            } if source.typed.expr(*value).is_some() => inputs
                                .push(DefinitionInput {
                                    site: name.span,
                                    body_span: name.span,
                                    label: name.segments.join("."),
                                    expression: Some(*value),
                                    arms: Vec::new(),
                                    fill: true,
                                }),
                            ImplMember::Constructor { arm, .. } => {
                                arms.push(arm.clone());
                            }
                            ImplMember::Named { .. } => (),
                        }
                    }
                    if let Some(first) = arms.first() {
                        if !self
                            .definitions
                            .contains_key(&(source.home.clone(), first.span))
                            && arms
                                .iter()
                                .all(|a| source.typed.expr(a.body).is_some())
                            && source.typed.schemes.contains_key(&(
                                first.span.start,
                                first.span.end,
                            ))
                        {
                            inputs.push(DefinitionInput {
                                site: first.span,
                                body_span: item.span,
                                label: String::from("Self"),
                                expression: None,
                                arms,
                                fill: true,
                            });
                        }
                    }
                }
            }
        }
        inputs
    }

    pub(in super::super) fn emit_definitions(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        inputs: Vec<DefinitionInput>,
    ) -> Vec<Body> {
        let mut bodies = Vec::new();
        for input in inputs {
            // Plans precede emission of every source. An earlier source may
            // already have emitted this constructor, as in the original pass.
            if input.expression.is_none()
                && self
                    .definitions
                    .contains_key(&(source.home.clone(), input.site))
            {
                continue;
            }

            let body = input.expression.map_or_else(
                || {
                    let scheme = &source.typed.schemes
                        [&(input.site.start, input.site.end)];
                    self.source_node(
                        source,
                        input.body_span,
                        &scheme.ty,
                        hir::Kind::Block(Vec::new()),
                    )
                },
                |value| scope.expression(value),
            );
            let definition =
                self.definition(source, scope, input.site, input.label, body);
            if input.fill {
                bodies.push(Body {
                    definition,
                    expression: input.expression,
                    arms: input.arms,
                });
            }
        }
        bodies
    }

    pub(in super::super) fn definition(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        site: crate::token::Span,
        label: String,
        body: usize,
    ) -> usize {
        let key = (source.home.clone(), site);
        if let Some(index) = self.definitions.get(&key) {
            return *index;
        }
        let slot = scope.slots[&site];
        let signature = self.store.tables().slots[slot].clone();
        let namespace = self.namespace(&source.home);
        let index = self.store.push_definition(hir::Definition {
            derived_default: false,
            namespace,
            label,
            span: site,
            parameters: signature.parameters,
            hidden: signature.hidden,
            ty: signature.ty,
            body,
            slot,
        });
        self.store.slot_mut(slot).definition = Some(index);
        self.store.insert_slot(key.clone(), slot);
        self.definitions.insert(key, index);
        index
    }

    fn scope_has(
        &self,
        source: &Source<'_>,
        site: crate::token::Span,
        earlier: &[crate::token::Span],
    ) -> bool {
        (self.home.as_ref() == Some(&source.home)
            && self.store.visible().contains_key(&site))
            || source.typed.schemes.contains_key(&(site.start, site.end))
            || earlier.contains(&site)
    }
}
