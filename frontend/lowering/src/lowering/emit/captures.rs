//! Hidden parameters of generic local lambdas
//! and the slots each function captures.
use super::super::{hir, Index, Scope, Vec};

impl Index {
    /// A local binding of a lambda whose scheme keeps a member limit
    /// (`body = n x => n + 1`): the slot carries hidden meaning
    /// parameters, so the lambda's function node carries them too and
    /// each use re-creates the closure with the use's witnesses.
    pub(in super::super) fn local_functions(&mut self, scope: &Scope) {
        let tables = self.store.tables();
        let mut generic = Vec::new();
        for node in scope.nodes.iter().flatten().copied() {
            let hir::Kind::Bind { pattern, value } = &tables.nodes[node].kind
            else {
                continue;
            };
            let hir::PatternKind::Slot(slot) = pattern.kind else {
                continue;
            };
            let signature = &tables.slots[slot];
            if signature.definition.is_some() {
                continue;
            }
            let mut body = *value;
            while let hir::Kind::Block(parts) = &tables.nodes[body].kind {
                let [part] = parts.as_slice() else { break };
                body = *part;
            }
            if matches!(tables.nodes[body].kind, hir::Kind::Function { .. }) {
                generic.push((
                    body,
                    signature.parameters.clone(),
                    signature.hidden.clone(),
                ));
            }
        }
        drop(tables);
        for (body, parameters, hidden) in generic {
            if let hir::Kind::Function {
                parameters: stored,
                hidden: stored_hidden,
                ..
            } = &mut self.store.node_mut(body).kind
            {
                *stored = parameters;
                *stored_hidden = hidden;
            }
        }
    }

    /// A nested function that uses a generic local lambda re-creates
    /// its closure, so it captures what the lambda captures.
    fn lambda_captures(
        scope: &Scope,
        tables: &hir::Tables,
        functions: &[usize],
        sites: &alloc::collections::BTreeMap<usize, crate::token::Span>,
        captures: &mut alloc::collections::BTreeMap<usize, Vec<usize>>,
    ) {
        use alloc::collections::BTreeMap;
        let lambdas: BTreeMap<usize, usize> = scope
            .nodes
            .iter()
            .flatten()
            .filter_map(|node| match &tables.nodes[*node].kind {
                hir::Kind::Bind { pattern, value } => match pattern.kind {
                    hir::PatternKind::Slot(slot)
                        if !tables.slots[slot].hidden.is_empty() =>
                    {
                        let mut body = *value;
                        while let hir::Kind::Block(parts) =
                            &tables.nodes[body].kind
                        {
                            let [part] = parts.as_slice() else { break };
                            body = *part;
                        }
                        Some((slot, body))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let mut settled = false;
        while !settled {
            settled = true;
            for function in functions {
                let Some(slots) = captures.get(function).cloned() else {
                    continue;
                };
                for slot in slots {
                    let Some(lambda) = lambdas.get(&slot) else {
                        continue;
                    };
                    let Some(inner) = captures.get(lambda).cloned() else {
                        continue;
                    };
                    let mine = captures.entry(*function).or_default();
                    Self::inherit_captures(
                        tables,
                        *function,
                        sites,
                        mine,
                        inner,
                        &mut settled,
                    );
                }
            }
        }
    }

    /// Inherit slots captured outside the function and flag any change
    /// for another pass.
    fn inherit_captures(
        tables: &hir::Tables,
        function: usize,
        sites: &alloc::collections::BTreeMap<usize, crate::token::Span>,
        mine: &mut Vec<usize>,
        inner: Vec<usize>,
        settled: &mut bool,
    ) {
        for slot in inner {
            let site = sites.get(&slot);
            let span = tables.nodes[function].span;
            let outside = site.is_some_and(|site| {
                !(span.start <= site.start && site.end <= span.end)
            });
            if outside && !mine.contains(&slot) {
                mine.push(slot);
                *settled = false;
            }
        }
    }

    pub(in super::super) fn captures(&mut self, scope: &Scope) {
        let first_node = self.store.first_node();
        let tables = self.store.tables();
        let functions: Vec<_> = scope
            .nodes
            .iter()
            .flatten()
            .copied()
            .filter(|index| {
                matches!(tables.nodes[*index].kind, hir::Kind::Function { .. })
            })
            .collect();
        let Some(first) = functions.first() else {
            return;
        };
        let namespace = tables.nodes[*first].namespace;
        let sites: alloc::collections::BTreeMap<_, _> = scope
            .slots
            .iter()
            .map(|(site, slot)| (*slot, *site))
            .collect();
        let mut events: Vec<_> =
            functions.iter().map(|index| (*index, true)).collect();
        // A function this line emitted has its locals among the line's
        // own nodes; only an older namespace's needs the whole table.
        let from = if functions.iter().all(|index| *index >= first_node) {
            first_node
        } else {
            0
        };
        events.extend(tables.nodes.iter().enumerate().skip(from).filter_map(
            |(index, node)| {
                (node.namespace == namespace
                    && matches!(
                        node.kind,
                        hir::Kind::Local { .. } | hir::Kind::Capture { .. }
                    ))
                .then_some((index, false))
            },
        ));
        events.sort_by_key(|(index, function)| {
            let span = tables.nodes[*index].span;
            (span.start, core::cmp::Reverse(span.end), !function)
        });
        let mut enclosing: Vec<usize> = Vec::new();
        let mut captures: alloc::collections::BTreeMap<usize, Vec<usize>> =
            alloc::collections::BTreeMap::new();
        let mut external = Vec::new();
        for (index, function) in events {
            let span = tables.nodes[index].span;
            while enclosing.last().is_some_and(|outer| {
                let outer = tables.nodes[*outer].span;
                !crate::token::within(span, outer) || span.start == outer.end
            }) {
                enclosing.pop();
            }
            if function {
                enclosing.push(index);
                continue;
            }
            let (hir::Kind::Local { slot, meanings }
            | hir::Kind::Capture { slot, meanings }) =
                tables.nodes[index].kind.clone()
            else {
                unreachable!()
            };
            let Some(site) = sites.get(&slot) else {
                continue;
            };
            let mut outside = false;
            for outer in &enclosing {
                let span = tables.nodes[*outer].span;
                if !(span.start <= site.start && site.end <= span.end) {
                    let slots = captures.entry(*outer).or_default();
                    if !slots.contains(&slot) {
                        slots.push(slot);
                    }
                    outside = true;
                }
            }
            if outside {
                external.push((index, hir::Kind::Capture { slot, meanings }));
            }
        }
        Self::lambda_captures(
            scope,
            &tables,
            &functions,
            &sites,
            &mut captures,
        );
        drop(tables);
        for (index, kind) in external {
            self.store.node_mut(index).kind = kind;
        }
        for function in functions {
            if let hir::Kind::Function {
                captures: stored, ..
            } = &mut self.store.node_mut(function).kind
            {
                *stored = captures.remove(&function).unwrap_or_default();
            }
        }
    }
}
