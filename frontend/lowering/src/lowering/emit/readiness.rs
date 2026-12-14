//! Checking that a source's aliases, selections, defaults and tests
//! are ready for emission.
use super::super::{
    Contribution, DefinitionInput, Index, Origin, Readiness, Source, Vec,
};

impl Index {
    fn replay_ready(
        &self,
        source: &Source<'_>,
        recorded: &crate::typed::DeclaredExpression,
        earlier: &[crate::token::Span],
        ready: &Readiness<'_, '_>,
    ) -> bool {
        let Some(instance) = self.recorded_source(source, recorded) else {
            return false;
        };
        let (inputs, contribution) = self.replay_plan(&instance);
        self.source_ready(&instance, &inputs, earlier, &contribution, ready)
    }

    fn selected_ready(
        &self,
        source: &Source<'_>,
        selected: &crate::typed::Selected,
        planned: &alloc::collections::BTreeSet<(Origin, crate::token::Span)>,
        own: &[DefinitionInput],
    ) -> bool {
        let crate::typed::Selected::Value { origin, site } = selected else {
            return true;
        };
        let home = super::super::home_origin(&source.home, origin);
        self.definitions.contains_key(&(home.clone(), *site))
            || planned.contains(&(home.clone(), *site))
            || home == source.home
                && own.iter().any(|input| input.site == *site)
    }

    pub(super) fn source_ready(
        &self,
        source: &Source<'_>,
        own: &[DefinitionInput],
        earlier: &[crate::token::Span],
        contribution: &Contribution,
        ready: &Readiness<'_, '_>,
    ) -> bool {
        if !self.aliases_ready(source, contribution, ready.owned, earlier) {
            return false;
        }
        let nodes = &contribution.nodes;
        let typed = &source.typed;
        if !self.selections_ready(source, ready.definitions, own, Some(nodes)) {
            return false;
        }
        for (value, place, earlier) in
            Self::executable_defaults(source, contribution)
        {
            if !self.default_ready(source, value, place, own, &earlier, ready) {
                return false;
            }
        }
        for test in &typed.tests {
            let Some(recorded) = &test.expression else {
                continue;
            };
            if self.emitted.iter().any(|(home, roots)| {
                *home == recorded.origin && roots.contains(&recorded.value)
            }) {
                continue;
            }
            let Some(index) = ready.sources.iter().position(|candidate| {
                candidate.home == recorded.origin
                    && candidate.roots.contains(&recorded.value)
            }) else {
                return false;
            };
            let assigned = &ready.contributions[index];
            // Every assigned source is checked by the outer prepare loop. Do
            // not recursively replay its complete frozen snapshot as a default.
            if !assigned.nodes.expressions.contains(&test.value.0)
                || !assigned.owned.contains(&test.self_site)
                || !self.aliases_ready(
                    &ready.sources[index],
                    assigned,
                    ready.owned,
                    &[],
                )
            {
                return false;
            }
        }
        true
    }

    fn selections_ready(
        &self,
        source: &Source<'_>,
        planned: &alloc::collections::BTreeSet<(Origin, crate::token::Span)>,
        own: &[DefinitionInput],
        nodes: Option<&crate::infer::SourceNodes>,
    ) -> bool {
        let typed = &source.typed;
        // name() directly lowers lexical locals; call_expression() normally
        // uses its callee node. Neither consumes the redundant selection here.
        let unused: alloc::collections::BTreeSet<_> = source
            .module
            .expressions
            .iter()
            .enumerate()
            .filter(|(index, expr)| match &expr.kind {
                crate::ast::ExprKind::Name(_)
                | crate::ast::ExprKind::Instance { .. } => matches!(
                    source.resolved.expr(crate::ast::ExprId(*index)),
                    Some(crate::resolve::Target::Local { .. })
                ),
                crate::ast::ExprKind::Call { .. } => !typed
                    .conversions
                    .contains_key(&(expr.span.start, expr.span.end)),
                _ => false,
            })
            .map(|(_, expr)| (expr.span.start, expr.span.end))
            .collect();
        let selections = typed
            .selected
            .iter()
            .filter(|(site, _)| {
                !unused.contains(site)
                    && nodes.is_none_or(|nodes| nodes.sites.contains(site))
            })
            .map(|(_, selected)| selected)
            .chain(
                typed
                    .roots
                    .iter()
                    .filter(|(site, _)| {
                        nodes.is_none_or(|nodes| nodes.sites.contains(site))
                    })
                    .map(|(_, root)| &root.selected),
            )
            .chain(
                typed
                    .accesses
                    .iter()
                    .filter(|(site, _)| {
                        nodes.is_none_or(|nodes| nodes.sites.contains(site))
                    })
                    .flat_map(|(_, accesses)| accesses)
                    .map(|access| &access.selected),
            )
            .chain(
                typed
                    .casts
                    .iter()
                    .enumerate()
                    .filter(|(id, _)| {
                        nodes.is_none_or(|nodes| nodes.expressions.contains(id))
                    })
                    .filter_map(|(_, cast)| cast.as_ref())
                    .filter_map(|cast| {
                        cast.operation.as_ref().map(|op| &op.selected)
                    }),
            )
            .chain(
                typed
                    .pattern_equals
                    .iter()
                    .filter(|(id, _)| {
                        nodes.is_none_or(|nodes| nodes.patterns.contains(id))
                    })
                    .map(|(_, op)| &op.selected),
            )
            .chain(
                typed
                    .dispatch
                    .iter()
                    .flat_map(|d| d.rows.iter().map(|r| &r.selected)),
            );
        if selections
            .into_iter()
            .any(|s| !self.selected_ready(source, s, planned, own))
        {
            return false;
        }
        true
    }

    fn default_ready(
        &self,
        source: &Source<'_>,
        value: &crate::typed::DefaultValue,
        (span, spot): (crate::token::Span, usize),
        own: &[DefinitionInput],
        earlier: &[crate::token::Span],
        ready: &Readiness<'_, '_>,
    ) -> bool {
        use crate::typed::DefaultValue;
        match value {
            DefaultValue::Prepared { selected, .. } => {
                self.selected_ready(source, selected, ready.definitions, own)
            }
            DefaultValue::Record { fields, .. } => {
                fields.iter().enumerate().all(|(spot, (_, _, value))| {
                    let earlier: Vec<_> = fields
                        .iter()
                        .take(spot)
                        .map(|(site, _, _)| *site)
                        .collect();
                    self.default_ready(
                        source,
                        value,
                        (span, spot),
                        own,
                        &earlier,
                        ready,
                    )
                })
            }
            DefaultValue::Array { element, .. } => {
                self.default_ready(source, element, (span, 0), own, &[], ready)
            }
            DefaultValue::Expression(recorded) => {
                self.replay_ready(source, recorded, earlier, ready)
            }
            DefaultValue::Declared { .. } => source
                .typed
                .default_instances
                .get(&(span.start, span.end, spot))
                .is_some_and(|recorded| {
                    self.replay_ready(source, recorded, earlier, ready)
                }),
            DefaultValue::Type(_) => true,
        }
    }
}
