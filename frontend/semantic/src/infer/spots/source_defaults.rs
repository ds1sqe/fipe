//! Resolve defaults in their lexical scope and finalize their recorded uses.

use super::{Expected, Infer, Reason, Slot, SourceNodes, State};
use crate::{
    ast::ExprId, resolve::Origin, token::Span, typed::binding::Local,
    types::Scheme,
};
use alloc::{rc::Rc, vec::Vec};

impl Infer<'_> {
    fn scope_source_default(
        &self,
        typed: &mut crate::typed::Typed,
        value: ExprId,
        earlier: &[Slot],
    ) -> SourceNodes {
        let roots = core::iter::once(value).chain(
            typed
                .tests
                .iter()
                .filter(|test| test.expression.is_none())
                .map(|test| test.value),
        );
        let nodes = SourceNodes::collect(self.module, roots);
        for (index, ty) in typed.expressions.iter_mut().enumerate() {
            if !nodes.expressions.contains(&index) {
                *ty = None;
            }
        }
        for (index, cast) in typed.casts.iter_mut().enumerate() {
            if !nodes.expressions.contains(&index) {
                *cast = None;
            }
        }
        for (index, scheme) in typed.bindings.iter_mut().enumerate() {
            if !nodes.expressions.contains(&index) {
                *scheme = None;
            }
        }
        for (index, known) in typed.known.iter_mut().enumerate() {
            if !nodes.expressions.contains(&index) {
                *known = crate::typed::known::Known::default();
            }
        }
        typed
            .pattern_types
            .retain(|id, _| nodes.patterns.contains(id));
        typed
            .pattern_equals
            .retain(|id, _| nodes.patterns.contains(id));
        macro_rules! scoped { ($($field:ident),*) => { $(typed.$field.retain(|site,_|nodes.sites.contains(site));)* }; }
        scoped!(
            selected,
            meaning_arguments,
            callee_types,
            accesses,
            roots,
            bound,
            conversions,
            rebuilds,
            rebuild_types,
            modes,
            supplied,
            constructor_fields,
            derived_defaults
        );
        typed
            .default_instances
            .retain(|(start, end, _), _| nodes.sites.contains(&(*start, *end)));
        typed.checks.retain(|check| match check.value {
            Some(id) => nodes.expressions.contains(&id.0),
            None => {
                nodes.sites.contains(&(check.place.start, check.place.end))
                    || check.receiving_call.is_some_and(|call| {
                        nodes.sites.contains(&(call.start, call.end))
                    })
            }
        });
        typed.facts.retain(|(site, _)| nodes.sites.contains(site));
        typed
            .warnings
            .retain(|w| nodes.sites.contains(&(w.span.start, w.span.end)));
        let mut locals = nodes.sites.clone();
        locals.extend(
            earlier.iter().map(|slot| (slot.site.start, slot.site.end)),
        );
        for id in &nodes.expressions {
            if let Some(crate::resolve::Target::Local { site }) =
                self.resolved.expr(ExprId(*id))
            {
                locals.insert((site.start, site.end));
            }
        }
        locals.extend(
            self.items
                .iter()
                .zip(&self.state.status)
                .filter(|(_, status)| matches!(status, super::Status::Done(_)))
                .map(|(item, _)| (item.site.start, item.site.end)),
        );
        locals.extend(
            typed
                .tests
                .iter()
                .map(|test| (test.self_site.start, test.self_site.end)),
        );
        typed.schemes.retain(|site, _| locals.contains(site));
        typed.frozen.retain(|(site, _)| locals.contains(site));
        typed
            .body_parameters
            .retain(|site, _| locals.contains(site));
        typed.hidden.retain(|site, _| locals.contains(site));
        nodes
    }

    fn source_default_context(
        &self,
        owner: &super::LexicalOwner,
        home: &Origin,
        resolved: &Rc<crate::resolve::Resolved>,
        earlier: &[Slot],
    ) -> Rc<super::LexicalContext> {
        let mut lexical = State::new(
            crate::types::Subst::default(),
            self.module.expressions.len(),
        );
        lexical.env.clone_from(&self.state.env);
        lexical.claims.clone_from(&self.state.claims);
        let globals = if self.state.lexical_owner.is_none() {
            &self.state.locals
        } else {
            &self
                .state
                .lexical_frames
                .iter()
                .rev()
                .find(|frame| frame.owner.is_none())
                .expect("unit lexical frame")
                .facts
                .locals
        };
        for (item, status) in self.items.iter().zip(&self.state.status) {
            if matches!(status, super::Status::Done(_)) {
                let site = (item.site.start, item.site.end);
                if let Some(local) = globals.get(&site) {
                    lexical.locals.insert(site, local.clone());
                }
            }
        }
        for prior in earlier.iter().filter(|s| s.name.is_some()) {
            lexical.locals.insert(
                (prior.site.start, prior.site.end),
                Local {
                    owner: None,
                    scheme: Scheme::mono(prior.ty.clone()),
                    heads: None,
                },
            );
        }
        Rc::new(super::LexicalContext {
            owner: owner.clone(),
            resolved: Rc::clone(resolved),
            self_type: self.self_type.clone(),
            home: Some(home.clone()),
            facts: super::LexicalFacts::capture(&lexical),
        })
    }

    fn resolve_source_default(
        &self,
        home: &Origin,
        value: ExprId,
        earlier: &[Slot],
    ) -> Option<Rc<crate::resolve::Resolved>> {
        let names: Vec<_> = earlier
            .iter()
            .filter_map(|s| Some((s.name.clone()?, s.site)))
            .collect();
        let (extra, errors) =
            crate::resolve::resolve_declared_expression_in_sources(
                self.module,
                self.declarations,
                home,
                value,
                &names,
                None,
                self.file_cache.sources(self.files),
            );
        if !errors.is_empty() {
            return None;
        }
        Some(Rc::new(crate::resolve::declared_overlay(
            self.resolved,
            &extra,
        )))
    }

    pub(super) fn source_default(
        &mut self,
        home: &Origin,
        slot: &Slot,
        earlier: &[Slot],
        stage: Span,
    ) -> Result<
        Option<crate::typed::DeclaredExpression>,
        Option<alloc::boxed::Box<Reason>>,
    > {
        let key = (home.clone(), slot.site);
        if self.state.defaults.contains(&key) {
            return Ok(None);
        }
        let Some(value) = slot.value else {
            return Err(None);
        };
        let Some(resolved) = self.resolve_source_default(home, value, earlier)
        else {
            return Err(None);
        };
        let token = Rc::new(super::DefaultOwner { key });
        let owner = Some(Rc::clone(&token));
        let context =
            self.source_default_context(&owner, home, &resolved, earlier);
        let provisional = crate::typed::DeclaredExpression {
            origin: home.clone(),
            value,
            resolved: Rc::clone(&resolved),
            typed: Rc::new(crate::typed::Typed::default()).into(),
        };
        let use_start = self.state.uses.len();
        self.journal_list(|state| &mut state.pending_defaults);
        self.state.pending_defaults.push(super::PendingDefault {
            context: Rc::clone(&context),
            earlier: earlier.to_vec(),
            instance: provisional,
            uses: Vec::new(),
            invocation: use_start..use_start,
            roots: alloc::collections::BTreeMap::new(),
        });
        // Selective rollback preserves the token but clears its temporary lookup maps.
        self.state.journal(super::trial::Undo::Capsule(context));
        let (instance, failure, uses, end, roots) =
            self.with_lexical_owner(&owner, |inner| {
                let error_start = inner.state.errors.len();
                let expected = Expected {
                    place_kind: slot.place_kind.clone(),
                    ty: slot.ty.clone(),
                    span: stage,
                    spot: true,
                    cast: true,
                };
                inner.expr(value, Some(&expected));
                inner.dots();
                // The common group's ordinary marks own literal/rebuild finishing.
                // Never drain its obligations at a lexical default return.
                let (mut typed, limits) = inner.default_checks(Some(value));
                let nodes =
                    inner.scope_source_default(&mut typed, value, earlier);
                let failure = inner.state.errors[error_start..]
                    .iter()
                    .chain(&limits)
                    .next()
                    .map(|error| alloc::boxed::Box::new(error.reason.clone()));
                inner.state.errors.truncate(error_start);
                let uses = inner
                    .state
                    .uses
                    .iter()
                    .cloned()
                    .enumerate()
                    .skip(use_start)
                    .filter(|(_, used)| {
                        super::same_owner(&used.lexical_owner, &owner)
                    })
                    .collect();
                let roots = typed
                    .roots
                    .keys()
                    .map(|site| (*site, inner.state.roots[site].clone()))
                    .collect();
                let _ = nodes;
                (
                    crate::typed::DeclaredExpression {
                        origin: home.clone(),
                        value,
                        resolved: Rc::clone(&resolved),
                        typed: Rc::new(typed).into(),
                    },
                    failure,
                    uses,
                    inner.state.uses.len(),
                    roots,
                )
            });
        self.journal_list(|state| &mut state.pending_defaults);
        let pending = self
            .state
            .pending_defaults
            .iter_mut()
            .find(|pending| super::same_owner(&pending.context.owner, &owner))
            .expect("registered default invocation");
        pending.instance = instance.clone();
        pending.uses = uses;
        pending.invocation = use_start..end;
        pending.roots = roots;
        failure.map_or_else(|| Ok(Some(instance)), |failure| Err(Some(failure)))
    }

    pub(super) fn finish_source_defaults(&mut self) {
        let plans = self.state.pending_defaults.clone();
        let mut replacements = Vec::new();
        for plan in plans.iter().rev() {
            let (mut refreshed, limits, saved_roots) =
                self.with_lexical_owner(&plan.context.owner, |inner| {
                    let (mut typed, limits) =
                        inner.default_checks(Some(plan.instance.value));
                    inner.scope_source_default(
                        &mut typed,
                        plan.instance.value,
                        &plan.earlier,
                    );
                    let roots = typed
                        .roots
                        .keys()
                        .map(|site| (*site, inner.state.roots[site].clone()))
                        .collect::<alloc::collections::BTreeMap<_, _>>();
                    (typed, limits, roots)
                });
            if !limits.is_empty() {
                self.state.errors.extend(limits);
                return;
            }
            // Keep provisional Rc identities until the exact child replacements below.
            let mut instance = plan.instance.clone();
            instance.typed = Rc::new(core::mem::take(&mut refreshed)).into();
            instance =
                super::record::replace_recorded(&instance, &replacements);
            let typed = instance.typed.make_mut();
            typed.schemes.extend(
                self.items.iter().zip(&self.state.status).filter_map(
                    |(item, status)| {
                        let super::Status::Done(member) = status else {
                            return None;
                        };
                        Some((
                            (item.site.start, item.site.end),
                            super::bind::applied(
                                &member.scheme,
                                &self.state.subst,
                            ),
                        ))
                    },
                ),
            );
            let Some(uses) = self.finalized_default_uses(
                plan,
                &instance.origin,
                instance.value,
            ) else {
                return;
            };
            self.complete_saved_references(typed, &uses, &saved_roots);
            typed.complete_references(&self.state.subst);
            let pending: Vec<_> = replacements
                .iter()
                .map(
                    |(_, instance): &(
                        Rc<crate::typed::Typed>,
                        crate::typed::DeclaredExpression,
                    )| Rc::clone(&instance.typed),
                )
                .collect();
            instance = super::record::apply_recorded_preserving(
                &instance,
                &self.state.subst,
                &pending,
            );
            replacements.push((Rc::clone(&plan.instance.typed), instance));
        }
        self.replace_source_defaults(&replacements);
        self.journal_list(|s| &mut s.pending_defaults);
        for plan in &mut self.state.pending_defaults {
            if let Some((_, instance)) = replacements
                .iter()
                .find(|(old, _)| Rc::ptr_eq(old, &plan.instance.typed))
            {
                plan.instance = instance.clone();
            }
        }
    }

    fn finalized_default_uses(
        &mut self,
        plan: &super::PendingDefault,
        origin: &Origin,
        value: ExprId,
    ) -> Option<Vec<super::Use>> {
        let mut uses = Vec::new();
        for (index, captured) in &plan.uses {
            let Some(current) = self.state.uses.get(*index).filter(|current| {
                current.item == captured.item
                    && super::same_owner(
                        &current.lexical_owner,
                        &captured.lexical_owner,
                    )
                    && current.span == captured.span
                    && current.ty == captured.ty
                    && current.owner == captured.owner
            }) else {
                self.error(
                    self.module.span,
                    Reason::DeclarationValue {
                        name: "default".into(),
                        origin: origin.clone(),
                        declaration: self.module.expressions[value.0].span,
                    },
                );
                return None;
            };
            let _ = current;
        }
        let owned_uses: Vec<_> = self
            .state
            .uses
            .iter()
            .cloned()
            .enumerate()
            .filter(|(_, used)| {
                super::same_owner(&used.lexical_owner, &plan.context.owner)
            })
            .collect();
        uses.extend(owned_uses.iter().map(|(_, used)| used.clone()));
        self.journal_list(|state| &mut state.pending_defaults);
        let current_plan = self
            .state
            .pending_defaults
            .iter_mut()
            .find(|pending| {
                super::same_owner(&pending.context.owner, &plan.context.owner)
            })
            .expect("final default owner");
        current_plan.uses = owned_uses;
        current_plan.invocation.end = self.state.uses.len();
        debug_assert!(plan
            .uses
            .iter()
            .all(|(index, _)| plan.invocation.contains(index)));
        Some(uses)
    }

    /// Seed retained lexical snapshots from the completed owner's actual checks.
    pub(super) fn finish_source_default_masks(
        &mut self,
        typed: &mut crate::typed::Typed,
    ) {
        // The complete source, not a pruned default body, owns helper masks.
        let authoritative = &typed.hidden;
        let seed: alloc::collections::BTreeMap<_, _> = self
            .items
            .iter()
            .zip(&self.state.status)
            .filter(|(_, status)| matches!(status, super::Status::Done(_)))
            .filter_map(|(item, _)| {
                let site = (item.site.start, item.site.end);
                authoritative.get(&site).map(|mask| (site, mask.clone()))
            })
            .collect();
        let phase1 = self.state.pending_defaults.clone();
        let mut finished = Vec::new();
        for plan in phase1.iter().rev() {
            let mut instance =
                super::record::replace_recorded(&plan.instance, &finished);
            let typed = instance.typed.make_mut();
            typed.hidden =
                self.record_hidden_seed(&typed.schemes, typed, &seed);
            finished.push((Rc::clone(&plan.instance.typed), instance));
        }
        self.replace_source_defaults(&finished);
        self.journal_list(|s| &mut s.pending_defaults);
        for plan in &mut self.state.pending_defaults {
            if let Some((_, instance)) = finished
                .iter()
                .find(|(old, _)| Rc::ptr_eq(old, &plan.instance.typed))
            {
                plan.instance = instance.clone();
            }
        }
        super::record::replace_typed(typed, &finished);
    }

    fn replace_source_defaults(
        &mut self,
        replacements: &[(
            Rc<crate::typed::Typed>,
            crate::typed::DeclaredExpression,
        )],
    ) {
        let defaults: Vec<_> = self
            .state
            .default_instances
            .iter()
            .map(|(at, instance)| {
                (*at, super::record::replace_recorded(instance, replacements))
            })
            .collect();
        for (at, instance) in defaults {
            self.set_default_instance(at, instance);
        }
        let bounds: Vec<_> = self
            .state
            .bound
            .iter()
            .map(|(at, bound)| {
                let mut bound = bound.clone();
                super::record::replace_bound(&mut bound, replacements);
                (*at, bound)
            })
            .collect();
        for (at, bound) in bounds {
            self.insert(|s| &mut s.bound, at, bound);
        }
        let defaults: Vec<_> = self
            .state
            .derived_defaults
            .iter()
            .map(|(at, default)| {
                let mut default = default.clone();
                super::record::replace_default(&mut default, replacements);
                (*at, default)
            })
            .collect();
        for (at, default) in defaults {
            self.insert(|s| &mut s.derived_defaults, at, default);
        }
        let accesses: Vec<_> = self
            .state
            .accesses
            .iter()
            .map(|(at, steps)| {
                let mut steps = steps.clone();
                for step in &mut steps {
                    if let Some(bound) = &mut step.bound {
                        super::record::replace_bound(bound, replacements);
                    }
                }
                (*at, steps)
            })
            .collect();
        for (at, steps) in accesses {
            self.insert(|s| &mut s.accesses, at, steps);
        }
        let roots: Vec<_> = self
            .state
            .roots
            .iter()
            .filter(|(_, saved)| saved.root.bound.is_some())
            .map(|(at, saved)| {
                let mut saved = saved.clone();
                if let Some(bound) = &mut saved.root.bound {
                    super::record::replace_bound(bound, replacements);
                }
                (*at, saved)
            })
            .collect();
        for (at, saved) in roots {
            self.insert(|s| &mut s.roots, at, saved);
        }
    }

    pub(super) fn default_checks(
        &mut self,
        value: Option<ExprId>,
    ) -> (crate::typed::Typed, Vec<super::Error>) {
        self.record_operations();
        let shapes = self.record_shapes();
        let dispatch = self.record_dispatch(&shapes);
        let recorded_rebuilds = self.state.rebuilds.clone();
        let recorded_modes = self.state.modes.clone();
        let recorded_expressions = self
            .state
            .types
            .iter()
            .map(|ty| ty.as_ref().map(|ty| self.apply(ty)))
            .collect();
        let recorded_supplied = self.state.supplied.clone();
        let recorded_checks = self
            .state
            .checks
            .iter()
            .cloned()
            .map(|mut check| {
                check.target = check.target.map(|ty| self.apply(&ty));
                check
            })
            .collect();
        let recorded_frozen = self
            .state
            .locals
            .iter()
            .map(|(site, local)| (*site, local.clone()))
            .collect();
        let mut typed = self.record_decisions();
        typed.dispatch = dispatch;
        typed.shapes = shapes;
        typed.rebuilds = recorded_rebuilds;
        typed.modes = recorded_modes;
        typed.expressions = recorded_expressions;
        typed.supplied = recorded_supplied;
        typed.checks = recorded_checks;
        typed.frozen = recorded_frozen;
        let entries: Vec<_> = self
            .state
            .entries
            .iter()
            .map(|(id, ty, span, kind, variable, receiving_call)| {
                (
                    *id,
                    self.apply(ty),
                    *span,
                    kind.clone(),
                    *variable,
                    *receiving_call,
                )
            })
            .collect();
        let errors = crate::limits::check(
            &self.limit_inputs(),
            &entries,
            value,
            &mut typed,
        );
        typed.hidden = self.record_hidden(&typed.schemes, &typed);
        (typed, errors)
    }
}
