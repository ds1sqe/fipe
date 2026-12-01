use super::{
    format, narrow_path, vec, BTreeMap, BinaryOp, ExprId, ExprKind, Literal,
    Module, Narrowed, Narrows, Origin, Pass, PatternKind, PipeOp, Site, String,
    Target, Type, Vec,
};
use crate::limits::meanings::meaning;
use crate::typed::known::{self, End, Integer, Known, Range};
/// A `Vec<U8>` place, the bytes of a text.
pub(super) fn bytes_place(ty: &Type) -> bool {
    let Type::Named { name, arguments } = meaning(ty) else {
        return false;
    };
    let [element] = &arguments[..] else {
        return false;
    };
    let element = match element {
        Type::Limited { name, .. } => &**name,
        other => other,
    };
    name.origin == Origin::Prelude
        && name.name == "Vec"
        && matches!(element, Type::Named { name, .. }
            if name.origin == Origin::Prelude && name.name == "U8")
}

pub(super) fn integer_type(ty: Option<&Type>) -> bool {
    match ty {
        Some(Type::Limited { meaning, .. }) => integer_type(Some(meaning)),
        Some(Type::Named { name, .. }) => {
            name.origin == Origin::Prelude && name.name == "Integer"
        }
        _ => false,
    }
}
pub(super) fn exact(n: Integer) -> Known {
    Known {
        range: Some(Range::exact(n)),
        ..Known::default()
    }
}
pub(super) fn literal_fact(literal: &Literal) -> Known {
    match literal {
        Literal::Int {
            negative,
            magnitude,
            ..
        } => exact(Integer::new(*negative, magnitude.clone())),
        Literal::Str { value, .. } => Known {
            exact: Some(format!("{value:?}")),
            parts: vec![(
                String::from("len"),
                exact(Integer::from(value.len() as u64)),
            )],
            ..Known::default()
        },
        _ => Known::default(),
    }
}
pub(super) fn test_binary(op: BinaryOp, a: &Known, b: &Known) -> Known {
    if a.failure == Some(known::Failure::Fault)
        || b.failure == Some(known::Failure::Fault)
    {
        return Known {
            failure: Some(known::Failure::Fault),
            ..Known::default()
        };
    }
    if matches!(op, BinaryOp::Divide | BinaryOp::Remainder)
        && b.range.as_ref().is_none_or(Range::contains_zero)
    {
        return Known {
            failure: (b.range == Some(Range::exact(0.into())))
                .then_some(known::Failure::Fault),
            ..Known::default()
        };
    }
    binary(op, a, b)
}
pub(super) fn binary(op: BinaryOp, a: &Known, b: &Known) -> Known {
    if a.failure == Some(known::Failure::Dependency)
        || b.failure == Some(known::Failure::Dependency)
    {
        return Known {
            failure: Some(known::Failure::Dependency),
            ..Known::default()
        };
    }
    let (a, b) = (
        a.range.clone().unwrap_or_else(Range::unknown),
        b.range.clone().unwrap_or_else(Range::unknown),
    );
    if matches!(
        op,
        BinaryOp::Add
            | BinaryOp::Subtract
            | BinaryOp::Multiply
            | BinaryOp::Divide
            | BinaryOp::Remainder
    ) {
        Known {
            range: Some(a.arithmetic(op, &b)),
            ..Known::default()
        }
    } else {
        Known {
            boolean: a.compare(op, &b),
            ..Known::default()
        }
    }
}
pub(super) fn bool_op(op: PipeOp, a: &Known, b: &Known) -> Known {
    if a.failure == Some(known::Failure::Fault)
        || (b.failure == Some(known::Failure::Fault)
            && !matches!(
                (op, a.boolean),
                (PipeOp::And, Some(false)) | (PipeOp::Or, Some(true))
            ))
    {
        return Known {
            failure: Some(known::Failure::Fault),
            ..Known::default()
        };
    }
    let boolean = match (op, a.boolean, b.boolean) {
        (PipeOp::And, Some(false), _) | (PipeOp::And, _, Some(false)) => {
            Some(false)
        }
        (PipeOp::Or, Some(true), _) | (PipeOp::Or, _, Some(true)) => Some(true),
        (PipeOp::And | PipeOp::Or, Some(a), Some(b)) => {
            Some(if op == PipeOp::And { a && b } else { a || b })
        }
        _ => None,
    };
    Known {
        boolean,
        ..Known::default()
    }
}
pub(super) fn test(module: &Module, id: ExprId, value: &Known) -> Known {
    match &module.expressions[id.0].kind {
        ExprKind::Literal(l) => literal_fact(l),
        ExprKind::Name(n)
            if n.segments.first().is_some_and(|s| s == "self") =>
        {
            let mut k = value.clone();
            for part in &n.segments[1..] {
                k = k
                    .parts
                    .iter()
                    .find(|(n, _)| n == part)
                    .map_or_else(Known::default, |(_, k)| k.clone());
            }
            k
        }
        ExprKind::Field { value: v, field } => field
            .segments
            .iter()
            .fold(test(module, *v, value), |known, part| known.part(part)),
        ExprKind::Binary {
            op, left, right, ..
        } => test_binary(
            *op,
            &test(module, *left, value),
            &test(module, *right, value),
        ),
        ExprKind::Pipe {
            op, left, right, ..
        } if matches!(op, PipeOp::And | PipeOp::Or) => bool_op(
            *op,
            &test(module, *left, value),
            &test(module, *right, value),
        ),
        ExprKind::Not { value: v, .. } => {
            let mut result = test(module, *v, value);
            result.boolean = result.boolean.map(|b| !b);
            result
        }
        ExprKind::Group(ids) => ids
            .last()
            .map_or_else(Known::default, |id| test(module, *id, value)),
        // A call, as a test's helper, is unknown here: the body read
        // once at its declared parameters (rule 5) gives a Bool not
        // known but for a constant body, which this reading leaves open.
        _ => Known::default(),
    }
}
/// Evaluate a default's expression with the facts of the spots it may
/// name: an earlier field or parameter by its bare name.
pub(super) fn spot_test(
    module: &Module,
    id: ExprId,
    spots: &[(String, Known)],
) -> Known {
    match &module.expressions[id.0].kind {
        ExprKind::Literal(l) => literal_fact(l),
        ExprKind::Name(n) if n.segments.len() == 1 => spots
            .iter()
            .find(|(name, _)| *name == n.segments[0])
            .map_or_else(Known::default, |(_, k)| k.clone()),
        ExprKind::Field { value, field } => field
            .segments
            .iter()
            .fold(spot_test(module, *value, spots), |known, part| {
                known.part(part)
            }),
        ExprKind::Binary {
            op, left, right, ..
        } => test_binary(
            *op,
            &spot_test(module, *left, spots),
            &spot_test(module, *right, spots),
        ),
        ExprKind::Group(ids) => ids
            .last()
            .map_or_else(Known::default, |id| spot_test(module, *id, spots)),
        _ => Known::default(),
    }
}
impl Pass<'_> {
    pub(super) fn narrow_test(
        &self,
        module: &Module,
        origin: &Origin,
        id: ExprId,
        known: &mut Known,
    ) {
        if let Some((_, value)) = self.timed_test(module, origin, id) {
            self.narrow_test(module, origin, value, known);
            return;
        }
        if let ExprKind::Pipe {
            op: PipeOp::And,
            left,
            right,
            ..
        } = module.expressions[id.0].kind
        {
            self.narrow_test(module, origin, left, known);
            self.narrow_test(module, origin, right, known);
            return;
        }
        if let ExprKind::Group(ids) = &module.expressions[id.0].kind {
            if let Some(id) = ids.last() {
                self.narrow_test(module, origin, *id, known);
            }
            return;
        }
        let ExprKind::Binary {
            op, left, right, ..
        } = module.expressions[id.0].kind
        else {
            return;
        };
        let path = |id: ExprId| match &module.expressions[id.0].kind {
            ExprKind::Name(n)
                if n.segments.first().is_some_and(|s| s == "self") =>
            {
                Some(n.segments[1..].to_vec())
            }
            _ => None,
        };
        let (op, value, path) = if let Some(path) = path(left) {
            (op, right, path)
        } else if let Some(path) = path(right) {
            (
                match op {
                    BinaryOp::Less => BinaryOp::Greater,
                    BinaryOp::LessEqual => BinaryOp::GreaterEqual,
                    BinaryOp::Greater => BinaryOp::Less,
                    BinaryOp::GreaterEqual => BinaryOp::LessEqual,
                    other => other,
                },
                left,
                path,
            )
        } else {
            return;
        };
        let Some(Range {
            lo: End::Finite(n),
            hi: End::Finite(hi),
        }) = self
            .test_value(module, origin, value, &Known::default())
            .range
        else {
            return;
        };
        if n != hi {
            return;
        }
        let one = Integer::from(1);
        let range = match op {
            BinaryOp::Less => Range {
                lo: End::Negative,
                hi: End::Finite(n.add(&one.negated())),
            },
            BinaryOp::LessEqual => Range {
                lo: End::Negative,
                hi: End::Finite(n),
            },
            BinaryOp::Greater => Range {
                lo: End::Finite(n.add(&one)),
                hi: End::Positive,
            },
            BinaryOp::GreaterEqual => Range {
                lo: End::Finite(n),
                hi: End::Positive,
            },
            BinaryOp::Equal => Range::exact(n),
            _ => return,
        };
        narrow_path(known, path, &range);
    }
}

/// Each condition, guard, `&&` left side and piped name, with where it
/// narrows. Ids are post-order, so each precedes what it narrows.
pub(super) fn conditions(module: &Module) -> BTreeMap<usize, Vec<Narrows>> {
    let mut conditions: BTreeMap<usize, Vec<Narrows>> = BTreeMap::new();
    let span = |id: ExprId| module.expressions[id.0].span;
    for (index, expression) in module.expressions.iter().enumerate() {
        let mut add = |id: ExprId, narrows| {
            conditions.entry(id.0).or_default().push(narrows);
        };
        match &expression.kind {
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                add(
                    *condition,
                    Narrows::Body {
                        span: span(*then_body),
                        holds: true,
                    },
                );
                if let Some(else_body) = else_body {
                    add(
                        *condition,
                        Narrows::Body {
                            span: span(*else_body),
                            holds: false,
                        },
                    );
                }
            }
            ExprKind::Pipe {
                op: PipeOp::And,
                left,
                right,
                ..
            } => add(
                *left,
                Narrows::Body {
                    span: span(*right),
                    holds: true,
                },
            ),
            ExprKind::Pipe {
                op: PipeOp::Plain,
                left,
                right,
                ..
            } if matches!(
                module.expressions[right.0].kind,
                ExprKind::Arms(_)
            ) =>
            {
                add(*left, Narrows::Piped { arms: *right });
            }
            ExprKind::Arms(arms) => {
                for (i, arm) in arms.iter().enumerate() {
                    let Some(guard) = arm.guard else { continue };
                    add(
                        guard,
                        Narrows::Body {
                            span: span(arm.body),
                            holds: true,
                        },
                    );
                    add(
                        guard,
                        Narrows::Later {
                            arms: ExprId(index),
                            index: i,
                        },
                    );
                }
            }
            _ => (),
        }
    }
    conditions
}

impl Pass<'_> {
    /// Record what `id`, read as a condition, narrows (07-checks §What
    /// is known 4).
    pub(super) fn narrow(&mut self, id: ExprId, narrows: &Narrows) {
        let arms_of = |arms: ExprId| match &self.module.expressions[arms.0].kind
        {
            ExprKind::Arms(arms) => arms.as_slice(),
            _ => &[],
        };
        match narrows {
            Narrows::Body { span, holds } => {
                for (site, len, range) in self.condition(id, *holds) {
                    self.narrowed.push(Narrowed {
                        span: *span,
                        site,
                        len,
                        range,
                    });
                }
            }
            Narrows::Later { arms, index } => {
                self.later_arms(id, arms_of(*arms), *index);
            }
            Narrows::Piped { arms } => self.piped_arms(id, arms_of(*arms)),
        }
    }

    /// A guard's negation narrows the later arms at the same parameter
    /// position. A later arm is reached past the guard's failure only
    /// when the guarded arm's patterns cannot fail.
    fn later_arms(
        &mut self,
        guard: ExprId,
        arms: &[crate::ast::Arm],
        index: usize,
    ) {
        let module = self.module;
        let name = |pattern: &crate::ast::PatternId| match &module.patterns
            [pattern.0]
            .kind
        {
            PatternKind::Name(name) => Some((name.span.start, name.span.end)),
            _ => None,
        };
        let arm = &arms[index];
        if !arm.patterns.iter().all(|p| {
            matches!(
                module.patterns[p.0].kind,
                PatternKind::Name(_) | PatternKind::Wildcard
            )
        }) {
            return;
        }
        for (site, len, range) in self.condition(guard, false) {
            let Some(position) =
                arm.patterns.iter().position(|p| name(p) == Some(site))
            else {
                continue;
            };
            for later in &arms[index + 1..] {
                if let Some(site) = later.patterns.get(position).and_then(name)
                {
                    self.narrowed.push(Narrowed {
                        span: later.span,
                        site,
                        len,
                        range: range.clone(),
                    });
                }
            }
        }
    }

    /// A literal pattern narrows the piped bare name to itself in its
    /// arm, and by `!=` the later arms past an unguarded one.
    fn piped_arms(&mut self, piped: ExprId, arms: &[crate::ast::Arm]) {
        let Some((site, false)) = self.narrowable(piped) else {
            return;
        };
        let read = self.typed.known[piped.0]
            .range
            .clone()
            .unwrap_or_else(Range::unknown);
        let mut own = read.clone();
        for arm in arms {
            let mut push = |range: Range| {
                self.narrowed.push(Narrowed {
                    span: arm.span,
                    site,
                    len: false,
                    range,
                });
            };
            if own != read {
                push(own.clone());
            }
            let [pattern] = arm.patterns[..] else {
                continue;
            };
            let PatternKind::Literal(literal @ Literal::Int { .. }) =
                &self.module.patterns[pattern.0].kind
            else {
                continue;
            };
            let Some(value) = literal_fact(literal).range else {
                continue;
            };
            push(value.clone());
            if arm.guard.is_none() {
                if let Some(range) =
                    Range::narrowed(BinaryOp::NotEqual, &value, Some(&own))
                {
                    own.intersect(&range);
                }
            }
        }
    }

    /// What holds of each narrowable name when `id` evaluates to
    /// `holds`: one range per local, or per local's `len`.
    pub(super) fn condition(
        &self,
        id: ExprId,
        holds: bool,
    ) -> Vec<(Site, bool, Range)> {
        match &self.module.expressions[id.0].kind {
            ExprKind::Group(lines) => lines
                .last()
                .map_or_else(Vec::new, |id| self.condition(*id, holds)),
            ExprKind::Not { value, .. } => self.condition(*value, !holds),
            ExprKind::Pipe {
                op: PipeOp::And,
                left,
                right,
                ..
            } if holds => {
                let mut both = self.condition(*left, true);
                both.extend(self.condition(*right, true));
                both
            }
            ExprKind::Pipe {
                op: PipeOp::Or,
                left,
                right,
                ..
            } if !holds => {
                let mut both = self.condition(*left, false);
                both.extend(self.condition(*right, false));
                both
            }
            ExprKind::Binary {
                op, left, right, ..
            } => {
                use BinaryOp as B;
                let op = if holds {
                    *op
                } else {
                    match op {
                        B::Less => B::GreaterEqual,
                        B::LessEqual => B::Greater,
                        B::Greater => B::LessEqual,
                        B::GreaterEqual => B::Less,
                        B::Equal => B::NotEqual,
                        B::NotEqual => B::Equal,
                        _ => return Vec::new(),
                    }
                };
                let flipped = match op {
                    B::Less => B::Greater,
                    B::LessEqual => B::GreaterEqual,
                    B::Greater => B::Less,
                    B::GreaterEqual => B::LessEqual,
                    other => other,
                };
                [(*left, *right, op), (*right, *left, flipped)]
                    .into_iter()
                    .filter_map(|(x, e, op)| {
                        let (site, len) = self.narrowable(x)?;
                        let range = Range::narrowed(
                            op,
                            self.typed.known[e.0].range.as_ref()?,
                            self.typed.known[x.0].range.as_ref(),
                        )?;
                        Some((site, len, range))
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// The local an `Integer` read names, by itself or by its `len`.
    fn narrowable(&self, id: ExprId) -> Option<(Site, bool)> {
        if !integer_type(self.typed.expr(id)) {
            return None;
        }
        let local = |id: ExprId| match self.resolved.expr(id) {
            Some(Target::Local { site }) => Some((site.start, site.end)),
            _ => None,
        };
        let len =
            |field: &crate::ast::Name| field.segments.as_slice() == ["len"];
        match (&self.module.expressions[id.0].kind, self.resolved.expr(id)) {
            (ExprKind::Name(_), Some(Target::Local { site })) => {
                Some(((site.start, site.end), false))
            }
            (ExprKind::Name(_), Some(Target::Members { head, members }))
                if members.len() == 1 && members[0] == "len" =>
            {
                match &**head {
                    Target::Local { site } => {
                        Some(((site.start, site.end), true))
                    }
                    _ => None,
                }
            }
            (ExprKind::Field { value, field }, _) if len(field) => {
                Some((local(*value)?, true))
            }
            _ => None,
        }
    }
}
