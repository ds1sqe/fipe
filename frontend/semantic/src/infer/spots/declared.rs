//! Type expressions and constructor groups in their declaring modules.

use super::{Expected, Infer, Key, Reason, Slot, State};
use crate::{
    ast::ExprId,
    resolve::Origin,
    token::Span,
    typed::{binding::Local, files::Constructor},
    types::{Scheme, Type},
};
use alloc::{rc::Rc, string::String, vec, vec::Vec};

/// Outside slots renamed into the default's module, with its names resolved.
struct DeclaredInputs {
    same_file: bool,
    foreign: Option<Vec<bool>>,
    earlier: Vec<(String, Span, Type)>,
    resolved: Rc<crate::resolve::Resolved>,
    resolve_errors: Vec<crate::resolve::Error>,
    slot: Slot,
}

impl Infer<'_> {
    /// Step 4 for a callee declared elsewhere: its spot default, typed
    /// in its declaring module against the spot. Its errors are the
    /// declaration's; what it solves is this application's.
    pub(super) fn declared_default(
        &mut self,
        home: &Origin,
        slots: &[Slot],
        index: usize,
        stage: Span,
    ) {
        if self.declared_home.as_ref() == Some(home) {
            match self.source_default(
                home,
                &slots[index],
                &slots[..index],
                stage,
            ) {
                Ok(Some(instance)) => self.set_default_instance(
                    (stage.start, stage.end, index),
                    instance,
                ),
                Ok(None) => {}
                Err(cause) => self.error(
                    stage,
                    Reason::Default {
                        name: slots[index].name.clone().unwrap_or_default(),
                        cause,
                    },
                ),
            }
            return;
        }
        let (_, valid) = self.declared_expression(
            home,
            &slots[index],
            &slots[..index],
            stage,
            true,
        );
        if valid.is_ok() {
            if let Some(value) = slots[index].value {
                if let Some(recorded) = self
                    .file_cache
                    .expressions
                    .borrow()
                    .get(&(home.clone(), value.0))
                    .cloned()
                {
                    self.set_default_instance(
                        (stage.start, stage.end, index),
                        recorded,
                    );
                }
            }
        }
        if let Err(cause) = valid {
            self.error(
                stage,
                Reason::Default {
                    name: slots[index].name.clone().unwrap_or_default(),
                    cause,
                },
            );
        }
    }

    pub(in super::super) fn declared_expression(
        &mut self,
        home: &Origin,
        slot: &Slot,
        earlier: &[Slot],
        stage: Span,
        is_default: bool,
    ) -> (Scheme, Result<(), Option<alloc::boxed::Box<Reason>>>) {
        self.declared_context(home, slot, earlier, stage, is_default, None)
    }

    /// A declared expression typed in its own module against its slot.
    /// `Err` carries the first error of that typing, none when a name
    /// of the expression did not resolve.
    pub(in super::super) fn declared_context(
        &mut self,
        home: &Origin,
        slot: &Slot,
        earlier: &[Slot],
        stage: Span,
        is_default: bool,
        owner: Option<&Type>,
    ) -> (Scheme, Result<(), Option<alloc::boxed::Box<Reason>>>) {
        // Recursive defaults use their signatures. Evaluation decides termination.
        let key = (home.clone(), slot.site);
        if self.state.defaults.contains(&key) {
            return (Scheme::mono(slot.ty.clone()), Ok(()));
        }
        let (Some(module), Some(value)) = (self.owner(home), slot.value) else {
            return (Scheme::mono(slot.ty.clone()), Err(None));
        };
        // A limited type's test is closed over its owner and shares no
        // state with the line, so a test recorded earlier, in this
        // session or this unit, is read back rather than typed again.
        if *home != Origin::This
            && owner.is_some()
            && self
                .file_cache
                .expression(&(home.clone(), value.0))
                .is_some()
        {
            return (Scheme::mono(slot.ty.clone()), Ok(()));
        }
        let DeclaredInputs {
            same_file,
            foreign,
            earlier,
            resolved,
            resolve_errors,
            ref slot,
        } = self.declared_inputs(home, slot, earlier, owner, module, value);
        let mut inner = self.inner(module, &resolved, home, key, earlier);
        if let Some(owner) = owner {
            inner.assume_test_owner(owner, slot.site);
        }
        let (scheme, mut typed, errors) =
            inner.check_declared_body(value, slot, stage, is_default);
        if !is_default {
            inner.finish_declared_binding(
                &mut typed,
                slot.site,
                &scheme,
                &resolve_errors,
                &errors,
            );
        }
        let valid =
            if resolve_errors.is_empty() {
                inner.state.errors.iter().chain(&errors).next().map_or(
                    Ok(()),
                    |error| {
                        Err(Some(alloc::boxed::Box::new(error.reason.clone())))
                    },
                )
            } else {
                Err(None)
            };
        let recorded = valid.is_ok().then(|| typed.clone());
        if owner.is_none() && is_default {
            self.adopt_checks(
                core::mem::take(&mut typed.checks),
                home,
                stage,
                !same_file,
            );
        }
        let owed = inner
            .state
            .obligations
            .into_iter()
            .filter(|_| owner.is_none())
            .collect();
        self.adopt_solutions(
            inner.state.subst,
            owed,
            foreign.as_deref(),
            home,
            stage,
        );
        self.record_declared(home, value, resolved, recorded);
        let scheme = if foreign.is_some() {
            scheme.rehome(home)
        } else {
            scheme
        };
        (scheme, valid)
    }

    /// Rename the supplied slots and resolve the default against earlier names.
    fn declared_inputs(
        &self,
        home: &Origin,
        slot: &Slot,
        earlier: &[Slot],
        owner: Option<&Type>,
        module: &crate::ast::Module,
        value: ExprId,
    ) -> DeclaredInputs {
        // A file's default is typed as the file types it, naming the
        // file's own declarations as the file does; what the outside
        // supplies is renamed in, what it solves and owes renamed out.
        let same_file = matches!(home, Origin::File(stem) if self.checked_file_scope.as_ref() == Some(stem));
        let foreign =
            (owner.is_none() && matches!(home, Origin::File(_)) && !same_file)
                .then(|| self.state.subst.solved());
        let supplied = |ty: &Type| {
            if foreign.is_some() {
                ty.unhome(home)
            } else {
                ty.clone()
            }
        };
        let earlier: Vec<_> = earlier
            .iter()
            .filter_map(|slot| {
                Some((slot.name.clone()?, slot.site, supplied(&slot.ty)))
            })
            .collect();
        let names: Vec<_> = earlier
            .iter()
            .map(|(name, site, _)| (name.clone(), *site))
            .collect();
        let (resolved, resolve_errors) =
            self.default_resolution(home, module, value, &names, owner);
        let slot = Slot {
            ty: supplied(&slot.ty),
            ..slot.clone()
        };
        DeclaredInputs {
            same_file,
            foreign,
            earlier,
            resolved,
            resolve_errors,
            slot,
        }
    }

    /// Record the binding and complete its references on success.
    fn finish_declared_binding(
        &self,
        typed: &mut crate::typed::Typed,
        site: Span,
        scheme: &Scheme,
        resolve_errors: &[crate::resolve::Error],
        errors: &[super::Error],
    ) {
        typed.schemes.insert((site.start, site.end), scheme.clone());
        if resolve_errors.is_empty()
            && self.state.errors.is_empty()
            && errors.is_empty()
        {
            self.complete_owned_references(typed);
            typed.complete_references(&self.state.subst);
        }
        typed.hidden = self.record_hidden(&typed.schemes, typed);
    }

    fn record_declared(
        &self,
        home: &Origin,
        value: ExprId,
        resolved: Rc<crate::resolve::Resolved>,
        recorded: Option<crate::typed::Typed>,
    ) {
        if let Some(typed) = recorded {
            self.file_cache.record(
                (home.clone(), value.0),
                crate::typed::DeclaredExpression {
                    origin: home.clone(),
                    value,
                    resolved,
                    typed: Rc::new(typed).into(),
                },
            );
        }
    }

    /// The inner typing's solutions and a default's obligations become
    /// this unit's; a file's are renamed to the file's home.
    fn adopt_solutions(
        &mut self,
        subst: crate::types::Subst,
        owed: Vec<super::Owed>,
        foreign: Option<&[bool]>,
        home: &Origin,
        stage: Span,
    ) {
        self.state.subst = subst;
        if let Some(solved) = foreign {
            self.state.subst.rehome_since(solved, home);
        }
        for mut owed in owed {
            owed.span = stage;
            if foreign.is_some() {
                owed.obligation = owed.obligation.map(|ty| ty.rehome(home));
            }
            self.push_owed(owed);
        }
    }

    /// What an expression of `home` sees besides its own module: this
    /// unit's locals and items, a file's bindings typed with the file;
    /// a line's bindings are the frame's, found by the lookup.
    fn scope_inner(&self, inner: &mut Infer<'_>, home: &Origin) {
        match home {
            Origin::This => {
                inner.state.locals.clone_from(&self.state.locals);
                inner.state.status.clone_from(&self.state.status);
                inner.items.clone_from(&self.items);
                inner.groups.clone_from(&self.groups);
                inner.self_type.clone_from(&self.self_type);
                inner
                    .checked_file_scope
                    .clone_from(&self.checked_file_scope);
            }
            Origin::File(stem) => {
                inner.state.locals.extend(self.file_locals(stem));
                if self.checked_file(stem).is_some() {
                    inner.checked_file_scope = Some(stem.clone());
                }
            }
            _ => {}
        }
    }
}

impl<'a> Infer<'a> {
    /// An inference over `module` for one declared expression of `home`,
    /// continuing this unit's substitution, with the earlier spots as
    /// locals and `key` among the defaults being typed.
    fn inner<'r>(
        &mut self,
        module: &'r crate::ast::Module,
        resolved: &'r crate::resolve::Resolved,
        home: &Origin,
        key: (Origin, Span),
        earlier: Vec<(String, Span, Type)>,
    ) -> Infer<'r>
    where
        'a: 'r,
    {
        let subst = core::mem::take(&mut self.state.subst);
        let mut inner = Infer {
            capture_contracts: self.capture_contracts,
            capture_intrinsics: self.capture_intrinsics,
            source_contracts: self.source_contracts.clone(),
            contract_modules: self.contract_modules.clone(),
            module,
            resolved,
            declarations: self.declarations,
            files: self.files,
            frame: self.frame,
            visiting: self.visiting.clone(),
            file_cache: self.file_cache,
            indexes: self.indexes.clone(),
            declared_names: self.declared_names.clone(),
            expression_ids: Rc::new(super::expression_ids(module)),
            operators: Rc::new(super::operators(module)),
            weak: self.weak,
            state: State::new(subst, module.expressions.len()),
            items: Vec::new(),
            groups: Vec::new(),
            self_type: None,
            declared_home: None,
            declared_claim: None,
            checked_file_scope: None,
            caller_this: match home {
                Origin::Prelude | Origin::Commands | Origin::Host(_) => true,
                Origin::File(_) => false,
                Origin::This | Origin::Line(_) => self.caller_this,
            },
        };
        self.scope_inner(&mut inner, home);
        inner.state.defaults.clone_from(&self.state.defaults);
        inner.state.defaults.push(key);
        for (_, site, ty) in earlier {
            let local = Local {
                owner: None,
                scheme: Scheme::mono(ty),
                heads: None,
            };
            inner.state.locals.insert((site.start, site.end), local);
        }
        inner
    }

    /// A default's limit checks, listed at this call with their limits
    /// kept in the declaring module.
    fn adopt_checks(
        &mut self,
        checks: Vec<crate::typed::plan::Check>,
        home: &Origin,
        stage: Span,
        rehome_types: bool,
    ) {
        for mut check in checks {
            check.role = crate::typed::plan::CheckRole::CallerReport;
            check.place = stage;
            check.receiving_call = None;
            check.frequency = crate::limits::frequency(self.module, stage);
            check.place_origin = Origin::This;
            if check.limit_origin == Origin::This {
                check.limit_origin = home.clone();
            }
            if rehome_types {
                check.target = check.target.map(|ty| ty.rehome(home));
                check.known.rehome(home);
            }
            self.state.checks.push(check);
        }
    }
    /// The resolution a declared expression is typed under: its own
    /// module's for this unit, an accepted line or a file, which saw the
    /// frame and the module's bindings; a declaration's is built here.
    fn default_resolution(
        &self,
        home: &Origin,
        module: &crate::ast::Module,
        value: ExprId,
        names: &[(String, Span)],
        owner: Option<&Type>,
    ) -> (Rc<crate::resolve::Resolved>, Vec<crate::resolve::Error>) {
        let owner_name = owner.and_then(|ty| {
            if let Type::Named { name, .. } = ty {
                Some(name.name.as_str())
            } else {
                None
            }
        });
        let own = match home {
            Origin::This => Some(Rc::new(self.resolved.clone())),
            Origin::Line(line) => self
                .frame
                .and_then(|frame| frame.lines().get(*line))
                .map(|line| Rc::new(line.resolved.clone())),
            Origin::File(stem) => {
                self.checked_file(stem).map(|file| file.resolved)
            }
            _ => None,
        };
        if let Some(resolved) = own {
            return (resolved, Vec::new());
        }
        let (resolved, errors) =
            crate::resolve::resolve_declared_expression_in_sources(
                module,
                self.declarations,
                home,
                value,
                names,
                owner_name,
                self.file_cache.sources(self.files),
            );
        (Rc::new(resolved), errors)
    }

    fn check_declared_body(
        &mut self,
        value: ExprId,
        slot: &Slot,
        stage: Span,
        is_default: bool,
    ) -> (Scheme, crate::typed::Typed, Vec<super::Error>) {
        let expected = Expected {
            place_kind: slot.place_kind.clone(),
            ty: slot.ty.clone(),
            span: stage,
            spot: is_default,
            cast: true,
        };
        let mark = self.mark();
        self.expr(value, Some(&expected));
        self.dots();
        let scheme = if is_default {
            // A literal default at a spot still open chooses with the
            // call's other literals, not alone.
            if !matches!(self.apply(&slot.ty), Type::Var(_)) {
                self.default_literals(0, &[], &[]);
            }
            Scheme::mono(self.apply(&slot.ty))
        } else {
            let annotated = self.module.entries.iter().any(|entry| {
                let crate::ast::Entry::Line(id) = entry else {
                    return false;
                };
                let crate::ast::ExprKind::Bind {
                    pattern,
                    annotation: Some(_),
                    value: bound,
                    ..
                } = &self.module.expressions[id.0].kind
                else {
                    return false;
                };
                let pattern = &self.module.patterns[pattern.0];
                if *bound != value {
                    return false;
                }
                pattern.span == slot.site
                    && matches!(&pattern.kind, crate::ast::PatternKind::Name(name)
                        if name.segments.last().map(String::as_str) == slot.name.as_deref())
            });
            self.generalize(
                &[super::bind::Part {
                    owner: None,
                    ty: slot.ty.clone(),
                    site: slot.site,
                    annotated,
                }],
                mark,
                &[],
            )
            .remove(0)
            .scheme
        };
        self.finish_dots();
        self.settle();
        self.record_supplied_tests();
        let (typed, errors) = self.default_checks(Some(value));
        (scheme, typed, errors)
    }

    pub(in super::super) fn constructor_error(
        &mut self,
        home: &Origin,
        name: &str,
        site: Span,
    ) -> Option<Local> {
        self.error(
            self.module.span,
            Reason::DeclarationValue {
                name: name.into(),
                origin: home.clone(),
                declaration: site,
            },
        );
        None
    }

    pub(in super::super) fn supplied_constructor(
        &mut self,
        home: &Origin,
        name: &str,
        module: &crate::ast::Module,
        site: Span,
    ) -> Option<Local> {
        let key = (home.clone(), site);
        if let Some(cached) = self.file_cache.constructor(&key) {
            return match cached {
                Constructor::Checking(local)
                | Constructor::Checked(local, _) => Some(local),
                Constructor::Failed => self.constructor_error(home, name, site),
            };
        }
        self.file_cache
            .constructor_scopes
            .borrow_mut()
            .push((key.clone(), alloc::collections::BTreeSet::new()));
        let mut state = self.check_constructor_group(home, name, module, site);
        let (_, dependencies) = self
            .file_cache
            .constructor_scopes
            .borrow_mut()
            .pop()
            .expect("constructor check scope");
        if let Constructor::Checked(_, source) = &mut state {
            source.dependencies = dependencies.into_iter().collect();
            for cached in self.file_cache.constructors.borrow_mut().values_mut()
            {
                if let Constructor::Checked(_, sibling) = cached {
                    if Rc::ptr_eq(&sibling.typed, &source.typed) {
                        sibling.dependencies.clone_from(&source.dependencies);
                    }
                }
            }
        }
        self.file_cache
            .constructors
            .borrow_mut()
            .insert(key.clone(), state);
        if let Some(Constructor::Checked(local, _)) =
            self.file_cache.constructor(&key)
        {
            Some(local)
        } else {
            self.constructor_error(home, name, site)
        }
    }

    fn pending_constructor(&mut self, index: usize, site: Span) -> Local {
        // A recursive caller already knows a constructor returns its owning Self.
        let mut result = self.items[index].ty.clone();
        while let Type::Function { result: next, .. } = result {
            result = *next;
        }
        let owner = self.groups[self.items[index].group].self_type.clone();
        if matches!(self.items[index].body, Some(super::Body::Arms(_))) {
            if let Some(owner) = &owner {
                self.unify(owner, &result, site, site);
            }
        }
        Local {
            owner: matches!(
                self.items[index].body,
                Some(super::Body::Value(_))
            )
            .then_some(owner)
            .flatten(),
            scheme: Scheme::mono(self.apply(&self.items[index].ty)),
            heads: self.items[index].heads.clone(),
        }
    }

    fn check_constructor_group(
        &mut self,
        home: &Origin,
        name: &str,
        module: &crate::ast::Module,
        site: Span,
    ) -> Constructor {
        let key = (home.clone(), site);
        let (resolved, resolver_groups) =
            crate::resolve::resolve_declared_source_in_sources(
                module,
                self.declarations,
                home,
                self.file_cache.sources(self.files),
            );
        let resolved = Rc::new(resolved);
        let mut inner =
            self.inner(module, &resolved, home, key.clone(), Vec::new());
        inner.declared_home = Some(home.clone());
        inner.declare();
        inner.declare_source_bindings();
        let Some(index) = inner.items.iter().position(|item| item.site == site).or_else(|| {
            module.entries.iter().any(|entry| matches!(entry, crate::ast::Entry::Item(crate::ast::Item { kind: crate::ast::ItemKind::Impl { members, .. }, .. }) if members.iter().any(|m| matches!(m, crate::ast::ImplMember::Constructor { arm, .. } if arm.span == site))))
                .then(|| inner.item_index(&Key::Constructor(name.into()))).flatten()
        }) else { self.state.subst = inner.state.subst; return Constructor::Failed; };
        let pending = inner.pending_constructor(index, site);
        inner
            .file_cache
            .constructors
            .borrow_mut()
            .insert(key, Constructor::Checking(pending));
        let _callee = inner.item_callee(index, site);
        inner.finish_dots();
        inner.settle();
        let reached: Vec<_> = inner
            .items
            .iter()
            .zip(&inner.state.status)
            .filter(|(_, status)| matches!(status, super::Status::Done(_)))
            .map(|(item, _)| item.site)
            .collect();
        let resolve_valid = resolver_groups.iter().all(|(span, errors)| {
            errors.is_empty()
                || !reached.iter().any(|site| {
                    span.start <= site.start && site.end <= span.end
                })
        });
        if resolve_valid && inner.state.errors.is_empty() {
            inner.finish_source_defaults();
            inner.record_supplied_tests();
        }
        let (frozen, _, _) = inner.frozen();
        let local = frozen
            .iter()
            .find(|(at, _)| *at == (site.start, site.end))
            .map(|(_, local)| local.clone());
        let (mut typed, limits) =
            if resolve_valid && inner.state.errors.is_empty() {
                inner.default_checks(None)
            } else {
                (crate::typed::Typed::default(), Vec::new())
            };
        typed.frozen.clone_from(&frozen);
        let valid =
            resolve_valid && inner.state.errors.is_empty() && limits.is_empty();
        if valid {
            inner.finish_source_default_masks(&mut typed);
        }
        let roots = inner.reached_source_roots();
        let subst = inner.state.subst;
        let owed = inner.state.obligations;
        self.adopt_solutions(subst, owed, None, home, self.module.span);
        if !valid {
            return Constructor::Failed;
        }
        for plan in &inner.state.pending_defaults {
            self.file_cache.record(
                (home.clone(), plan.instance.value.0),
                plan.instance.clone(),
            );
        }
        let source = crate::typed::DeclaredConstructor {
            home: home.clone(),
            dependencies: Vec::new(),
            roots,
            resolved,
            typed: Rc::new(typed).into(),
        };
        // Publish only finalized reached locals; every entry shares the same source transaction.
        for (at, local) in frozen {
            if reached.iter().any(|site| at == (site.start, site.end)) {
                self.file_cache.constructors.borrow_mut().insert(
                    (
                        home.clone(),
                        Span {
                            start: at.0,
                            end: at.1,
                        },
                    ),
                    Constructor::Checked(local, source.clone()),
                );
            }
        }
        local.map_or(Constructor::Failed, |local| {
            Constructor::Checked(local, source)
        })
    }

    fn reached_source_roots(&self) -> Vec<ExprId> {
        self.items
            .iter()
            .zip(&self.state.status)
            .filter(|(_, status)| matches!(status, super::Status::Done(_)))
            .flat_map(|(item, _)| match &item.body {
                Some(super::Body::Value(value)) => vec![*value],
                Some(super::Body::Arms(arms)) => arms
                    .iter()
                    .flat_map(|arm| {
                        arm.guard.into_iter().chain(core::iter::once(arm.body))
                    })
                    .collect(),
                None => Vec::new(),
            })
            .collect()
    }
}
