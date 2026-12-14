//! Lexical traversal of items, expressions, patterns and types.
use super::{
    bindings, bytes, last, named, scope::test_chain, Position, Reason,
    Resolver, Space, Target, Unchecked,
};
use crate::ast::{
    Arm, Entry, ExprId, ExprKind, ImplMember, ItemKind, Limit, Literal, Member,
    Name, PatternId, PatternKind, TypeId, TypeKind, TypeParameter,
};
use alloc::{string::String, vec, vec::Vec};

impl<'a> Resolver<'a> {
    // ---- the walk ---------------------------------------------------

    pub(super) fn walk(&mut self) {
        self.scopes.push(Vec::new());
        for entry in &self.module.entries {
            match entry {
                Entry::Item(item) => match &item.kind {
                    ItemKind::Use { names, .. } => {
                        for name in names {
                            self.import(name, item.public);
                        }
                    }
                    ItemKind::Declare { .. } => {
                        self.documentation(item.doc.as_ref());
                    }
                    ItemKind::Type {
                        resource: _,
                        name,
                        parameters,
                        members,
                        base,
                        limits,
                    } => {
                        self.walk_type(
                            name,
                            parameters,
                            members.as_deref().unwrap_or(&[]),
                            *base,
                            limits,
                            item.doc.as_ref(),
                        );
                    }
                    ItemKind::Impl {
                        target,
                        claim,
                        members,
                    } => {
                        self.walk_impl(
                            *target,
                            *claim,
                            members,
                            false,
                            item.doc.as_ref(),
                        );
                    }
                },
                Entry::Line(id) => self.line(*id),
            }
        }
        if let Some(text) = self.module.doc.as_ref() {
            self.documentation_body(text);
        }
        self.top = self.scopes.pop().unwrap_or_default();
    }

    fn walk_type(
        &mut self,
        name: &Name,
        parameters: &[TypeParameter],
        members: &[Member],
        base: Option<TypeId>,
        limits: &[Limit],
        doc: Option<&crate::documentation::Text>,
    ) {
        self.self_type = Some(last(name));
        self.parameters = parameters.iter().map(|p| last(&p.name)).collect();
        self.documentation(doc);
        for parameter in parameters {
            if let Some(bound) = parameter.bound {
                self.ty(bound);
            }
            if let Some(default) = parameter.default {
                self.ty(default);
            }
        }
        if let Some(base) = base {
            match &self.module.types[base.0].kind {
                TypeKind::Both(parts) => {
                    for part in parts {
                        self.ty(*part);
                    }
                }
                _ => self.ty(base),
            }
        }
        for limit in limits {
            match limit {
                Limit::Member { ty, .. } => {
                    self.ty(*ty);
                }
                Limit::Test(id) => {
                    self.scopes.push(vec![(
                        String::from("self"),
                        Target::Local { site: name.span },
                    )]);
                    self.expr(*id, Position::Other);
                    self.scopes.pop();
                }
            }
        }
        self.walk_type_members(members);
        self.self_type = None;
        self.parameters.clear();
    }

    fn walk_type_members(&mut self, members: &[Member]) {
        let mut fields = Vec::new();
        for member in members {
            match member {
                Member::Field(field) => self.walk_field(field, &mut fields),
                // A constructor's defaults see its own earlier fields
                // only.
                Member::Constructor {
                    fields: payload,
                    doc,
                    ..
                } => {
                    self.documentation(doc.as_ref());
                    let mut earlier = Vec::new();
                    for field in payload {
                        self.walk_field(field, &mut earlier);
                    }
                }
            }
        }
    }

    /// One field: its default sees `earlier`, which it then joins.
    fn walk_field(
        &mut self,
        field: &crate::ast::Field,
        earlier: &mut Vec<(String, Target)>,
    ) {
        self.documentation(field.doc.as_ref());
        self.ty(field.ty);
        if let Some(default) = field.default {
            self.scopes.push(earlier.clone());
            self.default_expression(default);
            self.scopes.pop();
        }
        earlier.push((
            last(&field.name),
            Target::Local {
                site: field.name.span,
            },
        ));
    }

    pub(super) fn structural_parameters(&mut self, target: TypeId) {
        let TypeKind::Array { element, length } =
            &self.module.types[target.0].kind
        else {
            return;
        };
        self.structural_self = true;
        self.parameters.clear();
        for id in [element, length] {
            if let TypeKind::Named { name, arguments } =
                &self.module.types[id.0].kind
            {
                if arguments.is_empty() && name.segments.len() == 1 {
                    self.parameters.push(last(name));
                }
            }
        }
    }

    pub(super) fn walk_impl(
        &mut self,
        target: TypeId,
        claim: Option<TypeId>,
        members: &[ImplMember],
        declared_signatures: bool,
        doc: Option<&crate::documentation::Text>,
    ) {
        if let TypeKind::Named { arguments, .. } =
            &self.module.types[target.0].kind
        {
            self.parameters = arguments
                .iter()
                .filter_map(|id| match &self.module.types[id.0].kind {
                    TypeKind::Named { name, arguments }
                        if arguments.is_empty() && name.segments.len() == 1 =>
                    {
                        Some(last(name))
                    }
                    _ => None,
                })
                .collect();
        }
        self.ty(target);
        self.self_type = named(self.module, target);
        self.documentation(doc);
        if let Some(claim) = claim {
            self.ty(claim);
        }
        for member in members {
            match member {
                ImplMember::Named {
                    name,
                    annotation,
                    value,
                    doc,
                    ..
                } => {
                    self.documentation(doc.as_ref());
                    if let Some(annotation) = annotation {
                        if declared_signatures {
                            self.declared_signature(*annotation);
                        } else {
                            self.ty(*annotation);
                        }
                    }
                    match value {
                        Some(value) => {
                            self.expr(*value, Position::Other);
                        }
                        None => self.error(name.span, Reason::DeclarationForm),
                    }
                }
                ImplMember::Constructor { arm, doc } => {
                    self.documentation(doc.as_ref());
                    self.arm(arm);
                }
            }
        }
        self.self_type = None;
        self.parameters.clear();
    }

    /// A line of a file, block or group: a binding is visible after it.
    fn line(&mut self, id: ExprId) {
        let ExprKind::Bind {
            pattern,
            annotation,
            value,
            doc,
            ..
        } = &self.module.expressions[id.0].kind
        else {
            self.expr(id, Position::Other);
            return;
        };
        if let Some(annotation) = annotation {
            self.ty(*annotation);
        }
        // An arm binding's own name is in scope in its arms.
        let recursive = self.recursive(*pattern, *value);
        if let Some(name) = recursive {
            self.local(name);
        }
        self.arms_of(recursive, *value);
        match &self.module.patterns[pattern.0].kind {
            // `Nothing = e` is a binding pattern on a constructor;
            // another uppercase name is a binding against the case rule.
            PatternKind::Name(name)
                if name.is_uppercase()
                    && !matches!(
                        self.lookup_value(&name.segments[0]),
                        Some(Target::Constructor { .. })
                    ) =>
            {
                self.error(name.span, Reason::CaseRule { uppercase: false });
            }
            _ if recursive.is_some() => {}
            _ => self.bind(*pattern),
        }
        self.documentation(doc.as_ref());
    }

    /// The name of a binding `name = arms`, which its arms may call.
    fn recursive(&self, pattern: PatternId, value: ExprId) -> Option<&'a Name> {
        let module = self.module;
        match (
            &module.patterns[pattern.0].kind,
            &module.expressions[value.0].kind,
        ) {
            (PatternKind::Name(name), ExprKind::Arms(_))
                if !name.is_uppercase() =>
            {
                Some(name)
            }
            _ => None,
        }
    }

    pub(super) fn expr(&mut self, id: ExprId, position: Position) {
        let expr = &self.module.expressions[id.0];
        match &expr.kind {
            ExprKind::Literal(Literal::Affixed(affixed))
                if bytes(affixed).is_none() =>
            {
                self.unchecked(expr.span, Unchecked::Affix);
            }
            ExprKind::Literal(_)
            | ExprKind::Word(_)
            | ExprKind::Path(_)
            | ExprKind::Selector(_) => {}
            ExprKind::Name(name) => {
                let target = self.value_name(name, position);
                self.resolved.expressions[id.0] = target;
            }
            ExprKind::Instance { name, arguments } => {
                let target = self.value_name(name, Position::Other);
                self.resolved.expressions[id.0] = target;
                for argument in arguments {
                    self.ty(*argument);
                }
            }
            ExprKind::Record { name, fields } => {
                let target = self.record_name(name);
                let names: Vec<_> = fields.iter().map(|f| &f.name).collect();
                self.fields(target.as_ref(), &names);
                self.resolved.expressions[id.0] = target;
                for field in fields {
                    self.expr(field.value, Position::Other);
                }
            }
            ExprKind::Call {
                callee, arguments, ..
            } => self.call(*callee, arguments),
            ExprKind::Field { value, .. } | ExprKind::Not { value, .. } => {
                self.expr(*value, Position::Other);
            }
            ExprKind::Group(lines) | ExprKind::Block(lines) => {
                self.scopes.push(Vec::new());
                for line in lines {
                    self.line(*line);
                }
                self.scopes.pop();
            }
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                for item in items {
                    self.expr(*item, Position::Other);
                }
            }
            ExprKind::Outcome { payload, .. } => {
                if let Some(payload) = payload {
                    self.expr(*payload, Position::Other);
                }
            }
            ExprKind::Binary { .. } | ExprKind::Pipe { .. } => self.chain(id),
            ExprKind::Bind {
                pattern,
                annotation,
                value,
                doc,
                ..
            } => {
                self.inner_binding(*pattern, *annotation, *value, doc.as_ref());
            }
            ExprKind::With { value, body, .. } => {
                self.expr(*value, Position::Other);
                self.expr(*body, Position::Other);
            }
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                self.expr(*condition, Position::Other);
                self.expr(*then_body, Position::Other);
                if let Some(else_body) = else_body {
                    self.expr(*else_body, Position::Other);
                }
            }
            ExprKind::Arms(arms) => {
                for arm in arms {
                    self.arm(arm);
                }
            }
        }
    }

    /// A flat chain nests to the left: walk its spine without a frame
    /// per operator, in source order.
    fn chain(&mut self, id: ExprId) {
        let mut rights = Vec::new();
        let mut node = id;
        while let ExprKind::Binary { left, right, .. }
        | ExprKind::Pipe { left, right, .. } =
            &self.module.expressions[node.0].kind
        {
            rights.push(*right);
            node = *left;
        }
        self.expr(node, Position::Other);
        for right in rights.into_iter().rev() {
            self.expr(right, Position::Other);
        }
    }

    /// A binding as an arm body or a `with` body binds nothing visible
    /// after it; an arm binding still sees itself.
    fn inner_binding(
        &mut self,
        pattern: PatternId,
        annotation: Option<TypeId>,
        value: ExprId,
        doc: Option<&crate::documentation::Text>,
    ) {
        if let Some(annotation) = annotation {
            self.ty(annotation);
        }
        self.scopes.push(Vec::new());
        let recursive = self.recursive(pattern, value);
        if let Some(name) = recursive {
            self.local(name);
        }
        self.arms_of(recursive, value);
        if recursive.is_none() {
            self.bind(pattern);
        }
        self.documentation(doc);
        self.scopes.pop();
    }

    /// The value of a binding; an arm binding's arms know their binding
    /// while their heads are bound.
    fn arms_of(&mut self, recursive: Option<&'a Name>, value: ExprId) {
        let outer = self.declaring;
        self.declaring = recursive.map(|name| name.span);
        self.expr(value, Position::Other);
        self.declaring = outer;
    }

    /// A callee stands in value position; an argument may be text.
    fn call(&mut self, callee: ExprId, arguments: &[crate::ast::Argument]) {
        self.expr(callee, Position::Other);
        // A derived constructor called from outside its module has only
        // the public fields as spots.
        let shape = self.resolved.expressions[callee.0]
            .as_ref()
            .filter(|t| matches!(t, Target::Constructor { .. }))
            .and_then(|t| self.shape(t))
            .filter(|shape| shape.foreign && !shape.written);
        let public = shape
            .as_ref()
            .map_or(usize::MAX, |s| s.fields.iter().filter(|f| f.1).count());
        let private_flag = arguments.iter().any(|argument| matches!(&argument.kind, crate::ast::ArgumentKind::Flag { name, .. } if shape.as_ref().is_some_and(|s| s.fields.iter().any(|f| f.0 == *name && !f.1))));
        let mut positional = 0;
        for argument in arguments {
            match &argument.kind {
                crate::ast::ArgumentKind::Positional(value) => {
                    self.expr(*value, Position::Argument);
                    if positional == public && !private_flag {
                        let field = shape.as_ref().and_then(|s| {
                            s.fields.iter().find(|f| !f.1).map(|f| f.0.clone())
                        });
                        if let Some(field) = field {
                            self.error(
                                argument.span,
                                Reason::PrivateField { field },
                            );
                        }
                    }
                    positional += 1;
                }
                crate::ast::ArgumentKind::Flag { name, value } => {
                    if let Some(value) = value {
                        self.expr(*value, Position::Argument);
                    }
                    let private = shape.as_ref().is_some_and(|s| {
                        s.fields.iter().any(|f| f.0 == *name && !f.1)
                    });
                    if private {
                        self.error(
                            argument.span,
                            Reason::PrivateField {
                                field: name.clone(),
                            },
                        );
                    }
                }
            }
        }
    }

    /// The fields a record form names must exist and, outside the
    /// type's module, be public.
    fn fields(&mut self, target: Option<&Target>, names: &[&Name]) {
        let Some(shape) = target.and_then(|t| self.shape(t)) else {
            return;
        };
        for name in names {
            let text = last(name);
            match shape.fields.iter().find(|f| f.0 == text) {
                None => self.error(name.span, Reason::UnknownField),
                Some((_, false)) if shape.foreign => {
                    self.error(name.span, Reason::PrivateField { field: text });
                }
                Some(_) => {}
            }
        }
    }

    /// A head binds its parameters in order; a default sees the earlier
    /// ones; the guard and body see them all.
    fn arm(&mut self, arm: &Arm) {
        for documentation in &arm.documentation {
            self.documentation_body(&documentation.text);
        }
        self.scopes.push(Vec::new());
        for pattern in &arm.patterns {
            self.bind(*pattern);
        }
        // The body may name its binding; a default of a function written
        // in it belongs to that function.
        let declaring = self.declaring.take();
        if let Some(guard) = arm.guard {
            self.expr(guard, Position::Other);
        }
        self.expr(arm.body, Position::Other);
        self.declaring = declaring;
        self.scopes.pop();
    }

    /// Bind a pattern's names in the innermost scope; constructor and
    /// type names in it resolve.
    fn bind(&mut self, id: PatternId) {
        let module = self.module;
        bindings::walk(module, id, &mut |site| match site {
            bindings::Site::Shorthand(name) => self.local(name),
            bindings::Site::Pattern(id) => self.bind_node(id),
        });
    }

    fn bind_node(&mut self, id: PatternId) {
        let pattern = &self.module.patterns[id.0];
        match &pattern.kind {
            PatternKind::Literal(Literal::Affixed(affixed))
                if bytes(affixed).is_none() =>
            {
                self.unchecked(pattern.span, Unchecked::Affix);
            }
            PatternKind::Name(name) => {
                if name.is_uppercase() {
                    let target = self.value_name(name, Position::Other);
                    self.resolved.patterns[id.0] = target;
                } else {
                    self.local(name);
                }
            }
            PatternKind::Constructor { name, .. } => {
                if self.gate(name) {
                    let target = self.lookup_type(&name.segments[0]);
                    self.reference_name(name, Space::Type);
                    self.resolved.patterns[id.0] = target;
                } else {
                    let target = self.value_name(name, Position::Other);
                    self.resolved.patterns[id.0] = target;
                }
            }
            PatternKind::Default { name, value } => {
                self.default_expression(*value);
                self.local(name);
            }
            PatternKind::Record { name, fields, .. } => {
                let target = self.record_name(name);
                let names: Vec<_> = fields.iter().map(|f| &f.name).collect();
                self.fields(target.as_ref(), &names);
                self.resolved.patterns[id.0] = target;
            }
            _ => {}
        }
    }

    pub(super) fn base_gate(&self, id: TypeId) -> bool {
        match &self.module.types[id.0].kind {
            TypeKind::Named { name, .. } => {
                let Some(Target::Type { origin, name }) =
                    self.lookup_type(&last(name))
                else {
                    return false;
                };
                self.owner(&origin).is_some_and(|(module, _)| {
                    test_chain(
                        module,
                        &self.declarations.prelude.module,
                        &name,
                        0,
                    )
                })
            }
            TypeKind::Both(parts) | TypeKind::Either(parts) => {
                parts.iter().any(|p| self.base_gate(*p))
            }
            TypeKind::Not(inner) => self.base_gate(*inner),
            _ => false,
        }
    }

    /// A pattern head that names a type and no value: a gate.
    fn gate(&self, name: &Name) -> bool {
        let [first] = name.segments.as_slice() else {
            return false;
        };
        (self.lookup_value(first).is_none()
            || matches!(self.lookup_value(first), Some(Target::Type { .. })))
            && self.lookup_type(first).is_some()
    }

    fn local(&mut self, name: &Name) {
        let target = Target::Local { site: name.span };
        if let Some(scope) = self.scopes.last_mut() {
            scope.push((last(name), target));
        }
    }

    pub(super) fn ty(&mut self, id: TypeId) {
        let ty = &self.module.types[id.0];
        match &ty.kind {
            TypeKind::Unit => {}
            TypeKind::Named { name, arguments } => {
                let target = self.type_name(name);
                self.resolved.types[id.0] = target;
                for argument in arguments {
                    self.ty(*argument);
                }
            }
            TypeKind::Array { element, length } => {
                self.ty(*element);
                self.ty(*length);
            }
            TypeKind::Number(_) => (),
            TypeKind::Function { parameter, result } => {
                self.ty(*parameter);
                self.ty(*result);
            }
            TypeKind::Sum(parts)
            | TypeKind::Tuple(parts)
            | TypeKind::Both(parts)
            | TypeKind::Either(parts) => {
                for part in parts {
                    self.ty(*part);
                }
            }
            TypeKind::Not(inner) => {
                self.ty(*inner);
            }
            TypeKind::Qualified { constraints, ty } => {
                self.signature_constraints(constraints);
                self.ty(*ty);
            }
            TypeKind::Labeled { .. } => {
                self.error(ty.span, Reason::DeclarationForm);
            }
        }
    }
}

impl Resolver<'_> {
    fn default_expression(&mut self, value: ExprId) {
        let mut allowed: Vec<_> = self
            .scopes
            .first()
            .into_iter()
            .chain(self.scopes.last())
            .flat_map(|scope| scope.iter().map(|(_, target)| target.clone()))
            .collect();
        if let Some(frame) = self.frame_in {
            allowed.extend(frame.values.values().cloned());
        }
        self.expr(value, Position::Other);
        let span = self.module.expressions[value.0].span;
        let mut errors = Vec::new();
        for (id, target) in self.resolved.expressions() {
            let expression = &self.module.expressions[id.0];
            if expression.span.start < span.start
                || expression.span.end > span.end
            {
                continue;
            }
            let mut root = target;
            while let Target::Members { head, .. } = root {
                root = head;
            }
            let Target::Local { site } = root else {
                continue;
            };
            let own = self.declaring == Some(*site);
            if !own
                && (allowed.contains(root)
                    || (span.start <= site.start && site.end <= span.end))
            {
                continue;
            }
            let mut name = expression.span;
            if let ExprKind::Name(written)
            | ExprKind::Instance { name: written, .. } = &expression.kind
            {
                if let Some(first) = written.segments.first() {
                    name.end = name.start + first.len();
                }
            }
            errors.push((name, own));
        }
        for (span, own) in errors {
            let reason = if own {
                Reason::SelfDefault
            } else {
                Reason::DefaultScope
            };
            self.error(span, reason);
        }
    }
}
