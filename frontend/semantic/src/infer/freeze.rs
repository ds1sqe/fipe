//! Freeze generalized bindings and weak variables for later lines.
use super::{bind, count, gather, Generalized, Infer, Status};
use crate::{
    typed::binding::Local,
    types::{replace, Scheme, Subst, Type, Var},
};
use alloc::{collections::BTreeMap, vec::Vec};

/// Every binding and item of a module by its site, frozen.
type Frozen = Vec<((usize, usize), Local)>;

/// The first variable a frozen scheme quantifies: its variables are
/// numbered apart from the weak ones, which later lines extend.
const QUANTIFIED: u32 = 1 << 31;

impl Infer<'_> {
    fn freeze_member(
        scheme: &Scheme,
        owner: Option<&Type>,
        subst: &Subst,
        env: &[Var],
        weak: &[(Var, Type)],
    ) -> Generalized {
        let scheme = bind::applied(scheme, subst);
        let owner = owner.map(|owner| subst.apply(owner));
        let root = owner.as_ref().map_or_else(
            || scheme.ty.clone(),
            |owner| Type::Tuple(alloc::vec![scheme.ty.clone(), owner.clone()]),
        );
        let general = Scheme::generalize(
            &root,
            &scheme.obligations,
            env,
            &Subst::default(),
        );
        let mut quantified = if owner.is_some() {
            scheme.variables.clone()
        } else {
            Vec::new()
        };
        for var in general.variables {
            if !quantified.contains(&var) {
                quantified.push(var);
            }
        }
        quantified.retain(|var| !env.contains(var));
        let mut names = weak.to_vec();
        let mut variables = Vec::new();
        for (index, var) in quantified.iter().enumerate() {
            let name = Var(QUANTIFIED.saturating_add(count(index)));
            names.push((*var, Type::Var(name)));
            variables.push(name);
        }
        Generalized {
            owner: owner.map(|owner| replace(&owner, &names)),
            scheme: Scheme {
                variables,
                obligations: scheme
                    .obligations
                    .iter()
                    .map(|o| o.map(|ty| replace(ty, &names)))
                    .collect(),
                literals: scheme
                    .literals
                    .iter()
                    .map(|(ty, form, span)| {
                        (replace(ty, &names), form.clone(), *span)
                    })
                    .collect(),
                ty: replace(&scheme.ty, &names),
            },
        }
    }

    /// Every binding and item by its site, applied and generalized
    /// against the file-level environment, and the weak variables after
    /// this module. A pattern-bound binding is monomorphic in a file, so
    /// it freezes monomorphic: its variables stay weak, shared with the
    /// lines after it, which may solve them as the file's later lines
    /// would. Every other variable is quantified.
    pub(super) fn frozen(&self) -> (Frozen, Subst, BTreeMap<u32, usize>) {
        let subst = &self.state.subst;
        // The earlier lines' weak variables and the file-level
        // monomorphic types: parameters and blocks have left `env`.
        // Gathered through a set: the weak variables alone number the
        // session's, and `variables` scans its output for each one.
        let mut env = Vec::new();
        let mut seen = alloc::collections::BTreeSet::new();
        for var in 0..self.weak {
            gather(&subst.apply(&Type::Var(Var(var))), &mut seen, &mut env);
        }
        for ty in &self.state.env {
            gather(&subst.apply(ty), &mut seen, &mut env);
        }
        self.close(&mut env);
        // New weak variables follow the earlier ones.
        let mut weak: Vec<(Var, Type)> = Vec::new();
        for var in env.iter().filter(|var| var.0 >= self.weak) {
            let next = self.weak.saturating_add(count(weak.len()));
            weak.push((*var, Type::Var(Var(next))));
        }
        let freeze = |scheme: &Scheme, owner: Option<&Type>| {
            Self::freeze_member(scheme, owner, subst, &env, &weak)
        };
        let mut frozen: Vec<_> = self
            .state
            .locals
            .iter()
            .map(|(site, local)| {
                let pair = freeze(&local.scheme, local.owner.as_ref());
                (
                    *site,
                    Local {
                        scheme: pair.scheme,
                        owner: pair.owner,
                        heads: local.heads.clone(),
                    },
                )
            })
            .collect();
        for (item, status) in self.items.iter().zip(&self.state.status) {
            let pair = match status {
                Status::Done(member) => {
                    freeze(&member.scheme, member.owner.as_ref())
                }
                _ => freeze(&Scheme::mono(item.ty.clone()), None),
            };
            frozen.push((
                (item.site.start, item.site.end),
                Local {
                    scheme: pair.scheme,
                    owner: pair.owner,
                    heads: item.heads.clone(),
                },
            ));
        }
        let earlier = (0..self.weak).map(|var| {
            let ty = subst.apply(&Type::Var(Var(var)));
            (ty != Type::Var(Var(var))).then(|| replace(&ty, &weak))
        });
        let later = weak.iter().map(|_| None);
        let session_variables = weak
            .iter()
            .map(|(var, target)| {
                let Type::Var(target) = target else {
                    unreachable!()
                };
                (var.0, target.0 as usize)
            })
            .collect();
        (
            frozen,
            Subst::from_bindings(earlier.chain(later).collect()),
            session_variables,
        )
    }
}
