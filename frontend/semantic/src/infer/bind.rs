//! Bindings and their schemes ([types.md] §Core judgments, BIND and
//! Generalization): a binding generalizes over the variables not free
//! in the environment and carries their obligations; a variable held
//! only by literals, or bound as a non-function value, defaults first; an obligation whose variable left
//! the type is ambiguous at its member; an annotation
//! quantifies its written names; a `pub` binding keeps its scheme. A member
//! obligation's type stays with its head.
//!
//! [types.md]: https://github.com/ds1sqe/fipe/blob/develop/Documentation/spec/03-types.md

mod generalize;
mod literals;

use super::{gather, is_prelude, prelude, prelude_of, Expected, Infer, Owed};
use crate::{
    ast::{ExprId, ExprKind, PatternKind},
    resolve::{Origin, Target},
    token::Span,
    types::{Obligation, Scheme, Subst, Type},
};
use alloc::{string::String, vec::Vec};
pub(super) use literals::decided_literal;

/// A refutable binding in a body, `[:x] = e`: the rest of the body is
/// `e |: (x => rest)` (evaluation.md §Pattern binding).
#[derive(Clone)]
pub(super) struct Lift {
    pub value: Type,
    pub span: Span,
}

/// Where a binding's typing began: its obligations and errors since.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    obligations: usize,
    errors: usize,
}

/// One binding at a generalization boundary.
pub(super) struct Part {
    pub owner: Option<Type>,
    pub ty: Type,
    pub site: Span,
    pub annotated: bool,
}

impl Infer<'_> {
    /// `pattern = value` (BIND). An arm binding's own name is in scope
    /// in its arms, monomorphic there and generalized after.
    pub(super) fn bind(&mut self, id: ExprId) -> Option<Lift> {
        let module = self.module;
        let ExprKind::Bind {
            pattern,
            annotation,
            value,
            ..
        } = &module.expressions[id.0].kind
        else {
            return None;
        };
        let mark = self.mark();
        let env = self.state.env.len();
        let mut expected = annotation.map(|annotation| {
            let span = module.types[annotation.0].span;
            let expected = Expected::new(self.lower_here(annotation), span)
                .at(crate::typed::Place::Result);
            if matches!(module.expressions[value.0].kind, ExprKind::Arms(_)) {
                expected
            } else {
                expected.at(crate::typed::Place::Binding(
                    match &module.patterns[pattern.0].kind {
                        PatternKind::Name(name) => super::last(name),
                        _ => String::from("pattern"),
                    },
                ))
            }
        });
        if let (PatternKind::Name(name), ExprKind::Arms(arms)) = (
            &module.patterns[pattern.0].kind,
            &module.expressions[value.0].kind,
        ) {
            if !name.is_uppercase() {
                let ty = expected.as_ref().map_or_else(
                    || self.skeleton(arms),
                    |expected| expected.ty.clone(),
                );
                let local = crate::typed::binding::Local {
                    owner: None,
                    scheme: Scheme::mono(ty.clone()),
                    heads: Some(self.heads(arms)),
                };
                self.insert(
                    |s| &mut s.locals,
                    (name.span.start, name.span.end),
                    local,
                );
                // Monomorphic in its arms: a binding inside them must not
                // generalize over it, or recursion would be polymorphic.
                self.state.env.push(ty.clone());
                if expected.is_none() {
                    expected = Some(Expected::new(ty, name.span));
                }
            }
        }
        let ty = self.expr(*value, expected.as_ref());
        self.state.env.truncate(env);
        let pattern_node = &module.patterns[pattern.0];
        match &pattern_node.kind {
            PatternKind::Name(name) if !name.is_uppercase() => {
                let part = Part {
                    owner: None,
                    ty: expected
                        .as_ref()
                        .map_or_else(|| ty.clone(), |e| e.ty.clone()),
                    site: name.span,
                    annotated: annotation.is_some(),
                };
                let scheme =
                    self.generalize(&[part], mark, &[]).remove(0).scheme;
                let heads = match &module.expressions[value.0].kind {
                    ExprKind::Arms(arms) => Some(self.heads(arms)),
                    _ => None,
                };
                let local = crate::typed::binding::Local {
                    owner: None,
                    scheme: scheme.clone(),
                    heads,
                };
                let key = (name.span.start, name.span.end);
                self.insert(|s| &mut s.locals, key, local);
                self.set_binding(id.0, scheme);
            }
            _ => {
                self.pattern(*pattern, &ty, self.span(*value));
                self.dots();
                if !matches!(self.apply(&ty), Type::Function { .. }) {
                    let env = self.environment(&[]);
                    self.default_literals(mark.obligations, &env, &[]);
                }
                self.state.env.push(ty.clone());
            }
        }
        let good = self.good_side(*pattern);
        good.then_some(Lift {
            value: ty,
            span: pattern_node.span,
        })
    }

    fn good_side(&self, pattern: crate::ast::PatternId) -> bool {
        let module = self.module;
        let mut side = pattern;
        while let PatternKind::Group(inner) = module.patterns[side.0].kind {
            side = inner;
        }
        match &module.patterns[side.0].kind {
            PatternKind::Outcome { good: true, .. } => true,
            PatternKind::Constructor { .. } => matches!(
                self.resolved.pattern(side),
                Some(Target::Constructor { origin: Origin::Prelude, name, .. })
                    if name == "Just" || name == "Ok"
            ),
            _ => false,
        }
    }

    pub(super) const fn mark(&self) -> Mark {
        Mark {
            obligations: self.state.obligations.len(),
            errors: self.state.errors.len(),
        }
    }

    /// An open literal meaning cannot be an outcome or function.
    pub(super) fn numeric_var(&self, ty: &Type) -> bool {
        let ty = self.apply(ty);
        matches!(ty, Type::Var(_))
            && self.state.obligations.iter().any(|owed| {
                matches!(&owed.obligation, Obligation::Claim { class, head, .. }
                    if is_prelude(class, "Literal") && self.apply(head) == ty)
            })
    }

    /// VAR: fresh variables, and the scheme's obligations owed at `span`.
    pub(super) fn instantiate_with_meanings(
        &mut self,
        scheme: &Scheme,
        span: Span,
    ) -> (Type, Vec<Type>) {
        let fresh: Vec<_> = scheme
            .variables
            .iter()
            .map(|v| (*v, self.fresh()))
            .collect();
        let ty = crate::types::replace(&scheme.ty, &fresh);
        let obligations = scheme
            .obligations
            .iter()
            .map(|o| o.map(|t| crate::types::replace(t, &fresh)));
        for (head, form, dot) in &scheme.literals {
            let head = crate::types::replace(head, &fresh);
            let mut owed = Owed::new(
                Obligation::Claim {
                    head,
                    class: prelude("Literal"),
                    dot: *dot,
                },
                span,
            );
            owed.literal = Some(form.clone());
            self.push_owed(owed);
        }
        for (ordinal, obligation) in obligations.enumerate() {
            if matches!(&obligation, Obligation::Claim { head, class, .. } if is_prelude(class, "Literal") && scheme.literals.iter().any(|(h, _, _)| crate::types::replace(h, &fresh) == *head))
            {
                continue;
            }
            let mut owed = Owed::new(obligation, span);
            owed.contract_ordinal = Some(ordinal);
            self.push_owed(owed);
        }
        (ty, fresh.into_iter().map(|(_, ty)| ty).collect())
    }

    pub(super) fn instantiate_member(
        &mut self,
        scheme: &Scheme,
        owner: Option<&Type>,
        span: Span,
    ) -> (Type, Vec<Type>, Option<Type>) {
        let (ty, meanings) = self.instantiate_with_meanings(scheme, span);
        let fresh: Vec<_> = scheme
            .variables
            .iter()
            .copied()
            .zip(meanings.iter().cloned())
            .collect();
        let owner = owner.map(|owner| crate::types::replace(owner, &fresh));
        (ty, meanings, owner)
    }

    /// A main line defaults literal meanings, then reports any member
    /// whose head remains unknown.
    pub(super) fn line_boundary(&mut self, span: Span, mark: Mark) {
        self.dots();
        let env = self.environment(&[]);
        self.default_literals(mark.obligations, &env, &[]);
        self.finish_rebuilds();
        let quiet = self.state.errors.len() > mark.errors;
        let mut left = Vec::new();
        for owed in self.split_obligations(mark.obligations) {
            if owed.solved {
                continue;
            }
            match self.apply(owed.obligation.subject()) {
                Type::Var(var) if !env.contains(&var) => {
                    if !quiet {
                        left.push(owed.obligation);
                    }
                }
                _ => self.state.obligations.push(owed),
            }
        }
        self.left(left, span);
    }

    /// At the end, a member obligation whose head is in no line's type
    /// has left it: ambiguous at its dot.
    pub(super) fn left_members(&mut self) {
        let mut stay = Vec::new();
        for entry in &self.module.entries {
            let crate::ast::Entry::Line(id) = entry else {
                continue;
            };
            if let Some(ty) = &self.state.types[id.0] {
                self.apply(ty).variables(&mut stay);
            }
        }
        self.close(&mut stay);
        let mut left = Vec::new();
        for index in 0..self.state.obligations.len() {
            let owed = &self.state.obligations[index];
            let head = self.state.subst.apply(owed.obligation.subject());
            if !owed.solved
                && matches!(head, Type::Var(v) if !stay.contains(&v))
            {
                left.push(owed.obligation.clone());
                self.solve_obligation(index);
            }
        }
        self.left(left, Span::default());
    }

    pub(super) fn settle(&mut self) -> Vec<Obligation> {
        self.dots();
        self.journal_list(|s| &mut s.obligations);
        let mut unsolved = Vec::new();
        for owed in core::mem::take(&mut self.state.obligations) {
            if owed.solved {
                continue;
            }
            let obligation = owed.obligation.map(|ty| self.apply(ty));
            if !unsolved.contains(&obligation) {
                unsolved.push(obligation);
            }
        }
        unsolved
    }
}

/// A scheme with the substitution applied to its type and obligations.
pub(super) fn applied(scheme: &Scheme, subst: &Subst) -> Scheme {
    Scheme {
        variables: scheme.variables.clone(),
        obligations: scheme
            .obligations
            .iter()
            .map(|obligation| obligation.map(|ty| subst.apply(ty)))
            .collect(),
        literals: scheme
            .literals
            .iter()
            .map(|(ty, form, span)| (subst.apply(ty), form.clone(), *span))
            .collect(),
        ty: subst.apply(&scheme.ty),
    }
}

pub(super) fn rigids(ty: &Type, out: &mut Vec<String>) {
    match ty {
        Type::Rigid(name) if !out.contains(name) => out.push(name.clone()),
        Type::Named { arguments, .. } => {
            for argument in arguments {
                rigids(argument, out);
            }
        }
        Type::Not(inner) => rigids(inner, out),
        Type::Sum(parts)
        | Type::Tuple(parts)
        | Type::Either(parts)
        | Type::Both(parts) => {
            for p in parts {
                rigids(p, out);
            }
        }
        Type::Limited { name, .. } => rigids(name, out),
        Type::Array { element, length } => {
            rigids(element, out);
            rigids(length, out);
        }
        Type::Function { parameter, result } => {
            rigids(parameter, out);
            rigids(result, out);
        }
        _ => {}
    }
}

impl Infer<'_> {
    fn split_obligations(&mut self, mark: usize) -> Vec<Owed> {
        self.journal_list(|s| &mut s.obligations);
        self.state.dots_start = self.state.dots_start.min(mark);
        self.state.obligations.split_off(mark)
    }
}
