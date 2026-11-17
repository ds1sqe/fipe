use super::{home_origin, ir, owner, Index, Origin, Rc, Source, Type, Vec};
use crate::{
    token::Span,
    typed::{Bound, DeclaredExpression, DefaultValue},
};

impl Index {
    pub(super) fn defaults(
        &mut self,
        source: &Source<'_>,
        bound: &Bound,
        slots: &[usize],
        span: Span,
    ) -> Vec<(usize, usize)> {
        bound
            .defaults
            .iter()
            .map(|(spot, value)| {
                let earlier: Vec<_> = earlier_spots(source, bound, span, *spot)
                    .into_iter()
                    .map(|(index, site)| (site, slots[index]))
                    .collect();
                let node =
                    self.default_node(source, span, value, &earlier, *spot);
                (*spot, self.constant_default(node))
            })
            .collect()
    }

    pub(super) fn default_node(
        &mut self,
        source: &Source<'_>,
        span: Span,
        value: &DefaultValue,
        earlier: &[(Span, usize)],
        spot: usize,
    ) -> usize {
        match value {
            DefaultValue::Prepared {
                selected,
                meanings,
                ty,
                contract,
            } => {
                let node =
                    self.selected(source, span, selected, meanings, ty, None);
                if let Some(usage) = contract {
                    self.record_contract_use(
                        source,
                        crate::admission::UseSite::Default(span, spot),
                        usage,
                        node,
                    );
                }
                node
            }
            DefaultValue::Declared { .. } => {
                let recorded = &source.typed.default_instances
                    [&(span.start, span.end, spot)];
                self.default_expression(source, recorded, earlier)
            }
            DefaultValue::Expression(recorded) => {
                self.default_expression(source, recorded, earlier)
            }
            DefaultValue::Record { ty, fields } => {
                self.default_record(source, span, ty, fields)
            }
            DefaultValue::Array { ty, element } => {
                let Type::Array { length, .. } = ty else {
                    unreachable!("array default")
                };
                let length = self.source_ty(source, length);
                let value = self.default_node(source, span, element, &[], 0);
                self.source_node(
                    source,
                    span,
                    ty,
                    ir::Kind::Repeat { value, length },
                )
            }
            DefaultValue::Type(ty) => {
                let meaning = self.source_ty(source, ty);
                self.source_node(
                    source,
                    span,
                    ty,
                    ir::Kind::Derived {
                        kind: ir::Derived::Default,
                        ty: meaning,
                    },
                )
            }
        }
    }

    pub(super) fn derived_default(
        &mut self,
        source: &Source<'_>,
        value: &DefaultValue,
        ty: &Type,
    ) -> usize {
        let signature = self.source_ty(source, ty);
        if let Some(index) =
            self.store
                .tables()
                .definitions
                .iter()
                .position(|definition| {
                    definition.derived_default && definition.ty == signature
                })
        {
            return index;
        }
        let span = source.module.span;
        let result = self.default_node(source, span, value, &[], 0);
        let mut parameters = Vec::new();
        super::free_parameters(&signature, &mut parameters);
        let body = self.source_node(
            source,
            span,
            ty,
            ir::Kind::Function {
                parameters: Vec::new(),
                hidden: parameters.clone(),
                captures: Vec::new(),
                arms: alloc::vec![ir::Arm {
                    span,
                    patterns: Vec::new(),
                    guard: None,
                    body: result,
                }],
            },
        );
        let slot = self.store.push_slot(ir::Slot {
            ty: signature.clone(),
            parameters: parameters.clone(),
            hidden: parameters.clone(),
            definition: None,
            name: None,
        });
        let namespace = self.namespace(&source.home);
        let index = self.store.push_definition(ir::Definition {
            derived_default: true,
            namespace,
            label: "default".into(),
            span,
            parameters: parameters.clone(),
            hidden: parameters,
            ty: signature,
            body,
            slot,
        });
        self.store.slot_mut(slot).definition = Some(index);
        index
    }

    fn default_record(
        &mut self,
        source: &Source<'_>,
        span: Span,
        ty: &Type,
        fields: &[(Span, Type, DefaultValue)],
    ) -> usize {
        let mut slots = Vec::new();
        for (_, ty, _) in fields {
            let ty = self.source_ty(source, ty);
            let slot = self.store.push_slot(ir::Slot {
                ty,
                parameters: Vec::new(),
                hidden: Vec::new(),
                definition: None,
                name: None,
            });
            slots.push(slot);
        }
        let ir::Type::Meaning { index: meaning, .. } =
            self.source_ty(source, ty)
        else {
            unreachable!("record default")
        };
        let mut defaults = Vec::new();
        for (spot, (_, _, value)) in fields.iter().enumerate() {
            let earlier: Vec<_> = fields
                .iter()
                .zip(&slots)
                .take(spot)
                .map(|((site, _, _), slot)| (*site, *slot))
                .collect();
            let node = self.default_node(source, span, value, &earlier, spot);
            defaults.push((spot, self.constant_default(node)));
        }
        let signature = fields
            .iter()
            .rev()
            .fold(ty.clone(), |result, (_, field, _)| {
                Type::function(field.clone(), result)
            });
        let callee = self.source_node(
            source,
            span,
            &signature,
            ir::Kind::Constructor {
                meaning,
                constructor: 0,
                fields: (0..fields.len()).collect(),
            },
        );
        self.source_node(
            source,
            span,
            ty,
            ir::Kind::Call {
                callee,
                slots,
                supplies: Vec::new(),
                defaults,
                open: Vec::new(),
            },
        )
    }

    fn default_expression(
        &mut self,
        source: &Source<'_>,
        recorded: &DeclaredExpression,
        earlier: &[(Span, usize)],
    ) -> usize {
        let origin = &recorded.origin;
        let module = if *origin == Origin::This {
            source.module.clone()
        } else {
            self.store
                .source_modules()
                .get(origin)
                .cloned()
                .unwrap_or_else(|| {
                    Rc::new(
                        owner(source.declarations, source.files, origin)
                            .clone(),
                    )
                })
        };
        let instance = Source {
            initializes_file: false,
            module,
            declarations: source.declarations,
            files: source.files,
            home: home_origin(&source.home, origin),
            parameters_home: source.parameters_home.clone(),
            resolved: recorded.resolved.clone(),
            typed: Rc::clone(&recorded.typed),
            roots: alloc::vec![recorded.value],
        };
        let (inputs, contribution) = self.replay_plan(&instance);
        let mut scope = self.reserve(
            &instance,
            &contribution,
            &alloc::collections::BTreeMap::default(),
        );
        scope.slots.extend(earlier.iter().copied());
        self.resolve_aliases(
            &instance,
            &mut scope,
            &contribution,
            &alloc::collections::BTreeMap::default(),
        );
        let bodies = self.emit_definitions(&instance, &scope, inputs);
        self.fill(&instance, &scope, &bodies);
        self.local_functions(&scope);
        self.captures(&scope);
        self.entries(&instance, &scope, &mut Vec::new());
        scope.expression(recorded.value)
    }
}

/// Earlier declaration sites available to this default, in physical field order.
pub(super) fn earlier_spots(
    source: &Source<'_>,
    bound: &Bound,
    span: Span,
    spot: usize,
) -> Vec<(usize, Span)> {
    bound
        .spots
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            source
                .typed
                .constructor_fields
                .get(&(span.start, span.end))
                .map_or(*index < spot, |fields| fields[*index] < fields[spot])
        })
        .map(|(index, (site, _))| (index, *site))
        .collect()
}
