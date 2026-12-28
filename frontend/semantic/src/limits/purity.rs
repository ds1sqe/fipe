//! Purity of expressions, tests and supplied bodies, including
//! the check for impure limit tests.
use super::phase::{first_argument, operator_member, type_head};
use super::{
    Error, ExprId, ExprKind, Frame, Limit, Module, Origin, Pass, Span, String,
    Target, Type, TypeReason,
};
use crate::ast::{ArgumentKind, Entry, ImplMember, ItemKind};
use crate::limits::meanings::{meaning, walked_members};
use alloc::format;
use alloc::vec::Vec;

impl Pass<'_> {
    pub(super) fn pure_expression(&self, id: ExprId) -> bool {
        if !self.form_purity(self.module, self.resolved, id, &mut Vec::new()) {
            return false;
        }
        let pure = |id: ExprId| self.typed.known[id.0].pure;
        match &self.module.expressions[id.0].kind {
            ExprKind::Name(_) | ExprKind::Instance { .. } => {
                self.pure_name(self.resolved.expr(id))
            }
            ExprKind::Call {
                callee, arguments, ..
            } => {
                (crate::resolve::timing(self.resolved.expr(*callee)).is_some()
                    || pure(*callee))
                    && arguments.iter().all(|a| match a.kind {
                        ArgumentKind::Positional(id)
                        | ArgumentKind::Flag {
                            value: Some(id), ..
                        } => pure(id),
                        ArgumentKind::Flag { value: None, .. } => true,
                    })
            }
            ExprKind::Binary {
                op, left, right, ..
            } => {
                pure(*left)
                    && pure(*right)
                    && self.pure_member_of(
                        operator_member(*op),
                        self.typed.expr(*left).and_then(type_head),
                        &mut Vec::new(),
                    )
            }
            ExprKind::Pipe { left, right, .. } => pure(*left) && pure(*right),
            ExprKind::Group(ids)
            | ExprKind::Block(ids)
            | ExprKind::List(ids)
            | ExprKind::Tuple(ids) => ids.iter().all(|id| pure(*id)),
            ExprKind::Bind { value, .. } | ExprKind::Not { value, .. } => {
                pure(*value)
            }
            ExprKind::Field { value, .. } => {
                pure(*value)
                    && self.field_chain_pure(self.module, id, &mut Vec::new())
            }
            ExprKind::Selector(name) => self.pure_member(
                name.segments
                    .last()
                    .map_or("", alloc::string::String::as_str),
                &mut Vec::new(),
            ),
            ExprKind::Arms(arms) => arms
                .iter()
                .all(|a| pure(a.body) && a.guard.is_none_or(pure)),
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                pure(*condition)
                    && pure(*then_body)
                    && else_body.is_none_or(pure)
            }
            ExprKind::Record { fields, .. } => {
                fields.iter().all(|f| pure(f.value))
            }
            ExprKind::Outcome { payload, .. } => payload.is_none_or(pure),
            ExprKind::With { .. } => false,
            _ => true,
        }
    }

    fn field_chain_pure(
        &self,
        module: &Module,
        id: ExprId,
        visited: &mut Vec<Target>,
    ) -> bool {
        if core::ptr::eq(module, self.module) {
            return self.field_chain_pure_in(self.typed, module, id, visited);
        }
        if let Some(line) = self.frame.and_then(|frame| {
            let index = frame
                .accepted
                .modules()
                .iter()
                .position(|m| core::ptr::eq(m.as_ref(), module))?;
            frame.lines().get(index)
        }) {
            return self.field_chain_pure_in(&line.typed, module, id, visited);
        }
        if let Some((stem, _)) = self
            .files
            .iter()
            .find(|(_, source)| core::ptr::eq(source, module))
        {
            return self.cache.files.borrow().get(stem).is_some_and(
                |checked| {
                    self.field_chain_pure_in(
                        &checked.typed,
                        module,
                        id,
                        visited,
                    )
                },
            );
        }
        false
    }

    fn field_chain_pure_in(
        &self,
        typed: &crate::typed::Typed,
        module: &Module,
        id: ExprId,
        visited: &mut Vec<Target>,
    ) -> bool {
        let expression = &module.expressions[id.0];
        let ExprKind::Field { field, .. } = &expression.kind else {
            return true;
        };
        let Some(steps) = typed
            .accesses
            .get(&(expression.span.start, expression.span.end))
        else {
            return false;
        };
        let steps_pure = steps.len() == field.segments.len()
            && steps.iter().zip(&field.segments).all(|(step, name)| {
                let operation = match &step.selected {
                    crate::typed::Selected::Field { .. } => true,
                    crate::typed::Selected::Value {
                        origin: Origin::Host(_) | Origin::Commands,
                        site,
                    } => {
                        let crate::typed::Selected::Value { origin, .. } =
                            &step.selected
                        else {
                            unreachable!()
                        };
                        self.checked_member_pure(typed, origin, *site)
                    }
                    _ => self.pure_member_of(
                        name,
                        type_head(&step.head),
                        visited,
                    ),
                };
                operation
                    && step.bound.as_ref().is_none_or(|bound| {
                        bound.defaults.iter().all(|(_, default)| {
                            self.recorded_default_pure(default, visited)
                        })
                    })
            });
        steps_pure
            && typed
                .bound
                .get(&(expression.span.start, expression.span.end))
                .filter(|bound| !bound.spots.is_empty())
                .is_none_or(|bound| {
                    bound.defaults.iter().all(|(_, default)| {
                        self.recorded_default_pure(default, visited)
                    })
                })
    }

    fn checked_member_pure(
        &self,
        typed: &crate::typed::Typed,
        origin: &Origin,
        site: Span,
    ) -> bool {
        let Some(module) = self.owner(origin) else {
            return false;
        };
        let Some(value) = module.entries.iter().find_map(|entry| {
            let Entry::Item(item) = entry else {
                return None;
            };
            let ItemKind::Impl { members, .. } = &item.kind else {
                return None;
            };
            members.iter().find_map(|member| match member {
                ImplMember::Named { name, value, .. } if name.span == site => {
                    *value
                }
                _ => None,
            })
        }) else {
            return false;
        };
        self.supplied_body_purity(typed, origin, value)
            .unwrap_or(false)
    }

    /// Only checked supplied bodies belong to the unit.
    pub(super) fn supplied_body_purity(
        &self,
        typed: &crate::typed::Typed,
        origin: &Origin,
        value: ExprId,
    ) -> Option<bool> {
        let earlier = self
            .frame
            .into_iter()
            .flat_map(Frame::lines)
            .flat_map(|line| &line.typed.constructors);
        typed
            .constructors
            .iter()
            .chain(&self.typed.constructors)
            .chain(earlier)
            .filter(|source| {
                source.home == *origin && source.roots.contains(&value)
            })
            .map(|source| {
                source.typed.known(value).is_some_and(|known| known.pure)
            })
            .reduce(|left, right| left && right)
    }

    fn recorded_default_pure(
        &self,
        default: &crate::typed::DefaultValue,
        visited: &mut Vec<Target>,
    ) -> bool {
        use crate::typed::DefaultValue;
        match default {
            DefaultValue::Expression(instance) => instance
                .typed
                .known(instance.value)
                .is_some_and(|known| known.pure),
            DefaultValue::Record { fields, .. } => {
                fields.iter().all(|(_, _, default)| {
                    self.recorded_default_pure(default, visited)
                })
            }
            DefaultValue::Array { element, .. } => {
                self.recorded_default_pure(element, visited)
            }
            DefaultValue::Type(ty) => {
                self.pure_member_of("default", type_head(ty), visited)
            }
            DefaultValue::Prepared { selected, ty, .. } => match &**selected {
                crate::typed::Selected::Field { .. } => true,
                crate::typed::Selected::Value {
                    origin: Origin::Host(_) | Origin::Commands,
                    site,
                } => {
                    let crate::typed::Selected::Value { origin, .. } =
                        &**selected
                    else {
                        unreachable!()
                    };
                    self.checked_member_pure(self.typed, origin, *site)
                }
                _ => self.pure_member_of("default", type_head(ty), visited),
            },
            DefaultValue::Declared { .. } => false,
        }
    }

    /// The purity of the Prelude word `name` at `id`: the rows of the
    /// members it performs, of the owner its signature there names, or
    /// every written row of them without one.
    fn walked_word_pure(
        &self,
        module: &Module,
        id: ExprId,
        name: &str,
        visited: &mut Vec<Target>,
    ) -> bool {
        let span = module.expressions[id.0].span;
        let signature = self.type_in(module, |typed| {
            typed.callee_types.get(&(span.start, span.end))
        });
        let owner = match (name, signature.as_ref()) {
            ("show", Some(Type::Function { parameter, .. })) => {
                Some(&**parameter)
            }
            ("sum", Some(Type::Function { result, .. })) => Some(&**result),
            ("read", Some(Type::Function { result, .. })) => {
                first_argument(result)
            }
            // concat performs the member of its second parameter.
            ("concat", Some(Type::Function { result, .. })) => {
                match &**result {
                    Type::Function { parameter, .. } => Some(&**parameter),
                    _ => None,
                }
            }
            // sort compares the result of its by function.
            ("sort", Some(Type::Function { parameter, .. })) => {
                match &**parameter {
                    Type::Function { result, .. } => Some(&**result),
                    _ => None,
                }
            }
            // count returns Vec<Count<a>>, even for a generic Items input.
            ("count", Some(Type::Function { result, .. })) => {
                first_argument(result).and_then(first_argument)
            }
            ("len", Some(Type::Function { parameter, .. })) => {
                if matches!(meaning(parameter), Type::Array { .. }) {
                    return true;
                }
                Some(&**parameter)
            }
            _ => None,
        };
        walked_members(name).iter().all(|(member, _)| {
            self.pure_member_of(member, owner.and_then(type_head), visited)
        })
    }

    fn form_purity(
        &self,
        module: &Module,
        resolved: &crate::resolve::Resolved,
        id: ExprId,
        visited: &mut Vec<Target>,
    ) -> bool {
        if let Some(Target::Value {
            origin: Origin::Prelude,
            name,
        }) = resolved.expr(id)
        {
            // A word performing members is judged where its name is, so a
            // call, a pipe and the bare value handed to a higher-order
            // function (`map show`) all meet the rows it enters.
            if !walked_members(name).is_empty() {
                return self.walked_word_pure(module, id, name, visited);
            }
        }
        let output_type = self.expression_type(module, id);
        let mut output = output_type.as_ref();
        let input_type = super::first_input(module, id)
            .and_then(|input| self.expression_type(module, input));
        let input = input_type.as_ref();
        let members: &[&str] = match &module.expressions[id.0].kind {
            ExprKind::Literal(_) => &["literal"],
            ExprKind::List(_)
                if !matches!(output, Some(super::Type::Array { .. })) =>
            {
                &["sequence"]
            }
            ExprKind::Call { .. }
            | ExprKind::Pipe {
                op: crate::ast::PipeOp::Plain,
                ..
            } => {
                match super::call_head(module, id)
                    .and_then(|head| resolved.expr(head))
                {
                    Some(Target::Value {
                        origin: Origin::Prelude,
                        name,
                    }) => match name.as_str() {
                        "sum" => &["add", "zero"],
                        "show" => {
                            output = input;
                            &["show"]
                        }
                        "to" => &["from"],
                        "try" | "read" => {
                            if let Some(crate::types::Type::Named {
                                arguments,
                                ..
                            }) = output
                            {
                                output = arguments.first();
                            }
                            if name == "try" {
                                &["try_from"]
                            } else {
                                &["read"]
                            }
                        }
                        _ => &[],
                    },
                    _ => &[],
                }
            }
            _ => &[],
        };
        members.iter().all(|member| {
            self.pure_member_of(member, output.and_then(type_head), visited)
        })
    }

    fn pure_name(&self, target: Option<&Target>) -> bool {
        self.pure_target(target, &mut Vec::new())
    }

    pub(super) fn check_purity(&mut self) {
        for entry in &self.module.entries {
            let Entry::Item(item) = entry else {
                continue;
            };
            let ItemKind::Type { limits, .. } = &item.kind else {
                continue;
            };
            for limit in limits {
                let Limit::Test(id) = limit else {
                    continue;
                };
                if self.typed.expr(*id).is_some() && !self.pure_test(*id) {
                    self.errors.push(Error {
                        span: self.module.expressions[id.0].span,
                        reason: TypeReason::Limit {
                            message: String::from("a limit test must be pure"),
                        },
                    });
                }
            }
        }
    }

    pub(super) fn pure_test(&self, id: ExprId) -> bool {
        self.pure_tree(self.module, self.resolved, id, &mut Vec::new())
    }

    pub(super) fn pure_tree(
        &self,
        module: &Module,
        resolved: &crate::resolve::Resolved,
        id: ExprId,
        visited: &mut Vec<Target>,
    ) -> bool {
        self.pure_region(
            module,
            resolved,
            module.expressions[id.0].span,
            id,
            visited,
        )
    }

    pub(super) fn pure_region(
        &self,
        module: &Module,
        resolved: &crate::resolve::Resolved,
        span: Span,
        id: ExprId,
        visited: &mut Vec<Target>,
    ) -> bool {
        let start = module.expressions[..=id.0]
            .partition_point(|e| e.span.end <= span.start);
        (start..=id.0).all(|index| {
            let expression = &module.expressions[index];
            if expression.span.start < span.start
                || expression.span.end > span.end
            {
                return true;
            }
            let pure = resolved.expr(ExprId(index)).is_none_or(|target| {
                self.pure_scoped(module, resolved, target, visited)
            });
            pure && self.form_purity(module, resolved, ExprId(index), visited)
                && (!matches!(expression.kind, ExprKind::Field { .. })
                    || self.field_chain_pure(module, ExprId(index), visited))
                && if let ExprKind::Binary { op, left, .. } = expression.kind {
                    let ty = self.expression_type(module, left);
                    self.pure_member_of(
                        operator_member(op),
                        ty.as_ref().and_then(type_head),
                        visited,
                    )
                } else {
                    true
                }
        })
    }

    fn expression_type(
        &self,
        module: &Module,
        id: ExprId,
    ) -> Option<super::Type> {
        self.type_in(module, |typed| typed.expr(id))
    }

    fn type_in(
        &self,
        module: &Module,
        get: impl FnOnce(&crate::typed::Typed) -> Option<&Type>,
    ) -> Option<Type> {
        if core::ptr::eq(module, self.module) {
            return get(self.typed).cloned();
        }
        if let Some((index, line)) = self.frame.and_then(|f| {
            let index = f
                .accepted
                .modules()
                .iter()
                .position(|m| core::ptr::eq(m.as_ref(), module))?;
            Some((index, f.lines().get(index)?))
        }) {
            return get(&line.typed).map(|ty| ty.rehome(&Origin::Line(index)));
        }
        let (stem, _) =
            self.files.iter().find(|(_, m)| core::ptr::eq(m, module))?;
        get(&self.cache.files.borrow().get(stem)?.typed)
            .map(|ty| ty.rehome(&Origin::File(stem.clone())))
    }

    fn pure_scoped(
        &self,
        module: &Module,
        resolved: &crate::resolve::Resolved,
        target: &Target,
        visited: &mut Vec<Target>,
    ) -> bool {
        if core::ptr::eq(module, self.module) {
            return self.pure_target(Some(target), visited);
        }
        let origin = self
            .files
            .iter()
            .find(|(_, m)| core::ptr::eq(m, module))
            .map(|(n, _)| Origin::File(n.clone()))
            .or_else(|| {
                self.frame
                    .and_then(|f| {
                        f.accepted
                            .modules()
                            .iter()
                            .position(|m| core::ptr::eq(m.as_ref(), module))
                    })
                    .map(Origin::Line)
            })
            .unwrap_or(Origin::This);
        match target {
            Target::Value {
                origin: Origin::This,
                name,
            } => self.pure_target(
                Some(&Target::Value {
                    origin,
                    name: name.clone(),
                }),
                visited,
            ),
            Target::Local { site } => {
                if let Some(value) = self.bindings_of(module).site(*site) {
                    let key = Target::Value {
                        origin,
                        name: format!("@{}:{}", site.start, site.end),
                    };
                    if visited.contains(&key) {
                        return true;
                    }
                    visited.push(key);
                    self.pure_tree(module, resolved, value, visited)
                } else if matches!(origin, Origin::Line(_)) {
                    self.pure_target(Some(target), visited)
                } else {
                    true
                }
            }
            Target::Members { head, members } => {
                self.pure_scoped(module, resolved, head, visited)
                    && members.iter().all(|m| self.pure_member(m, visited))
            }
            _ => self.pure_target(Some(target), visited),
        }
    }
}
