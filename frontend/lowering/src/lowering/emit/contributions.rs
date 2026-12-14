//! Each source's nodes and owned sites, including contributions
//! from replayed tests and defaults.
use super::super::{
    defaults, pattern_names, Contribution, DefinitionInput, Index, Rc, Source,
    Vec,
};

impl Index {
    pub(in super::super) fn replay_plan(
        &self,
        source: &Source<'_>,
    ) -> (Vec<DefinitionInput>, Contribution) {
        let inputs = self.replay_inputs(source);
        let mut contribution =
            Self::contribution(source, &inputs, source.roots.clone(), false);
        contribution.replay = true;
        (inputs, contribution)
    }

    pub(in super::super) fn replay_inputs(
        &self,
        source: &Source<'_>,
    ) -> Vec<DefinitionInput> {
        let contribution =
            Self::contribution(source, &[], source.roots.clone(), false);
        self.definition_inputs(source)
            .into_iter()
            .filter(|input| contribution.owned.contains(&input.site))
            .collect()
    }

    #[must_use]
    pub fn contribution(
        source: &Source<'_>,
        inputs: &[DefinitionInput],
        mut roots: Vec<crate::ast::ExprId>,
        lexical: bool,
    ) -> Contribution {
        let mut patterns = Vec::new();
        for input in inputs {
            roots.extend(input.expression);
            for arm in &input.arms {
                roots.push(arm.body);
                roots.extend(arm.guard);
                patterns.extend(arm.patterns.iter().copied());
            }
        }
        let nodes = crate::infer::SourceNodes::from_roots(
            &source.module,
            roots,
            patterns,
        );
        let mut contribution = Contribution {
            nodes: crate::infer::SourceNodes::default(),
            owned: alloc::collections::BTreeSet::default(),
            lexical,
            replay: false,
        };
        Self::extend_contribution(source, &mut contribution, nodes);
        contribution
            .owned
            .extend(inputs.iter().map(|input| input.site));
        contribution
    }

    fn extend_contribution(
        source: &Source<'_>,
        contribution: &mut Contribution,
        nodes: crate::infer::SourceNodes,
    ) {
        for id in &nodes.patterns {
            let mut names = Vec::new();
            let pattern = crate::ast::PatternId(*id);
            if let crate::ast::PatternKind::Default { name, .. } =
                &source.module.patterns[*id].kind
            {
                names.push(name);
            } else {
                pattern_names(&source.module, pattern, &mut names);
            }
            contribution
                .owned
                .extend(names.into_iter().map(|name| name.span));
        }
        contribution.nodes.expressions.extend(nodes.expressions);
        contribution.nodes.patterns.extend(nodes.patterns);
        contribution.nodes.types.extend(nodes.types);
        contribution.nodes.sites.extend(nodes.sites);
    }

    pub(super) fn source_contributions(
        &self,
        sources: &[Source<'_>],
        definitions: &[Vec<DefinitionInput>],
    ) -> Vec<Contribution> {
        let mut contributions: Vec<_> = sources
            .iter()
            .zip(definitions)
            .enumerate()
            .map(|(index, (source, inputs))| {
                let roots = if index == 0 || source.initializes_file {
                    source.roots.clone()
                } else {
                    Vec::new()
                };
                Self::contribution(
                    source,
                    inputs,
                    roots,
                    index == 0 && self.home.is_some(),
                )
            })
            .collect();
        let mut pending: alloc::collections::VecDeque<_> = sources
            .iter()
            .enumerate()
            .map(|(index, source)| (source.clone(), Some(index)))
            .collect();
        let mut prepared_seen = alloc::collections::BTreeSet::new();
        let mut replay_seen = alloc::collections::BTreeSet::new();
        while let Some((source, prepared)) = pending.pop_front() {
            let replay;
            let contribution = if let Some(index) = prepared {
                if !prepared_seen.insert((
                    index,
                    Self::contribution_size(&contributions[index]),
                )) {
                    continue;
                }
                &contributions[index]
            } else {
                let key = (
                    Rc::as_ptr(&source.typed).addr(),
                    source.home.clone(),
                    source.parameters_home.clone(),
                    source.roots.iter().map(|id| id.0).collect::<Vec<_>>(),
                );
                if !replay_seen.insert(key) {
                    continue;
                }
                replay = self.replay_plan(&source);
                &replay.1
            };
            let mut defaults = Vec::new();
            for (value, place, _) in
                Self::executable_defaults(&source, contribution)
            {
                self.replay_default_sources(
                    &source,
                    value,
                    place,
                    &mut defaults,
                );
            }
            pending.extend(defaults.into_iter().map(|source| (source, None)));
            for test in &source.typed.tests {
                if test.expression.as_ref().is_some_and(|expression| {
                    self.emitted.iter().any(|(home, roots)| {
                        *home == expression.origin
                            && roots.contains(&expression.value)
                    })
                }) {
                    continue;
                }
                let index = test.expression.as_ref().map_or_else(
                    || prepared,
                    |expression| {
                        sources.iter().position(|candidate| {
                            candidate.home == expression.origin
                                && candidate.roots.contains(&expression.value)
                        })
                    },
                );
                if let Some(index) = index {
                    let before = Self::contribution_size(&contributions[index]);
                    let found = crate::infer::SourceNodes::from_roots(
                        &sources[index].module,
                        [test.value],
                        core::iter::empty(),
                    );
                    Self::extend_contribution(
                        &sources[index],
                        &mut contributions[index],
                        found,
                    );
                    contributions[index].owned.insert(test.self_site);
                    if Self::contribution_size(&contributions[index]) != before
                    {
                        pending
                            .push_back((sources[index].clone(), Some(index)));
                    }
                }
            }
        }
        contributions
    }

    fn contribution_size(
        contribution: &Contribution,
    ) -> (usize, usize, usize, usize, usize) {
        (
            contribution.nodes.expressions.len(),
            contribution.nodes.patterns.len(),
            contribution.nodes.types.len(),
            contribution.nodes.sites.len(),
            contribution.owned.len(),
        )
    }

    pub(super) fn executable_defaults<'a>(
        source: &'a Source<'_>,
        contribution: &Contribution,
    ) -> Vec<(
        &'a crate::typed::DefaultValue,
        (crate::token::Span, usize),
        Vec<crate::token::Span>,
    )> {
        let mut defaults = Vec::new();
        for ((start, end), bound) in source
            .typed
            .bound
            .iter()
            .chain(source.typed.accesses.iter().flat_map(|(site, accesses)| {
                accesses.iter().filter_map(move |access| {
                    access.bound.as_ref().map(|bound| (site, bound))
                })
            }))
            .chain(source.typed.roots.iter().filter_map(|(site, root)| {
                root.bound.as_ref().map(|bound| (site, bound))
            }))
        {
            if !contribution.nodes.sites.contains(&(*start, *end)) {
                continue;
            }
            let span = crate::token::Span {
                start: *start,
                end: *end,
            };
            for (spot, value) in &bound.defaults {
                let earlier =
                    defaults::earlier_spots(source, bound, span, *spot)
                        .into_iter()
                        .map(|(_, site)| site)
                        .collect();
                defaults.push((value, (span, *spot), earlier));
            }
        }
        for ((start, end), value) in &source.typed.derived_defaults {
            if contribution.nodes.sites.contains(&(*start, *end)) {
                defaults.push((
                    value,
                    (
                        crate::token::Span {
                            start: *start,
                            end: *end,
                        },
                        0,
                    ),
                    Vec::new(),
                ));
            }
        }
        for row in source
            .typed
            .dispatch
            .iter()
            .flat_map(|dispatch| &dispatch.rows)
        {
            if let Some(value) = &row.default {
                defaults.push((value, (source.module.span, 0), Vec::new()));
            }
        }
        defaults
    }

    fn replay_default_sources<'a>(
        &self,
        source: &Source<'a>,
        value: &crate::typed::DefaultValue,
        (span, spot): (crate::token::Span, usize),
        found: &mut Vec<Source<'a>>,
    ) {
        use crate::typed::DefaultValue;
        match value {
            DefaultValue::Record { fields, .. } => {
                for (spot, (_, _, value)) in fields.iter().enumerate() {
                    self.replay_default_sources(
                        source,
                        value,
                        (span, spot),
                        found,
                    );
                }
            }
            DefaultValue::Array { element, .. } => {
                self.replay_default_sources(source, element, (span, 0), found);
            }
            DefaultValue::Expression(recorded) => {
                if let Some(instance) = self.recorded_source(source, recorded) {
                    found.push(instance);
                }
            }
            DefaultValue::Declared { .. } => {
                if let Some(recorded) = source
                    .typed
                    .default_instances
                    .get(&(span.start, span.end, spot))
                {
                    if let Some(instance) =
                        self.recorded_source(source, recorded)
                    {
                        found.push(instance);
                    }
                }
            }
            DefaultValue::Prepared { .. } | DefaultValue::Type(_) => {}
        }
    }
}
