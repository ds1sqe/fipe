use super::{bool_op, Limit, Module, Origin, Pass, Type, TypeId, TypeKind};
use crate::ast::PipeOp;
use crate::typed::known::Known;
use alloc::string::String;
use alloc::vec::Vec;

impl Pass<'_> {
    pub(super) fn evaluate_type(
        &self,
        ty: &Type,
        known: &Known,
        depth: usize,
    ) -> Known {
        if depth > crate::parse::MAX_NESTING {
            return Known::default();
        }
        match ty {
            Type::Limited { name, .. } => {
                self.evaluate_type(name, known, depth + 1)
            }
            Type::Not(inner) => {
                let mut result = self.evaluate_type(inner, known, depth + 1);
                result.boolean = result.boolean.map(|b| !b);
                result
            }
            Type::Both(parts) | Type::Either(parts) => {
                let op = if matches!(ty, Type::Both(_)) {
                    PipeOp::And
                } else {
                    PipeOp::Or
                };
                parts.iter().fold(
                    Known {
                        boolean: Some(op == PipeOp::And),
                        ..Known::default()
                    },
                    |result, part| {
                        bool_op(
                            op,
                            &result,
                            &self.evaluate_type(part, known, depth + 1),
                        )
                    },
                )
            }
            Type::Named { .. } => self.evaluate_named_type(ty, known, depth),
            _ => Known {
                boolean: Some(true),
                ..Known::default()
            },
        }
    }
    fn evaluate_named_type(
        &self,
        ty: &Type,
        known: &Known,
        depth: usize,
    ) -> Known {
        let Type::Named { name, arguments } = ty else {
            unreachable!("named entry type")
        };
        if known.names.contains(name) {
            return Known {
                boolean: Some(true),
                ..Known::default()
            };
        }
        let Some((module, base, limits)) = self.declaration(name) else {
            return Known::default();
        };
        let meaning = module.entries.iter().any(|entry| {
            matches!(entry,
            crate::ast::Entry::Item(item) if matches!(&item.kind,
            crate::ast::ItemKind::Type { name: n, members: Some(_), .. }
            if n.segments.last() == Some(&name.name)))
        });
        let mut result = base.filter(|_| !meaning).map_or_else(
            || Known {
                boolean: if super::modifier(ty) {
                    Some(true)
                } else {
                    known.meaning.as_ref().map(|actual| actual == name).or_else(
                        || {
                            if known.boolean.is_some() {
                                Some(
                                    name.origin == Origin::Prelude
                                        && name.name == "Bool",
                                )
                            } else if known.range.is_some() {
                                Some(
                                    name.origin == Origin::Prelude
                                        && name.name == "Integer",
                                )
                            } else {
                                None
                            }
                        },
                    )
                },
                ..Known::default()
            },
            |base| {
                self.evaluate_type(
                    &self.instantiated_base(name, arguments, module, base),
                    known,
                    depth + 1,
                )
            },
        );
        for limit in limits {
            if let Limit::Test(id) = limit {
                result = bool_op(
                    PipeOp::And,
                    &result,
                    &self.test_value(module, &name.origin, *id, known),
                );
            }
        }
        result
    }

    pub(super) fn syntax_type(
        &self,
        module: &Module,
        origin: &Origin,
        id: TypeId,
    ) -> Type {
        self.syntax_bound(module, origin, id, &[])
    }
    pub(super) fn syntax_bound(
        &self,
        module: &Module,
        origin: &Origin,
        id: TypeId,
        bindings: &[(String, Type)],
    ) -> Type {
        if let TypeKind::Named { name, arguments } = &module.types[id.0].kind {
            if arguments.is_empty() && name.segments.len() == 1 {
                if let Some((_, ty)) = bindings
                    .iter()
                    .find(|(n, _)| name.segments.last() == Some(n))
                {
                    return ty.clone();
                }
            }
        }
        match &module.types[id.0].kind {
            TypeKind::Named { name, arguments }
                if arguments.is_empty()
                    && self.type_name(module, origin, id).is_none() =>
            {
                Type::Rigid(name.segments.last().cloned().unwrap_or_default())
            }
            TypeKind::Tuple(parts) => Type::Tuple(
                parts
                    .iter()
                    .map(|p| self.syntax_bound(module, origin, *p, bindings))
                    .collect(),
            ),
            TypeKind::Both(parts) => Type::Both(
                parts
                    .iter()
                    .map(|p| self.syntax_bound(module, origin, *p, bindings))
                    .collect(),
            ),
            TypeKind::Either(parts) => Type::Either(
                parts
                    .iter()
                    .map(|p| self.syntax_bound(module, origin, *p, bindings))
                    .collect(),
            ),
            TypeKind::Not(inner) => Type::Not(alloc::boxed::Box::new(
                self.syntax_bound(module, origin, *inner, bindings),
            )),
            TypeKind::Number(n) => Type::Number(n.clone()),
            TypeKind::Sum(parts) => Type::sum(
                parts
                    .iter()
                    .map(|p| self.syntax_bound(module, origin, *p, bindings))
                    .collect(),
            ),
            TypeKind::Array { element, length } => Type::Array {
                element: alloc::boxed::Box::new(
                    self.syntax_bound(module, origin, *element, bindings),
                ),
                length: alloc::boxed::Box::new(
                    self.syntax_bound(module, origin, *length, bindings),
                ),
            },
            TypeKind::Function { parameter, result } => Type::function(
                self.syntax_bound(module, origin, *parameter, bindings),
                self.syntax_bound(module, origin, *result, bindings),
            ),
            _ => {
                self.type_name(module, origin, id)
                    .map_or(Type::Unit, |name| Type::Named {
                        name,
                        arguments: if let TypeKind::Named {
                            arguments, ..
                        } = &module.types[id.0].kind
                        {
                            arguments
                                .iter()
                                .map(|id| {
                                    self.syntax_bound(
                                        module, origin, *id, bindings,
                                    )
                                })
                                .collect()
                        } else {
                            Vec::new()
                        },
                    })
            }
        }
    }
}
