use super::{
    feeds, named_arguments, takes, Entry, Error, ExprId, ExprKind, ItemKind,
    Origin, Pass, PatternKind, Span, String, Target, ToString, Type, TypeName,
    TypeReason, Vec,
};
use crate::limits::meanings::canonical_body_type;
use crate::typed::known::{self, Known};
use crate::typed::plan::{Frequency, Phase};
impl Pass<'_> {
    pub(super) fn seed_places(&mut self) {
        for (site, local) in &self.typed.frozen {
            let mut known = Known {
                pure: true,
                ..Known::default()
            };
            self.place_facts(&local.scheme.ty, &mut known);
            self.locals.insert(*site, known);
        }
        // Parameters are places: seed their written limits before reading
        // bodies, for every bound arm list, nested ones included, and
        // each `impl` member with a signature.
        for index in 0..self.module.expressions.len() {
            self.seed(ExprId(index));
        }
        for entry in &self.module.entries {
            let Entry::Item(item) = entry else { continue };
            let ItemKind::Impl { members, .. } = &item.kind else {
                continue;
            };
            for member in members {
                if let crate::ast::ImplMember::Named {
                    annotation: Some(_),
                    value: Some(value),
                    ..
                } = member
                {
                    self.seed_arm_parameters(*value);
                }
            }
        }
    }

    /// An arm's places use their checked body types, not the binding's
    /// generalized scheme variables.
    pub(super) fn seed_arm_parameters(&mut self, value: ExprId) {
        let ExprKind::Arms(arms) = &self.module.expressions[value.0].kind
        else {
            return;
        };
        for arm in arms {
            for pattern in &arm.patterns {
                if let (PatternKind::Name(name), Some(ty)) = (
                    &self.module.patterns[pattern.0].kind,
                    self.typed.pattern(*pattern),
                ) {
                    let mut known = Known {
                        pure: true,
                        ..Known::default()
                    };
                    self.place_facts(ty, &mut known);
                    self.locals.insert((name.span.start, name.span.end), known);
                }
            }
        }
    }

    fn fact_binder_error(&mut self, span: Span, mut fact: Known) -> Known {
        self.errors.push(Error {
            span,
            reason: TypeReason::Limit { message: String::from("generic function facts do not match their checked declaration binders") },
        });
        fact.failure = Some(known::Failure::Dependency);
        fact
    }

    /// Only this binding's annotation rigids become its unique scheme variables.
    /// Already-instantiated facts from inner bindings contain canonical Vars.
    fn canonical_local_fact(&mut self, site: Span, mut fact: Known) -> Known {
        if fact.failure == Some(known::Failure::Dependency)
            || !fact.has_generic_type_facts()
        {
            return fact;
        }
        // Parameter and constructor-pattern names are places, not declarations.
        if self.bindings_of(self.module).site(site).is_none() {
            return fact;
        }
        let key = (site.start, site.end);
        let Some(scheme) = self.typed.schemes.get(&key).cloned() else {
            return self.fact_binder_error(site, fact);
        };
        if scheme.variables.is_empty() {
            return fact;
        }
        let Some(parameters) = self.typed.body_parameters.get(&key) else {
            return self.fact_binder_error(site, fact);
        };
        if parameters.len() != scheme.variables.len() {
            return self.fact_binder_error(site, fact);
        }
        let mut rigids = Vec::new();
        for (parameter, variable) in parameters.iter().zip(&scheme.variables) {
            match parameter {
                Type::Var(known) if known == variable => (),
                Type::Rigid(name) => rigids.push((name.clone(), *variable)),
                _ => return self.fact_binder_error(site, fact),
            }
        }
        if !rigids.is_empty() {
            fact.map_types(&mut |ty| canonical_body_type(ty, &rigids));
        }
        fact
    }

    /// `None` is unsupported provenance, not missing canonical metadata.
    /// A supported route obtains fact and scheme from the SAME checked owner.
    fn reference_fact_source(
        &self,
        id: ExprId,
        origin: &Origin,
        site: Span,
    ) -> Option<Result<(Known, Option<crate::types::Scheme>), ()>> {
        let key = (site.start, site.end);
        match (origin, self.resolved.expr(id)) {
            (Origin::This, Some(Target::Local { site: actual }))
                if *actual == site =>
            {
                let mut fact =
                    self.locals.get(&key).cloned().unwrap_or_default();
                self.narrow_local_fact(
                    key,
                    Some(self.module.expressions[id.0].span),
                    &mut fact,
                );
                Some(Ok((fact, self.typed.schemes.get(&key).cloned())))
            }
            (Origin::Line(index), Some(Target::Local { site: actual }))
                if *actual == site =>
            {
                let Some(line) =
                    self.frame.and_then(|frame| frame.lines().get(*index))
                else {
                    return Some(Err(()));
                };
                let mut fact = line
                    .typed
                    .facts
                    .iter()
                    .find(|(at, _)| *at == key)
                    .map_or_else(Known::default, |(_, fact)| fact.clone());
                self.narrow_local_fact(
                    key,
                    Some(self.module.expressions[id.0].span),
                    &mut fact,
                );
                Some(Ok((fact, line.typed.schemes.get(&key).cloned())))
            }
            (
                Origin::File(stem),
                Some(Target::Value {
                    origin: Origin::File(target),
                    name,
                }),
            ) if stem == target => {
                let Some((_, module)) =
                    self.files.iter().find(|(name, _)| name == stem)
                else {
                    return Some(Err(()));
                };
                let cache = self.cache.files.borrow();
                let Some(checked) = cache.get(stem) else {
                    return Some(Err(()));
                };
                if !checked.resolve_errors.is_empty()
                    || !checked.type_errors.is_empty()
                {
                    return None;
                }
                let actual = module.entries.iter().rev().find_map(|entry| {
                    let Entry::Line(id) = entry else {
                        return None;
                    };
                    let ExprKind::Bind { pattern, .. } =
                        &module.expressions[id.0].kind
                    else {
                        return None;
                    };
                    let PatternKind::Name(bound) =
                        &module.patterns[pattern.0].kind
                    else {
                        return None;
                    };
                    (bound.segments.last() == Some(name)).then_some(bound.span)
                });
                let actual = actual?;
                if actual != site {
                    return Some(Err(()));
                }
                let mut fact = checked
                    .typed
                    .facts
                    .iter()
                    .find(|(at, _)| *at == key)
                    .map_or_else(Known::default, |(_, fact)| fact.clone());
                fact.rehome(origin);
                Some(Ok((fact, checked.typed.schemes.get(&key).cloned())))
            }
            // Host syntax and composite fields do not prove canonical provenance.
            _ => None,
        }
    }

    /// A proven canonical read instantiates once, before call planning.
    pub(super) fn reference_fact(
        &mut self,
        id: ExprId,
        legacy: Known,
    ) -> Known {
        let span = self.module.expressions[id.0].span;
        let key = (span.start, span.end);
        let Some(crate::typed::Selected::Value { origin, site }) =
            self.typed.selected.get(&key).cloned()
        else {
            return legacy;
        };
        let Some(source) = self.reference_fact_source(id, &origin, site) else {
            return legacy;
        };
        let (mut fact, scheme) = match source {
            Ok(source) => source,
            Err(())
                if legacy.has_generic_type_facts()
                    && legacy.failure != Some(known::Failure::Dependency) =>
            {
                return self.fact_binder_error(span, legacy)
            }
            Err(()) => return legacy,
        };
        if fact.failure == Some(known::Failure::Dependency)
            || !fact.has_generic_type_facts()
        {
            return fact;
        }
        let Some(scheme) = scheme else {
            return self.fact_binder_error(span, fact);
        };
        if scheme.variables.is_empty() {
            return fact;
        }
        let Some(arguments) = self.typed.meaning_arguments.get(&key) else {
            return self.fact_binder_error(span, fact);
        };
        if arguments.len() != scheme.variables.len() {
            return self.fact_binder_error(span, fact);
        }
        let bindings: Vec<_> = scheme
            .variables
            .iter()
            .copied()
            .zip(arguments.iter().cloned())
            .collect();
        fact.map_types(&mut |ty| crate::types::replace(ty, &bindings));
        fact
    }

    pub(super) fn binding_facts(&mut self, id: ExprId) {
        if let ExprKind::Bind {
            pattern,
            annotation,
            value,
            ..
        } = self.module.expressions[id.0].kind
        {
            let mut fact = self.typed.known[value.0].clone();
            if annotation.is_some()
                && fact.failure != Some(known::Failure::Dependency)
            {
                if let Some(scheme) = self.typed.binding(id).cloned() {
                    fact.demanded |= annotation.is_some_and(|annotation| {
                        self.type_timings(
                            self.module,
                            &Origin::This,
                            annotation,
                            &mut Vec::new(),
                        )
                        .iter()
                        .any(|(phase, _)| *phase == Phase::Compile)
                    });
                    self.typed.known[value.0].demanded = fact.demanded;
                    self.place_facts(&scheme.ty, &mut fact);
                    fact.holding = self.holding(&scheme.ty, &mut Vec::new());
                    self.typed.known[value.0].holding.clone_from(&fact.holding);
                }
            }
            if matches!(
                self.module.expressions[value.0].kind,
                ExprKind::Arms(_)
            ) {
                if let (Some(function), Some(scheme)) =
                    (fact.function.as_deref_mut(), self.typed.binding(id))
                {
                    function.feeds = feeds(scheme, function.parameters.len());
                    function.takes = takes(scheme, function.parameters.len());
                }
            }
            self.pattern_facts(pattern, &fact);
        }
    }

    fn pattern_facts(&mut self, pattern: crate::ast::PatternId, fact: &Known) {
        match &self.module.patterns[pattern.0].kind {
            PatternKind::Name(name) => {
                let fact = self.canonical_local_fact(name.span, fact.clone());
                self.locals.insert((name.span.start, name.span.end), fact);
            }
            PatternKind::Tuple(parts) | PatternKind::List(parts) => {
                for (index, part) in parts.iter().enumerate() {
                    let mut known = fact
                        .parts
                        .iter()
                        .find(|(name, _)| *name == index.to_string())
                        .map_or_else(Known::default, |(_, k)| k.clone());
                    known.phase = fact.phase;
                    known.pure = fact.pure;
                    self.pattern_facts(*part, &known);
                }
            }
            PatternKind::Constructor { payload, .. } => {
                if let Some(Target::Type { origin, name }) =
                    self.resolved.pattern(pattern)
                {
                    let name = TypeName {
                        origin: origin.clone(),
                        name: name.clone(),
                    };
                    let arguments = self
                        .typed
                        .pattern(pattern)
                        .and_then(|ty| named_arguments(ty, &name))
                        .unwrap_or(&[])
                        .to_vec();
                    let start = self.typed.checks.len();
                    self.named_entry(
                        &name,
                        &arguments,
                        fact,
                        self.module.patterns[pattern.0].span,
                        Frequency::Once,
                        &mut Vec::new(),
                    );
                    for check in &mut self.typed.checks[start..] {
                        check.gate = true;
                    }
                    let mut fact = fact.clone();
                    self.named_facts(&name, &mut fact, &mut Vec::new());
                    self.pattern_facts(*payload, &fact);
                }
            }
            PatternKind::Group(inner) => self.pattern_facts(*inner, fact),
            _ => (),
        }
    }

    pub(super) fn keep_facts(&mut self) {
        for expr in &self.module.expressions {
            if let ExprKind::Bind { pattern, value, .. } = expr.kind {
                if let PatternKind::Name(name) =
                    &self.module.patterns[pattern.0].kind
                {
                    if let Some(fact) =
                        self.locals.get_mut(&(name.span.start, name.span.end))
                    {
                        fact.phase = self.typed.known[value.0].phase;
                        fact.demanded = self.typed.known[value.0].demanded;
                        fact.holding
                            .clone_from(&self.typed.known[value.0].holding);
                    }
                }
            }
        }
    }
}
