//! Hidden meanings follow actual runtime type reads and references.

mod reads;

use crate::infer::Infer;
use crate::{
    ast::{ExprKind, PatternKind},
    resolve::Origin,
    token::Span,
    typed::{DeclaredExpression, DefaultValue, Selected, Typed},
    types::{Scheme, Type},
};
use alloc::{collections::BTreeMap, vec::Vec};
use reads::SourceReads;

type Site = (usize, usize);
type ReadKey = (usize, Origin, Origin);

/// Executable snapshots, with the receiving site in their containing source.
fn default_edges(typed: &Typed) -> Vec<(Site, &DeclaredExpression)> {
    let mut edges: Vec<_> = typed
        .default_instances
        .iter()
        .map(|((start, end, _), instance)| ((*start, *end), instance))
        .collect();
    let mut pending: Vec<_> = typed
        .derived_defaults
        .iter()
        .map(|(site, value)| (*site, value))
        .collect();
    for (site, bound) in typed
        .bound
        .iter()
        .chain(typed.accesses.iter().flat_map(|(site, steps)| {
            steps.iter().filter_map(move |step| {
                step.bound.as_ref().map(|bound| (site, bound))
            })
        }))
        .chain(typed.roots.iter().filter_map(|(site, root)| {
            root.bound.as_ref().map(|bound| (site, bound))
        }))
    {
        pending.extend(bound.defaults.iter().map(|(_, value)| (*site, value)));
    }
    while let Some((site, value)) = pending.pop() {
        match value {
            DefaultValue::Expression(instance) => edges.push((site, instance)),
            DefaultValue::Record { fields, .. } => {
                pending
                    .extend(fields.iter().map(|(_, _, value)| (site, value)));
            }
            DefaultValue::Array { element, .. } => {
                pending.push((site, element));
            }
            _ => (),
        }
    }
    edges
}

fn default_root_key(
    instance: &DeclaredExpression,
    home: &Origin,
) -> (usize, Origin, usize) {
    (
        alloc::rc::Rc::as_ptr(&instance.typed) as usize,
        home.clone(),
        instance.value.0,
    )
}

impl Infer<'_> {
    pub(super) fn record_hidden(
        &self,
        schemes: &BTreeMap<Site, Scheme>,
        decisions: &Typed,
    ) -> BTreeMap<Site, Vec<usize>> {
        self.record_hidden_seed(schemes, decisions, &BTreeMap::new())
    }
    pub(super) fn record_hidden_seed(
        &self,
        schemes: &BTreeMap<Site, Scheme>,
        decisions: &Typed,
        seed: &BTreeMap<Site, Vec<usize>>,
    ) -> BTreeMap<Site, Vec<usize>> {
        let mut hidden: BTreeMap<_, _> = schemes
            .iter()
            .map(|(site, scheme)| {
                let mut variables = Vec::new();
                for (ty, _, _) in &scheme.literals {
                    ty.variables(&mut variables);
                }
                (
                    *site,
                    scheme
                        .variables
                        .iter()
                        .enumerate()
                        .filter_map(|(index, var)| {
                            variables.contains(var).then_some(index)
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        for (site, indices) in seed {
            if let Some(known) = hidden.get_mut(site) {
                for index in indices {
                    if !known.contains(index) {
                        known.push(*index);
                    }
                }
                known.sort_unstable();
            }
        }
        // Each body is found once, and a pass reads the indices this pass
        // already added, so a chain of references settles in one pass
        // in source order; the loop ends when a pass adds nothing.
        let bodies = self.binding_bodies();
        let reads = self.source_reads(decisions);
        loop {
            let mut changed = false;
            for (site, scheme) in schemes {
                let Some(span) = bodies.get(site).copied() else {
                    continue;
                };
                let parameters = decisions
                    .body_parameters
                    .get(site)
                    .cloned()
                    .unwrap_or_else(|| {
                        scheme
                            .variables
                            .iter()
                            .map(|var| Type::Var(*var))
                            .collect()
                    });
                let added: Vec<usize> = parameters
                    .iter()
                    .enumerate()
                    .filter(|(index, parameter)| {
                        !hidden[site].contains(index)
                            && self.hidden_in(
                                span, parameter, &reads, &hidden, decisions,
                            )
                    })
                    .map(|(index, _)| index)
                    .collect();
                if !added.is_empty() {
                    changed = true;
                    let indices =
                        hidden.get_mut(site).expect("binding indexed");
                    indices.extend(added);
                    indices.sort_unstable();
                }
            }
            if !changed {
                return hidden;
            }
        }
    }

    /// The body of each name binding and item, by its site; a binding
    /// written in the module before an item of the same site.
    fn binding_bodies(&self) -> BTreeMap<Site, Span> {
        let mut bodies = BTreeMap::new();
        for expression in &self.module.expressions {
            if let ExprKind::Bind { pattern, value, .. } = expression.kind {
                let pattern = &self.module.patterns[pattern.0];
                if matches!(pattern.kind, PatternKind::Name(_)) {
                    bodies
                        .entry((pattern.span.start, pattern.span.end))
                        .or_insert(self.module.expressions[value.0].span);
                }
            }
        }
        for item in &self.items {
            let span = match item.body.as_ref() {
                Some(super::Body::Value(value)) => {
                    self.module.expressions[value.0].span
                }
                Some(super::Body::Arms(arms)) => {
                    let (Some(first), Some(last)) = (arms.first(), arms.last())
                    else {
                        continue;
                    };
                    Span {
                        start: first.span.start,
                        end: last.span.end,
                    }
                }
                None => continue,
            };
            bodies
                .entry((item.site.start, item.site.end))
                .or_insert(span);
        }
        bodies
    }

    /// Whether `parameter` is hidden in the body at `span`: read by a
    /// cast or selected by an operation inside it.
    fn hidden_in(
        &self,
        span: Span,
        parameter: &Type,
        reads: &BTreeMap<ReadKey, SourceReads<'_>>,
        hidden: &BTreeMap<Site, Vec<usize>>,
        decisions: &Typed,
    ) -> bool {
        let current_home = self.declared_home.clone().unwrap_or(Origin::This);
        let parameter = self.apply(parameter).rehome(&current_home);
        if self.direct_hidden_in(
            span,
            &parameter,
            &reads[&(
                core::ptr::from_ref(decisions) as usize,
                current_home.clone(),
                current_home.clone(),
            )],
            hidden,
            decisions,
            &current_home,
        ) {
            return true;
        }
        let mut pending: Vec<_> = default_edges(decisions)
            .into_iter()
            .filter(|(at, _)| span.start <= at.0 && at.1 <= span.end)
            .map(|(_, instance)| {
                (instance, current_home.clone(), current_home.clone())
            })
            .collect();
        let mut seen = alloc::collections::BTreeSet::new();
        while let Some((instance, parent_home, parameters_home)) = pending.pop()
        {
            let home = if instance.origin == Origin::This {
                parent_home
            } else {
                instance.origin.clone()
            };
            if !seen.insert((
                default_root_key(instance, &home),
                parameters_home.clone(),
            )) {
                continue;
            }
            let module = if home == current_home {
                self.module
            } else {
                self.owner(&home)
                    .expect("default source owner is available")
            };
            let nested = module
                .expressions
                .get(instance.value.0)
                .expect("default expression belongs to its owner")
                .span;
            let nested_reads = &reads[&(
                alloc::rc::Rc::as_ptr(&instance.typed) as usize,
                home.clone(),
                parameters_home.clone(),
            )];
            let masks = if home == current_home {
                hidden
            } else {
                &instance.typed.hidden
            };
            if self.direct_hidden_in(
                nested,
                &parameter,
                nested_reads,
                masks,
                &instance.typed,
                &home,
            ) {
                return true;
            }
            pending.extend(
                default_edges(&instance.typed)
                    .into_iter()
                    .filter(|(at, _)| {
                        nested.start <= at.0 && at.1 <= nested.end
                    })
                    .map(|(_, instance)| {
                        (instance, home.clone(), parameters_home.clone())
                    }),
            );
        }
        false
    }

    fn direct_hidden_in(
        &self,
        span: Span,
        parameter: &Type,
        reads: &SourceReads<'_>,
        hidden: &BTreeMap<Site, Vec<usize>>,
        decisions: &Typed,
        home: &Origin,
    ) -> bool {
        let contains = |ty: &Type| {
            super::dot::contains_type(&self.apply(ty).rehome(home), parameter)
        };
        let first = reads
            .ordinary
            .partition_point(|(site, _)| site.start < span.start);
        let predicate_start = reads
            .predicates
            .partition_point(|read| read.site.start < span.start);
        reads.ordinary[first..]
            .iter()
            .take_while(|(site, _)| site.start <= span.end)
            .any(|(site, to)| site.end <= span.end && contains(to))
            || reads.predicates[predicate_start..]
                .iter()
                .take_while(|read| read.site.start <= span.end)
                .any(|read| {
                    let current_home =
                        self.declared_home.clone().unwrap_or(Origin::This);
                    read.home == current_home
                        && read.site.end <= span.end
                        && contains(&read.parameter)
                })
            || decisions
                .selected
                .range((span.start, 0)..=(span.end, usize::MAX))
                .any(|(site, selected)| {
                    if site.1 > span.end {
                        return false;
                    }
                    match selected {
                        Selected::Static { head, .. }
                        | Selected::Member { head, .. } => contains(head),
                        Selected::Derived {
                            ty,
                            kind: crate::hir::Derived::Default,
                        } => contains(ty),
                        Selected::Declared { .. } => {
                            let Some(ty) = decisions.callee_types.get(site)
                            else {
                                return false;
                            };
                            let mut result = ty;
                            while let Type::Function {
                                result: output, ..
                            } = result
                            {
                                result = output;
                            }
                            contains(result)
                        }
                        Selected::Value { .. } => decisions
                            .meaning_arguments
                            .get(site)
                            .is_some_and(|arguments| {
                                self.reference_uses(
                                    selected, arguments, parameter, hidden,
                                    home,
                                )
                            }),
                        _ => false,
                    }
                })
            || decisions
                .roots
                .range((span.start, 0)..=(span.end, usize::MAX))
                .any(|(site, root)| {
                    site.1 <= span.end
                        && self.reference_uses(
                            &root.selected,
                            &root.meanings,
                            parameter,
                            hidden,
                            home,
                        )
                })
            || decisions
                .accesses
                .range((span.start, 0)..=(span.end, usize::MAX))
                .any(|(site, steps)| {
                    site.1 <= span.end
                        && steps.iter().any(|step| {
                            self.reference_uses(
                                &step.selected,
                                &step.meanings,
                                parameter,
                                hidden,
                                home,
                            )
                        })
                })
    }

    fn reference_uses(
        &self,
        selected: &Selected,
        arguments: &[Type],
        parameter: &Type,
        hidden: &BTreeMap<Site, Vec<usize>>,
        home: &Origin,
    ) -> bool {
        if let Selected::Member { head, .. } = selected {
            return super::dot::contains_type(
                &self.apply(head).rehome(home),
                parameter,
            );
        }
        let Selected::Value { origin, site } = selected else {
            return false;
        };
        let origin_home = if *origin == Origin::This {
            home
        } else {
            origin
        };
        let indices =
            if *origin == Origin::This {
                hidden.get(&(site.start, site.end)).cloned().unwrap_or_else(
                    || self.reference_hidden(origin_home, *site, hidden),
                )
            } else {
                self.reference_hidden(origin_home, *site, hidden)
            };
        indices.iter().any(|index| {
            arguments.get(*index).is_some_and(|ty| {
                super::dot::contains_type(
                    &self.apply(ty).rehome(home),
                    parameter,
                )
            })
        })
    }

    fn reference_hidden(
        &self,
        origin: &Origin,
        site: Span,
        local: &BTreeMap<Site, Vec<usize>>,
    ) -> Vec<usize> {
        let key = (site.start, site.end);
        match origin {
            Origin::This => local.get(&key).cloned().unwrap_or_default(),
            Origin::Line(index) => self
                .frame
                .and_then(|frame| frame.lines().get(*index))
                .and_then(|line| line.typed.hidden.get(&key))
                .cloned()
                .unwrap_or_default(),
            Origin::File(stem) => self
                .file_cache
                .files
                .borrow()
                .get(stem)
                .and_then(|file| file.typed.hidden.get(&key))
                .cloned()
                .unwrap_or_default(),
            _ => self
                .file_cache
                .constructor(&(origin.clone(), site))
                .and_then(|entry| match entry {
                    crate::typed::files::Constructor::Checked(_, source) => {
                        source.typed.hidden.get(&key).cloned()
                    }
                    _ => None,
                })
                .unwrap_or_else(|| {
                    self.file_cache
                        .expressions
                        .borrow()
                        .values()
                        .find_map(|expression| {
                            (expression.origin == *origin)
                                .then(|| {
                                    expression.typed.hidden.get(&key).cloned()
                                })
                                .flatten()
                        })
                        .unwrap_or_default()
                }),
        }
    }
}

#[cfg(test)]
#[path = "hidden_tests.rs"]
mod retained_default_tests;
