//! The projector's pending work: dependencies, instances, derived and builtin
//! walks and the member rows they reach, drained in order.
use super::{
    cost::type_cost, invalid, projection::nominal, projector::Projector,
};
use crate::hir::Derived;
use crate::{
    ast,
    infer::Infer,
    limits::meanings::{meaning, walked_members},
    meter::declarations::Error,
    resolve::Origin,
    token::Span,
    typed::{
        contract::{Named, SourceContract},
        files::FileCache,
        Selected,
    },
    types::{Obligation, Type},
};
use alloc::{rc::Rc, vec::Vec};

pub(super) enum Work {
    Source {
        source: Rc<SourceContract>,
        arguments: Vec<Type>,
    },
    Derived {
        ty: Type,
        kind: Derived,
        home: Origin,
    },
    Builtin {
        source: Rc<SourceContract>,
        callable: Type,
        home: Origin,
    },
}
impl Projector<'_> {
    pub(super) fn dependency(
        &mut self,
        origin: &Origin,
        site: Span,
    ) -> Result<(), Error> {
        let source = self.source(origin, site)?;
        self.global(&source)?;
        if !self.dependencies.contains(&(origin.clone(), site)) {
            self.meter.members(1)?;
            self.dependencies.push((origin.clone(), site));
            self.meter.nodes(1)?;
            self.pending.push_back(Work::Source {
                source,
                arguments: Vec::new(),
            });
        }
        Ok(())
    }
    pub(super) fn instance(
        &mut self,
        origin: &Origin,
        site: Span,
        arguments: &[Type],
        home: &Origin,
    ) -> Result<(), Error> {
        if arguments.is_empty() {
            return Ok(());
        }
        let arguments = arguments
            .iter()
            .map(|ty| self.applied(ty, home))
            .collect::<Result<Vec<_>, _>>()?;
        if arguments
            .iter()
            .all(|ty| matches!(ty, Type::Var(_) | Type::Rigid(_)))
        {
            return Ok(());
        }
        self.meter.work(
            arguments.iter().map(type_cost).sum::<u64>()
                + self.instances.len() as u64,
        )?;
        let key = (origin.clone(), site, arguments.clone());
        if self.instances.contains(&key) {
            return Ok(());
        }
        let source = self.source(origin, site)?;
        if source.body.is_none() {
            return Ok(());
        }
        self.meter.members(1)?;
        self.instances.push(key);
        self.meter.nodes(1)?;
        self.pending.push_back(Work::Source { source, arguments });
        Ok(())
    }
    pub(super) fn drain(&mut self) -> Result<(), Error> {
        while let Some(work) = self.pending.pop_front() {
            self.meter.work(1)?;
            match work {
                Work::Source { source, arguments } => {
                    self.bindings.clear();
                    self.locals.clear();
                    self.variables.clear();
                    self.rigids.clear();
                    self.tag(225)?;
                    self.global(&source)?;
                    self.count(arguments.len())?;
                    for argument in &arguments {
                        self.checked_type(argument, &source.member.origin)?;
                    }
                    if arguments.is_empty() {
                        self.contract(&source)?;
                    } else if let Some(body) = &source.body {
                        let checked = self
                            .checked
                            .iter()
                            .find(|c| {
                                c.origin == body.origin && c.value == body.value
                            })
                            .ok_or_else(|| {
                                invalid(0, source.member.declaration)
                            })?;
                        let parameters = checked
                            .typed
                            .body_parameters
                            .get(&(
                                source.member.declaration.start,
                                source.member.declaration.end,
                            ))
                            .ok_or_else(|| {
                                invalid(0, source.member.declaration)
                            })?;
                        if parameters.len() != arguments.len() {
                            return Err(invalid(0, source.member.declaration));
                        }
                        self.bindings =
                            parameters.iter().cloned().zip(arguments).collect();
                    }
                    if let Some(body) = &source.body {
                        self.code(body)?;
                    }
                    self.bindings.clear();
                }
                Work::Derived { ty, kind, home } => {
                    self.walk_derived(&ty, kind, &home)?;
                }
                Work::Builtin {
                    source,
                    callable,
                    home,
                } => self.walk_builtin(&source, &callable, &home)?,
            }
        }
        Ok(())
    }
    fn walk_builtin(
        &mut self,
        source: &SourceContract,
        callable: &Type,
        home: &Origin,
    ) -> Result<(), Error> {
        self.bindings.clear();
        self.meter.work(type_cost(callable))?;
        let empty = ast::Module::default();
        let resolved = self
            .probes
            .resolved(&empty, self.declarations, self.context)
            .map_err(|()| invalid(0, source.member.declaration))?;
        let cache = FileCache::fresh(self.context);
        let mut query = Infer::new(
            &empty,
            &resolved,
            self.declarations,
            self.context.files,
            None,
            &[],
            &cache,
        );
        let mut variables = Vec::new();
        callable.variables(&mut variables);
        if let Some(max) = variables.iter().map(|v| v.0).max() {
            for _ in 0..=max {
                query.fresh();
            }
        }
        let (original, obligations) =
            source.scheme.instantiate(&mut query.state.subst);
        if query.state.subst.unify(&original, callable).is_err() {
            return Err(invalid(0, source.member.declaration));
        }
        self.tag(228)?;
        self.global(source)?;
        self.checked_type(callable, home)?;
        let mut operations = Vec::new();
        for (member, receiverless) in walked_members(&source.member.name) {
            for obligation in &obligations {
                let Obligation::Claim { head, class, .. } = obligation else {
                    continue;
                };
                let head = query.state.subst.apply(head);
                let class = query.state.subst.apply(class);
                for requirement in query.member_limits(
                    &class,
                    &head,
                    Span::default(),
                    &mut Vec::new(),
                ) {
                    let Obligation::Member { head, name, ty, .. } = requirement
                    else {
                        continue;
                    };
                    if name != *member
                        || matches!(
                            meaning(&head),
                            Type::Var(_) | Type::Rigid(_)
                        )
                    {
                        continue;
                    }
                    let argument = if let Type::Function { parameter, .. } = ty
                    {
                        Some(*parameter)
                    } else {
                        None
                    };
                    let operation = (head, name, argument, *receiverless);
                    if !operations.contains(&operation) {
                        operations.push(operation);
                    }
                }
            }
        }
        self.count(operations.len())?;
        for (head, name, argument, receiverless) in operations {
            self.actual_member(
                home,
                &head,
                &name,
                argument.as_ref(),
                receiverless,
            )?;
        }
        Ok(())
    }
    pub(super) fn actual_member(
        &mut self,
        home: &Origin,
        head: &Type,
        name: &str,
        argument: Option<&Type>,
        receiverless: bool,
    ) -> Result<(), Error> {
        self.meter.work(type_cost(head) + name.len() as u64 + 1)?;
        let empty = ast::Module::default();
        let resolved = self
            .probes
            .resolved(&empty, self.declarations, self.context)
            .map_err(|()| invalid(0, Span::default()))?;
        let cache = FileCache::fresh(self.context);
        let mut query = Infer::new(
            &empty,
            &resolved,
            self.declarations,
            self.context.files,
            None,
            &[],
            &cache,
        );
        query.contract_modules.clone_from(&self.arenas);
        let mut variables = Vec::new();
        head.variables(&mut variables);
        if let Some(argument) = argument {
            argument.variables(&mut variables);
        }
        if let Some(max) = variables.iter().map(|v| v.0).max() {
            for _ in 0..=max {
                query.fresh();
            }
        }
        let rows = query.dispatch_rows(meaning(head), name, receiverless);
        let mut matches = Vec::new();
        for row in rows {
            let mark = query.state.subst.mark();
            let valid = match (argument, row.argument.as_ref()) {
                (Some(actual), Some(expected)) => {
                    query.state.subst.unify(actual, expected).is_ok()
                }
                (Some(_), None) => false,
                _ => true,
            };
            if valid {
                matches.push((
                    row.selected.applied(&query.state.subst),
                    row.meanings
                        .iter()
                        .map(|ty| query.state.subst.apply(ty))
                        .collect::<Vec<_>>(),
                    query.state.subst.apply(&row.ty),
                ));
            }
            query.state.subst.restore(mark);
        }
        if matches.len() != 1 {
            return Err(invalid(0, Span::default()));
        }
        self.checked
            .extend(cache.expressions.borrow().values().cloned());
        let (selected, arguments, prototype) =
            matches.pop().expect("one checked source row");
        if matches!(selected, Selected::Member { .. } | Selected::Static { .. })
        {
            return Err(invalid(0, Span::default()));
        }
        self.tag(226)?;
        let bindings = core::mem::take(&mut self.bindings);
        self.selected_prototype(
            &empty,
            home,
            &selected,
            &arguments,
            Some(&prototype),
        )?;
        self.bindings = bindings;
        Ok(())
    }
    pub(super) fn queue_derived(
        &mut self,
        ty: &Type,
        kind: Derived,
        home: &Origin,
    ) -> Result<(), Error> {
        let ty = self.applied(ty, home)?;
        self.meter.work(type_cost(&ty) + self.walked.len() as u64)?;
        if self.walked.contains(&(ty.clone(), kind)) {
            return Ok(());
        }
        self.walked.push((ty.clone(), kind));
        self.meter.nodes(1)?;
        self.pending.push_back(Work::Derived {
            ty,
            kind,
            home: home.clone(),
        });
        Ok(())
    }
    fn walk_derived(
        &mut self,
        ty: &Type,
        kind: Derived,
        home: &Origin,
    ) -> Result<(), Error> {
        self.bindings.clear();
        let fields = self.derived_fields(ty, kind)?;
        let (name, receiverless) = derived_member(kind);
        self.tag(227)?;
        self.checked_type(ty, home)?;
        self.count(fields.len())?;
        for field in fields {
            self.checked_type(&field, home)?;
            if !matches!(meaning(&field), Type::Var(_) | Type::Rigid(_)) {
                let argument = matches!(kind, Derived::Eq | Derived::Cmp)
                    .then_some(&field);
                self.actual_member(home, &field, name, argument, receiverless)?;
            }
        }
        Ok(())
    }
    /// The field types a derived member of `ty` reads: tuple parts, the
    /// array element, or the fields of a named type whose schema is known;
    /// none otherwise.
    fn derived_fields(
        &self,
        ty: &Type,
        kind: Derived,
    ) -> Result<Vec<Type>, Error> {
        let mut fields = Vec::new();
        match meaning(ty) {
            Type::Tuple(parts) => fields.extend(parts.iter().cloned()),
            Type::Array { element, .. } => fields.push((**element).clone()),
            Type::Named { name, arguments } => {
                if let Some(schema) =
                    self.named_contexts.iter().find(|schema| {
                        nominal(&schema.shape.ty).as_ref() == Some(name)
                    })
                {
                    fields = schema_fields(schema, arguments, kind)?;
                }
            }
            _ => {}
        }
        Ok(fields)
    }
}

/// A named type's field types with its parameters bound to `arguments`,
/// without the defaulted fields when deriving `Default`.
fn schema_fields(
    schema: &Named,
    arguments: &[Type],
    kind: Derived,
) -> Result<Vec<Type>, Error> {
    let Type::Named {
        arguments: parameters,
        ..
    } = &schema.shape.ty
    else {
        return Err(invalid(0, Span::default()));
    };
    let bindings: Vec<_> = parameters
        .iter()
        .zip(arguments)
        .filter_map(|(parameter, argument)| {
            if let Type::Var(var) = parameter {
                Some((*var, argument.clone()))
            } else {
                None
            }
        })
        .collect();
    let mut fields = Vec::new();
    for constructor in &schema.shape.constructors {
        for field in &constructor.fields {
            if kind != Derived::Default || field.default.is_none() {
                fields.push(crate::types::replace(&field.ty, &bindings));
            }
        }
    }
    Ok(fields)
}

/// The member a derived kind needs of each field, and whether it takes no
/// receiver.
const fn derived_member(kind: Derived) -> (&'static str, bool) {
    match kind {
        Derived::Eq => ("eq", false),
        Derived::Cmp => ("cmp", false),
        Derived::Show => ("show", false),
        Derived::Default => ("default", true),
    }
}
