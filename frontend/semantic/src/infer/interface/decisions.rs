//! Projecting the checker's decisions: types under the current bindings,
//! selections, defaults, the decision tables at a site.
use super::{
    cost::type_cost, invalid, projection::Atom, projector::Projector,
    work::Work, written::written_at,
};
use crate::{
    ast::{self, Entry, ItemKind},
    infer::count,
    limits::meanings::{canonical_body_type, meaning, walked_members},
    meter::declarations::{Bound, Error},
    resolve::Origin,
    token::Span,
    typed::{
        self,
        contract::{SourceExpression, UseSite},
        Selected,
    },
    types::{Type, Var},
};
use alloc::{rc::Rc, string::String, vec::Vec};

impl Projector<'_> {
    pub(super) fn applied(
        &mut self,
        ty: &Type,
        home: &Origin,
    ) -> Result<Type, Error> {
        self.meter.work(type_cost(ty))?;
        let ty = ty.rehome(home);
        if self.bindings.is_empty() {
            return Ok(ty);
        }
        let mut variables = Vec::new();
        ty.variables(&mut variables);
        for (parameter, _) in &self.bindings {
            parameter.variables(&mut variables);
        }
        let mut next = variables.iter().map(|v| v.0).max().unwrap_or(0);
        let mut rigid = Vec::new();
        let mut replacements = Vec::new();
        for (parameter, argument) in &self.bindings {
            match parameter {
                Type::Var(var) => replacements.push((*var, argument.clone())),
                Type::Rigid(name) => {
                    next = next.checked_add(1).ok_or(Error::LimitExceeded {
                        bound: Bound::Nodes,
                    })?;
                    let var = Var(next);
                    rigid.push((name.clone(), var));
                    replacements.push((var, argument.clone()));
                }
                _ => return Err(invalid(0, Span::default())),
            }
        }
        Ok(crate::types::replace(
            &canonical_body_type(&ty, &rigid),
            &replacements,
        ))
    }
    fn selected_arguments(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        selected: &Selected,
        arguments: &[Type],
    ) -> Result<(), Error> {
        self.selected(module, home, selected)?;
        if let Selected::Value { origin, site }
        | Selected::Declared { origin, site } = selected
        {
            let origin = if *origin == Origin::This {
                home
            } else {
                origin
            };
            if self.contract_site(origin, *site) {
                self.instance(origin, *site, arguments, home)?;
            }
        }
        Ok(())
    }
    pub(super) fn selected_prototype(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        selected: &Selected,
        arguments: &[Type],
        prototype: Option<&Type>,
    ) -> Result<(), Error> {
        self.selected_arguments(module, home, selected, arguments)?;
        if let Selected::Declared {
            origin: Origin::Prelude,
            site,
        } = selected
        {
            let source = self.source(&Origin::Prelude, *site)?;
            if !walked_members(&source.member.name).is_empty() {
                if let Some(prototype) = prototype {
                    let callable = self.applied(prototype, home)?;
                    let key = (*site, callable.clone());
                    if !self.builtins.contains(&key) {
                        self.meter.nodes(1)?;
                        self.builtins.push(key);
                        self.pending.push_back(Work::Builtin {
                            source,
                            callable,
                            home: home.clone(),
                        });
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn checked_type(
        &mut self,
        ty: &Type,
        home: &Origin,
    ) -> Result<(), Error> {
        fn rigids(ty: &Type, names: &mut Vec<String>) {
            match ty {
                Type::Rigid(name) => {
                    if !names.contains(name) {
                        names.push(name.clone());
                    }
                }
                Type::Named { arguments, .. }
                | Type::Sum(arguments)
                | Type::Tuple(arguments)
                | Type::Either(arguments)
                | Type::Both(arguments) => {
                    for part in arguments {
                        rigids(part, names);
                    }
                }
                Type::Not(inner) => rigids(inner, names),
                Type::Limited { name, meaning } => {
                    rigids(name, names);
                    rigids(meaning, names);
                }
                Type::Array { element, length }
                | Type::Function {
                    parameter: element,
                    result: length,
                } => {
                    rigids(element, names);
                    rigids(length, names);
                }
                _ => {}
            }
        }
        let applied = self.applied(ty, home)?;
        let ty = &applied;
        self.meter.work(type_cost(ty))?;
        let mut variables = Vec::new();
        ty.variables(&mut variables);
        for variable in variables {
            if !self.variables.iter().any(|(v, _)| *v == variable) {
                let index =
                    Var(count(self.variables.len() + self.rigids.len()));
                self.variables.push((variable, index));
            }
        }
        let mut names = Vec::new();
        rigids(ty, &mut names);
        for name in names {
            if !self.rigids.iter().any(|(n, _)| *n == name) {
                let index =
                    Var(count(self.variables.len() + self.rigids.len()));
                self.rigids.push((name, index));
            }
        }
        let rigid = self.rigids.clone();
        let variables: Vec<_> = self
            .variables
            .iter()
            .map(|(v, index)| (*v, Type::Var(*index)))
            .collect();
        let ty =
            crate::types::replace(&canonical_body_type(ty, &rigid), &variables)
                .rehome(home);
        self.atom(Atom::Type(ty.clone()))?;
        self.code_types(&ty, home)
    }
    fn selected(
        &mut self,
        _module: &ast::Module,
        home: &Origin,
        selected: &Selected,
    ) -> Result<(), Error> {
        match selected {
            Selected::Value { origin, site }
            | Selected::Declared { origin, site } => {
                self.tag(if matches!(selected, Selected::Value { .. }) {
                    190
                } else {
                    191
                })?;
                self.selected_site(home, origin, *site)?;
            }
            Selected::Static { head, name } => {
                self.tag(192)?;
                self.checked_type(head, home)?;
                self.text(name)?;
                let actual = self.applied(head, home)?;
                if actual != head.rehome(home)
                    && !matches!(
                        meaning(&actual),
                        Type::Var(_) | Type::Rigid(_)
                    )
                {
                    self.actual_member(home, &actual, name, None, true)?;
                }
            }
            Selected::Field { head, index } => {
                self.tag(193)?;
                self.checked_type(head, home)?;
                self.count(*index)?;
            }
            Selected::Member {
                head,
                name,
                argument,
            } => {
                self.tag(194)?;
                self.checked_type(head, home)?;
                self.text(name)?;
                self.boolean(argument.is_some())?;
                if let Some(argument) = argument {
                    self.checked_type(argument, home)?;
                }
                let actual = self.applied(head, home)?;
                if actual != head.rehome(home)
                    && !matches!(
                        meaning(&actual),
                        Type::Var(_) | Type::Rigid(_)
                    )
                {
                    let argument = argument
                        .as_ref()
                        .map(|ty| self.applied(ty, home))
                        .transpose()?;
                    self.actual_member(
                        home,
                        &actual,
                        name,
                        argument.as_ref(),
                        false,
                    )?;
                }
            }
            Selected::Constructor { ty, name } => {
                self.tag(195)?;
                self.checked_type(ty, home)?;
                self.text(name)?;
            }
            Selected::Derived { ty, kind } => {
                self.tag(196)?;
                self.checked_type(ty, home)?;
                self.atom(Atom::Derived(*kind))?;
                self.queue_derived(ty, *kind, home)?;
            }
        }
        Ok(())
    }
    /// The member a value or declared selection depends on, else the
    /// local index of its site, numbered on first sight.
    fn selected_site(
        &mut self,
        home: &Origin,
        origin: &Origin,
        site: Span,
    ) -> Result<(), Error> {
        let origin = if *origin == Origin::This {
            home
        } else {
            origin
        };
        if self.contract_site(origin, site)
            || self
                .module(origin)
                .is_some_and(|m| declares_member(m, site))
        {
            self.dependency(origin, site)?;
        } else {
            let next = self.locals.len();
            let index = *self.locals.entry(site).or_insert(next);
            self.atom(Atom::Local(index))?;
        }
        Ok(())
    }
    /// Whether a source contract or a written binding of `origin` is at
    /// `site`.
    fn contract_site(&self, origin: &Origin, site: Span) -> bool {
        self.sources
            .iter()
            .any(|s| s.member.origin == *origin && s.member.declaration == site)
            || self
                .module(origin)
                .is_some_and(|m| written_at(m, site).is_some())
    }
    pub(super) fn default(
        &mut self,
        default: &typed::DefaultValue,
        home: &Origin,
        module: &Rc<ast::Module>,
    ) -> Result<(), Error> {
        match default {
            typed::DefaultValue::Record { ty, fields } => {
                self.tag(200)?;
                self.checked_type(ty, home)?;
                self.count(fields.len())?;
                for (_, ty, default) in fields {
                    self.checked_type(ty, home)?;
                    self.default(default, home, module)?;
                }
            }
            typed::DefaultValue::Array { ty, element } => {
                self.tag(201)?;
                self.checked_type(ty, home)?;
                self.default(element, home, module)?;
            }
            typed::DefaultValue::Type(ty) => {
                self.tag(202)?;
                self.checked_type(ty, home)?;
            }
            typed::DefaultValue::Declared { origin, value } => {
                self.tag(203)?;
                let origin = if *origin == Origin::This {
                    home
                } else {
                    origin
                };
                let owned = self.arena(origin)?;
                self.code(&SourceExpression {
                    origin: origin.clone(),
                    module: owned,
                    value: *value,
                })?;
            }
            typed::DefaultValue::Expression(expression) => {
                self.tag(204)?;
                let origin = if expression.origin == Origin::This {
                    home
                } else {
                    &expression.origin
                };
                let owned = self.arena(origin)?;
                self.checked_code(&owned, origin, expression)?;
            }
            typed::DefaultValue::Prepared {
                contract,
                selected,
                meanings,
                ty,
            } => {
                self.tag(205)?;
                self.selected_prototype(
                    module,
                    home,
                    selected,
                    meanings,
                    Some(ty),
                )?;
                self.checked_type(ty, home)?;
                self.count(meanings.len())?;
                for ty in meanings {
                    self.checked_type(ty, home)?;
                }
                if let Some(contract) = contract {
                    self.dependency(
                        &contract.source.member.origin,
                        contract.source.member.declaration,
                    )?;
                    self.instance(
                        &contract.source.member.origin,
                        contract.source.member.declaration,
                        &contract.meanings,
                        home,
                    )?;
                }
            }
        }
        Ok(())
    }
    pub(super) fn decisions(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        typed: &typed::Typed,
        span: Span,
    ) -> Result<(), Error> {
        let key = (span.start, span.end);
        self.boolean(typed.selected.contains_key(&key))?;
        if let Some(selected) = typed.selected.get(&key) {
            self.selected_prototype(
                module,
                home,
                selected,
                typed.meaning_arguments.get(&key).map_or(&[], Vec::as_slice),
                typed.callee_types.get(&key),
            )?;
        }
        if let Some(accesses) = typed.accesses.get(&key) {
            self.access_decisions(module, home, accesses)?;
        } else {
            self.count(0)?;
        }
        if let Some(bound) = typed.bound.get(&key) {
            self.bound_decisions(home, bound)?;
        } else {
            self.boolean(false)?;
        }
        self.count(typed.meaning_arguments.get(&key).map_or(0, Vec::len))?;
        if let Some(meanings) = typed.meaning_arguments.get(&key) {
            for meaning in meanings {
                self.checked_type(meaning, home)?;
            }
        }
        self.boolean(typed.callee_types.contains_key(&key))?;
        if let Some(ty) = typed.callee_types.get(&key) {
            self.checked_type(ty, home)?;
        }
        self.boolean(typed.modes.contains_key(&key))?;
        if let Some(mode) = typed.modes.get(&key) {
            self.atom(Atom::Mode(*mode))?;
        }
        self.boolean(typed.rebuilds.contains_key(&key))?;
        if let Some(rebuild) = typed.rebuilds.get(&key) {
            self.atom(Atom::Rebuild(*rebuild))?;
        }
        self.boolean(typed.rebuild_types.contains_key(&key))?;
        if let Some(ty) = typed.rebuild_types.get(&key) {
            self.checked_type(ty, home)?;
        }
        self.boolean(typed.conversions.contains_key(&key))?;
        if let Some(conversion) = typed.conversions.get(&key) {
            self.atom(Atom::Conversion(conversion.mode))?;
            for ty in [
                &conversion.from,
                &conversion.to,
                &conversion.parameter,
                &conversion.result,
            ] {
                self.checked_type(ty, home)?;
            }
        }
        self.boolean(typed.constructor_fields.contains_key(&key))?;
        if let Some(fields) = typed.constructor_fields.get(&key) {
            self.count(fields.len())?;
            for index in fields {
                self.count(*index)?;
            }
        }
        self.boolean(typed.derived_defaults.contains_key(&key))?;
        if let Some(default) = typed.derived_defaults.get(&key) {
            let owned = self.arena(home)?;
            self.default(default, home, &owned)?;
        }
        self.use_decisions(home, typed, span)
    }
    /// The accesses checked at a span: their count, then each access's
    /// selection and types.
    fn access_decisions(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        accesses: &[typed::Access],
    ) -> Result<(), Error> {
        self.count(accesses.len())?;
        for access in accesses {
            self.selected_prototype(
                module,
                home,
                &access.selected,
                &access.meanings,
                Some(&access.callee),
            )?;
            self.checked_type(&access.head, home)?;
            self.checked_type(&access.callee, home)?;
            self.checked_type(&access.result, home)?;
            for meaning in &access.meanings {
                self.checked_type(meaning, home)?;
            }
        }
        Ok(())
    }
    /// The bound call checked at a span: spots, supplies, open slots,
    /// defaults and applied types.
    fn bound_decisions(
        &mut self,
        home: &Origin,
        bound: &typed::Bound,
    ) -> Result<(), Error> {
        self.boolean(true)?;
        self.count(bound.spots.len())?;
        for (_, ty) in &bound.spots {
            self.checked_type(ty, home)?;
        }
        self.count(bound.supplies.len())?;
        for (index, supply) in &bound.supplies {
            self.count(*index)?;
            self.tag(supply_tag(supply))?;
        }
        self.count(bound.open.len())?;
        for index in &bound.open {
            self.count(*index)?;
        }
        self.count(bound.defaults.len())?;
        for (index, default) in &bound.defaults {
            let owned = self.arena(home)?;
            self.count(*index)?;
            self.default(default, home, &owned)?;
        }
        self.count(bound.applied.len())?;
        for (ty, _) in &bound.applied {
            self.checked_type(ty, home)?;
        }
        Ok(())
    }
    /// The host uses the checker recorded at a span.
    fn use_decisions(
        &mut self,
        home: &Origin,
        typed: &typed::Typed,
        span: Span,
    ) -> Result<(), Error> {
        let uses: Vec<_> = typed
            .host_uses
            .iter()
            .filter(|(site, _)| site.span() == span)
            .collect();
        self.count(uses.len())?;
        for (site, usage) in uses {
            let (kind, index) = use_site_tag(site);
            self.tag(kind)?;
            self.count(index)?;
            self.dependency(
                &usage.source.member.origin,
                usage.source.member.declaration,
            )?;
            self.instance(
                &usage.source.member.origin,
                usage.source.member.declaration,
                &usage.meanings,
                home,
            )?;
            self.checked_type(&usage.callable, home)?;
            self.count(usage.meanings.len())?;
            for ty in &usage.meanings {
                self.checked_type(ty, home)?;
            }
            self.boolean(usage.receiver.is_some())?;
            if let Some(ty) = &usage.receiver {
                self.checked_type(ty, home)?;
            }
        }
        Ok(())
    }
}
/// Whether a `declare` item or a named impl member of `module` is written
/// at `site`.
fn declares_member(module: &ast::Module, site: Span) -> bool {
    module.entries.iter().any(|entry| match entry {
        Entry::Item(ast::Item {
            kind: ItemKind::Declare { name, .. },
            ..
        }) => name.span == site,
        Entry::Item(ast::Item {
            kind: ItemKind::Impl { members, .. },
            ..
        }) => members.iter().any(
            |m| matches!(m,ast::ImplMember::Named{name,..} if name.span==site),
        ),
        _ => false,
    })
}
/// The tag a bound call's supply is written with.
const fn supply_tag(supply: &typed::Supply) -> u8 {
    match supply {
        typed::Supply::Expression(_) => 210,
        typed::Supply::Flag(_) => 211,
        typed::Supply::Pipe(_) => 212,
        typed::Supply::Head(_) => 213,
        typed::Supply::Element(_) => 214,
    }
}
/// The tag a host use's site is written with, and its index.
const fn use_site_tag(site: &UseSite) -> (u8, usize) {
    match site {
        UseSite::Callee(_) => (0, 0),
        UseSite::Access(_, index) => (1, *index),
        UseSite::Pattern(_) => (2, 0),
        UseSite::Cast(_) => (3, 0),
        UseSite::Member(_, index) => (4, *index),
        UseSite::Default(_, index) => (5, *index),
    }
}
