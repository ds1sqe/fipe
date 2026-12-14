//! Apply substitutions to recorded facts, preserving bounds and defaults.

use crate::typed::DefaultValue;

pub(in super::super) fn apply_bound_preserving(
    binding: &mut crate::typed::Bound,
    subst: &crate::types::Subst,
    pending: &[alloc::rc::Rc<crate::typed::Typed>],
) {
    for (_, ty) in &mut binding.spots {
        *ty = subst.apply(ty);
    }
    for (ty, _) in &mut binding.applied {
        *ty = subst.apply(ty);
    }
    for (_, default) in &mut binding.defaults {
        apply_default_preserving(default, subst, pending);
    }
}

pub(in super::super) fn apply_default_preserving(
    default: &mut DefaultValue,
    subst: &crate::types::Subst,
    pending: &[alloc::rc::Rc<crate::typed::Typed>],
) {
    match default {
        DefaultValue::Type(ty) => *ty = subst.apply(ty),
        DefaultValue::Prepared {
            selected,
            meanings,
            ty,
            contract,
        } => {
            if let Some(usage) = contract {
                *usage = usage.applied(subst);
            }
            **selected = selected.applied(subst);
            *ty = subst.apply(ty);
            for meaning in meanings {
                *meaning = subst.apply(meaning);
            }
        }
        DefaultValue::Record { ty, fields } => {
            *ty = subst.apply(ty);
            for (_, ty, value) in fields {
                *ty = subst.apply(ty);
                apply_default_preserving(value, subst, pending);
            }
        }
        DefaultValue::Array { ty, element } => {
            *ty = subst.apply(ty);
            apply_default_preserving(element, subst, pending);
        }
        DefaultValue::Expression(instance) => {
            **instance = apply_recorded_preserving(instance, subst, pending);
        }
        DefaultValue::Declared { .. } => (),
    }
}

pub(in super::super) fn replace_recorded(
    instance: &crate::typed::DeclaredExpression,
    replacements: &[(
        alloc::rc::Rc<crate::typed::Typed>,
        crate::typed::DeclaredExpression,
    )],
) -> crate::typed::DeclaredExpression {
    if let Some((_, finished)) = replacements
        .iter()
        .find(|(original, _)| alloc::rc::Rc::ptr_eq(original, &instance.typed))
    {
        return finished.clone();
    }
    let mut instance = instance.clone();
    let typed = instance.typed.make_mut();
    replace_typed(typed, replacements);
    instance
}
/// Replace finalized default snapshots in an already completed owner tree.
pub(in super::super) fn replace_typed(
    typed: &mut crate::typed::Typed,
    replacements: &[(
        alloc::rc::Rc<crate::typed::Typed>,
        crate::typed::DeclaredExpression,
    )],
) {
    for nested in typed
        .default_instances
        .values_mut()
        .chain(&mut typed.declared)
    {
        *nested = replace_recorded(nested, replacements);
    }
    for default in typed
        .dispatch
        .iter_mut()
        .flat_map(|dispatch| &mut dispatch.rows)
        .filter_map(|row| row.default.as_mut())
    {
        replace_default(default, replacements);
    }
    for default in typed.derived_defaults.values_mut() {
        replace_default(default, replacements);
    }
    for step in typed.accesses.values_mut().flatten() {
        if let Some(bound) = &mut step.bound {
            replace_bound(bound, replacements);
        }
    }
    for root in typed.roots.values_mut() {
        if let Some(bound) = &mut root.bound {
            replace_bound(bound, replacements);
        }
    }
    for bound in typed.bound.values_mut() {
        for (_, default) in &mut bound.defaults {
            replace_default(default, replacements);
        }
    }
    for field in typed
        .shapes
        .iter_mut()
        .flat_map(|shape| &mut shape.constructors)
        .flat_map(|c| &mut c.fields)
    {
        if let Some(default) = &mut field.default {
            replace_default(default, replacements);
        }
    }
}
pub(in super::super) fn replace_bound(
    bound: &mut crate::typed::Bound,
    replacements: &[(
        alloc::rc::Rc<crate::typed::Typed>,
        crate::typed::DeclaredExpression,
    )],
) {
    for (_, default) in &mut bound.defaults {
        replace_default(default, replacements);
    }
}
pub(in super::super) fn replace_default(
    default: &mut DefaultValue,
    replacements: &[(
        alloc::rc::Rc<crate::typed::Typed>,
        crate::typed::DeclaredExpression,
    )],
) {
    match default {
        DefaultValue::Expression(instance) => {
            **instance = replace_recorded(instance, replacements);
        }
        DefaultValue::Record { fields, .. } => {
            for (_, _, default) in fields {
                replace_default(default, replacements);
            }
        }
        DefaultValue::Array { element, .. } => {
            replace_default(element, replacements);
        }
        _ => {}
    }
}

fn apply_known(
    known: &mut crate::typed::known::Known,
    subst: &crate::types::Subst,
) {
    for (_, part) in &mut known.parts {
        apply_known(part, subst);
    }
    if let Some(element) = &mut known.element {
        apply_known(element, subst);
    }
    if let Some(function) = &mut known.function {
        for ty in function.parameters.iter_mut().flatten() {
            *ty = subst.apply(ty);
        }
        apply_known(&mut function.result, subst);
    }
}

fn apply_recorded_facts(
    typed: &mut crate::typed::Typed,
    subst: &crate::types::Subst,
) {
    for ty in typed
        .expressions
        .iter_mut()
        .flatten()
        .chain(typed.pattern_types.values_mut())
        .chain(typed.callee_types.values_mut())
        .chain(typed.rebuild_types.values_mut())
        .chain(typed.meaning_arguments.values_mut().flatten())
        .chain(typed.main.iter_mut())
    {
        *ty = subst.apply(ty);
    }
    for scheme in typed
        .bindings
        .iter_mut()
        .flatten()
        .chain(typed.schemes.values_mut())
    {
        *scheme = super::bind::applied(scheme, subst);
    }
    for (_, local) in &mut typed.frozen {
        local.scheme = super::bind::applied(&local.scheme, subst);
        local.owner = local.owner.as_ref().map(|owner| subst.apply(owner));
    }
    for cast in typed.casts.iter_mut().flatten() {
        cast.from = subst.apply(&cast.from);
        cast.to = subst.apply(&cast.to);
        cast.operation = cast
            .operation
            .as_ref()
            .map(|operation| operation.applied(subst));
    }
    for conversion in typed.conversions.values_mut() {
        conversion.result = subst.apply(&conversion.result);
        conversion.from = subst.apply(&conversion.from);
        conversion.to = subst.apply(&conversion.to);
        conversion.parameter = subst.apply(&conversion.parameter);
    }
    for check in &mut typed.checks {
        check.target = check.target.as_ref().map(|ty| subst.apply(ty));
        apply_known(&mut check.known, subst);
    }
    for comparison in typed.pattern_equals.values_mut() {
        *comparison = comparison.applied(subst);
    }
    for selected in typed.selected.values_mut() {
        *selected = selected.applied(subst);
    }
}

pub(in super::super) fn apply_recorded_preserving(
    instance: &crate::typed::DeclaredExpression,
    subst: &crate::types::Subst,
    pending: &[alloc::rc::Rc<crate::typed::Typed>],
) -> crate::typed::DeclaredExpression {
    if pending
        .iter()
        .any(|original| alloc::rc::Rc::ptr_eq(original, &instance.typed))
    {
        return instance.clone();
    }
    let mut instance = instance.clone();
    let typed = instance.typed.make_mut();
    apply_recorded_facts(typed, subst);
    for value in typed.derived_defaults.values_mut() {
        apply_default_preserving(value, subst, pending);
    }
    for binding in typed.bound.values_mut() {
        apply_bound_preserving(binding, subst, pending);
    }
    for step in typed.accesses.values_mut().flatten() {
        *step = step.applied_preserving(subst, pending);
    }
    for root in typed.roots.values_mut() {
        *root = root.applied_preserving(subst, pending);
    }
    for usage in typed.host_uses.values_mut() {
        *usage = usage.applied(subst);
    }
    for shape in &mut typed.shapes {
        shape.ty = subst.apply(&shape.ty);
        for base in &mut shape.bases {
            *base = subst.apply(base);
        }
        for field in shape.constructors.iter_mut().flat_map(|c| &mut c.fields) {
            field.ty = subst.apply(&field.ty);
            if let Some(default) = &mut field.default {
                apply_default_preserving(default, subst, pending);
            }
        }
    }
    for obligation in &mut typed.unsolved {
        *obligation = obligation.map(|ty| subst.apply(ty));
    }
    for row in typed
        .dispatch
        .iter_mut()
        .flat_map(|dispatch| &mut dispatch.rows)
    {
        row.host_contract =
            row.host_contract.as_ref().map(|usage| usage.applied(subst));
        if let Some(default) = &mut row.default {
            apply_default_preserving(default, subst, pending);
        }
        row.receiver = subst.apply(&row.receiver);
        row.argument = row.argument.as_ref().map(|ty| subst.apply(ty));
        row.selected = row.selected.applied(subst);
        row.ty = subst.apply(&row.ty);
        for ty in &mut row.meanings {
            *ty = subst.apply(ty);
        }
    }
    for nested in typed
        .default_instances
        .values_mut()
        .chain(&mut typed.declared)
    {
        *nested = apply_recorded_preserving(nested, subst, pending);
    }
    instance
}

impl crate::typed::Root {
    pub(in super::super) fn applied_preserving(
        &self,
        subst: &crate::types::Subst,
        pending: &[alloc::rc::Rc<crate::typed::Typed>],
    ) -> Self {
        Self {
            selected: self.selected.applied(subst),
            meanings: self.meanings.iter().map(|ty| subst.apply(ty)).collect(),
            bound: self.bound.clone().map(|mut bound| {
                apply_bound_preserving(&mut bound, subst, pending);
                bound
            }),
        }
    }
}

impl crate::typed::Access {
    pub(in super::super) fn applied_preserving(
        &self,
        subst: &crate::types::Subst,
        pending: &[alloc::rc::Rc<crate::typed::Typed>],
    ) -> Self {
        Self {
            head: subst.apply(&self.head),
            callee: subst.apply(&self.callee),
            result: subst.apply(&self.result),
            selected: self.selected.applied(subst),
            meanings: self.meanings.iter().map(|ty| subst.apply(ty)).collect(),
            bound: self.bound.clone().map(|mut bound| {
                apply_bound_preserving(&mut bound, subst, pending);
                bound
            }),
        }
    }
}

impl crate::typed::Conversion {
    pub(in super::super) fn applied(
        &self,
        subst: &crate::types::Subst,
    ) -> Self {
        Self {
            mode: self.mode,
            result: subst.apply(&self.result),
            from: subst.apply(&self.from),
            to: subst.apply(&self.to),
            parameter: subst.apply(&self.parameter),
        }
    }
}

impl crate::typed::Comparison {
    pub(in super::super) fn applied(
        &self,
        subst: &crate::types::Subst,
    ) -> Self {
        Self {
            selected: self.selected.applied(subst),
            ty: subst.apply(&self.ty),
            meanings: self.meanings.iter().map(|ty| subst.apply(ty)).collect(),
            self_slot: self.self_slot,
        }
    }
}
