//! Default literal meanings and check literals against their inferred types.

use super::{is_prelude, prelude, Infer};
use crate::{
    infer::{Lit, Reason},
    limits::meanings::meaning,
    resolve::Origin,
    token::Span,
    types::{Obligation, Type, Var},
};
use alloc::{string::String, vec::Vec};

impl Infer<'_> {
    /// Literal forms choose one meaning together. A binding retains a
    /// literal with other member requirements in a function; other values
    /// default to the first meaning that meets their claims.
    pub(in super::super) fn default_literals(
        &mut self,
        mark: usize,
        env: &[Var],
        stay: &[Var],
    ) {
        let groups = self.literal_groups(mark, env);
        for (var, indices) in groups {
            if !matches!(self.apply(&Type::Var(var)), Type::Var(_)) {
                continue;
            }
            let held: Vec<_> = indices
                .iter()
                .map(|i| &self.state.obligations[*i])
                .filter(|o| !o.solved)
                .collect();
            let literal = held.iter().any(|o| matches!(&o.obligation, Obligation::Claim { class, .. } if is_prelude(class, "Literal")));
            let only = held.iter().all(|o| matches!(&o.obligation, Obligation::Claim { class, .. } if is_prelude(class, "Literal")));
            if !literal || stay.contains(&var) {
                continue;
            }
            let forms: Vec<_> =
                held.iter().filter_map(|o| o.literal.as_ref()).collect();
            let mut kinds = Vec::new();
            for form in &forms {
                let kind = match form {
                    Lit::Int { .. } => "Whole",
                    Lit::Float { .. } => "Fraction",
                    Lit::Text => "Text",
                    Lit::Bytes => "Bytes",
                };
                if !kinds.contains(&kind) {
                    kinds.push(kind);
                }
            }
            if kinds.len() > 1
                && !kinds.iter().all(|k| matches!(*k, "Whole" | "Fraction"))
            {
                let start = held.iter().map(|o| o.span.start).min().unwrap();
                let end = held.iter().map(|o| o.span.end).max().unwrap();
                let span = self
                    .module
                    .expressions
                    .iter()
                    .map(|e| e.span)
                    .filter(|s| s.start <= start && s.end >= end)
                    .min_by_key(|s| s.end - s.start)
                    .unwrap_or_else(|| {
                        held.iter().max_by_key(|o| o.span.end).unwrap().span
                    });
                let forms = kinds.into_iter().map(String::from).collect();
                for index in mark..self.state.obligations.len() {
                    if self.apply(
                        self.state.obligations[index].obligation.subject(),
                    ) == Type::Var(var)
                    {
                        self.solve_obligation(index);
                    }
                }
                self.error(span, Reason::NoCommonMeaning { forms });
                continue;
            }
            let name = if forms.iter().any(|l| matches!(l, Lit::Float { .. })) {
                "F64"
            } else if forms.iter().any(|l| matches!(l, Lit::Int { .. })) {
                "Integer"
            } else if forms.iter().any(|l| matches!(l, Lit::Text)) {
                "String"
            } else if forms.iter().any(|l| matches!(l, Lit::Bytes)) {
                "Vec"
            } else {
                "Integer"
            };
            let ty = if name == "Vec" {
                super::prelude_of(
                    "Vec",
                    alloc::vec![self.limited(prelude("U8"))],
                )
            } else {
                prelude(name)
            };
            if name == "Vec" {
                self.state.subst.default_bytes(var, ty);
            } else if name == "Integer" && !only {
                self.default_whole(var);
            } else {
                self.hint(&Type::Var(var), &ty);
            }
        }
        self.dots();
    }

    /// A whole literal's variable is `Integer`, or `F64` when only a
    /// fraction fits; when neither does, the `Integer` reading reports.
    fn default_whole(&mut self, var: Var) {
        let errors = self.state.errors.len();
        let before = self.snapshot();
        self.hint(&Type::Var(var), &prelude("Integer"));
        self.dots();
        if self.state.errors.len() == errors {
            self.keep(before);
            return;
        }
        self.restore(before);
        let float = self.snapshot();
        self.hint(&Type::Var(var), &prelude("F64"));
        self.dots();
        if self.state.errors.len() == errors {
            self.keep(float);
            return;
        }
        self.restore(float);
        self.hint(&Type::Var(var), &prelude("Integer"));
        self.dots();
    }

    /// A literal whose type was left open, against the type it got.
    pub(in super::super) fn check_literal(
        &mut self,
        literal: Lit,
        ty: &Type,
        span: Span,
        other: Span,
    ) {
        if let Type::Limited { meaning, .. } = ty {
            return self.check_literal(literal, meaning, span, other);
        }
        let float = is_prelude(ty, "F32") || is_prelude(ty, "F64");
        let actual = match literal {
            _ if matches!(ty, Type::Var(_)) => return,
            Lit::Int { ref magnitude, .. } if float => {
                let (precision, exponent) = if is_prelude(ty, "F32") {
                    (24, 128)
                } else {
                    (53, 1024)
                };
                // Past the exponent the float has no value; within it
                // but past the precision it has no exact one.
                if !magnitude.fits_binary_float(usize::MAX, exponent) {
                    self.error(span, Reason::OutOfRange);
                } else if !magnitude.fits_binary_float(precision, exponent) {
                    let ty = ty.clone();
                    self.error(span, Reason::NotExact { ty });
                }
                return;
            }
            Lit::Float { .. } if float => return,
            Lit::Int { .. } if is_prelude(ty, "Integer") => return,
            // A fraction at an integer place is the integer it spells
            // exactly, or a check error (04-members §Conversions).
            Lit::Float { whole: Some(_) } if is_prelude(ty, "Integer") => {
                return;
            }
            Lit::Float { whole: None } if is_prelude(ty, "Integer") => {
                let ty = ty.clone();
                self.error(span, Reason::NotExact { ty });
                return;
            }
            Lit::Int { .. } => prelude("Integer"),
            Lit::Float { .. } => prelude("F64"),
            Lit::Text if is_prelude(ty, "String") => return,
            Lit::Text => prelude("String"),
            Lit::Bytes if matches!(ty, Type::Named { name, arguments } if name.origin == Origin::Prelude && name.name == "Vec" && arguments.len() == 1 && is_prelude(meaning(&arguments[0]), "Integer")) => {
                return
            }
            Lit::Bytes => super::prelude_of(
                "Vec",
                alloc::vec![self.limited(prelude("U8"))],
            ),
        };
        let expected = ty.clone();
        self.error(
            span,
            Reason::Mismatch {
                expected,
                actual,
                other,
            },
        );
    }
}

impl Infer<'_> {
    fn literal_groups(
        &self,
        mark: usize,
        env: &[Var],
    ) -> alloc::collections::BTreeMap<Var, Vec<usize>> {
        let mut groups = alloc::collections::BTreeMap::<Var, Vec<usize>>::new();
        for (index, owed) in self
            .state
            .obligations
            .iter()
            .enumerate()
            .skip(mark.max(self.state.dots_start))
        {
            if !owed.solved {
                if let Type::Var(var) = self.apply(owed.obligation.subject()) {
                    if !env.contains(&var) {
                        groups.entry(var).or_default().push(index);
                    }
                }
            }
        }
        groups
    }
}

impl Infer<'_> {
    pub(in super::super) fn default_entering(&mut self, actual: &Type) {
        let mut own = Vec::new();
        self.apply(actual).variables(&mut own);
        let mut env = self.environment(&[]);
        for owed in &self.state.obligations {
            let mut variables = Vec::new();
            self.apply(owed.obligation.subject())
                .variables(&mut variables);
            env.extend(variables.into_iter().filter(|v| !own.contains(v)));
        }
        self.default_literals(0, &env, &[]);
    }
}

/// Whether a literal error settles the reading: an integer past its
/// type's range, or one a float cannot hold exactly, which no cast
/// mends. A fraction at an integer meaning is read again without the
/// place's expectation, since the meaning may have been the place's.
pub(in super::super) fn decided_literal(reason: &Reason) -> bool {
    match reason {
        Reason::OutOfRange => true,
        Reason::NotExact { ty } => {
            is_prelude(ty, "F32") || is_prelude(ty, "F64")
        }
        _ => false,
    }
}
