use crate::{
    ast::{Entry, ExprId, ExprKind, ItemKind, Module, PatternKind},
    token::Span,
};
use alloc::{collections::BTreeMap, string::String};

/// A module's bindings, found once: by the site of a binding's pattern
/// (the first such binding), and by a top-level line's name (the last).
#[derive(Clone, Debug, Default)]
pub struct Bindings {
    sites: BTreeMap<(usize, usize), ExprId>,
    names: BTreeMap<String, ExprId>,
    /// Whether the module writes an `impl`.
    pub(crate) impls: bool,
    /// Whether the module declares a type.
    pub(crate) types: bool,
}

impl Bindings {
    pub(crate) fn of(module: &Module) -> Self {
        let mut bindings = Self::default();
        for expression in &module.expressions {
            if let ExprKind::Bind { pattern, value, .. } = expression.kind {
                let span = module.patterns[pattern.0].span;
                bindings
                    .sites
                    .entry((span.start, span.end))
                    .or_insert(value);
            }
        }
        bindings.impls = module.entries.iter().any(|entry| {
            matches!(entry, Entry::Item(item) if matches!(item.kind, ItemKind::Impl { .. }))
        });
        bindings.types = module.entries.iter().any(|entry| {
            matches!(entry, Entry::Item(item) if matches!(item.kind, ItemKind::Type { .. }))
        });
        for entry in &module.entries {
            let Entry::Line(id) = entry else { continue };
            let ExprKind::Bind { pattern, value, .. } =
                module.expressions[id.0].kind
            else {
                continue;
            };
            if let PatternKind::Name(name) = &module.patterns[pattern.0].kind {
                if let Some(last) = name.segments.last() {
                    bindings.names.insert(last.clone(), value);
                }
            }
        }
        bindings
    }

    /// The value bound by the pattern at `site`.
    pub(crate) fn site(&self, site: Span) -> Option<ExprId> {
        self.sites.get(&(site.start, site.end)).copied()
    }

    /// The value of the module's last top-level binding of `name`.
    pub(crate) fn name(&self, name: &str) -> Option<ExprId> {
        self.names.get(name).copied()
    }
}
