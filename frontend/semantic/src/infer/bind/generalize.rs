//! Generalize bindings into schemes with their variables and obligations.

use super::{rigids, Infer, Mark, Owed, Part};
use crate::{
    infer::{Error, Generalized, Lit, Reason, Status},
    limits::meanings::unrigid,
    token::Span,
    types::{Obligation, Scheme, Type, Var},
};
use alloc::{string::String, vec::Vec};

impl Infer<'_> {
    /// The free variables of the environment: every monomorphic type in
    /// scope, every use held until its group is typed, the session's
    /// weak variables, and every item typed without a scheme, except
    /// `group`.
    pub(super) fn environment(&self, group: &[usize]) -> Vec<Var> {
        let mut vars = Vec::new();
        let mut seen = alloc::collections::BTreeSet::new();
        for ty in &self.state.env {
            super::gather(&self.apply(ty), &mut seen, &mut vars);
        }
        for used in &self.state.deferred {
            super::gather(&self.apply(&used.ty), &mut seen, &mut vars);
            if let Some(owner) = &used.owner {
                super::gather(&self.apply(owner), &mut seen, &mut vars);
            }
        }
        for var in 0..self.weak {
            let ty = self.apply(&Type::Var(Var(var)));
            super::gather(&ty, &mut seen, &mut vars);
        }
        for (index, item) in self.items.iter().enumerate() {
            let live = match self.state.status[index] {
                Status::Typing => !group.contains(&index),
                Status::Pending | Status::Done(_) => false,
            };
            if live {
                super::gather(&self.apply(&item.ty), &mut seen, &mut vars);
            }
        }
        self.close(&mut vars);
        vars
    }

    /// Add the type of every pending member obligation whose head is
    /// among `vars`: it is fixed once the head is.
    pub(in super::super) fn close(&self, vars: &mut Vec<Var>) {
        loop {
            let before = vars.len();
            for owed in self
                .state
                .obligations
                .iter()
                .skip(self.state.dots_start)
                .filter(|o| !o.solved)
            {
                let head = owed.obligation.subject();
                let ty = match &owed.obligation {
                    Obligation::Member { ty, .. } => ty,
                    Obligation::Claim { class, .. } => class,
                };
                if let Type::Var(var) = self.apply(head) {
                    if vars.contains(&var) {
                        self.apply(ty).variables(vars);
                    }
                }
            }
            if vars.len() == before {
                return;
            }
        }
    }

    fn reachable(&self, ty: &Type) -> Vec<Var> {
        let mut vars = Vec::new();
        self.apply(ty).variables(&mut vars);
        self.close(&mut vars);
        vars
    }

    fn generalization_reach(
        &self,
        parts: &[Part],
    ) -> (Vec<Vec<Var>>, Vec<Var>) {
        let reach: Vec<Vec<Var>> = parts
            .iter()
            .map(|part| {
                let root = part.owner.as_ref().map_or_else(
                    || part.ty.clone(),
                    |owner| {
                        Type::Tuple(alloc::vec![part.ty.clone(), owner.clone()])
                    },
                );
                self.reachable(&root)
            })
            .collect();
        let stay: Vec<_> = parts
            .iter()
            .zip(&reach)
            .filter(|(part, _)| {
                matches!(self.apply(&part.ty), Type::Function { .. })
            })
            .flat_map(|(_, vars)| vars.iter().copied())
            .collect();
        (reach, stay)
    }

    /// Generalize `parts`, typed together, over the obligations owed
    /// since `mark`. An error while typing them silences ambiguity.
    pub(in super::super) fn generalize(
        &mut self,
        parts: &[Part],
        mark: Mark,
        group: &[usize],
    ) -> Vec<Generalized> {
        self.dots();
        let env = self.environment(group);
        let errors = mark.errors;
        let mark = mark.obligations;
        let (reach, stay) = self.generalization_reach(parts);
        self.default_literals(mark, &env, &stay);
        self.finish_rebuilds();
        let quiet = self.state.errors.len() > errors;
        let types: Vec<Type> =
            parts.iter().map(|p| self.apply(&p.ty)).collect();
        let mut carried = alloc::vec![Vec::new(); parts.len()];
        let mut contract_reads: Vec<
            Vec<Vec<crate::typed::MemberContractRead>>,
        > = alloc::vec![Vec::new(); parts.len()];
        let mut literals = alloc::vec![Vec::new(); parts.len()];
        let mut kept = Vec::new();
        let mut left: Vec<Obligation> = Vec::new();
        for owed in self.split_obligations(mark) {
            if owed.solved {
                self.carry_solved_obligation(
                    &owed,
                    parts,
                    &mut literals,
                    &mut carried,
                );
                continue;
            }
            let obligation = owed.obligation.map(|ty| self.apply(ty));
            let &Type::Var(var) = obligation.subject() else {
                kept.push(owed);
                continue;
            };
            if env.contains(&var) {
                kept.push(owed);
                continue;
            }
            let mut placed = false;
            let mut keep = false;
            for (index, part) in parts.iter().enumerate() {
                if reach[index].contains(&var) {
                    placed = true;
                    if let Some(form) = &owed.literal {
                        literals[index].push((
                            obligation.subject().clone(),
                            form.clone(),
                            owed.span,
                        ));
                    }
                    let list: &mut Vec<Obligation> = &mut carried[index];
                    // Not written: an annotated type leaves it.
                    if part.annotated {
                        keep = true;
                    } else {
                        Self::carry_unsolved_obligation(
                            &obligation,
                            &owed.contract_reads,
                            list,
                            &mut contract_reads[index],
                        );
                    }
                }
            }
            if keep {
                kept.push(owed);
            } else if !placed && !quiet {
                left.push(obligation);
            }
        }
        self.state.obligations.extend(kept);
        let site = parts.first().map_or_else(Span::default, |part| part.site);
        self.left(left, site);
        parts
            .iter()
            .zip(types)
            .zip(carried)
            .zip(literals)
            .zip(contract_reads)
            .map(|((((part, ty), obligations), literals), reads)| {
                self.generalized_contract_reads(
                    part,
                    ty,
                    obligations,
                    literals,
                    &reads,
                    &env,
                )
            })
            .collect()
    }

    fn carry_unsolved_obligation(
        obligation: &Obligation,
        reads: &[crate::typed::MemberContractRead],
        list: &mut Vec<Obligation>,
        contract_reads: &mut Vec<Vec<crate::typed::MemberContractRead>>,
    ) {
        let ordinal = list
            .iter()
            .position(|saved| saved == obligation)
            .unwrap_or_else(|| {
                list.push(obligation.clone());
                list.len() - 1
            });
        contract_reads.resize_with(list.len(), Vec::new);
        for read in reads {
            if !contract_reads[ordinal].contains(read) {
                contract_reads[ordinal].push(read.clone());
            }
        }
    }

    fn carry_solved_obligation(
        &self,
        owed: &Owed,
        parts: &[Part],
        literals: &mut [Vec<(Type, Lit, Span)>],
        carried: &mut [Vec<Obligation>],
    ) {
        if let Some(form) = &owed.literal {
            let head = self.apply(owed.obligation.subject());
            if let Type::Rigid(name) = &head {
                for (index, part) in parts.iter().enumerate() {
                    let mut names = Vec::new();
                    rigids(&part.ty, &mut names);
                    if let Some(owner) = &part.owner {
                        rigids(owner, &mut names);
                    }
                    if part.annotated && names.contains(name) {
                        literals[index].push((
                            head.clone(),
                            form.clone(),
                            owed.span,
                        ));
                    }
                }
            }
        }
        if owed.assumed {
            for (index, part) in parts.iter().enumerate() {
                if part.annotated {
                    carried[index].push(owed.obligation.clone());
                }
            }
        }
    }

    fn generalized_contract_reads(
        &mut self,
        part: &Part,
        ty: Type,
        obligations: Vec<Obligation>,
        literals: Vec<(Type, Lit, Span)>,
        reads: &[Vec<crate::typed::MemberContractRead>],
        env: &[Var],
    ) -> Generalized {
        let mut members = obligations
            .iter()
            .enumerate()
            .filter(|(_, obligation)| {
                matches!(obligation, Obligation::Member { .. })
            })
            .map(|(index, _)| reads.get(index).cloned().unwrap_or_default())
            .collect::<Vec<_>>()
            .into_iter();
        let member_count = members.len();
        let mut scheme = self.scheme(part, ty, obligations, literals, env);
        assert_eq!(
            scheme
                .scheme
                .obligations
                .iter()
                .filter(|obligation| matches!(
                    obligation,
                    Obligation::Member { .. }
                ))
                .count(),
            member_count
        );
        self.trim_claims(&mut scheme.scheme);
        // trim_claims preserves every Member and its order; only claims are removed.
        let final_reads = scheme
            .scheme
            .obligations
            .iter()
            .map(|obligation| {
                if matches!(obligation, Obligation::Member { .. }) {
                    members.next().expect("carried member source identity")
                } else {
                    Vec::new()
                }
            })
            .collect();
        assert!(members.next().is_none());
        self.insert(
            |s| &mut s.member_contract_reads,
            (part.site.start, part.site.end),
            final_reads,
        );
        scheme
    }

    fn finish_lengths(&mut self, site: Span) {
        match self.state.subst.settle_lengths() {
            Ok(false) => (),
            Ok(true) => self.error(
                site,
                Reason::Ambiguous {
                    class: String::from("length"),
                },
            ),
            Err(_) => self.error(
                site,
                Reason::Limit {
                    message: String::from("length mismatch"),
                },
            ),
        }
    }

    /// An escaping obligation is ambiguous once per member name.
    pub(super) fn left(&mut self, left: Vec<Obligation>, site: Span) {
        self.finish_lengths(site);
        let mut seen = alloc::collections::BTreeSet::new();
        for obligation in left {
            let (name, dot) = match obligation {
                Obligation::Member { name, dot, .. } => (name, dot),
                Obligation::Claim { class, dot, .. } => {
                    (alloc::format!("{class}"), dot)
                }
            };
            let error = Error {
                span: if dot == Span::default() { site } else { dot },
                reason: Reason::Ambiguous {
                    class: name.clone(),
                },
            };
            if seen.insert((error.span, name)) {
                self.state.errors.push(error);
            }
        }
    }

    fn scheme(
        &mut self,
        part: &Part,
        ty: Type,
        obligations: Vec<Obligation>,
        literals: Vec<(Type, Lit, Span)>,
        env: &[Var],
    ) -> Generalized {
        let mut variables = Vec::new();
        ty.variables(&mut variables);
        let owner = part.owner.as_ref().map(|owner| self.apply(owner));
        if let Some(owner) = &owner {
            owner.variables(&mut variables);
        }
        if !part.annotated {
            for obligation in &obligations {
                obligation.variables(&mut variables);
            }
            variables.retain(|var| !env.contains(var));
            self.insert(
                |s| &mut s.body_parameters,
                (part.site.start, part.site.end),
                variables.iter().map(|var| Type::Var(*var)).collect(),
            );
            return Generalized {
                scheme: Scheme {
                    variables,
                    obligations,
                    literals,
                    ty,
                },
                owner,
            };
        }
        // The written names, each a quantified variable.
        let mut names = Vec::new();
        rigids(&ty, &mut names);
        if let Some(owner) = &owner {
            rigids(owner, &mut names);
        }
        let fresh: Vec<(String, Var)> = names
            .into_iter()
            .map(|name| (name, self.state.subst.fresh()))
            .collect();
        self.insert(
            |s| &mut s.body_parameters,
            (part.site.start, part.site.end),
            variables
                .iter()
                .filter(|var| !env.contains(var))
                .map(|var| Type::Var(*var))
                .chain(fresh.iter().map(|(name, _)| Type::Rigid(name.clone())))
                .collect(),
        );
        Generalized {
            owner: owner.as_ref().map(|owner| unrigid(owner, &fresh)),
            scheme: Scheme {
                variables: variables
                    .into_iter()
                    .filter(|v| !env.contains(v))
                    .chain(fresh.iter().map(|(_, var)| *var))
                    .collect(),
                literals: literals
                    .iter()
                    .map(|(ty, form, span)| {
                        (unrigid(ty, &fresh), form.clone(), *span)
                    })
                    .collect(),
                obligations: obligations
                    .iter()
                    .map(|o| o.map(|t| unrigid(t, &fresh)))
                    .collect(),
                ty: unrigid(&ty, &fresh),
            },
        }
    }
}
