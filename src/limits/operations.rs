use super::{
    binary, call_head, construction_fields, declared_takes, exact, first_input,
    format, has_limits, integer_type, literal_fact, named_arguments, spot_test,
    test, variable, vec, BinaryOp, Entry, Error, ExprId, ExprKind, ItemKind,
    Literal, Module, Origin, Pass, PipeOp, String, Target, ToString, Type,
    TypeId, TypeKind, TypeName, TypeReason, Vec,
};
use crate::typed::known::{self, Integer, Known, Range};
use crate::typed::plan::{Check, Place, Reason};
impl Pass<'_> {
    pub(super) fn literal_value(&self, id: ExprId) -> Known {
        let expression = &self.module.expressions[id.0];
        let ExprKind::Literal(literal) = &expression.kind else {
            return Known::default();
        };

        let mut known = literal_fact(literal);
        if let Literal::Float(text) = literal {
            if integer_type(self.typed.expr(id)) {
                if let Some((negative, magnitude)) =
                    crate::token::Magnitude::whole_of_fraction(text)
                {
                    known = exact(Integer::new(negative, magnitude));
                }
            }
        }
        if let Literal::Affixed(affixed) = literal {
            // A bytes literal is exact: its length, and every byte a `U8`.
            if let Some(bytes) = crate::resolve::bytes(affixed) {
                known.parts.push((
                    String::from("len"),
                    exact(Integer::from(bytes.len() as u64)),
                ));
                known.element = Some(alloc::boxed::Box::new(self.byte_facts()));
            }
        }
        if !integer_type(self.typed.expr(id))
            && matches!(literal, Literal::Int { .. } | Literal::Float(_))
        {
            let text = match literal {
                Literal::Float(text) => text.clone(),
                Literal::Int {
                    negative,
                    magnitude,
                    ..
                } => Integer::new(*negative, magnitude.clone()).to_string(),
                _ => String::new(),
            };
            if !self.typed.expr(id).is_some_and(|ty| matches!(crate::infer::meaning(ty), Type::Named { name, .. } if name.origin == Origin::Prelude && matches!(name.name.as_str(), "F32" | "F64"))) { return Known::default(); }
            known.range = None;
            known.exact = text.parse::<f64>().ok().map(|value| {
                if self
                    .typed
                    .expr(id)
                    .is_some_and(|ty| ty.to_string() == "F32")
                {
                    text.parse::<f32>().map_or_else(
                        |_| String::new(),
                        |value| format!("{value}"),
                    )
                } else {
                    format!("{value}")
                }
            });
        }
        if let Some(exact) = &mut known.exact {
            if exact.parse::<f64>().is_ok_and(f64::is_finite)
                && !exact.contains(['.', 'e', 'E'])
            {
                exact.push_str(".0");
            }
        }
        known
    }
    pub(super) fn binary_value(&mut self, id: ExprId) -> Known {
        let expression = &self.module.expressions[id.0];
        let ExprKind::Binary {
            op,
            left,
            right,
            operator,
        } = &expression.kind
        else {
            return Known::default();
        };
        let get = |id: ExprId| self.typed.known[id.0].clone();

        let a = get(*left);
        let b = get(*right);
        let when_integer = matches!(
            self.typed.expr(*right),
            Some(Type::Var(_) | Type::Rigid(_))
        );
        // A division in a type's test is the test's own fault, never a
        // separate entry; one in a field default enters at each
        // construction, as a function spot's default does at each call.
        if matches!(op, BinaryOp::Divide | BinaryOp::Remainder)
            && (integer_type(self.typed.expr(*right)) || when_integer)
            && self.divisor_entered(expression.span)
        {
            // A literal divisor is exact whatever meaning the instance
            // gives it (07-checks §What is known 1): no entry for `n / 8`.
            let literal = match &self.module.expressions[right.0].kind {
                ExprKind::Literal(literal @ Literal::Int { .. })
                    if when_integer =>
                {
                    literal_fact(literal).range
                }
                _ => None,
            };
            let range = literal
                .or_else(|| b.range.clone())
                .unwrap_or_else(Range::unknown);
            if !when_integer && range == Range::exact(0.into()) {
                self.errors.push(Error {
                    span: *operator,
                    reason: TypeReason::Limit {
                        message: String::from(
                            "division by zero: divisor is exact 0",
                        ),
                    },
                });
            } else if range.contains_zero() {
                self.typed.checks.push(Check {
                    role: crate::typed::plan::CheckRole::Local,
                    receiving_call: None,
                    value: Some(*right),
                    path: Vec::new(),
                    target: None,
                    place: self.module.expressions[right.0].span,
                    place_kind: Place::Parameter(Some(if when_integer {
                        match &self.module.expressions[right.0].kind {
                            ExprKind::Name(name) => name.segments.join("."),
                            _ => String::from("divisor"),
                        }
                    } else {
                        String::from("divisor")
                    })),
                    limit: *operator,
                    phase: self.site_phase(expression.span),
                    reason: Reason::UnknownInput,
                    frequency: self.frequency(expression.span),
                    place_origin: Origin::This,
                    limit_origin: Origin::This,
                    name: String::from("nonzero divisor"),
                    test_count: 1,
                    known: b.clone(),
                    gate: false,
                    when_integer,
                    owner: self.entry_owner(expression.span),
                });
            }
        }
        if integer_type(self.typed.expr(*left)) {
            binary(*op, &a, &b)
        } else {
            Known::default()
        }
    }
    pub(super) fn convert_value(&mut self, id: ExprId) -> Known {
        let expression = &self.module.expressions[id.0];
        let Some(callee) = call_head(self.module, id) else {
            return Known::default();
        };
        let get = |id: ExprId| self.typed.known[id.0].clone();

        let Some(Target::Value { name, .. }) = self.resolved.expr(callee)
        else {
            return Known::default();
        };
        let fallible = name != "to";
        let mut known = if name == "read" {
            Known::default()
        } else {
            first_input(self.module, id).map(get).unwrap_or_default()
        };
        let ty = self.typed.expr(id).cloned();
        let target = if fallible {
            ty.as_ref().and_then(|ty| {
                if let Type::Named { arguments, .. } = ty {
                    arguments.first()
                } else {
                    None
                }
            })
        } else {
            ty.as_ref()
        };
        if let Some(target) = target {
            let source = first_input(self.module, id)
                .and_then(|input| self.typed.expr(input));
            // Across meanings the conversion is a cast: what it gives is
            // known by the target's limits alone (§What is known 10).
            if source.is_none_or(|source| {
                crate::infer::meaning(source) != crate::infer::meaning(target)
            }) {
                known = Known::default();
            }
            let start = self.typed.checks.len();
            let errors = self.errors.len();
            self.enter(
                target,
                &known,
                expression.span,
                self.frequency(expression.span),
            );
            for check in &mut self.typed.checks[start..] {
                check.gate = true;
            }
            if fallible && self.errors.len() > errors {
                self.errors.truncate(errors);
                self.typed.checks.truncate(start);
                return Known {
                    constructor: Some(String::from("Err")),
                    parts: vec![(String::from("Err"), Known::default())],
                    ..Known::default()
                };
            }
            self.place_facts(target, &mut known);
        }
        if fallible {
            Known {
                parts: vec![(String::from("Ok"), known)],
                ..Known::default()
            }
        } else {
            known
        }
    }
    pub(super) fn construct_value(&self, id: ExprId) -> Known {
        let expression = &self.module.expressions[id.0];
        let Some(callee) = call_head(self.module, id) else {
            return Known::default();
        };

        let (origin, ty, name) = match self.resolved.expr(callee) {
            Some(Target::Constructor { origin, ty, name }) => {
                (origin, ty, name)
            }
            Some(Target::SelfType) => {
                let Some(Type::Named { name, .. }) = self.typed.expr(id) else {
                    return Known::default();
                };
                (&name.origin, &name.name, &name.name)
            }
            _ => return Known::default(),
        };
        let Some(module) = self.owner(origin) else {
            return Known::default();
        };
        let written = core::iter::once((self.module, Origin::This))
            .chain(self.frame.into_iter().flat_map(|f| f.lines.iter().enumerate().map(|(i,l)| (&l.module, Origin::Line(i)))))
            .chain(self.files.iter().map(|(n,m)| (m, Origin::File(n.clone()))))
            .any(|(m, o)| m.entries.iter().any(|entry| matches!(entry, Entry::Item(item) if matches!(&item.kind, ItemKind::Impl { target, members, .. } if self.type_name(m, &o, *target).as_ref() == Some(&TypeName { origin: origin.clone(), name: ty.clone() }) && members.iter().any(|member| matches!(member, crate::ast::ImplMember::Constructor { .. }))))));
        // A written constructor is a call, known by its declared result
        // (07-checks §What is known 5).
        if written
            && !matches!(self.resolved.expr(callee), Some(Target::SelfType))
        {
            return self.declared(id);
        }
        let fields = construction_fields(module, ty, name);
        let stage = match expression.kind {
            ExprKind::Pipe {
                op: PipeOp::Plain,
                right,
                ..
            } => self.module.expressions[right.0].span,
            _ => expression.span,
        };
        let supplied = self.typed.supplied.get(&(stage.start, stage.end));
        // A field default is read with the fields before it, which it
        // may name, as the construction fills them in order.
        let mut parts: Vec<(String, Known)> = Vec::new();
        for field in fields {
            let name = field.name.segments.last().cloned().unwrap_or_default();
            let value = supplied
                .and_then(|values| {
                    values.iter().find(|(n, supply)| {
                        *n == name
                            && !matches!(
                                supply,
                                crate::infer::Supply::Declared(..)
                            )
                    })
                })
                .map(|(_, supplied)| self.supply_fact(supplied))
                .or_else(|| {
                    field.default.map(|id| spot_test(module, id, &parts))
                })
                .unwrap_or_default();
            parts.push((name, value));
        }
        Known {
            parts,
            constructor: Some(name.clone()),
            ..Known::default()
        }
    }
    pub(super) fn gate_value(&mut self, id: ExprId) -> Known {
        let expression = &self.module.expressions[id.0];
        let Some(callee) = call_head(self.module, id) else {
            return Known::default();
        };
        let get = |id: ExprId| self.typed.known[id.0].clone();

        let mut known =
            first_input(self.module, id).map(get).unwrap_or_default();
        if let Some(Target::Type { origin, name }) = self.resolved.expr(callee)
        {
            let name = TypeName {
                origin: origin.clone(),
                name: name.clone(),
            };
            let span = self.module.expressions[callee.0].span;
            let arguments = self
                .typed
                .conversions
                .get(&(span.start, span.end))
                .and_then(|conversion| named_arguments(&conversion.to, &name))
                .unwrap_or(&[])
                .to_vec();
            let start = self.typed.checks.len();
            self.named_entry(
                &name,
                &arguments,
                &known,
                expression.span,
                self.frequency(expression.span),
                &mut Vec::new(),
            );
            for check in &mut self.typed.checks[start..] {
                check.gate = true;
            }
            self.named_facts(&name, &mut known, &mut Vec::new());
        }
        known
    }
    pub(super) fn host_fact(&self, origin: &Origin, name: &str) -> Known {
        self.owner(origin)
            .and_then(|module| {
                self.bindings_of(module)
                    .name(name)
                    .map(|id| test(module, id, &Known::default()))
            })
            .unwrap_or_default()
    }
    /// A prelude or host function, known by its declared scheme alone
    /// (07-checks §What is known 5, 8): its parameters' and result's
    /// limits, and where each variable parameter of a function argument
    /// is fed.
    pub(super) fn declared_function(
        &self,
        origin: &Origin,
        name: &str,
    ) -> Option<known::Function> {
        let namespace = match origin {
            Origin::Prelude => Some(&self.declarations.prelude),
            Origin::Commands => self.declarations.commands.as_ref(),
            Origin::Host(module) => self.declarations.get_module(module),
            _ => None,
        }?;
        let declared = namespace.values.iter().find(|v| v.name == name)?;
        let crate::decl::Kind::Function { spots, result, .. } = &declared.kind
        else {
            return None;
        };
        let module = &namespace.module;
        let types: Vec<_> = spots
            .iter()
            .map(|spot| self.syntax_type(module, origin, spot.ty))
            .collect();
        let parameters = types
            .iter()
            .map(|ty| has_limits(ty).then(|| ty.clone()))
            .collect();
        let mut result_known = Known::default();
        self.place_facts(
            &self.syntax_type(module, origin, *result),
            &mut result_known,
        );
        let first = spots.first().map(|spot| spot.ty);
        let contents = first
            .map(|first| self.contents_limits(module, origin, first))
            .unwrap_or_default();
        Some(known::Function {
            parameters,
            result: result_known,
            feeds: None,
            takes: declared_takes(&types, &contents),
        })
    }
    /// The pairs `(a, c)` of a declared scheme's limits saying that the
    /// argument of type `c` holds values of type `a`: `Items<a> c`, or a
    /// member limit on `c` taking a function of `a`, as `c.map`.
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn contents_limits(
        &self,
        module: &Module,
        origin: &Origin,
        first: TypeId,
    ) -> Vec<(String, String)> {
        let Some(constraints) = module.types.iter().find_map(|node| {
            let TypeKind::Qualified { constraints, ty } = &node.kind else {
                return None;
            };
            let TypeKind::Function { parameter, .. } = &module.types[ty.0].kind
            else {
                return None;
            };
            let inner = match &module.types[parameter.0].kind {
                TypeKind::Labeled { ty, .. } => *ty,
                _ => *parameter,
            };
            (inner == first).then_some(constraints)
        }) else {
            return Vec::new();
        };
        let mut pairs = Vec::new();
        for constraint in constraints {
            match &constraint.kind {
                crate::ast::ConstraintKind::Named { class, variable } => {
                    if let Type::Named { name, arguments } =
                        self.syntax_type(module, origin, *class)
                    {
                        if let (true, [a]) = (
                            name.origin == Origin::Prelude
                                && name.name == "Items",
                            arguments.as_slice(),
                        ) {
                            let Some(a) = self::variable(a) else { continue };
                            pairs.push((
                                String::from(a),
                                variable
                                    .segments
                                    .last()
                                    .cloned()
                                    .unwrap_or_default(),
                            ));
                        }
                    }
                }
                crate::ast::ConstraintKind::Member { member, ty } => {
                    let Some(receiver) = member.segments.first() else {
                        continue;
                    };
                    let mut ty = self.syntax_type(module, origin, *ty);
                    while let Type::Function { parameter, result } = ty {
                        if let Type::Function { parameter, .. } = *parameter {
                            if let Some(a) = variable(&parameter) {
                                pairs.push((String::from(a), receiver.clone()));
                            }
                        }
                        ty = *result;
                    }
                }
            }
        }
        pairs
    }
}
