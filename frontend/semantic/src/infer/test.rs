//! Retain supplied limit bodies as checked functions of self.
use super::{
    bind, last,
    lower::{SelfKind, Vars},
    prelude, Error, Expected, Infer, Reason, Slot,
};
use crate::{
    ast::{Entry, ExprId, ExprKind, ItemKind, Limit, Module, Name},
    limits::meanings::meaning,
    resolve::{Origin, Resolved, Target},
    token::Span,
    typed::{self, Typed},
    types::Type,
};
use alloc::{collections::BTreeSet, string::String, vec, vec::Vec};

impl Infer<'_> {
    pub(super) fn assume_test_owner(
        &mut self,
        owner: &Type,
        site: crate::token::Span,
    ) {
        let limited = self.limited(owner.clone());
        self.self_type = Some(meaning(&limited).clone());
        let mut vars = Vars::new(SelfKind::Type(owner.clone()));
        self.parameter_claims(owner, &mut vars, site);
        for obligation in vars.obligations {
            let mut owed = super::Owed::new(obligation, site);
            owed.solved = true;
            owed.assumed = true;
            self.push_owed(owed);
        }
    }

    pub(super) fn record_local_test(
        &mut self,
        owner: &Type,
        self_site: crate::token::Span,
        value: crate::ast::ExprId,
    ) {
        self.state.tests.push(typed::Test {
            origin: Origin::This,
            owner: owner.clone(),
            self_site,
            value,
            expression: None,
        });
    }

    pub(super) fn record_supplied_tests(&mut self) {
        if !self.state.errors.is_empty() {
            return;
        }
        let mut pending: Vec<_> = self
            .state
            .types
            .iter()
            .flatten()
            .map(|ty| self.apply(ty))
            .collect();
        pending.extend(
            self.state.entries.iter().map(|(_, ty, ..)| self.apply(ty)),
        );
        for index in 0..self.module.patterns.len() {
            if let Some(crate::resolve::Target::Type { origin, name }) =
                self.resolved.pattern(crate::ast::PatternId(index))
            {
                pending.push(Type::named(origin.clone(), name, Vec::new()));
            }
        }
        self.record_supplied_type_tests(pending);
    }

    pub(super) fn record_dispatch_input_tests(
        &mut self,
        dispatch: &[typed::Dispatch],
    ) {
        if !self.state.errors.is_empty() {
            return;
        }
        let mut pending = Vec::new();
        for row in dispatch.iter().flat_map(|dispatch| &dispatch.rows) {
            let typed::Selected::Declared { origin, site } = &row.selected
            else {
                continue;
            };
            let Some(module) = self.owner(origin) else {
                continue;
            };
            let Some(annotation) = module.entries.iter().find_map(|entry| {
                let Entry::Item(item) = entry else {
                    return None;
                };
                let ItemKind::Impl { members, .. } = &item.kind else {
                    return None;
                };
                members.iter().find_map(|member| match member {
                    crate::ast::ImplMember::Named {
                        name,
                        annotation,
                        value: None,
                        ..
                    } if name.span == *site => *annotation,
                    _ => None,
                })
            }) else {
                continue;
            };
            let mut annotation = annotation;
            if let crate::ast::TypeKind::Qualified { ty, .. } =
                &module.types[annotation.0].kind
            {
                annotation = *ty;
            }
            let mut ty = &row.ty;
            while let crate::ast::TypeKind::Function { result: next, .. } =
                &module.types[annotation.0].kind
            {
                let Type::Function { parameter, result } = ty else {
                    break;
                };
                pending.push(parameter.as_ref().clone());
                ty = result;
                annotation = *next;
            }
        }
        // Type tests are checked in their closed, rigid owner context. They
        // contribute no caller obligations or executable caller checks.
        self.record_supplied_type_tests(pending);
    }

    fn record_supplied_type_tests(&mut self, mut pending: Vec<Type>) {
        let mut seen = BTreeSet::new();
        while let Some(ty) = pending.pop() {
            match ty {
                Type::Named { name, arguments } => {
                    pending.extend(arguments);
                    if seen.insert(name.clone()) {
                        self.record_type_tests(&name, &mut pending);
                    }
                }
                Type::Limited { name, meaning } => {
                    pending.push(*name);
                    pending.push(*meaning);
                }
                Type::Array { element, length }
                | Type::Function {
                    parameter: element,
                    result: length,
                } => {
                    pending.push(*element);
                    pending.push(*length);
                }
                Type::Tuple(parts)
                | Type::Either(parts)
                | Type::Both(parts)
                | Type::Sum(parts) => pending.extend(parts),
                Type::Not(inner) => pending.push(*inner),
                _ => (),
            }
        }
    }

    fn record_type_tests(
        &mut self,
        owner: &crate::types::TypeName,
        pending: &mut Vec<Type>,
    ) {
        let Some(module) = self.owner(&owner.origin) else {
            return;
        };
        let Some((name, parameters, base, limits)) =
            module.entries.iter().find_map(|entry| {
                let Entry::Item(item) = entry else {
                    return None;
                };
                let ItemKind::Type {
                    name,
                    parameters,
                    base,
                    limits,
                    ..
                } = &item.kind
                else {
                    return None;
                };
                (super::last(name) == owner.name)
                    .then_some((name, parameters, base, limits))
            })
        else {
            return;
        };
        let owner_type = Type::Named {
            name: owner.clone(),
            arguments: parameters
                .iter()
                .map(|parameter| Type::Rigid(super::last(&parameter.name)))
                .collect(),
        };
        let mut vars = Vars::new(SelfKind::Type(owner_type.clone()));
        vars.names.extend(parameters.iter().map(|parameter| {
            let name = super::last(&parameter.name);
            (name.clone(), Type::Rigid(name))
        }));
        if let (Some(base), Some(scope)) = (base, self.scope(&owner.origin)) {
            let parts = match &module.types[base.0].kind {
                crate::ast::TypeKind::Both(parts) => parts.clone(),
                _ => alloc::vec![*base],
            };
            for part in parts {
                pending.push(self.lower(&scope, part, &mut vars));
            }
        }
        // Local, loaded-file and accepted-line bodies already have their
        // checked owner. Discover their bases without checking them again.
        if matches!(
            owner.origin,
            Origin::This | Origin::File(_) | Origin::Line(_)
        ) {
            return;
        }
        let limited = self.limited(owner_type.clone());
        let earlier = Slot {
            place_kind: typed::Place::Parameter(Some(String::from("self"))),
            name: Some(String::from("self")),
            ty: meaning(&limited).clone(),
            default: false,
            value: None,
            site: name.span,
        };
        for limit in limits {
            let Limit::Test(value) = limit else { continue };
            let slot = Slot {
                place_kind: typed::Place::Result,
                name: None,
                ty: super::prelude("Bool"),
                default: false,
                value: Some(*value),
                site: module.expressions[value.0].span,
            };
            self.record_declared_type_test(
                owner,
                &owner_type,
                &earlier,
                &slot,
                *value,
            );
        }
    }

    fn record_declared_type_test(
        &mut self,
        owner: &crate::types::TypeName,
        owner_type: &Type,
        earlier: &Slot,
        slot: &Slot,
        value: crate::ast::ExprId,
    ) {
        if self.state.tests.iter().any(|test| {
            test.origin == owner.origin
                && test.owner == *owner_type
                && test.value == value
        }) {
            return;
        }
        let (_, valid) = self.declared_context(
            &owner.origin,
            slot,
            core::slice::from_ref(earlier),
            slot.site,
            true,
            Some(owner_type),
        );
        if valid.is_ok() {
            if let Some(expression) =
                self.file_cache.expression(&(owner.origin.clone(), value.0))
            {
                self.state.tests.push(typed::Test {
                    origin: owner.origin.clone(),
                    owner: owner_type.clone(),
                    self_site: earlier.site,
                    value,
                    expression: Some(expression),
                });
            }
        } else {
            self.error(
                self.module.span,
                super::Reason::DeclarationValue {
                    name: owner.name.clone(),
                    origin: owner.origin.clone(),
                    declaration: slot.site,
                },
            );
        }
    }
}

impl Infer<'_> {
    /// Obligations settle, members resolve or fail, and
    /// every type is applied through the final substitution.
    fn limit_reads_line(&self, target: &Target, self_site: Span) -> bool {
        let site = match target {
            Target::Local { site } => *site,
            Target::Members { head, .. } => {
                return self.limit_reads_line(head, self_site)
            }
            _ => return false,
        };
        if site == self_site {
            return false;
        }
        core::iter::once(self.module)
            .chain(
                self.frame
                    .into_iter()
                    .flat_map(|f| f.accepted.modules().iter().map(|m| &**m)),
            )
            .any(|module| {
                module.expressions.iter().any(|e| {
                    let ExprKind::Bind { pattern, value, .. } = e.kind else {
                        return false;
                    };
                    module.patterns[pattern.0].span == site
                        && !matches!(
                            module.expressions[value.0].kind,
                            ExprKind::Arms(_)
                        )
                })
            })
    }

    fn assume_type_parameters(
        &mut self,
        name: &Name,
        parameters: &[crate::ast::TypeParameter],
    ) -> (Type, usize) {
        let named = Type::named(
            Origin::This,
            &last(name),
            parameters
                .iter()
                .map(|p| Type::Rigid(last(&p.name)))
                .collect(),
        );
        let mark = self.state.obligations.len();
        self.assume_parameter_claims(&named, name.span);
        (named, mark)
    }

    /// A type's tests, each typed as a `Bool` with `self` bound.
    pub(super) fn check_tests(&mut self, item: &crate::ast::Item) {
        let module = self.module;
        let resolved = self.resolved;
        let ItemKind::Type {
            resource: _,
            name,
            base,
            members,
            limits,
            parameters,
        } = &item.kind
        else {
            return;
        };
        let (named, mark) = self.assume_type_parameters(name, parameters);
        let owner = named.clone();
        let ty = self.limited(named);
        let ty = meaning(&ty).clone();
        self.bind_local(
            &Name {
                segments: vec![String::from("self")],
                span: name.span,
            },
            ty.clone(),
        );
        self.self_type = Some(ty);
        for limit in limits {
            if let crate::ast::Limit::Test(id) = limit {
                let span = module.expressions[id.0].span;
                if base.is_none() && members.is_none() {
                    self.error(
                        span,
                        Reason::Limit {
                            message: String::from("a test needs a base"),
                        },
                    );
                    continue;
                }
                let enters_self =
                    resolved.expressions().any(|(expr, target)| {
                        let expression = &module.expressions[expr.0];
                        span.start <= expression.span.start
                            && expression.span.end <= span.end
                            && test_enters_self(
                                module,
                                resolved,
                                expr,
                                target,
                                &last(name),
                            )
                    });
                let line_binding =
                    resolved.expressions().any(|(expr, target)| {
                        let expression = &module.expressions[expr.0];
                        span.start <= expression.span.start
                            && expression.span.end <= span.end
                            && self.limit_reads_line(target, name.span)
                    });
                if line_binding {
                    self.error(
                        span,
                        Reason::Limit {
                            message: String::from(
                                "a limit cannot read a line binding",
                            ),
                        },
                    );
                    continue;
                }
                if enters_self {
                    self.error(
                        span,
                        Reason::Limit {
                            message: String::from("a test enters its own type"),
                        },
                    );
                    continue;
                }
                self.record_local_test(&owner, name.span, *id);
                self.expr(
                    *id,
                    Some(&Expected::new(prelude("Bool"), name.span)),
                );
            }
        }
        self.dots();
        for owed in &mut self.state.obligations[mark..] {
            owed.assumed = false;
        }
        self.self_type = None;
    }

    /// A name binding whose value is no function runs that value once,
    /// with no meaning for a variable its scheme quantifies. A test the
    /// value runs on a type holding such a variable has no witness for
    /// it, so the binding is refused at its name, before lowering. When
    /// a top-level value is itself a function, a test inside a lambda
    /// nested in it runs only when that function is called, with the
    /// call's meanings, so it is left. Any other value may call such a
    /// lambda while it is built, or keep it where no use gives it
    /// meanings; a local function value is not given its call's
    /// meanings.
    pub(super) fn generic_value_tests(&self, typed: &Typed) -> Vec<Error> {
        let mut errors = Vec::new();
        let lambdas: Vec<_> = self
            .module
            .expressions
            .iter()
            .filter(|expression| matches!(expression.kind, ExprKind::Arms(_)))
            .map(|expression| expression.span)
            .collect();
        for (index, expression) in self.module.expressions.iter().enumerate() {
            let ExprKind::Bind { pattern, value, .. } = expression.kind else {
                continue;
            };
            let crate::ast::PatternKind::Name(name) =
                &self.module.patterns[pattern.0].kind
            else {
                continue;
            };
            let mut body = value;
            while let ExprKind::Group(parts) =
                &self.module.expressions[body.0].kind
            {
                let [part] = parts.as_slice() else { break };
                body = *part;
            }
            if matches!(self.module.expressions[body.0].kind, ExprKind::Arms(_))
            {
                continue;
            }
            // Its body parameters: each quantified variable, or the
            // written name an annotation quantifies.
            let Some(parameters) =
                typed.body_parameters.get(&(name.span.start, name.span.end))
            else {
                continue;
            };
            let span = self.module.expressions[value.0].span;
            let top =
                self.module.entries.iter().any(
                    |entry| matches!(entry, Entry::Line(id) if id.0 == index),
                );
            let function = top
                && typed
                    .schemes
                    .get(&(name.span.start, name.span.end))
                    .is_some_and(|scheme| {
                        matches!(scheme.ty, Type::Function { .. })
                    });
            let tested = typed.checks.iter().any(|check| {
                let Some(target) = &check.target else {
                    return false;
                };
                let (mut variables, mut written) = (Vec::new(), Vec::new());
                target.variables(&mut variables);
                bind::rigids(target, &mut written);
                check.role == crate::typed::plan::CheckRole::Local
                    && !check.gate
                    && check.place_origin == Origin::This
                    && span.start <= check.place.start
                    && check.place.end <= span.end
                    && parameters.iter().any(|parameter| match parameter {
                        Type::Var(var) => variables.contains(var),
                        Type::Rigid(name) => written.contains(name),
                        _ => false,
                    })
                    && !(function
                        && lambdas.iter().any(|lambda| {
                            span.start <= lambda.start
                                && lambda.end <= span.end
                                && lambda.start <= check.place.start
                                && check.place.end <= lambda.end
                        }))
            });
            if tested {
                errors.push(Error {
                    span: name.span,
                    reason: Reason::GenericValue {
                        name: name.segments.join("."),
                    },
                });
            }
        }
        errors
    }
}

fn test_enters_self(
    module: &Module,
    resolved: &Resolved,
    expr: ExprId,
    target: &Target,
    name: &str,
) -> bool {
    match target {
        Target::Type {
            origin: Origin::This,
            name: target,
        } => target == name,
        Target::Constructor {
            origin: Origin::This,
            ty,
            ..
        } => ty == name,
        Target::Value {
            origin: Origin::Prelude,
            name: target,
        } if matches!(target.as_str(), "to" | "try" | "read") => {
            matches!(&module.expressions[expr.0].kind, ExprKind::Instance { arguments, .. } if arguments.iter().any(|arg| matches!(resolved.ty(*arg), Some(Target::Type { origin: Origin::This, name: target }) if target == name)))
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "test_tests.rs"]
mod declared_input_discovery_tests;
