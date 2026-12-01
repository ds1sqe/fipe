use super::{
    bool_op, call_head, exact, first_input, has_limits, last_value, peel, vec,
    ExprId, ExprKind, Origin, Pass, PipeOp, Span, String, Target, ToString,
    Type, TypeName, Vec,
};
use crate::typed::known::{self, Integer, Known, Range};
use crate::typed::plan::Place;
impl Pass<'_> {
    pub(super) fn value(&mut self, id: ExprId) -> Known {
        let expression = &self.module.expressions[id.0];
        let get = |id: ExprId| self.typed.known[id.0].clone();
        match &expression.kind {
            ExprKind::Literal(_) => self.literal_value(id),
            ExprKind::Name(_) => {
                let known =
                    self.target(self.resolved.expr(id), Some(expression.span));
                self.reference_fact(id, known)
            }
            ExprKind::Field { value, field } => field
                .segments
                .iter()
                .fold(get(*value), |known, part| known.part(part)),
            ExprKind::Group(lines) | ExprKind::Block(lines) => {
                lines.last().map_or_else(Known::default, |id| get(*id))
            }
            ExprKind::List(items) => {
                // A list made into another sequence type is cast, known
                // by that type's meaning alone (07-checks §What is known
                // 10).
                if self.typed.expr(id).is_some_and(|ty| !matches!(crate::infer::meaning(ty), Type::Array { .. }) && !matches!(crate::infer::meaning(ty), Type::Named { name, .. } if name.origin == Origin::Prelude && matches!(name.name.as_str(), "Vec" | "Deque"))) {
                    return Known::default();
                }
                let mut parts = vec![(
                    String::from("len"),
                    exact(Integer::from(items.len() as u64)),
                )];
                parts.extend(
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, id)| (i.to_string(), get(*id))),
                );
                Known {
                    parts,
                    ..Known::default()
                }
            }
            ExprKind::Tuple(parts) => Known {
                parts: parts
                    .iter()
                    .enumerate()
                    .map(|(i, id)| (i.to_string(), get(*id)))
                    .collect(),
                ..Known::default()
            },
            ExprKind::Outcome { good, payload } => Known {
                constructor: Some(String::from(if *good {
                    "Ok"
                } else {
                    "Err"
                })),
                parts: payload
                    .iter()
                    .map(|id| (String::from("v"), get(*id)))
                    .collect(),
                ..Known::default()
            },
            ExprKind::Record { .. } => Known {
                parts: self.record_facts(id),
                ..Known::default()
            },
            ExprKind::Binary { .. } => self.binary_value(id),
            ExprKind::Not { value, .. } => Known {
                boolean: get(*value).boolean.map(|b| !b),
                ..Known::default()
            },
            ExprKind::Pipe {
                op: op @ (PipeOp::And | PipeOp::Or),
                left,
                right,
                ..
            } => bool_op(*op, &get(*left), &get(*right)),
            ExprKind::Call { .. }
            | ExprKind::Pipe {
                op: PipeOp::Plain, ..
            } => self.call_value(id),
            ExprKind::If {
                then_body,
                else_body,
                ..
            } => else_body.map_or_else(Known::default, |else_body| {
                get(*then_body).join(&get(else_body))
            }),
            // A marked pipe is its left value or the stage's result
            // (07-checks §What is known 7). A function stage's result is
            // rebuilt into the left's type, whose join keeps nothing but
            // its being dead.
            ExprKind::Pipe { left, right, .. } => {
                let stage = get(*right);
                let stage = match &stage.function {
                    Some(f) if f.result.is_dead() => f.result.clone(),
                    _ if matches!(
                        self.typed.expr(*right),
                        Some(Type::Function { .. })
                    ) =>
                    {
                        Known::default()
                    }
                    _ => stage,
                };
                get(*left).join(&stage)
            }
            ExprKind::Arms(arms) => self.arms_value(id, arms),
            _ => Known::default(),
        }
    }
    fn call_value(&mut self, id: ExprId) -> Known {
        if call_head(self.module, id)
            .and_then(|callee| {
                crate::resolve::timing(self.resolved.expr(callee))
            })
            .is_some()
        {
            return first_input(self.module, id)
                .map(|id| self.typed.known[id.0].clone())
                .unwrap_or_default();
        }
        match call_head(self.module, id)
            .and_then(|callee| self.resolved.expr(callee))
        {
            Some(Target::Value {
                origin: Origin::Prelude,
                name,
            }) if matches!(name.as_str(), "to" | "try" | "read") => {
                self.convert_value(id)
            }
            Some(Target::Value {
                origin: Origin::Prelude,
                name,
            }) if name == "len" => first_input(self.module, id)
                .map(|input| self.typed.known[input.0].part("len"))
                .unwrap_or_default(),
            Some(Target::Constructor { .. } | Target::SelfType) => {
                self.construct_value(id)
            }
            Some(Target::Type { .. }) => self.gate_value(id),
            // `fault` never returns: its branch is empty.
            Some(Target::Value {
                origin: Origin::Prelude,
                name,
            }) if name == "fault" => Known {
                failure: Some(known::Failure::Never),
                ..Known::default()
            },
            _ => {
                self.record_takes(id);
                self.applied(id)
            }
        }
    }
    /// What is known at each variable parameter of this call's function
    /// arguments (07-checks §What is known 8), kept for their entries.
    fn record_takes(&mut self, id: ExprId) {
        let Some(callee) = call_head(self.module, id) else {
            return;
        };
        let Some(function) = self.typed.known[callee.0].function.as_deref()
        else {
            return;
        };
        if function.takes.is_empty() {
            return;
        }
        let Some(bound) = self
            .binding_stage(id)
            .and_then(|s| self.typed.bound.get(&(s.start, s.end)))
        else {
            return;
        };
        let mut found = Vec::new();
        for take in &function.takes {
            if let Some(argument) = self.argument(id, bound, take.spot) {
                found.push((
                    last_value(self.module, argument).0,
                    take.parameter,
                    self.fed(id, bound, &take.feeds),
                ));
            }
        }
        for (argument, parameter, known) in found {
            let at = self.takes.entry(argument).or_default();
            if at.len() <= parameter {
                at.resize(parameter + 1, None);
            }
            at[parameter] = Some(known);
        }
    }
    /// What an arm list is known as (07-checks §What is known 5, 8): its
    /// declared parameters' facts, and its result: the join of its
    /// bodies, read once at those parameters, met with the declared
    /// result. An arm list with no signature, as one checked against
    /// a parameter's function type, declares nothing: it is known by its
    /// body alone.
    fn arms_value(&self, id: ExprId, arms: &[crate::ast::Arm]) -> Known {
        let Some(mut ty) = self.typed.expr(id) else {
            return Known::default();
        };
        let signed = self.signed.contains(&id.0);
        let mut parameters = Vec::new();
        for _ in arms.first().map_or(&[][..], |arm| &arm.patterns) {
            let Type::Function { parameter, result } = ty else {
                return Known::default();
            };
            parameters.push(
                (signed && has_limits(parameter))
                    .then(|| (**parameter).clone()),
            );
            ty = result;
        }
        let mut declared = Known::default();
        if signed {
            self.place_facts(ty, &mut declared);
        }
        let result = arms
            .iter()
            .map(|arm| self.typed.known[arm.body.0].clone())
            .reduce(|a, b| a.join(&b))
            .unwrap_or_default()
            .result()
            .meet(&declared);
        Known {
            function: Some(alloc::boxed::Box::new(known::Function {
                result,
                ..known::Function::of(parameters)
            })),
            ..Known::default()
        }
    }
    /// What the declared type of a call's value says of it.
    pub(super) fn declared(&self, id: ExprId) -> Known {
        let mut known = Known::default();
        if let Some(ty) = self.typed.expr(id) {
            self.place_facts(ty, &mut known);
        }
        known
    }
    /// A call of a function value (07-checks §What is known 5, 6, 8): its
    /// declared result, met with what the callee is known to give; each
    /// argument is tested against the callee's known parameter limits
    /// where its spot's type does not carry them. A callee not yet read,
    /// in a cycle or past the checked unit, is known by the declared
    /// result alone; a partial call is a function of the remaining
    /// parameters.
    fn applied(&mut self, id: ExprId) -> Known {
        let declared = self.declared(id);
        let Some(callee) = call_head(self.module, id) else {
            return declared;
        };
        let head = self.typed.known[callee.0].clone();
        if head.failure == Some(known::Failure::Dependency) {
            return Known {
                failure: head.failure,
                ..Known::default()
            };
        }
        let Some(function) = head.function.as_deref() else {
            return declared;
        };
        let Some(bound) = self
            .binding_stage(id)
            .and_then(|s| self.typed.bound.get(&(s.start, s.end)))
            .cloned()
        else {
            // A bare function stage, as an arm list piped into, takes
            // the piped value as its one argument.
            let ExprKind::Pipe {
                op: PipeOp::Plain,
                left,
                right,
                ..
            } = self.module.expressions[id.0].kind
            else {
                return declared;
            };
            if right != callee || function.parameters.len() != 1 {
                return declared;
            }
            if let Some(limit) = &function.parameters[0] {
                self.argument_entry(
                    left,
                    limit,
                    None,
                    self.module.expressions[right.0].span,
                );
            }
            return function.result.clone().meet(&declared);
        };
        for (spot, _) in &bound.supplies {
            let (Some(argument), Some(Some(limit))) = (
                self.argument(id, &bound, *spot),
                function.parameters.get(*spot),
            ) else {
                continue;
            };
            let own = bound.spots.get(*spot).map(|(_, ty)| ty);
            self.argument_entry(
                argument,
                limit,
                own,
                self.binding_stage(id).expect("bound stage"),
            );
        }
        if !bound.open.is_empty() {
            if !bound.applied.is_empty() {
                return declared;
            }
            return Known {
                function: Some(alloc::boxed::Box::new(known::Function {
                    result: function.result.clone(),
                    ..known::Function::of(
                        bound
                            .open
                            .iter()
                            .filter_map(|i| {
                                function.parameters.get(*i).cloned()
                            })
                            .collect(),
                    )
                })),
                ..Known::default()
            };
        }
        let mut result = function.result.clone();
        if let Some(feeds) = &function.feeds {
            result = result.meet(&self.fed(id, &bound, feeds));
        }
        for (ty, argument) in &bound.applied {
            let Some(function) = result.function.take() else {
                result = Known::default();
                break;
            };
            if let Some(Some(limit)) = function.parameters.first() {
                self.argument_entry(
                    *argument,
                    limit,
                    Some(ty),
                    self.binding_stage(id).expect("bound stage"),
                );
            }
            result = function.after(1);
        }
        result.meet(&declared)
    }
    /// An argument entering a callee's known parameter limit (07-checks
    /// §What is known 8), unless its spot's own type carries it, whose
    /// entry inference recorded.
    fn argument_entry(
        &mut self,
        argument: ExprId,
        limit: &Type,
        own: Option<&Type>,
        receiving_call: Span,
    ) {
        if own == Some(limit) {
            return;
        }
        let (known, received_ty) =
            self.receiving_fact(argument, Some(receiving_call));
        let span = self.module.expressions[argument.0].span;
        let place_kind =
            core::mem::replace(&mut self.place_kind, Place::Parameter(None));
        let entry = self.entry_of(&known);
        let value_ty = core::mem::replace(&mut self.value_ty, received_ty);
        let start = self.typed.checks.len();
        self.enter_value(limit, &known, span, self.frequency(span), None);
        for check in &mut self.typed.checks[start..] {
            check.value = Some(argument);
            check.receiving_call = Some(receiving_call);
        }
        self.place_kind = place_kind;
        (self.entry_phase, self.entry_ready) = entry;
        self.value_ty = value_ty;
    }
    /// What comes out at a callee's result variable (07-checks §What is
    /// known 6): the join of each argument of its type and each declared
    /// result of a function argument returning it. With nothing going in,
    /// or an argument not known one by one, it is unknown.
    fn fed(
        &self,
        id: ExprId,
        bound: &crate::typed::Bound,
        feeds: &[known::Feed],
    ) -> Known {
        let argument = |spot: usize| self.argument(id, bound, spot);
        let mut joined: Option<Known> = None;
        for feed in feeds {
            let known = match *feed {
                known::Feed::Value(spot) => {
                    argument(spot).map(|a| self.typed.known[a.0].branch())
                }
                known::Feed::Returns(spot, arity) => argument(spot)
                    .and_then(|a| self.typed.expr(a))
                    .and_then(|ty| {
                        let ty = peel(ty, arity)?;
                        // A function argument with no declared limit
                        // may return anything.
                        has_limits(ty).then(|| {
                            let mut known = Known::default();
                            self.place_facts(ty, &mut known);
                            known
                        })
                    }),
                known::Feed::Element(spot) => {
                    argument(spot).and_then(|a| self.contents(a))
                }
            };
            // An unknown feed is a value not known, which a join keeps
            // nothing of but a function's parameter limits.
            let known = known.unwrap_or_default();
            joined = Some(match joined {
                Some(joined) => joined.join(&known),
                None => known,
            });
        }
        joined.unwrap_or_default()
    }
    /// What is known of every element of a sequence argument, joined;
    /// dead when it has none. `None` when it is no sequence or its
    /// elements are not known.
    fn contents(&self, argument: ExprId) -> Option<Known> {
        let element = match self.typed.expr(argument).map(crate::infer::meaning)
        {
            Some(Type::Array { element, .. }) => &**element,
            Some(Type::Named { name, arguments })
                if name.origin == Origin::Prelude
                    && matches!(name.name.as_str(), "Vec" | "Deque")
                    && arguments.len() == 1 =>
            {
                &arguments[0]
            }
            _ => return None,
        };
        let known = &self.typed.known[argument.0];
        let parts: Vec<_> = known
            .parts
            .iter()
            .filter(|(name, _)| name != "len")
            .map(|(_, part)| part.branch())
            .collect();
        if let Some(joined) = parts.iter().cloned().reduce(|a, b| a.join(&b)) {
            return Some(joined);
        }
        if known.parts.iter().any(|(name, k)| {
            name == "len" && k.range == Some(Range::exact(0.into()))
        }) {
            return Some(Known {
                failure: Some(known::Failure::Never),
                ..Known::default()
            });
        }
        // Elements known alike, or by the element type's limits.
        let mut each = known
            .element
            .as_deref()
            .map_or_else(Known::default, Known::branch);
        self.place_facts(element, &mut each);
        Some(each)
    }
    /// The argument a call supplies at a spot, when it is one expression.
    pub(super) fn argument(
        &self,
        id: ExprId,
        bound: &crate::typed::Bound,
        spot: usize,
    ) -> Option<ExprId> {
        let span = match bound.supplies.iter().find(|(i, _)| *i == spot)? {
            (_, crate::typed::Supply::Expression(id)) => return Some(*id),
            (
                _,
                crate::typed::Supply::Pipe(span)
                | crate::typed::Supply::Head(span),
            ) => *span,
            _ => return None,
        };
        first_input(self.module, id)
            .filter(|input| self.module.expressions[input.0].span == span)
    }
    /// What a byte is known to be: a `U8`, with its chain of limits.
    pub(super) fn byte_facts(&self) -> Known {
        let mut known = Known::default();
        self.named_facts(
            &TypeName {
                origin: Origin::Prelude,
                name: String::from("U8"),
            },
            &mut known,
            &mut Vec::new(),
        );
        known
    }
}
