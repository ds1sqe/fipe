//! Calls: a call's slots, supplies and defaults, and the node its selected
//! callee lowers to, with the declarations and arities a selection reads.
mod dispatch;

use super::{
    hir, home_origin, owner, Index, Origin, Scope, Source, String, Type,
    TypeName, Vec,
};
use crate::typed::contract::host::IndexedTarget;

impl Index {
    pub(super) fn call(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        span: crate::token::Span,
        callee: usize,
        bound: &crate::typed::Bound,
        receiver: Option<usize>,
    ) -> hir::Kind {
        let callee = self.constructor_call(source, span, callee, bound);
        let slots: Vec<_> = bound
            .spots
            .iter()
            .map(|(_, ty)| {
                let ty = self.source_ty(source, ty);
                self.store.push_slot(hir::Slot {
                    ty,
                    parameters: Vec::new(),
                    hidden: Vec::new(),
                    definition: None,
                    name: None,
                })
            })
            .collect();
        let supplies = bound
            .supplies
            .iter()
            .map(|(spot, supply)| {
                let value = match supply {
                    crate::typed::Supply::Expression(id)
                    | crate::typed::Supply::Element(id) => {
                        scope.expression(*id)
                    }
                    crate::typed::Supply::Head(site) => receiver
                        .or_else(|| scope.receivers.borrow().get(site).copied())
                        .unwrap_or_else(|| {
                            panic!(
                                "receiver {site:?} at {span:?} in {:?}",
                                source.home
                            )
                        }),
                    crate::typed::Supply::Pipe(site) => {
                        self.pipe_supply(source, scope, span, *site)
                    }
                    crate::typed::Supply::Flag(site) => {
                        let meaning = self.meaning(
                            &source.home,
                            &TypeName {
                                origin: Origin::Prelude,
                                name: String::from("Bool"),
                            },
                        );
                        let constructor =
                            self.constructor_index(meaning, "True");
                        self.source_node(
                            source,
                            *site,
                            &Type::named(Origin::Prelude, "Bool", Vec::new()),
                            hir::Kind::Construct {
                                meaning,
                                constructor,
                                fields: Vec::new(),
                            },
                        )
                    }
                };
                hir::Supply {
                    spot: *spot,
                    value,
                    element: matches!(supply, crate::typed::Supply::Element(_)),
                }
            })
            .collect();
        let defaults = self.defaults(source, bound, &slots, span);
        let call = hir::Kind::Call {
            callee,
            slots,
            supplies,
            defaults,
            open: bound.open.clone(),
        };
        if bound.applied.is_empty() {
            return call;
        }
        let operator_result = source.module.expressions.iter().any(|expression| {
            matches!(expression.kind, crate::ast::ExprKind::Binary { operator, .. } | crate::ast::ExprKind::Pipe { operator, .. } | crate::ast::ExprKind::Not { operator, .. } if operator == span)
        }).then(|| {
            let mut ty = &source.typed.callee_types[&(span.start, span.end)];
            for _ in &bound.spots {
                let Type::Function { result, .. } = ty else { unreachable!("checked formal protocol") };
                ty = result;
            }
            ty.clone()
        });
        self.applied(
            source,
            scope,
            span,
            call,
            &bound.applied,
            operator_result.as_ref(),
        )
    }

    fn pipe_supply(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        span: crate::token::Span,
        site: crate::token::Span,
    ) -> usize {
        let id = source
            .module
            .expressions
            .iter()
            .position(|expr| expr.span == site)
            .expect("pipe source");
        let value = scope.expression(crate::ast::ExprId(id));
        if scope
            .payload_casts
            .get(&id)
            .is_some_and(|(stage, _)| *stage == span)
            && source.typed.casts[id].is_some()
        {
            let cast = source.typed.casts[id].as_ref().expect("payload cast");
            let (ty, kind) = self.cast_adapter(source, id, cast, value);
            let namespace = self.namespace(&source.home);
            self.store.push_node(hir::Node {
                namespace,
                span: site,
                ty,
                kind,
            })
        } else {
            value
        }
    }

    /// The operands past a spot list apply to the bound result: the bound
    /// call is a node of its own, a function, and the stage's node applies
    /// it to the operands as a call with one spot each.
    fn applied(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        span: crate::token::Span,
        call: hir::Kind,
        applied: &[(Type, crate::ast::ExprId)],
        operator_result: Option<&Type>,
    ) -> hir::Kind {
        let function = operator_result.cloned().unwrap_or_else(|| {
            let id = source
                .module
                .expressions
                .iter()
                .position(|expression| expression.span == span)
                .expect("stage expression");
            let result = source
                .typed
                .expr(crate::ast::ExprId(id))
                .expect("stage type")
                .clone();
            applied.iter().rev().fold(result, |result, (ty, _)| {
                Type::function(ty.clone(), result)
            })
        });
        let callee = self.source_node(source, span, &function, call);
        scope.receiving_calls.borrow_mut().insert(span, callee);
        let slots = applied
            .iter()
            .map(|(ty, _)| {
                let ty = self.source_ty(source, ty);
                self.store.push_slot(hir::Slot {
                    ty,
                    parameters: Vec::new(),
                    hidden: Vec::new(),
                    definition: None,
                    name: None,
                })
            })
            .collect();
        let supplies = applied
            .iter()
            .enumerate()
            .map(|(spot, (_, id))| hir::Supply {
                spot,
                value: scope.expression(*id),
                element: false,
            })
            .collect();
        hir::Kind::Call {
            callee,
            slots,
            supplies,
            defaults: Vec::new(),
            open: Vec::new(),
        }
    }

    fn constructor_call(
        &mut self,
        source: &Source<'_>,
        span: crate::token::Span,
        callee: usize,
        bound: &crate::typed::Bound,
    ) -> usize {
        let Some(fields) =
            source.typed.constructor_fields.get(&(span.start, span.end))
        else {
            return callee;
        };
        let original = self.store.tables().nodes[callee].clone();
        let hir::Kind::Constructor {
            meaning,
            constructor,
            ..
        } = original.kind
        else {
            return callee;
        };
        let mut result = original.ty;
        while let hir::Type::Function { result: next, .. } = result {
            result = *next;
        }
        let signature =
            bound
                .spots
                .iter()
                .rev()
                .fold(result, |result, (_, parameter)| hir::Type::Function {
                    parameter: alloc::boxed::Box::new(
                        self.source_ty(source, parameter),
                    ),
                    result: alloc::boxed::Box::new(result),
                });
        // The callee node is this call's own: it takes the fields in
        // place rather than leaving an unused copy beside it.
        *self.store.node_mut(callee) = hir::Node {
            ty: signature,
            kind: hir::Kind::Constructor {
                meaning,
                constructor,
                fields: fields.clone(),
            },
            ..original
        };
        callee
    }

    pub(super) fn selected(
        &mut self,
        source: &Source<'_>,
        span: crate::token::Span,
        selected: &crate::typed::Selected,
        arguments: &[Type],
        ty: &Type,
        receiver: Option<usize>,
    ) -> usize {
        let (kind, evidence) =
            self.selected_kind(source, selected, arguments, ty, receiver);
        self.instantiated_node(source, span, ty, kind, evidence)
    }

    /// The operation a selection lowers to, for the node that holds it.
    pub(super) fn selected_kind(
        &mut self,
        source: &Source<'_>,
        selected: &crate::typed::Selected,
        arguments: &[Type],
        ty: &Type,
        receiver: Option<usize>,
    ) -> (hir::Kind, Option<super::InstantiationEvidence>) {
        use crate::typed::Selected;
        match selected {
            Selected::Value { origin, site } => {
                self.selected_value(source, origin, *site, arguments)
            }
            Selected::Declared { origin, site } => {
                (self.selected_declaration(source, origin, *site, ty), None)
            }
            Selected::Derived { ty, kind } => (
                hir::Kind::Derived {
                    kind: *kind,
                    ty: self.source_ty(source, ty),
                },
                None,
            ),
            Selected::Constructor { ty, name } => {
                (self.selected_constructor(source, ty, name), None)
            }
            Selected::Field { index, .. } => (
                hir::Kind::Field {
                    value: receiver.expect("field has a receiver"),
                    index: *index,
                },
                None,
            ),
            Selected::Member { name, .. } => (
                hir::Kind::Dispatch {
                    receiver: hir::Receiver::Value(
                        receiver.expect("member has a receiver"),
                    ),
                    member: self.dispatch[&(name.clone(), false)],
                },
                None,
            ),
            Selected::Static { head, name } => (
                hir::Kind::Dispatch {
                    receiver: hir::Receiver::Meaning(
                        self.source_ty(source, head),
                    ),
                    member: self.dispatch[&(name.clone(), true)],
                },
                None,
            ),
        }
    }

    /// Capture a selected definition and lower its hidden meanings
    /// and instantiation evidence.
    fn selected_value(
        &mut self,
        source: &Source<'_>,
        origin: &Origin,
        site: crate::token::Span,
        arguments: &[Type],
    ) -> (hir::Kind, Option<super::InstantiationEvidence>) {
        let origin = home_origin(&source.home, origin);
        let index = self.definitions[&(origin.clone(), site)];
        self.store.capture_host_target(IndexedTarget {
            origin,
            site,
            target: hir::Implementation::Definition {
                index,
                meanings: Vec::new(),
            },
        });
        let count = self.store.tables().definitions[index].hidden.len();
        let meanings = (0..count)
            .map(|position| {
                let position = {
                    let tables = self.store.tables();
                    let definition = &tables.definitions[index];
                    let hidden = definition.hidden[position];
                    definition
                        .parameters
                        .iter()
                        .position(|parameter| *parameter == hidden)
                        .expect("hidden parameter belongs to definition")
                };
                self.source_ty(source, &arguments[position])
            })
            .collect();
        let evidence = self.instantiation(
            source,
            hir::InstantiationTarget::Definition(index),
            arguments,
        );
        (hir::Kind::Definition { index, meanings }, evidence)
    }

    /// Intern a declaration on first use and capture
    /// its host target on every selection.
    fn selected_declaration(
        &mut self,
        source: &Source<'_>,
        origin: &Origin,
        site: crate::token::Span,
        ty: &Type,
    ) -> hir::Kind {
        let origin = home_origin(&source.home, origin);
        let key = (origin.clone(), site);
        let index = if let Some(index) = self.declarations.get(&key) {
            *index
        } else {
            let (ordinal, label) = declaration(source, &origin, site);
            let namespace = self.namespace(&origin);
            let reply = self.reply_entry(source, &origin, site, ty, namespace);
            let ty = self.source_ty(source, ty);
            let index = self.store.push_declaration(hir::Declaration {
                namespace,
                index: ordinal,
                label,
                ty,
                reply,
            });
            self.declarations.insert(key, index);
            index
        };
        self.store.capture_host_target(IndexedTarget {
            origin,
            site,
            target: hir::Implementation::Declared(index),
        });
        hir::Kind::Declared(index)
    }

    /// Resolve a constructor and its fields from the nominal result type.
    fn selected_constructor(
        &mut self,
        source: &Source<'_>,
        ty: &Type,
        name: &str,
    ) -> hir::Kind {
        let mut result = ty;
        while let Type::Function { result: next, .. } = result {
            result = next;
        }
        let hir::Type::Meaning { index: meaning, .. } =
            self.source_ty(source, result)
        else {
            unreachable!("constructor result is nominal")
        };
        let constructor = self.constructor_index(meaning, name);
        let count = self.store.tables().meanings[meaning].constructors
            [constructor]
            .fields
            .len();
        hir::Kind::Constructor {
            meaning,
            constructor,
            fields: (0..count).collect(),
        }
    }

    /// The entry each reply of a host declaration passes: its declared
    /// result's own limit. A prelude native has none, and neither has a
    /// generic declaration, whose one row serves every instantiation.
    fn reply_entry(
        &mut self,
        source: &Source<'_>,
        origin: &Origin,
        site: crate::token::Span,
        ty: &Type,
        namespace: usize,
    ) -> Option<usize> {
        if *origin == Origin::Prelude {
            return None;
        }
        let contract = &source
            .typed
            .host_uses
            .values()
            .find(|usage| {
                let member = &usage.source.member;
                member.declaration == site
                    && home_origin(&source.home, &member.origin) == *origin
            })?
            .source;
        if !contract.scheme.variables.is_empty() {
            return None;
        }
        let mut result = ty;
        for _ in 0..declaration_arity(source, origin, site) {
            let Type::Function { result: next, .. } = result else {
                return None;
            };
            result = next;
        }
        self.limit_entry(source, result, (site, namespace), false)
    }
}

// Primitive ordinals follow source order, independent of use order.
fn declaration(
    source: &Source<'_>,
    origin: &Origin,
    site: crate::token::Span,
) -> (usize, String) {
    let module = owner(source.declarations, source.files, origin);
    let (index, name) = super::declaration_names(module)
        .enumerate()
        .find(|(_, name)| name.span == site)
        .expect("primitive declaration");
    (index, name.segments.join("."))
}

/// Count the original annotation's arrows before substituting its result.
fn declaration_arity(
    source: &Source<'_>,
    origin: &Origin,
    site: crate::token::Span,
) -> usize {
    use crate::ast::{Entry, ImplMember, ItemKind, TypeKind};
    let module = owner(source.declarations, source.files, origin);
    let mut found = None;
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        match &item.kind {
            ItemKind::Declare { name, ty } if name.span == site => {
                found = Some(*ty);
            }
            ItemKind::Impl { members, .. } => {
                for member in members {
                    let ImplMember::Named {
                        name,
                        annotation: Some(ty),
                        value: None,
                        ..
                    } = member
                    else {
                        continue;
                    };
                    if name.span == site {
                        found = Some(*ty);
                    }
                }
            }
            _ => (),
        }
    }
    let mut ty = found.expect("original declaration annotation");
    if let Some(TypeKind::Qualified { ty: inner, .. }) =
        module.ty(ty).map(|ty| &ty.kind)
    {
        ty = *inner;
    }
    let mut arity = 0;
    while let Some(TypeKind::Function { result, .. }) =
        module.ty(ty).map(|ty| &ty.kind)
    {
        arity += 1;
        ty = *result;
    }
    arity
}
