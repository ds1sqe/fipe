//! Finish inference and complete references in typed records.
use super::{bind, Error, Generalized, Infer, SavedRoot, Status, Use};
use crate::{
    ast::Entry,
    resolve::Origin,
    typed::{files::FileCache, Selected, Typed},
    types::{Subst, Type},
};
use alloc::{collections::BTreeMap, vec::Vec};

impl Infer<'_> {
    pub(super) fn record_decisions(&self) -> Typed {
        let mut decisions = self.state.decisions();
        let subst = &self.state.subst;
        decisions.casts = self
            .state
            .casts
            .iter()
            .map(|cast| {
                cast.as_ref().map(|cast| {
                    alloc::boxed::Box::new(crate::typed::Cast {
                        operation: cast
                            .operation
                            .as_ref()
                            .map(|operation| operation.applied(subst)),
                        row: cast.row,
                        from: subst.apply(&cast.from),
                        to: subst.apply(&cast.to),
                    })
                })
            })
            .collect();
        decisions.constructors = self.file_cache.used_constructors();
        decisions.schemes.extend(
            self.items.iter().zip(&self.state.status).filter_map(
                |(item, status)| {
                    let Status::Done(scheme) = status else {
                        return None;
                    };
                    Some((
                        (item.site.start, item.site.end),
                        bind::applied(&scheme.scheme, &self.state.subst),
                    ))
                },
            ),
        );
        if self.state.errors.is_empty() {
            self.complete_owned_references(&mut decisions);
            decisions.complete_references(&self.state.subst);
        }
        decisions.hidden = self.record_hidden(&decisions.schemes, &decisions);
        decisions
    }

    fn owned_arguments(
        &self,
        member: &Generalized,
        ty: &Type,
        actual_owner: &Type,
    ) -> Vec<Type> {
        let mut subst = self.state.subst.clone();
        let fresh: Vec<_> = member
            .scheme
            .variables
            .iter()
            .map(|v| (*v, Type::Var(subst.fresh())))
            .collect();
        subst
            .unify(&crate::types::replace(&member.scheme.ty, &fresh), ty)
            .expect("checked member reference");
        subst
            .unify(
                &crate::types::replace(
                    member.owner.as_ref().expect("member owner"),
                    &fresh,
                ),
                actual_owner,
            )
            .expect("checked member owner");
        fresh.iter().map(|(_, ty)| subst.apply(ty)).collect()
    }

    fn local_member(
        &self,
        selected: &crate::typed::Selected,
    ) -> Option<&Generalized> {
        let crate::typed::Selected::Value {
            origin: Origin::This,
            site,
        } = selected
        else {
            return None;
        };
        let index = self.items.iter().position(|item| item.site == *site)?;
        let Status::Done(member) = &self.state.status[index] else {
            return None;
        };
        member.owner.as_ref()?;
        Some(member)
    }

    pub(super) fn complete_owned_references(&self, decisions: &mut Typed) {
        self.complete_saved_references(
            decisions,
            &self.state.uses,
            &self.state.roots,
        );
    }
    pub(super) fn complete_saved_references(
        &self,
        decisions: &mut Typed,
        uses: &[Use],
        roots: &BTreeMap<(usize, usize), SavedRoot>,
    ) {
        for used in uses.iter().filter(|u| u.checked) {
            let Status::Done(member) = &self.state.status[used.item] else {
                continue;
            };
            let (Some(_), Some(owner)) = (&member.owner, &used.owner) else {
                continue;
            };
            decisions.meaning_arguments.insert(
                (used.span.start, used.span.end),
                self.owned_arguments(member, &used.ty, owner),
            );
        }
        for access in decisions.accesses.values_mut().flatten() {
            let Some(member) = self.local_member(&access.selected) else {
                continue;
            };
            access.meanings =
                self.owned_arguments(member, &access.callee, &access.head);
        }
        for (site, root) in &mut decisions.roots {
            let saved = &roots[site];
            let (Some(member), Some(owner)) =
                (self.local_member(&root.selected), &saved.owner)
            else {
                continue;
            };
            root.meanings = self.owned_arguments(member, &saved.callee, owner);
        }
        for row in decisions
            .dispatch
            .iter_mut()
            .flat_map(|dispatch| &mut dispatch.rows)
        {
            if let Some(member) = self.local_member(&row.selected) {
                row.meanings =
                    self.owned_arguments(member, &row.ty, &row.receiver);
            }
        }
    }

    #[must_use]
    pub fn finish(mut self) -> (Typed, Vec<Error>) {
        self.check_conversions();
        self.dots();
        self.default_literals(0, &[], &[]);
        self.finish_dots();
        self.solve_families(true);
        self.finish_rebuilds();
        let main = self.main_type();
        self.finish_rebuilds();
        self.settle_phantoms();
        self.left_members();
        self.record_supplied_tests();
        self.record_operations();
        let shapes = self.record_shapes();
        let unsolved = self.settle();
        let mut dispatch = self.record_dispatch(&shapes);
        loop {
            let requests: alloc::collections::BTreeSet<_> = dispatch
                .iter()
                .map(|dispatch| (dispatch.name.clone(), dispatch.receiverless))
                .collect();
            self.record_dispatch_input_tests(&dispatch);
            if !self.state.errors.is_empty() {
                break;
            }
            if self
                .dispatch_requests()
                .iter()
                .all(|request| requests.contains(request))
            {
                break;
            }
            // New checked row-input tests can call generic helpers. Rebuild
            // rows only when their finite semantic request set grows.
            dispatch = self.record_dispatch(&shapes);
        }
        let (frozen, weak, session_variables) = self.frozen();
        let decisions = self.record_decisions();
        let inputs = self.limit_inputs();
        let documentation = self.documentation();
        let subst = &self.state.subst;
        let mut typed = decisions;
        typed.documentation = documentation;
        typed.dispatch = dispatch;
        typed.shapes = shapes;
        typed.declared = self.file_cache.used();
        typed.constructors = self.file_cache.used_constructors();
        typed.main = Some(subst.apply(&main));
        typed.rebuilds = core::mem::take(&mut self.state.rebuilds);
        typed.modes = core::mem::take(&mut self.state.modes);
        typed.warnings = core::mem::take(&mut self.state.warnings);
        typed.expressions = self
            .state
            .types
            .iter()
            .map(|ty| ty.as_ref().map(|ty| subst.apply(ty)))
            .collect();
        typed.bindings = self
            .state
            .bindings
            .iter()
            .map(|scheme| scheme.as_ref().map(|s| bind::applied(s, subst)))
            .collect();
        typed.unsolved = unsolved;
        typed.supplied = core::mem::take(&mut self.state.supplied);
        typed.checks = core::mem::take(&mut self.state.checks)
            .into_iter()
            .map(|mut check| {
                check.target = check.target.map(|ty| subst.apply(&ty));
                check
            })
            .collect();
        typed.known = Vec::new();
        typed.facts = Vec::new();
        typed.frozen = frozen;
        typed.weak = weak;
        typed.session_variables = session_variables;
        typed.weak_before = self.weak;
        let entries: Vec<_> = self
            .state
            .entries
            .iter()
            .map(|(id, ty, span, kind, variable, receiving_call)| {
                (
                    *id,
                    subst.apply(ty),
                    *span,
                    kind.clone(),
                    *variable,
                    *receiving_call,
                )
            })
            .collect();
        let mut errors = core::mem::take(&mut self.state.errors);
        errors
            .extend(crate::limits::check(&inputs, &entries, None, &mut typed));
        errors.extend(self.generic_value_tests(&typed));
        typed.hidden = self.record_hidden(&typed.schemes, &typed);
        import_checks(self.file_cache, &mut typed);
        errors.sort_by_key(|error| (error.span.start, error.span.end));
        (typed, errors)
    }
}

impl Typed {
    /// Recursive uses were checked monomorphically before generalization.
    pub(super) fn complete_references(&mut self, subst: &Subst) {
        for usage in self.host_uses.values_mut() {
            *usage = usage.applied(subst);
        }
        for row in self
            .dispatch
            .iter_mut()
            .flat_map(|dispatch| &mut dispatch.rows)
        {
            row.host_contract =
                row.host_contract.as_ref().map(|usage| usage.applied(subst));
        }
        for contract in self.member_contracts.values_mut() {
            contract.selected = contract.selected.applied(subst);
            contract.meanings =
                contract.meanings.iter().map(|ty| subst.apply(ty)).collect();
            contract.receiver = subst.apply(&contract.receiver);
            contract.callable = subst.apply(&contract.callable);
        }
        for (span, selected) in &self.selected {
            let Selected::Value {
                origin: crate::resolve::Origin::This,
                site,
            } = selected
            else {
                continue;
            };
            let Some(scheme) = self.schemes.get(&(site.start, site.end)) else {
                continue;
            };
            if self
                .meaning_arguments
                .get(span)
                .is_some_and(|args| args.len() == scheme.variables.len())
            {
                continue;
            }
            let Some(actual) = self.callee_types.get(span) else {
                continue;
            };
            let mut subst = subst.clone();
            let fresh: Vec<_> = scheme
                .variables
                .iter()
                .map(|var| (*var, Type::Var(subst.fresh())))
                .collect();
            let template = crate::types::replace(&scheme.ty, &fresh);
            subst
                .unify(&template, actual)
                .expect("checked reference matches its scheme");
            self.meaning_arguments.insert(
                *span,
                fresh.iter().map(|(_, ty)| subst.apply(ty)).collect(),
            );
        }
    }
}

fn import_checks(cache: &FileCache, typed: &mut Typed) {
    for (stem, checked) in cache.files.borrow().iter() {
        for check in &checked.typed.checks {
            if check.place_origin != Origin::This {
                continue;
            }
            let mut check = check.clone();
            check.place_origin = Origin::File(stem.clone());
            if check.limit_origin == Origin::This {
                check.limit_origin = Origin::File(stem.clone());
            }
            check.target = check
                .target
                .map(|ty| ty.rehome(&Origin::File(stem.clone())));
            check.known.rehome(&Origin::File(stem.clone()));
            typed.checks.push(check);
        }
    }
}

impl Infer<'_> {
    pub(super) fn main_type(&mut self) -> Type {
        let mut main = self
            .module
            .entries
            .iter()
            .rev()
            .find_map(|entry| {
                if let Entry::Line(id) = entry {
                    self.state.types[id.0].clone()
                } else {
                    None
                }
            })
            .unwrap_or(Type::Unit);
        for lift in core::mem::take(&mut self.state.main_lifts)
            .into_iter()
            .rev()
        {
            main = self.rebuild(
                &self.apply(&lift.value),
                true,
                main,
                lift.span,
                lift.span,
            );
        }
        main
    }
}
