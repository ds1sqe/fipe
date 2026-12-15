//! Collect named nodes and spans or the first diagnostic from the Fipe parser.

use super::*;

// The crate's side: every node of the compared kinds, from the module's
// entries down.

struct Crate<'a> {
    module: &'a Module,
    nodes: Vec<Node>,
}

impl Crate<'_> {
    fn push(&mut self, kind: &'static str, span: token::Span) {
        self.nodes.push((kind, span.start, span.end));
    }

    fn name(&mut self, name: &Name) {
        let kind = if name.is_uppercase() {
            "upper_name"
        } else {
            "name"
        };
        self.push(kind, name.span);
    }

    fn literal(&mut self, literal: &Literal, span: token::Span) {
        let kind = match literal {
            Literal::Unit => "unit",
            Literal::Int { .. } => "integer",
            Literal::Float(_) => "float",
            Literal::Str { raw: false, .. } => "string",
            Literal::Str { raw: true, .. } => "raw_string",
            Literal::Affixed(affixed) => match &affixed.form {
                Written::Int { .. } | Written::Digits { .. } => "integer",
                Written::Float(_) => "float",
                Written::Text { raw: false, .. } => "string",
                Written::Text { raw: true, .. } => "raw_string",
            },
        };
        self.push(kind, span);
    }

    fn exprs(&mut self, ids: &[ExprId]) {
        for id in ids {
            self.expr(*id);
        }
    }

    fn patterns(&mut self, ids: &[PatternId]) {
        for id in ids {
            self.pattern(*id);
        }
    }

    fn types(&mut self, ids: &[TypeId]) {
        for id in ids {
            self.ty(*id);
        }
    }

    fn fields(&mut self, fields: &[ast::Field]) {
        for field in fields {
            self.field(field);
        }
    }

    fn arms(&mut self, arms: &[Arm]) {
        for arm in arms {
            self.arm(arm);
        }
    }

    fn arm(&mut self, arm: &Arm) {
        self.push("arm", arm.span);
        self.patterns(&arm.patterns);
        if let Some(guard) = arm.guard {
            self.expr(guard);
        }
        self.expr(arm.body);
    }

    fn expr(&mut self, id: ExprId) {
        let expr = self.module.expr(id).expect("an expression");
        let span = expr.span;
        match &expr.kind {
            ExprKind::Literal(literal) => self.literal(literal, span),
            ExprKind::Name(name) => self.name(name),
            ExprKind::Word(_) => self.push("word", span),
            ExprKind::Path(_) => self.push("path", span),
            ExprKind::Selector(_) => self.push("selector", span),
            ExprKind::Group(lines) => {
                self.push("group", span);
                self.exprs(lines);
            }
            ExprKind::Tuple(parts) => {
                self.push("tuple", span);
                self.exprs(parts);
            }
            ExprKind::List(elements) => {
                self.push("list", span);
                self.exprs(elements);
            }
            ExprKind::Outcome { payload, .. } => {
                self.push("outcome", span);
                if let Some(payload) = payload {
                    self.expr(*payload);
                }
            }
            ExprKind::Instance { name, arguments } => {
                self.push("instance", span);
                self.name(name);
                self.types(arguments);
            }
            ExprKind::Record { name, fields } => {
                self.record(span, name, fields);
            }
            ExprKind::Call {
                callee, arguments, ..
            } => self.call(span, *callee, arguments),
            ExprKind::Field { value, .. } => {
                self.push("field", span);
                self.expr(*value);
            }
            ExprKind::Not { value, .. } => {
                self.push("not", span);
                self.expr(*value);
            }
            ExprKind::Binary {
                operator,
                left,
                right,
                ..
            } => self.operator("binary", *operator, &[*left, *right]),
            ExprKind::Pipe {
                operator,
                left,
                right,
                ..
            } => self.operator("pipe", *operator, &[*left, *right]),
            ExprKind::Bind {
                pattern,
                annotation,
                value,
                ..
            } => {
                self.push("binding", span);
                self.pattern(*pattern);
                if let Some(annotation) = annotation {
                    self.ty(*annotation);
                }
                self.expr(*value);
            }
            ExprKind::With { key, value, body } => {
                self.push("with", span);
                self.name(key);
                self.expr(*value);
                self.expr(*body);
            }
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                self.push("if", span);
                self.expr(*condition);
                self.expr(*then_body);
                if let Some(else_body) = else_body {
                    self.expr(*else_body);
                }
            }
            ExprKind::Block(lines) => {
                self.push("block", span);
                self.exprs(lines);
            }
            ExprKind::Arms(arms) => {
                self.push("arms", span);
                self.arms(arms);
            }
        }
    }

    /// A binary operator or a pipe, compared by its operator's span.
    fn operator(
        &mut self,
        kind: &'static str,
        operator: token::Span,
        operands: &[ExprId],
    ) {
        self.push(kind, operator);
        self.exprs(operands);
    }

    fn record(
        &mut self,
        span: token::Span,
        name: &Name,
        fields: &[ast::FieldValue],
    ) {
        self.push("record", span);
        self.name(name);
        for field in fields {
            self.push("field_value", field.span);
            self.name(&field.name);
            let punned = self
                .module
                .expr(field.value)
                .is_some_and(|value| value.span == field.name.span);
            if !punned {
                self.expr(field.value);
            }
        }
    }

    fn call(
        &mut self,
        span: token::Span,
        callee: ExprId,
        arguments: &[ast::Argument],
    ) {
        self.push("call", span);
        self.expr(callee);
        for argument in arguments {
            match &argument.kind {
                ArgumentKind::Positional(value) => self.expr(*value),
                ArgumentKind::Flag { value, .. } => {
                    self.push("flag", argument.span);
                    if let Some(value) = value {
                        self.expr(*value);
                    }
                }
            }
        }
    }

    fn pattern(&mut self, id: PatternId) {
        let pattern = self.module.pattern(id).expect("a pattern");
        let span = pattern.span;
        match &pattern.kind {
            PatternKind::Wildcard => self.push("name", span),
            PatternKind::Name(name) => self.name(name),
            PatternKind::Literal(literal) => self.literal(literal, span),
            PatternKind::Constructor { name, payload } => {
                self.push("constructor_pattern", span);
                self.name(name);
                self.pattern(*payload);
            }
            PatternKind::Default { name, value } => {
                self.push("default_pattern", span);
                self.name(name);
                self.expr(*value);
            }
            PatternKind::Group(inner) => {
                self.push("group_pattern", span);
                self.pattern(*inner);
            }
            PatternKind::Tuple(parts) => {
                self.push("tuple_pattern", span);
                self.patterns(parts);
            }
            PatternKind::List(elements) => {
                self.push("list_pattern", span);
                self.patterns(elements);
            }
            PatternKind::Outcome { payload, .. } => {
                self.push("outcome_pattern", span);
                if let Some(payload) = payload {
                    self.pattern(*payload);
                }
            }
            PatternKind::Record { name, fields, rest } => {
                self.push("record_pattern", span);
                self.name(name);
                for field in fields {
                    self.push("pattern_field", field.span);
                    self.name(&field.name);
                    if let Some(inner) = field.pattern {
                        self.pattern(inner);
                    }
                }
                if let Some(rest) = rest {
                    self.push("rest_pattern", *rest);
                }
            }
        }
    }

    fn ty(&mut self, id: TypeId) {
        let ty = self.module.ty(id).expect("a type");
        let span = ty.span;
        match &ty.kind {
            TypeKind::Unit => self.push("unit_type", span),
            TypeKind::Named { name, arguments } => {
                self.push("named_type", span);
                self.name(name);
                self.types(arguments);
            }
            TypeKind::Array { element, length } => {
                self.push("array_type", span);
                self.ty(*element);
                self.ty(*length);
            }
            TypeKind::Number(_) => self.push("integer", span),
            TypeKind::Sum(parts) => {
                self.push("number_sum", span);
                self.types(parts);
            }
            TypeKind::Tuple(parts) => {
                self.push("tuple_type", span);
                self.types(parts);
            }
            TypeKind::Both(parts) => {
                self.push("both_type", span);
                self.types(parts);
            }
            TypeKind::Either(parts) => {
                self.push("either_type", span);
                self.types(parts);
            }
            TypeKind::Not(inner) => {
                self.push("not_type", span);
                self.ty(*inner);
            }
            TypeKind::Function { parameter, result } => {
                self.push("function_type", span);
                self.ty(*parameter);
                self.ty(*result);
            }
            TypeKind::Qualified { constraints, ty } => {
                self.push("qualified_type", span);
                for constraint in constraints {
                    self.push("constraint", constraint.span);
                    match &constraint.kind {
                        ast::ConstraintKind::Named { class, variable } => {
                            self.ty(*class);
                            self.name(variable);
                        }
                        ast::ConstraintKind::Member { member, ty } => {
                            self.name(member);
                            self.ty(*ty);
                        }
                    }
                }
                self.ty(*ty);
            }
            TypeKind::Labeled { name, ty, default } => {
                self.push("labeled_type", span);
                self.name(name);
                self.ty(*ty);
                if let Some(default) = default {
                    self.expr(*default);
                }
            }
        }
    }

    fn field(&mut self, field: &ast::Field) {
        self.push("field_declaration", field.span);
        self.name(&field.name);
        self.ty(field.ty);
        if let Some(default) = field.default {
            self.expr(default);
        }
    }

    fn import_names(&mut self, names: &[ast::ImportName]) {
        let mut written = Vec::new();
        for import in names {
            let mut path: Option<Name> = None;
            for (segment, span) in import.segments.iter().zip(&import.parts) {
                if let Some(name) =
                    path.as_mut().filter(|name| name.span.end + 1 == span.start)
                {
                    name.segments.push(segment.clone());
                    name.span.end = span.end;
                } else {
                    written.extend(path.take());
                    path = Some(Name {
                        segments: vec![segment.clone()],
                        span: *span,
                    });
                }
            }
            written.extend(path);
            written.extend(import.alias.clone());
        }
        written.sort_by_key(|name| (name.span.start, name.span.end));
        written.dedup_by_key(|name| (name.span.start, name.span.end));
        for name in written {
            self.name(&name);
        }
    }

    fn entry(&mut self, entry: &Entry) {
        let item = match entry {
            Entry::Line(line) => return self.expr(*line),
            Entry::Item(item) => item,
        };
        match &item.kind {
            ItemKind::Use { names, .. } => {
                self.push("import", item.span);
                self.import_names(names);
            }
            ItemKind::Type {
                resource: _,
                name,
                parameters,
                base,
                members,
                limits,
            } => {
                self.push("type_item", item.span);
                self.name(name);
                for parameter in parameters {
                    self.push("type_parameter", parameter.span);
                    self.name(&parameter.name);
                    if let Some(bound) = parameter.bound {
                        self.ty(bound);
                    }
                    if let Some(default) = parameter.default {
                        self.ty(default);
                    }
                }
                if let Some(base) = base {
                    self.ty(*base);
                }
                for member in members.iter().flatten() {
                    match member {
                        Member::Field(field) => self.field(field),
                        Member::Constructor {
                            name, fields, span, ..
                        } => {
                            self.push("constructor", *span);
                            self.name(name);
                            self.fields(fields);
                        }
                    }
                }
                for limit in limits {
                    match limit {
                        Limit::Member { name, ty, span } => {
                            self.push("member_limit", *span);
                            self.name(name);
                            self.ty(*ty);
                        }
                        Limit::Test(test) => self.expr(*test),
                    }
                }
            }
            ItemKind::Impl {
                target,
                claim,
                members,
            } => {
                self.push("impl_item", item.span);
                self.ty(*target);
                if let Some(claim) = claim {
                    self.ty(*claim);
                }
                for member in members {
                    match member {
                        ImplMember::Named {
                            name,
                            annotation,
                            value,
                            span,
                            ..
                        } => {
                            self.push("impl_member", *span);
                            self.name(name);
                            if let Some(annotation) = annotation {
                                self.ty(*annotation);
                            }
                            if let Some(value) = value {
                                self.expr(*value);
                            }
                        }
                        ImplMember::Constructor { arm, .. } => self.arm(arm),
                    }
                }
            }
            ItemKind::Declare { name, ty } => {
                self.push("declaration", item.span);
                self.name(name);
                self.ty(*ty);
            }
        }
    }
}

/// The crate's nodes, or its first diagnostic's span when it rejects the
/// source.
pub fn expected(text: &str) -> Result<Vec<Node>, (usize, usize)> {
    let module = parse(lex(text)).map_err(|errors| {
        let first = errors.first().expect("a rejection has an error");
        (first.span.start, first.span.end)
    })?;
    let mut walk = Crate {
        module: &module,
        nodes: Vec::new(),
    };
    for entry in &module.entries {
        walk.entry(entry);
    }
    let mut nodes = walk.nodes;
    nodes.sort_unstable();
    Ok(nodes)
}
