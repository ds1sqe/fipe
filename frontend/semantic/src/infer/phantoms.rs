//! Find phantom type parameters and settle variables used only there.
use super::{last, lower, Infer, Status};
use crate::{
    ast::{Entry, ItemKind, Module},
    types::{Type, Var},
};
use alloc::{collections::BTreeMap, string::String, vec::Vec};

impl Infer<'_> {
    /// Bind to `Unit` each variable this line leaves free that occurs
    /// only under a type parameter no field uses (a phantom parameter):
    /// nothing reads it, and lowering needs a meaning for it. A
    /// quantified variable stays generalized, a variable an unsolved
    /// obligation names stays for its diagnostic, and an earlier line's
    /// weak variable stays as that line left it.
    pub(super) fn settle_phantoms(&mut self) {
        let mut kept = alloc::collections::BTreeSet::new();
        for scheme in self.state.bindings.iter().flatten() {
            kept.extend(&scheme.variables);
        }
        for local in self.state.locals.values() {
            kept.extend(&local.scheme.variables);
        }
        for status in &self.state.status {
            if let Status::Done(member) = status {
                kept.extend(&member.scheme.variables);
            }
        }
        for parameters in self.state.body_parameters.values() {
            for ty in parameters {
                let mut named = Vec::new();
                self.apply(ty).variables(&mut named);
                kept.extend(named);
            }
        }
        for owed in self.state.obligations.iter().filter(|o| !o.solved) {
            let mut named = Vec::new();
            owed.obligation
                .map(|ty| self.apply(ty))
                .variables(&mut named);
            kept.extend(named);
        }
        let types: Vec<Type> = self
            .state
            .types
            .iter()
            .flatten()
            .chain(&self.state.env)
            .chain(self.state.entries.iter().map(|entry| &entry.1))
            .chain(self.state.deferred.iter().map(|used| &used.ty))
            .chain(self.items.iter().map(|item| &item.ty))
            .chain(self.state.bindings.iter().flatten().map(|s| &s.ty))
            .chain(self.state.locals.values().flat_map(|local| {
                core::iter::once(&local.scheme.ty).chain(&local.owner)
            }))
            .map(|ty| self.apply(ty))
            .collect();
        let mut walk = Phantoms::default();
        let mut positions = Positions::default();
        for ty in &types {
            self.phantom_occurrences(ty, false, &mut walk, &mut positions);
        }
        for var in walk.under {
            if var.0 >= self.weak
                && !walk.elsewhere.contains(&var)
                && !kept.contains(&var)
            {
                // A free variable unifies with any type.
                let _ = self.state.subst.unify(&Type::Var(var), &Type::Unit);
            }
        }
    }

    /// Sort `ty`'s variables by whether each sits under a phantom
    /// argument, and gather the rigid names outside every one.
    fn phantom_occurrences(
        &mut self,
        ty: &Type,
        phantom: bool,
        walk: &mut Phantoms,
        positions: &mut Positions,
    ) {
        match ty {
            Type::Var(var) if phantom => {
                walk.under.insert(*var);
            }
            Type::Var(var) => {
                walk.elsewhere.insert(*var);
            }
            Type::Rigid(name) if !phantom => {
                walk.rigid.insert(name.clone());
            }
            Type::Unit | Type::Number(_) | Type::Rigid(_) => {}
            Type::Named { name, arguments } => {
                let phantoms =
                    self.phantom_positions(name, arguments.len(), positions);
                for (index, argument) in arguments.iter().enumerate() {
                    let phantom = phantom || phantoms.get(index) == Some(&true);
                    self.phantom_occurrences(
                        argument, phantom, walk, positions,
                    );
                }
            }
            Type::Sum(parts)
            | Type::Tuple(parts)
            | Type::Either(parts)
            | Type::Both(parts) => {
                for part in parts {
                    self.phantom_occurrences(part, phantom, walk, positions);
                }
            }
            Type::Not(inner) | Type::Limited { name: inner, .. } => {
                self.phantom_occurrences(inner, phantom, walk, positions);
            }
            Type::Array {
                element: first,
                length: second,
            }
            | Type::Function {
                parameter: first,
                result: second,
            } => {
                self.phantom_occurrences(first, phantom, walk, positions);
                self.phantom_occurrences(second, phantom, walk, positions);
            }
        }
    }

    /// Per parameter of the declared type `name`, whether it is phantom:
    /// no bound, default or constraint names it, and each field,
    /// constructor field, base and member limit holds it only under
    /// another type's phantom parameter, through any depth of fields.
    /// An opaque or resource type has none: its data is not written.
    /// The answer is the greatest fixpoint: a type met again while its
    /// own answer is pending is assumed phantom in each of its `arity`
    /// parameters, and a refuted assumption is computed again from the
    /// refuted answer, with what settled meanwhile settled again.
    fn phantom_positions(
        &mut self,
        name: &crate::types::TypeName,
        arity: usize,
        positions: &mut Positions,
    ) -> Vec<bool> {
        if let Some(known) = positions.done.get(name) {
            return known.clone();
        }
        if let Some((assumed, read)) = positions.pending.get_mut(name) {
            *read = true;
            return assumed.clone();
        }
        let settled = positions.order.len();
        let mut assumed = alloc::vec![true; arity];
        loop {
            positions
                .pending
                .insert(name.clone(), (assumed.clone(), false));
            let found = self.declared_phantoms(name, positions);
            let read = positions.pending.remove(name).is_some_and(|p| p.1);
            if !read || found == assumed {
                positions.done.insert(name.clone(), found.clone());
                positions.order.push(name.clone());
                return found;
            }
            for stale in positions.order.drain(settled..) {
                positions.done.remove(&stale);
            }
            assumed = found;
        }
    }

    fn declared_phantoms(
        &mut self,
        name: &crate::types::TypeName,
        positions: &mut Positions,
    ) -> Vec<bool> {
        use crate::ast::{Limit, Member};
        let (Some(module), Some(scope)) =
            (self.owner(&name.origin), self.scope(&name.origin))
        else {
            return Vec::new();
        };
        let declared = module.entries.iter().find_map(|entry| match entry {
            Entry::Item(crate::ast::Item {
                kind:
                    ItemKind::Type {
                        resource: false,
                        name: declared,
                        parameters,
                        base,
                        members,
                        limits,
                    },
                ..
            }) if last(declared) == name.name
                && (base.is_some() || members.is_some()) =>
            {
                Some((parameters, base, members, limits))
            }
            _ => None,
        });
        let Some((parameters, base, members, limits)) =
            declared.filter(|declared| !declared.0.is_empty())
        else {
            return Vec::new();
        };
        let mut held: Vec<crate::ast::TypeId> = base.iter().copied().collect();
        for member in members.iter().flatten() {
            match member {
                Member::Field(field) => held.push(field.ty),
                Member::Constructor { fields, .. } => {
                    held.extend(fields.iter().map(|field| field.ty));
                }
            }
        }
        for limit in limits {
            if let Limit::Member { ty, .. } = limit {
                held.push(*ty);
            }
        }
        let used = named_parameters(module, parameters, &held);
        // Each held type, lowered with every parameter as a marker no
        // written name can spell, then walked for markers outside a
        // phantom argument. The lowering is a trial: it leaves nothing.
        let markers: Vec<_> = (0..parameters.len())
            .map(|index| alloc::format!("\0{index}"))
            .collect();
        let mut vars = lower::Vars::new(lower::SelfKind::Type(Type::named(
            name.origin.clone(),
            &name.name,
            markers.iter().cloned().map(Type::Rigid).collect(),
        )));
        for (parameter, marker) in parameters.iter().zip(&markers) {
            vars.names
                .push((last(&parameter.name), Type::Rigid(marker.clone())));
        }
        let trial = self.snapshot();
        let lowered: Vec<_> = held
            .iter()
            .map(|id| self.lower(&scope, *id, &mut vars))
            .collect();
        self.restore(trial);
        let mut walk = Phantoms::default();
        for ty in &lowered {
            self.phantom_occurrences(ty, false, &mut walk, positions);
        }
        parameters
            .iter()
            .zip(&markers)
            .map(|(parameter, marker)| {
                !used.contains(&last(&parameter.name))
                    && !walk.rigid.contains(marker)
            })
            .collect()
    }
}

/// The parameter names a bound or default of `parameters` names
/// outright, and those a constraint anywhere in them or in `held`
/// names.
fn named_parameters(
    module: &Module,
    parameters: &[crate::ast::TypeParameter],
    held: &[crate::ast::TypeId],
) -> alloc::collections::BTreeSet<String> {
    use crate::ast::{ConstraintKind, TypeKind as K};
    let mut used = alloc::collections::BTreeSet::new();
    let mut roots: Vec<(crate::ast::TypeId, bool)> =
        held.iter().map(|id| (*id, false)).collect();
    for parameter in parameters {
        roots.extend(
            parameter
                .bound
                .iter()
                .chain(&parameter.default)
                .map(|id| (*id, true)),
        );
    }
    while let Some((id, named)) = roots.pop() {
        match &module.types[id.0].kind {
            K::Unit | K::Number(_) => {}
            K::Named { name, arguments } => {
                if named {
                    used.insert(last(name));
                }
                roots.extend(arguments.iter().map(|id| (*id, named)));
            }
            K::Sum(parts)
            | K::Tuple(parts)
            | K::Both(parts)
            | K::Either(parts) => {
                roots.extend(parts.iter().map(|id| (*id, named)));
            }
            K::Not(inner) | K::Labeled { ty: inner, .. } => {
                roots.push((*inner, named));
            }
            K::Array {
                element: first,
                length: second,
            }
            | K::Function {
                parameter: first,
                result: second,
            } => roots.extend([(*first, named), (*second, named)]),
            K::Qualified { constraints, ty } => {
                roots.push((*ty, named));
                for constraint in constraints {
                    match &constraint.kind {
                        ConstraintKind::Named { class, variable } => {
                            used.insert(last(variable));
                            roots.push((*class, named));
                        }
                        ConstraintKind::Member { ty, .. } => {
                            roots.push((*ty, named));
                        }
                    }
                }
            }
        }
    }
    used
}

/// Each declared type's phantom positions: those settled, in the order
/// they settled, and those pending, with the assumed answer and whether
/// a use read it.
#[derive(Default)]
struct Positions {
    done: BTreeMap<crate::types::TypeName, Vec<bool>>,
    order: Vec<crate::types::TypeName>,
    pending: BTreeMap<crate::types::TypeName, (Vec<bool>, bool)>,
}

/// A phantom walk's state: the variables seen under a phantom argument
/// and elsewhere, and the rigid names seen outside every one.
#[derive(Default)]
struct Phantoms {
    under: alloc::collections::BTreeSet<Var>,
    elsewhere: alloc::collections::BTreeSet<Var>,
    rigid: alloc::collections::BTreeSet<String>,
}
