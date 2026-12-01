//! Resolve each tag-dispatched member to indexed-lowering inputs.
use super::Infer;
use crate::{typed::Shape, types::Type};
use alloc::vec::Vec;

impl Infer<'_> {
    pub(super) fn record_dispatch(
        &mut self,
        shapes: &[Shape],
    ) -> Vec<crate::typed::Dispatch> {
        if !self.state.errors.is_empty() {
            return Vec::new();
        }
        let mut requests = self.dispatch_requests();
        for request in self.packed_members() {
            if !requests.contains(&request) {
                requests.push(request);
            }
        }
        if requests.is_empty() {
            return Vec::new();
        }
        // Receivers are kept up to the names of their own variables: the
        // rows for `Maybe<a>` and `Maybe<b>` are the same rows, and a unit
        // of N arm lists over an unsolved input would otherwise try every
        // request N times over a state that grows with N. A session's
        // weak variable names a slot a later line may fix, so a receiver
        // over one stays apart.
        let mut receivers: Vec<Type> = Vec::new();
        let mut keys: Vec<Type> = Vec::new();
        for shape in shapes {
            keep_receiver(
                &mut receivers,
                &mut keys,
                shape.ty.clone(),
                self.weak,
            );
        }
        let mut pending: Vec<_> = self
            .state
            .types
            .iter()
            .flatten()
            .map(|ty| self.apply(ty))
            .collect();
        pending.extend(self.state.roots.values().filter_map(|root| {
            if let crate::typed::Selected::Derived {
                kind: crate::ir::Derived::Default,
                ty,
            } = &root.root.selected
            {
                Some(self.apply(ty))
            } else {
                None
            }
        }));
        while let Some(ty) = pending.pop() {
            match &ty {
                Type::Tuple(parts)
                | Type::Either(parts)
                | Type::Both(parts)
                | Type::Sum(parts) => pending.extend(parts.iter().cloned()),
                Type::Array { element, length }
                | Type::Function {
                    parameter: element,
                    result: length,
                } => {
                    pending.push((**element).clone());
                    pending.push((**length).clone());
                }
                Type::Named { arguments, .. } => {
                    pending.extend(arguments.iter().cloned());
                }
                Type::Limited { meaning, .. } | Type::Not(meaning) => {
                    pending.push((**meaning).clone());
                }
                _ => (),
            }
            if matches!(
                ty,
                Type::Unit
                    | Type::Named { .. }
                    | Type::Tuple(_)
                    | Type::Array { .. }
            ) {
                keep_receiver(&mut receivers, &mut keys, ty, self.weak);
            }
        }
        let (chains, plans) = self.chain_receivers();
        for ty in chains {
            keep_receiver(&mut receivers, &mut keys, ty, self.weak);
        }
        requests
            .into_iter()
            .map(|(name, receiverless)| {
                let rows = self.close_default_rows(
                    &receivers,
                    &name,
                    receiverless,
                    &plans,
                );
                crate::typed::Dispatch {
                    name,
                    receiverless,
                    rows,
                }
            })
            .collect()
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn close_default_rows(
        &mut self,
        receivers: &[Type],
        name: &str,
        receiverless: bool,
        plans: &[(Type, crate::typed::DefaultValue)],
    ) -> Vec<crate::typed::DispatchRow> {
        let defaults = name == "default" && receiverless;
        let roots = if defaults {
            self.dynamic_default_roots()
        } else {
            Vec::new()
        };
        let all = roots.iter().any(|root| {
            let mut variables = Vec::new();
            root.variables(&mut variables);
            !variables.is_empty() || matches!(root, Type::Rigid(_))
        });
        // Lowering interns a supplied declaration from its first row. Reserve
        // receiver positions before visiting dynamic dependencies out of order.
        let mut batches = Vec::new();
        let mut pending: Vec<_> = receivers
            .iter()
            .map(|receiver| {
                let receiver = self.apply(receiver);
                let dynamic = all
                    || roots.iter().any(|root| self.apply(root) == receiver);
                (receiver_position(&mut batches, receiver), dynamic)
            })
            .collect();
        pending.reverse();
        pending.sort_by_key(|(_, dynamic)| *dynamic);
        let mut structural = Vec::new();
        while let Some((position, dynamic)) = pending.pop() {
            let (receiver, rows) = &batches[position];
            if rows.is_some() {
                continue;
            }
            let mut found = self.dispatch_rows(receiver, name, receiverless);
            if dynamic {
                let saved = self.snapshot();
                let mut children = Vec::new();
                for (index, row) in found.iter_mut().enumerate() {
                    if matches!(
                        row.selected,
                        crate::typed::Selected::Derived {
                            kind: crate::ir::Derived::Default,
                            ..
                        }
                    ) {
                        let value = plans
                            .iter()
                            .find(|(ty, _)| self.apply(ty) == row.receiver)
                            .map_or_else(
                                || {
                                    self.default_value(
                                        &row.receiver,
                                        crate::token::Span::default(),
                                    )
                                },
                                |(_, value)| value.clone(),
                            );
                        let value = self.dynamic_default_value(value);
                        // Structural defaults still dispatch their children.
                        children.extend(deferred_default_receivers(&value));
                        if value.has_expression() {
                            row.default = Some(value);
                        } else {
                            structural.push((position, index, value));
                        }
                    }
                }
                let count = self.state.subst.count();
                self.restore(saved);
                while self.state.subst.count() < count {
                    self.state.subst.fresh();
                }
                for child in children {
                    let position =
                        receiver_position(&mut batches, self.apply(&child));
                    pending.push((position, true));
                }
            }
            batches[position].1 = Some(found);
        }
        self.tested_default_rows(&mut batches, structural);
        batches
            .into_iter()
            .flat_map(|(_, rows)| rows.unwrap())
            .collect()
    }

    /// Keep the value of each structural derived default that builds a
    /// record with a test, directly or through another such default, so
    /// lowering gives it a body that runs the test and the limits pass
    /// can read what it builds (06-limits §Gates).
    fn tested_default_rows(
        &self,
        batches: &mut [(Type, Option<Vec<crate::typed::DispatchRow>>)],
        mut structural: Vec<(usize, usize, crate::typed::DefaultValue)>,
    ) {
        let mut kept: Vec<crate::types::TypeName> = Vec::new();
        loop {
            let before = structural.len();
            let mut index = 0;
            while index < structural.len() {
                if self.builds_test(&structural[index].2, &kept) {
                    let (position, row, value) = structural.remove(index);
                    let rows = batches[position].1.as_mut().expect("rows");
                    if let Type::Named { name, .. } = &rows[row].receiver {
                        kept.push(name.clone());
                    }
                    rows[row].default = Some(value);
                } else {
                    index += 1;
                }
            }
            if structural.len() == before {
                break;
            }
        }
    }

    fn builds_test(
        &self,
        value: &crate::typed::DefaultValue,
        kept: &[crate::types::TypeName],
    ) -> bool {
        use crate::typed::DefaultValue;
        let tested = |ty: &Type| {
            let Type::Named { name, .. } = ty else {
                return false;
            };
            kept.contains(name)
                || self.owner(&name.origin).is_some_and(|module| {
                    self.type_entries(module, &name.name).iter().any(|entry| {
                        matches!(entry, crate::ast::Entry::Item(item)
                            if matches!(&item.kind,
                                crate::ast::ItemKind::Type { limits, .. }
                                    if limits.iter().any(|limit| matches!(
                                        limit, crate::ast::Limit::Test(_)))))
                    })
                })
        };
        let mut pending = alloc::vec![value];
        while let Some(value) = pending.pop() {
            match value {
                DefaultValue::Record { ty, fields } => {
                    if tested(ty) {
                        return true;
                    }
                    pending.extend(fields.iter().map(|(_, _, value)| value));
                }
                DefaultValue::Array { element, .. } => pending.push(element),
                DefaultValue::Type(ty) if tested(ty) => return true,
                _ => (),
            }
        }
        false
    }

    fn chain_receivers(
        &mut self,
    ) -> (Vec<Type>, Vec<(Type, crate::typed::DefaultValue)>) {
        use crate::typed::{DefaultValue, Selected};
        let mut receivers: Vec<_> = self
            .state
            .accesses
            .values()
            .flat_map(|steps| {
                steps
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| {
                        *index == 0
                            || !matches!(
                                steps[*index - 1].selected,
                                Selected::Field { .. }
                            )
                    })
                    .map(|(_, access)| access)
            })
            .filter(|access| {
                matches!(
                    access.selected,
                    Selected::Member { .. }
                        | Selected::Static { .. }
                        | Selected::Derived {
                            kind: crate::ir::Derived::Default,
                            ..
                        }
                )
            })
            .map(|access| self.apply(&access.head))
            .collect();
        let roots: Vec<_> = self
            .state
            .selected
            .values()
            .chain(
                self.state
                    .accesses
                    .values()
                    .flatten()
                    .map(|access| &access.selected),
            )
            .chain(self.state.roots.values().map(|root| &root.root.selected))
            .filter_map(|selected| match selected {
                Selected::Member { head, name, .. }
                | Selected::Static { head, name }
                    if name == "default" =>
                {
                    Some(self.apply(head))
                }
                Selected::Derived {
                    ty,
                    kind: crate::ir::Derived::Default,
                } => Some(self.apply(ty)),
                _ => None,
            })
            .collect();
        let mut seen = Vec::new();
        let mut plans = Vec::new();
        for root in roots {
            if seen.contains(&root) {
                continue;
            }
            seen.push(root.clone());
            // A derived default can dispatch a concrete nested receiver even
            // when the following chain steps only read its fields.
            let saved = self.snapshot();
            let value =
                self.default_value(&root, crate::token::Span::default());
            let mut pending = alloc::vec![&value];
            while let Some(value) = pending.pop() {
                match value {
                    DefaultValue::Record { ty, fields } => {
                        receivers.push(self.apply(ty));
                        pending
                            .extend(fields.iter().map(|(_, _, value)| value));
                    }
                    DefaultValue::Array { ty, element } => {
                        receivers.push(self.apply(ty));
                        pending.push(element);
                    }
                    DefaultValue::Type(ty) => receivers.push(self.apply(ty)),
                    _ => (),
                }
            }
            plans.push((root, value));
            let count = self.state.subst.count();
            self.restore(saved);
            while self.state.subst.count() < count {
                self.state.subst.fresh();
            }
        }
        receivers.retain(|ty| {
            matches!(
                ty,
                Type::Unit
                    | Type::Named { .. }
                    | Type::Tuple(_)
                    | Type::Array { .. }
            )
        });
        (receivers, plans)
    }

    /// The members a value packed here can be asked for: each member
    /// limit of the packed meaning, its bases' included. A later line
    /// reaches the value through the packed type alone, which no longer
    /// names its tag, so the rows for the tag are recorded where it packs.
    fn packed_members(&mut self) -> Vec<(alloc::string::String, bool)> {
        let targets: Vec<Type> = self
            .state
            .casts
            .iter()
            .flatten()
            .filter(|cast| cast.row == crate::typed::CastRow::Pack)
            .map(|cast| super::meaning(&self.apply(&cast.to)).clone())
            .fold(Vec::new(), |mut targets, target| {
                // A meaning packed at many places asks for its limits once.
                if !targets.contains(&target) {
                    targets.push(target);
                }
                targets
            });
        let mut members = Vec::new();
        for target in targets {
            let limits = self.member_limits(
                &target,
                &target,
                crate::token::Span::default(),
                &mut Vec::new(),
            );
            for limit in limits {
                if let crate::types::Obligation::Member { name, .. } = limit {
                    if !members.contains(&(name.clone(), false)) {
                        members.push((name, false));
                    }
                }
            }
        }
        members
    }

    pub(super) fn dispatch_requests(
        &self,
    ) -> Vec<(alloc::string::String, bool)> {
        use crate::typed::Selected;
        let mut requests = Vec::new();
        for selected in self
            .state
            .selected
            .values()
            .chain(
                self.state
                    .pattern_equals
                    .values()
                    .map(|comparison| &comparison.selected),
            )
            .chain(self.state.casts.iter().flatten().filter_map(|cast| {
                cast.operation.as_ref().map(|operation| &operation.selected)
            }))
            .chain(
                self.state
                    .accesses
                    .values()
                    .flatten()
                    .map(|step| &step.selected),
            )
            .chain(self.state.roots.values().filter_map(|root| {
                matches!(
                    root.root.selected,
                    Selected::Derived {
                        kind: crate::ir::Derived::Default,
                        ..
                    }
                )
                .then_some(&root.root.selected)
            }))
        {
            let request = match selected {
                Selected::Member { name, .. } => (name.clone(), false),
                Selected::Static { name, .. } => (name.clone(), true),
                Selected::Derived { kind, .. } => derived_member(*kind),
                _ => continue,
            };
            if !requests.contains(&request) {
                requests.push(request);
            }
        }
        // Only executable supplied sources and checked constructor dependencies
        // contribute names. Unused declaration catalogs are not authority.
        for source in self.file_cache.used() {
            for dispatch in &source.typed.dispatch {
                let request = (dispatch.name.clone(), dispatch.receiverless);
                if !requests.contains(&request) {
                    requests.push(request);
                }
            }
        }
        for source in self.file_cache.used_constructors() {
            for dispatch in &source.typed.dispatch {
                let request = (dispatch.name.clone(), dispatch.receiverless);
                if !requests.contains(&request) {
                    requests.push(request);
                }
            }
        }
        self.append_walked_member_requests(&mut requests);
        for dispatch in self
            .frame
            .into_iter()
            .flat_map(|frame| &frame.lines)
            .flat_map(|line| &line.typed.dispatch)
            .chain(
                self.state
                    .default_instances
                    .values()
                    .flat_map(|instance| &instance.typed.dispatch),
            )
        {
            let request = (dispatch.name.clone(), dispatch.receiverless);
            if !requests.contains(&request) {
                requests.push(request);
            }
        }
        for file in self.file_cache.files.borrow().values() {
            for dispatch in &file.typed.dispatch {
                let request = (dispatch.name.clone(), dispatch.receiverless);
                if !requests.contains(&request) {
                    requests.push(request);
                }
            }
        }
        requests
    }

    fn append_walked_member_requests(
        &self,
        requests: &mut Vec<(alloc::string::String, bool)>,
    ) {
        use crate::typed::Selected;
        // A prelude word that walks its argument (`show`, `sort`, `sum`)
        // performs a member of each value it meets; a backend finds a
        // written one through these rows, never by a label.
        let mut words = alloc::collections::BTreeMap::new();
        for expr in &self.module.expressions {
            // `read<Point>` is the word with type arguments.
            if let crate::ast::ExprKind::Name(name)
            | crate::ast::ExprKind::Instance { name, .. } = &expr.kind
            {
                if let Some(last) = name.segments.last() {
                    words
                        .entry((expr.span.start, expr.span.end))
                        .or_insert(last);
                }
            }
        }
        for (site, selected) in &self.state.selected {
            let Selected::Declared {
                origin: crate::resolve::Origin::Prelude,
                ..
            } = selected
            else {
                continue;
            };
            let Some(word) = words.get(site).copied() else {
                continue;
            };
            for request in walked_members(word) {
                let request =
                    (alloc::string::String::from(request.0), request.1);
                if !requests.contains(&request) {
                    requests.push(request);
                }
            }
        }
    }

    pub(super) fn dispatch_rows(
        &mut self,
        receiver: &Type,
        name: &str,
        receiverless: bool,
    ) -> Vec<crate::typed::DispatchRow> {
        // Candidate checks must not add obligations to the checked program.
        let saved = self.snapshot();
        let rows = self.dispatch_candidates(receiver, name, receiverless);
        let count = self.state.subst.count();
        self.restore(saved);
        while self.state.subst.count() < count {
            self.state.subst.fresh();
        }
        rows
    }

    fn dispatch_candidates(
        &mut self,
        receiver: &Type,
        name: &str,
        receiverless: bool,
    ) -> Vec<crate::typed::DispatchRow> {
        use crate::{
            token::Span,
            typed::{DispatchRow, Selected},
        };
        if !receiverless {
            if let Some((ty, selected @ Selected::Field { .. })) =
                self.field(receiver, name)
            {
                return alloc::vec![DispatchRow {
                    default: None,
                    host_contract: None,
                    receiver: receiver.clone(),
                    receiver_spot: Some(0),
                    argument: None,
                    selected,
                    meanings: Vec::new(),
                    ty
                }];
            }
        }
        let callee = if receiverless {
            if !matches!(receiver, Type::Named { .. }) {
                return Vec::new();
            }
            let previous = self.self_type.replace(receiver.clone());
            let callee = self.type_member(
                &crate::resolve::Target::SelfType,
                name,
                Span::default(),
            );
            self.self_type = previous;
            Some(callee)
        } else {
            self.self_function(name, receiver, Span::default())
        };
        let Some(callee) = callee else {
            return Vec::new();
        };
        let candidates = if callee.conversion.is_some() {
            if let Type::Named { name: owner, .. } = receiver {
                let mut choices = self.conversion_members(
                    &owner.origin,
                    &owner.name,
                    receiver,
                    name,
                    Span::default(),
                );
                if owner.origin == crate::resolve::Origin::This {
                    let key = super::Key::Member(
                        owner.name.clone(),
                        alloc::string::String::from(name),
                    );
                    let indices: Vec<_> = self
                        .items
                        .iter()
                        .enumerate()
                        .filter_map(|(index, item)| {
                            (item.key == key).then_some(index)
                        })
                        .collect();
                    for index in indices {
                        choices.push(self.item_callee(index, Span::default()));
                    }
                }
                choices
            } else {
                Vec::new()
            }
        } else {
            alloc::vec![callee]
        };
        candidates
            .into_iter()
            .filter(|callee| receiverless || callee.self_slot.is_some())
            .filter_map(|callee| self.dispatch_row(receiver, &callee))
            .collect()
    }

    fn dispatch_row(
        &mut self,
        receiver: &Type,
        callee: &super::Callee,
    ) -> Option<crate::typed::DispatchRow> {
        let saved = self.state.subst.mark();
        let row = self.dispatch_owned_row(receiver, callee);
        self.state.subst.restore(saved);
        row
    }

    fn dynamic_default_roots(&self) -> Vec<Type> {
        use crate::typed::{DefaultValue, Selected};
        let request = |selected: &Selected, access| match selected {
            Selected::Member { name, head, .. }
            | Selected::Static { name, head }
                if name == "default" =>
            {
                Some(head.clone())
            }
            Selected::Derived {
                ty,
                kind: crate::ir::Derived::Default,
            } if access => Some(ty.clone()),
            _ => None,
        };
        let mut roots: Vec<_> = self
            .state
            .selected
            .values()
            .filter_map(|selected| request(selected, false))
            .chain(
                self.state
                    .accesses
                    .values()
                    .flatten()
                    .filter_map(|access| request(&access.selected, true)),
            )
            .chain(
                self.state
                    .roots
                    .values()
                    .filter_map(|root| request(&root.root.selected, true)),
            )
            .collect();
        roots.extend(self.state.derived_defaults.values().filter_map(
            |value| {
                if let DefaultValue::Type(ty) = value {
                    Some(ty.clone())
                } else {
                    None
                }
            },
        ));
        let mut append =
            |typed: &crate::typed::Typed, home: &crate::resolve::Origin| {
                roots.extend(typed.derived_defaults.values().filter_map(
                    |value| {
                        if let DefaultValue::Type(ty) = value {
                            Some(ty.rehome(home))
                        } else {
                            None
                        }
                    },
                ));
                roots.extend(
                    typed
                        .selected
                        .values()
                        .filter_map(|selected| request(selected, false))
                        .chain(typed.accesses.values().flatten().filter_map(
                            |access| request(&access.selected, true),
                        ))
                        .chain(
                            typed.roots.values().filter_map(|root| {
                                request(&root.selected, true)
                            }),
                        )
                        .map(|ty| ty.rehome(home)),
                );
            };
        for (index, line) in self
            .frame
            .into_iter()
            .flat_map(|frame| frame.lines.iter().enumerate())
        {
            append(&line.typed, &crate::resolve::Origin::Line(index));
        }
        for source in self.file_cache.used() {
            append(&source.typed, &source.origin);
        }
        roots
    }

    fn dispatch_owned_row(
        &mut self,
        receiver: &Type,
        callee: &super::Callee,
    ) -> Option<crate::typed::DispatchRow> {
        use crate::typed::DispatchRow;
        if let Some(owner) = &callee.owner {
            self.state.subst.unify(owner, receiver).ok()?;
        }
        if let Some(slot) = callee
            .self_slot
            .and_then(|index| callee.spots.as_ref()?.get(index))
        {
            if self.state.subst.unify(&slot.ty, receiver).is_err() {
                return None;
            }
        }
        let selected = callee.selected.as_ref()?.applied(&self.state.subst);
        let argument = callee
            .spots
            .as_ref()
            .and_then(|spots| {
                spots
                    .iter()
                    .enumerate()
                    .find(|(index, _)| Some(*index) != callee.self_slot)
            })
            .map(|(_, slot)| self.apply(&slot.ty));
        Some(DispatchRow {
            default: None,
            host_contract: callee
                .host_use()
                .map(|usage| usage.applied(&self.state.subst)),
            receiver: self.apply(receiver),
            receiver_spot: callee.self_slot,
            argument,
            selected,
            meanings: callee.meanings.iter().map(|ty| self.apply(ty)).collect(),
            ty: self.apply(&callee.whole()),
        })
    }
}

fn receiver_position(
    batches: &mut Vec<(Type, Option<Vec<crate::typed::DispatchRow>>)>,
    receiver: Type,
) -> usize {
    if let Some(index) = batches.iter().position(|(ty, _)| *ty == receiver) {
        return index;
    }
    let index = batches.len();
    batches.push((receiver, None));
    index
}

fn deferred_default_receivers(value: &crate::typed::DefaultValue) -> Vec<Type> {
    use crate::{resolve::Origin, typed::DefaultValue};
    let mut receivers = Vec::new();
    let mut pending = alloc::vec![(value, Origin::This)];
    while let Some((value, home)) = pending.pop() {
        match value {
            DefaultValue::Type(ty) => receivers.push(ty.rehome(&home)),
            DefaultValue::Record { fields, .. } => {
                pending.extend(
                    fields.iter().map(|(_, _, value)| (value, home.clone())),
                );
            }
            DefaultValue::Array { element, .. } => {
                pending.push((element, home));
            }
            DefaultValue::Expression(expression) => {
                let origin = if expression.origin == Origin::This {
                    home
                } else {
                    expression.origin.clone()
                };
                pending.extend(
                    expression
                        .typed
                        .derived_defaults
                        .values()
                        .filter(|value| matches!(value, DefaultValue::Type(_)))
                        .map(|value| (value, origin.clone())),
                );
            }
            DefaultValue::Prepared { .. } | DefaultValue::Declared { .. } => (),
        }
    }
    receivers
}

/// Add `ty` to the receivers unless one differing only by the names of
/// its own variables is there; `keys` holds each kept receiver renamed.
fn keep_receiver(
    receivers: &mut Vec<Type>,
    keys: &mut Vec<Type>,
    ty: Type,
    weak: u32,
) {
    let key = renamed(&ty, weak);
    if !keys.contains(&key) {
        keys.push(key);
        receivers.push(ty);
    }
}

/// `ty` with its variables from `weak` on numbered from `weak` in order
/// of appearance; the session's weak variables below it keep their names.
fn renamed(ty: &Type, weak: u32) -> Type {
    let mut vars = Vec::new();
    ty.variables(&mut vars);
    let names: Vec<_> = vars
        .iter()
        .filter(|var| var.0 >= weak)
        .enumerate()
        .map(|(index, var)| {
            let fresh = u32::try_from(index)
                .map_or(u32::MAX, |index| weak.saturating_add(index));
            (*var, Type::Var(crate::types::Var(fresh)))
        })
        .collect();
    crate::types::replace(ty, &names)
}

/// The member a derived operation performs on each part it meets.
pub(super) fn derived_member(
    kind: crate::ir::Derived,
) -> (alloc::string::String, bool) {
    let (name, receiverless) = match kind {
        crate::ir::Derived::Eq => ("eq", false),
        crate::ir::Derived::Cmp => ("cmp", false),
        crate::ir::Derived::Show => ("show", false),
        crate::ir::Derived::Default => ("default", true),
    };
    (alloc::string::String::from(name), receiverless)
}

/// The members a prelude word performs on the values it walks, by the
/// claims of its declaration in `prelude/prelude.fipe`.
pub fn walked_members(word: &str) -> &'static [(&'static str, bool)] {
    match word {
        "show" => &[("show", false)],
        "len" => &[("len", false)],
        "read" => &[("read", true)],
        "concat" => &[("concat", false)],
        "sum" => &[("add", false), ("zero", true)],
        "count" => &[("eq", false)],
        "sort" => &[("cmp", false)],
        _ => &[],
    }
}
