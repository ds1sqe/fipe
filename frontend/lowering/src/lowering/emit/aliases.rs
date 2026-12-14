//! The local bindings an emitted contribution reads
//! and the slots they resolve to.
use super::super::{Contribution, Index, Origin, Scope, Source, Vec};

impl Index {
    /// A replay may capture a binding from an earlier accepted line. Its
    /// global site must still belong to that registered line and name the
    /// same published slot; foreign declaration syntax never uses this path.
    fn prior_line_alias(
        &self,
        source: &Source<'_>,
        contribution: &Contribution,
        site: crate::token::Span,
    ) -> Option<usize> {
        if !contribution.replay {
            return None;
        }
        let Origin::Line(line) = &source.home else {
            return None;
        };
        let visible = *self.store.visible().get(&site)?;
        self.store
            .source_modules()
            .range(Origin::Line(0)..Origin::Line(*line))
            .rev()
            .find_map(|(owner, module)| {
                (module.span.start <= site.start && site.end <= module.span.end)
                    .then(|| self.store.slots().get(&(owner.clone(), site)))
                    .flatten()
                    .filter(|slot| **slot == visible)
                    .copied()
            })
    }

    /// Exactly the local bindings read by this emitted contribution.
    fn executable_aliases(
        source: &Source<'_>,
        contribution: &Contribution,
    ) -> Vec<crate::token::Span> {
        fn local(
            target: &crate::resolve::Target,
        ) -> Option<crate::token::Span> {
            match target {
                crate::resolve::Target::Local { site } => Some(*site),
                crate::resolve::Target::Members { head, .. } => local(head),
                crate::resolve::Target::TypeMember { ty, .. } => local(ty),
                _ => None,
            }
        }
        source
            .resolved
            .expressions()
            .filter(|(id, _)| {
                contribution.nodes.expressions.contains(&id.0)
                    && source.typed.expr(*id).is_some()
            })
            .filter_map(|(_, target)| local(target))
            .collect()
    }

    pub(super) fn aliases_ready(
        &self,
        source: &Source<'_>,
        contribution: &Contribution,
        available: &alloc::collections::BTreeSet<(Origin, crate::token::Span)>,
        earlier: &[crate::token::Span],
    ) -> bool {
        Self::executable_aliases(source, contribution)
            .into_iter()
            .all(|site| {
                contribution.owned.contains(&site)
                    || earlier.contains(&site)
                    || available.contains(&(source.home.clone(), site))
                    || self
                        .store
                        .slots()
                        .contains_key(&(source.home.clone(), site))
                    || self
                        .prior_line_alias(source, contribution, site)
                        .is_some()
                    || contribution.lexical
                        && self.store.visible().contains_key(&site)
            })
    }

    pub(in super::super) fn resolve_aliases(
        &self,
        source: &Source<'_>,
        scope: &mut Scope,
        contribution: &Contribution,
        available: &alloc::collections::BTreeMap<
            (Origin, crate::token::Span),
            usize,
        >,
    ) {
        let sites: alloc::collections::BTreeSet<_> = source
            .typed
            .schemes
            .keys()
            .map(|(start, end)| crate::token::Span {
                start: *start,
                end: *end,
            })
            .chain(Self::executable_aliases(source, contribution))
            .collect();
        for site in sites {
            // Owned and supplied earlier bindings have already been installed.
            if scope.slots.contains_key(&site) {
                continue;
            }
            let key = (source.home.clone(), site);
            let slot = available
                .get(&key)
                .or_else(|| self.store.slots().get(&key))
                .copied()
                .or_else(|| self.prior_line_alias(source, contribution, site));
            if let Some(slot) = slot {
                scope.slots.insert(site, slot);
            }
        }
        let available = available.keys().cloned().collect();
        assert!(
            self.aliases_ready(
                source,
                contribution,
                &available,
                &scope.slots.keys().copied().collect::<Vec<_>>()
            ),
            "prepared executable aliases"
        );
    }
}
