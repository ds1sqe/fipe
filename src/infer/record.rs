//! Preserve checked type layouts before source references become IR indices.
use super::{
    lower::{SelfKind, Vars},
    Infer,
};
use crate::{
    ast::{Entry, ItemKind, Member},
    typed::{ConstructorShape, DefaultValue, FieldShape, Shape},
    types::Type,
};
use alloc::vec::Vec;

impl Infer<'_> {
    pub(super) fn record_operations(&mut self) {
        self.record_implementations();
        self.record_operator_operands();
        self.record_readers();
        self.record_pattern_equals();
        self.record_cast_operations();
        self.record_constructors();
        self.record_defaults();
    }

    pub(super) fn record_shapes(&mut self) -> Vec<Shape> {
        if !self.state.errors.is_empty() {
            return Vec::new();
        }
        let mut pending: Vec<_> = self
            .state
            .types
            .iter()
            .flatten()
            .map(|t| self.apply(t))
            .collect();
        pending.extend(
            self.state.locals.values().map(|l| self.apply(&l.scheme.ty)),
        );
        pending
            .extend(self.state.callee_types.values().map(|ty| self.apply(ty)));
        // A literal pattern's equality is no expression, yet a backend
        // switches on its Bool, so the unit carries that layout too.
        pending.extend(
            self.state
                .pattern_equals
                .values()
                .map(|comparison| self.apply(&comparison.ty)),
        );
        for cast in self.state.casts.iter().flatten() {
            pending.push(self.apply(&cast.from));
            pending.push(self.apply(&cast.to));
            if let Some(operation) = &cast.operation {
                pending.push(self.apply(&operation.ty));
            }
        }
        // Keep existing layout indices; only missing dispatched receivers follow.
        let heads: Vec<_> = self
            .state
            .accesses
            .values()
            .flatten()
            .filter_map(|access| match &access.selected {
                crate::typed::Selected::Member { .. }
                | crate::typed::Selected::Static { .. } => {
                    Some((self.apply(&access.head), None))
                }
                crate::typed::Selected::Derived {
                    kind:
                        kind @ (crate::ir::Derived::Default
                        | crate::ir::Derived::Show),
                    ..
                } => Some((self.apply(&access.head), Some(*kind))),
                _ => None,
            })
            .chain(self.state.roots.values().filter_map(|root| {
                if let crate::typed::Selected::Derived {
                    kind: crate::ir::Derived::Default,
                    ty,
                } = &root.root.selected
                {
                    Some((self.apply(ty), Some(crate::ir::Derived::Default)))
                } else {
                    None
                }
            }))
            .filter(|(head, _)| !pending.contains(head))
            .collect();
        let mut shapes = self.record_shapes_from(pending);
        let mut seen = Vec::new();
        for (head, kind) in heads {
            if matches!(&head, Type::Named { name, arguments } if arguments.is_empty()
                && shapes.iter().any(|shape| matches!(&shape.ty, Type::Named { name: known, .. } if name == known)))
            {
                continue;
            }
            if seen.contains(&(head.clone(), kind)) {
                continue;
            }
            seen.push((head.clone(), kind));
            let mut extra = self.record_shapes_from(alloc::vec![head]);
            extra.retain(|shape| {
                !shapes.iter().any(|known| match (&known.ty, &shape.ty) {
                    (
                        Type::Named { name: a, .. },
                        Type::Named { name: b, .. },
                    ) => a == b,
                    _ => known.ty == shape.ty,
                })
            });
            if let Some(kind) =
                kind.filter(|kind| *kind != crate::ir::Derived::Default)
            {
                let (name, receiverless) =
                    super::dispatch::derived_member(kind);
                // These walkers dispatch only written members of their parts;
                // their own structural fallback needs no new row or layout.
                extra.retain(|shape| {
                    self.dispatch_rows(&shape.ty, &name, receiverless)
                        .iter()
                        .any(|row| {
                            !matches!(
                                row.selected,
                                crate::typed::Selected::Derived { .. }
                            )
                        })
                });
            }
            shapes.extend(extra);
        }
        shapes
    }

    pub(super) fn record_shapes_from(
        &mut self,
        pending: Vec<Type>,
    ) -> Vec<Shape> {
        self.walk_shapes(pending, false)
    }

    pub(super) fn original_shapes_from(
        &mut self,
        pending: Vec<Type>,
    ) -> Vec<Shape> {
        self.walk_shapes(pending, true)
    }

    fn walk_shapes(
        &mut self,
        mut pending: Vec<Type>,
        original: bool,
    ) -> Vec<Shape> {
        let mut shapes: Vec<Shape> = Vec::new();
        while let Some(ty) = pending.pop() {
            match &ty {
                Type::Named { name, arguments } => {
                    pending.extend(arguments.iter().cloned());
                    // ponytail: linear layout interning; index it if units carry many distinct instantiations.
                    if shapes.iter().any(|shape| matches!(&shape.ty, Type::Named { name: existing, .. } if existing == name)) {
                        continue;
                    }
                    // The caller records its own layouts; looked up here,
                    // its `This` name would find this module's namesake.
                    if self.caller_this
                        && name.origin == crate::resolve::Origin::This
                    {
                        continue;
                    }
                    let declared = self
                        .owner(&name.origin)
                        .and_then(|module| self.type_item(module, &name.name));
                    let arity = if original {
                        declared.map_or(arguments.len(), |(parameters, _)| {
                            parameters.len()
                        })
                    } else {
                        arguments.len()
                    };
                    // Ordinary references may omit defaulted arguments, just as
                    // shape_constructors maps only the supplied ordinal prefix.
                    let parameter_kinds = declared.map(|(parameters, _)| {
                        parameters
                            .iter()
                            .take(arity)
                            .map(|parameter| parameter.name.is_uppercase())
                            .collect::<Vec<_>>()
                    });
                    let parameters = (0..arity).map(|_| self.fresh()).collect();
                    let template = Type::Named {
                        name: name.clone(),
                        arguments: parameters,
                    };
                    let Type::Named { arguments, .. } = &template else {
                        unreachable!()
                    };
                    let Some(constructors) =
                        self.shape_constructors(&template, name, arguments)
                    else {
                        continue;
                    };
                    for constructor in &constructors {
                        pending.extend(
                            constructor.fields.iter().map(|f| f.ty.clone()),
                        );
                    }
                    let bases = self.shape_bases(&template, name, arguments);
                    pending.extend(bases.iter().cloned());
                    let resource = self.resource(&template);
                    let parameter_kinds = parameter_kinds.expect(
                        "shape constructors have an original type declaration",
                    );
                    assert_eq!(
                        parameter_kinds.len(),
                        arity,
                        "checked nominal arity"
                    );
                    shapes.push(Shape {
                        resource,
                        parameter_kinds,
                        ty: template,
                        bases,
                        constructors,
                    });
                }
                Type::Array { element, length }
                | Type::Function {
                    parameter: element,
                    result: length,
                } => {
                    pending.push((**element).clone());
                    pending.push((**length).clone());
                }
                Type::Tuple(parts)
                | Type::Either(parts)
                | Type::Both(parts)
                | Type::Sum(parts) => pending.extend(parts.iter().cloned()),
                Type::Not(inner) => pending.push((**inner).clone()),
                Type::Limited { name, meaning } => {
                    pending.push((**name).clone());
                    pending.push((**meaning).clone());
                }
                Type::Unit
                | Type::Number(_)
                | Type::Var(_)
                | Type::Rigid(_) => (),
            }
        }
        shapes
    }

    fn shape_bases(
        &mut self,
        ty: &Type,
        name: &crate::types::TypeName,
        arguments: &[Type],
    ) -> Vec<Type> {
        let Some(module) = self.owner(&name.origin) else {
            return Vec::new();
        };
        let Some(scope) = self.scope(&name.origin) else {
            return Vec::new();
        };
        let Some((parameters, base)) =
            module.entries.iter().find_map(|entry| {
                let Entry::Item(item) = entry else {
                    return None;
                };
                let ItemKind::Type {
                    name: declared,
                    parameters,
                    base,
                    ..
                } = &item.kind
                else {
                    return None;
                };
                (super::last(declared) == name.name)
                    .then_some((parameters, base))
            })
        else {
            return Vec::new();
        };
        let Some(base) = base else { return Vec::new() };
        let mut vars = Vars::new(SelfKind::Type(ty.clone()));
        vars.names.extend(parameters.iter().zip(arguments).map(
            |(parameter, argument)| {
                (super::last(&parameter.name), argument.clone())
            },
        ));
        let parts = match &module.types[base.0].kind {
            crate::ast::TypeKind::Both(parts) => parts.clone(),
            _ => alloc::vec![*base],
        };
        parts
            .iter()
            .map(|part| self.lower(&scope, *part, &mut vars))
            .collect()
    }
    fn shape_constructors(
        &mut self,
        ty: &Type,
        name: &crate::types::TypeName,
        arguments: &[Type],
    ) -> Option<Vec<ConstructorShape>> {
        let module = self.owner(&name.origin)?;
        let scope = self.scope(&name.origin)?;
        let (parameters, members) = self.type_item(module, &name.name)?;
        let mut vars = Vars::new(SelfKind::Type(ty.clone()));
        vars.names.extend(
            parameters
                .iter()
                .zip(arguments)
                .map(|(p, t)| (super::last(&p.name), t.clone())),
        );
        let mut constructors = Vec::new();
        let field =
            |this: &mut Self, f: &crate::ast::Field, vars: &mut Vars| {
                let field_ty = this.lower(&scope, f.ty, vars);
                let default = f.default.map(|value| DefaultValue::Declared {
                    origin: name.origin.clone(),
                    value,
                });
                FieldShape {
                    name: super::last(&f.name),
                    ty: field_ty,
                    default,
                    public: f.public,
                }
            };
        let members = members.map_or(&[][..], Vec::as_slice);
        if members.iter().any(|m| matches!(m, Member::Constructor { .. })) {
                        for member in members {
                            if let Member::Constructor { name, fields, .. } = member {
                                constructors.push(ConstructorShape {
                                    name: super::last(name),
                                    fields: fields.iter().map(|f| field(self,f,&mut vars)).collect(),
                                });
                            }
                        }
                    } else if !members.is_empty() || module.entries.iter().any(|entry| matches!(entry,Entry::Item(item) if matches!(&item.kind,ItemKind::Type { name: n,members: Some(_),.. } if super::last(n)==name.name))) {
                        constructors.push(ConstructorShape {
                            name: name.name.clone(),
                            fields: members.iter().filter_map(|m| match m { Member::Field(f) => Some(field(self,f,&mut vars)), Member::Constructor { .. } => None }).collect(),
                        });
                    }
        Some(constructors)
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

impl Infer<'_> {
    pub(super) fn record_implementations(&mut self) {
        if !self.state.errors.is_empty() {
            return;
        }
        let uses: Vec<_> = self
            .state
            .selected
            .iter()
            .filter_map(|(site, selected)| {
                let crate::typed::Selected::Member {
                    head,
                    name,
                    argument,
                } = selected
                else {
                    return None;
                };
                Some((
                    *site,
                    self.apply(head),
                    name.clone(),
                    argument.as_ref().map(|ty| self.apply(ty)),
                ))
            })
            .collect();
        for (site, head, name, argument) in uses {
            let head = super::meaning(&head);
            if matches!(head, Type::Var(_) | Type::Rigid(_)) {
                continue;
            }
            let span = crate::token::Span {
                start: site.0,
                end: site.1,
            };
            let Some(mut callee) = self.self_function(&name, head, span) else {
                continue;
            };
            if callee.conversion.is_some() {
                let Some(source) = argument.as_ref() else {
                    continue;
                };
                let Some(chosen) =
                    self.record_overload(head, &name, source, span)
                else {
                    continue;
                };
                callee = chosen;
            }
            if callee.selected.is_none() {
                continue;
            }
            if let Some(spots) = &callee.spots {
                for (index, slot) in spots.iter().enumerate() {
                    let supplied = if Some(index) == callee.self_slot {
                        Some(head)
                    } else {
                        argument.as_ref()
                    };
                    if let Some(ty) = supplied {
                        self.unify(&slot.ty, ty, span, span);
                    }
                }
            }
            self.record_callee(&callee, span);
            self.record_operator_binding(&callee, span);
        }
    }
}

impl Infer<'_> {
    fn record_overload(
        &mut self,
        head: &Type,
        member: &str,
        source: &Type,
        span: crate::token::Span,
    ) -> Option<super::Callee> {
        let Type::Named { name, .. } = head else {
            return None;
        };
        let key = super::Key::Member(
            name.name.clone(),
            alloc::string::String::from(member),
        );
        let indices: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| (item.key == key).then_some(i))
            .collect();
        let mut choices = Vec::new();
        if name.origin == crate::resolve::Origin::This {
            for index in indices {
                choices.push(self.item_callee(index, span));
            }
        }
        choices.extend(self.conversion_members(
            &name.origin,
            &name.name,
            head,
            member,
            span,
        ));
        let mut matched = choices.into_iter().filter(|callee| {
            callee.spots.as_ref().is_some_and(|spots| {
                spots
                    .iter()
                    .enumerate()
                    .find(|(index, _)| Some(*index) != callee.self_slot)
                    .is_some_and(|(_, spot)| self.same_source(&spot.ty, source))
            })
        });
        let selected = matched.next()?;
        if matched.next().is_some() {
            None
        } else {
            Some(selected)
        }
    }
}

impl Infer<'_> {
    pub(super) fn record_operation(
        &mut self,
        span: crate::token::Span,
        head: Type,
        name: &str,
        argument: Option<Type>,
        result: Type,
    ) {
        let selected = crate::typed::Selected::Member {
            head: head.clone(),
            name: alloc::string::String::from(name),
            argument: argument.clone(),
        };
        let mut spots = Vec::new();
        for ty in argument.into_iter().chain(core::iter::once(head)) {
            spots.push(super::Slot {
                place_kind: crate::typed::Place::Parameter(None),
                name: None,
                ty,
                default: false,
                value: None,
                site: span,
            });
        }
        let self_slot = Some(spots.len() - 1);
        let mut callee = super::Callee::plain(result);
        callee.selected = Some(selected);
        callee.spots = Some(spots);
        callee.self_slot = self_slot;
        self.record_callee(&callee, span);
        self.record_operator_binding(&callee, span);
    }
}

impl Infer<'_> {
    pub(super) fn record_readers(&mut self) {
        if !self.state.errors.is_empty() {
            return;
        }
        let readers: Vec<_> = self
            .state
            .selected
            .iter()
            .filter_map(|(site, selected)| {
                let crate::typed::Selected::Static { head, name } = selected
                else {
                    return None;
                };
                Some((*site, self.apply(head), name.clone()))
            })
            .collect();
        for (site, head, member) in readers {
            let Type::Named { name, .. } = super::meaning(&head) else {
                continue;
            };
            let span = crate::token::Span {
                start: site.0,
                end: site.1,
            };
            let target = crate::resolve::Target::Type {
                origin: name.origin.clone(),
                name: name.name.clone(),
            };
            let callee = self.type_member(&target, &member, span);
            self.unify(&callee.ty, &head, span, span);
            self.record_callee(&callee, span);
        }
    }
}

pub(super) fn apply_bound_preserving(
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

pub(super) fn apply_default_preserving(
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

pub(super) fn replace_recorded(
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
pub(super) fn replace_typed(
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
pub(super) fn replace_bound(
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
pub(super) fn replace_default(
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
    known: &mut crate::limits::known::Known,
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

pub(super) fn apply_recorded_preserving(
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

impl Infer<'_> {
    /// An operator supplies both its operands. A literal operand's member
    /// resolution can record the operator's site as a member access with
    /// its argument open, as `"a" ++ "b"` did; the right operand fills
    /// that spot here.
    fn record_operator_operands(&mut self) {
        use crate::ast::ExprKind;
        let operators: Vec<_> = self
            .module
            .expressions
            .iter()
            .filter_map(|expr| match expr.kind {
                ExprKind::Binary {
                    operator,
                    left,
                    right,
                    ..
                } => Some(((operator.start, operator.end), left, right)),
                _ => None,
            })
            .collect();
        for (site, left, right) in operators {
            let Some(bound) = self.state.bound.get(&site) else {
                continue;
            };
            // A concrete self-only protocol returns a function which consumes
            // the RHS. Its member-access binding may replace the earlier
            // synthetic operator binding, so retain the surplus here, last.
            let receiver_only = bound.spots.len() == 1
                && bound.open.is_empty()
                && bound.defaults.is_empty()
                && bound.applied.is_empty()
                && (matches!(bound.supplies.as_slice(), [(0, crate::typed::Supply::Expression(value))] if *value == left)
                    || matches!(bound.supplies.as_slice(), [(0, crate::typed::Supply::Head(span))] if (span.start, span.end) == site));
            if receiver_only {
                let mut bound = bound.clone();
                let ty = self.state.types[right.0]
                    .as_ref()
                    .expect("checked operator operand");
                bound.applied.push((self.apply(ty), right));
                self.insert(|s| &mut s.bound, site, bound);
                continue;
            }
            let [spot] = bound.open.as_slice() else {
                continue;
            };
            if bound.supplies.len() != 1 {
                continue;
            }
            let mut bound = bound.clone();
            bound
                .supplies
                .push((*spot, crate::typed::Supply::Expression(right)));
            bound.open.clear();
            self.insert(|s| &mut s.bound, site, bound);
        }
    }

    fn record_operator_binding(
        &mut self,
        callee: &super::Callee,
        span: crate::token::Span,
    ) {
        let operands = self.operators.get(&span).copied();
        let (Some((left, right)), Some(spots), Some(receiver)) =
            (operands, &callee.spots, callee.self_slot)
        else {
            return;
        };
        let mut supplies =
            alloc::vec![(receiver, crate::typed::Supply::Expression(left))];
        if let Some(right) = right {
            if let Some(argument) =
                (0..spots.len()).find(|index| *index != receiver)
            {
                supplies
                    .push((argument, crate::typed::Supply::Expression(right)));
            }
        }
        self.insert(
            |s| &mut s.bound,
            (span.start, span.end),
            crate::typed::Bound {
                spots: spots
                    .iter()
                    .map(|slot| (slot.site, slot.ty.clone()))
                    .collect(),
                supplies,
                defaults: Vec::new(),
                open: Vec::new(),
                applied: Vec::new(),
            },
        );
    }
}

impl crate::typed::Root {
    pub(super) fn applied_preserving(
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
    pub(super) fn applied_preserving(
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
    pub(super) fn applied(&self, subst: &crate::types::Subst) -> Self {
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
    pub(super) fn applied(&self, subst: &crate::types::Subst) -> Self {
        Self {
            selected: self.selected.applied(subst),
            ty: subst.apply(&self.ty),
            meanings: self.meanings.iter().map(|ty| subst.apply(ty)).collect(),
            self_slot: self.self_slot,
        }
    }
}

#[cfg(test)]
mod pending_access_tests {
    use crate::{
        resolve::Origin,
        typed::{
            Access, Bound, DeclaredExpression, DefaultValue, Selected, Typed,
        },
        types::{Subst, Type},
    };
    use alloc::{rc::Rc, vec};

    #[test]
    fn intermediate_access_preserves_pending_identity_then_replaces_final_snapshot(
    ) {
        let module = crate::parse::parse(crate::lex::lex("7")).expect("module");
        let resolved = Rc::new(
            crate::resolve::resolve(
                &module,
                &crate::decl::Declarations::new(),
                &[],
            )
            .expect("resolved"),
        );
        let crate::ast::Entry::Line(value) = module.entries[0] else {
            panic!("expression")
        };
        let provisional = Rc::new(Typed::default());
        let child = DeclaredExpression {
            origin: Origin::This,
            value,
            resolved: Rc::clone(&resolved),
            typed: Rc::clone(&provisional).into(),
        };
        let access = Access {
            head: Type::Unit,
            callee: Type::Unit,
            result: Type::Unit,
            selected: Selected::Field {
                head: Type::Unit,
                index: 0,
            },
            meanings: vec![],
            bound: Some(Bound {
                defaults: vec![(
                    0,
                    DefaultValue::Expression(alloc::boxed::Box::new(
                        child.clone(),
                    )),
                )],
                ..Bound::default()
            }),
        };
        let pending = [Rc::clone(&provisional)];
        let access = access.applied_preserving(&Subst::default(), &pending);
        let DefaultValue::Expression(kept) =
            &access.bound.as_ref().expect("bound").defaults[0].1
        else {
            panic!("expression default")
        };
        assert!(Rc::ptr_eq(&kept.typed, &provisional));
        let mut outer = Typed::default();
        outer.accesses.insert((0, 1), vec![access]);
        let outer = DeclaredExpression {
            origin: Origin::This,
            value,
            resolved,
            typed: Rc::new(outer).into(),
        };
        let outer = super::apply_recorded_preserving(
            &outer,
            &Subst::default(),
            &pending,
        );
        let DefaultValue::Expression(kept) = &outer.typed.accesses[&(0, 1)][0]
            .bound
            .as_ref()
            .expect("bound")
            .defaults[0]
            .1
        else {
            panic!("nested expression")
        };
        assert!(Rc::ptr_eq(&kept.typed, &provisional));
        let mut finished = child;
        finished.typed = Rc::new(Typed {
            main: Some(Type::Tuple(vec![Type::Unit])),
            ..Typed::default()
        })
        .into();
        let outer =
            super::replace_recorded(&outer, &[(provisional, finished.clone())]);
        let DefaultValue::Expression(replaced) = &outer.typed.accesses[&(0, 1)]
            [0]
        .bound
        .as_ref()
        .expect("bound")
        .defaults[0]
            .1
        else {
            panic!("completed expression")
        };
        assert!(Rc::ptr_eq(&replaced.typed, &finished.typed));
        assert_eq!(replaced.typed.main, Some(Type::Tuple(vec![Type::Unit])));
    }
}
