//! Defaults of calls and records, derived and own-test defaults, sharing of
//! constant default nodes, and the earlier spots a default expression sees.
use super::{hir, home_origin, owner, Index, Origin, Rc, Source, Type, Vec};
use crate::hir::Derived;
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
                let node = self
                    .default_node(source, span, value, &earlier, *spot, false);
                (*spot, self.constant_default(node))
            })
            .collect()
    }

    /// The node building `value`. In a derived default's body (`enter`)
    /// each record with a test enters it: the body is what a default
    /// reached through a member chain, a deferred default or another
    /// default's field runs, with no site of its own to test it.
    pub(super) fn default_node(
        &mut self,
        source: &Source<'_>,
        span: Span,
        value: &DefaultValue,
        earlier: &[(Span, usize)],
        spot: usize,
        enter: bool,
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
                        crate::typed::contract::UseSite::Default(span, spot),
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
                self.default_record(source, span, ty, fields, enter)
            }
            DefaultValue::Array { ty, element } => {
                let Type::Array { length, .. } = ty else {
                    unreachable!("array default")
                };
                let length = self.source_ty(source, length);
                let value =
                    self.default_node(source, span, element, &[], 0, enter);
                self.source_node(
                    source,
                    span,
                    ty,
                    hir::Kind::Repeat { value, length },
                )
            }
            DefaultValue::Type(ty) => {
                let meaning = self.source_ty(source, ty);
                self.source_node(
                    source,
                    span,
                    ty,
                    hir::Kind::Derived {
                        kind: Derived::Default,
                        ty: meaning,
                    },
                )
            }
        }
    }

    /// A derived default of `ty` read inside one of `ty`'s own tests is
    /// the value under test, built here without entering `ty`: through
    /// the body, which enters it, the test would enter itself.
    pub(super) fn own_test_default(
        &mut self,
        source: &Source<'_>,
        span: Span,
        ty: &Type,
    ) -> Option<hir::Kind> {
        let Type::Named { name, .. } = ty else {
            return None;
        };
        let inside = source.typed.tests.iter().any(|test| {
            let test_span = source.module.expressions[test.value.0].span;
            test.expression.is_none()
                && matches!(&test.owner, Type::Named { name: owner, .. }
                    if owner == name)
                && test_span.start <= span.start
                && span.end <= test_span.end
        });
        if !inside {
            return None;
        }
        let value = source.typed.derived_body(ty)?;
        let node = self.default_node(source, span, value, &[], 0, false);
        Some(self.store.tables().nodes[node].kind.clone())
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
        let result = self.default_node(source, span, value, &[], 0, true);
        let mut parameters = Vec::new();
        super::free_parameters(&signature, &mut parameters);
        let body = self.source_node(
            source,
            span,
            ty,
            hir::Kind::Function {
                parameters: Vec::new(),
                hidden: parameters.clone(),
                captures: Vec::new(),
                arms: alloc::vec![hir::Arm {
                    span,
                    patterns: Vec::new(),
                    guard: None,
                    body: result,
                }],
            },
        );
        let slot = self.store.push_slot(hir::Slot {
            ty: signature.clone(),
            parameters: parameters.clone(),
            hidden: parameters.clone(),
            definition: None,
            name: None,
        });
        let namespace = self.namespace(&source.home);
        let index = self.store.push_definition(hir::Definition {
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
        enter: bool,
    ) -> usize {
        let mut slots = Vec::new();
        for (_, ty, _) in fields {
            let ty = self.source_ty(source, ty);
            let slot = self.store.push_slot(hir::Slot {
                ty,
                parameters: Vec::new(),
                hidden: Vec::new(),
                definition: None,
                name: None,
            });
            slots.push(slot);
        }
        let hir::Type::Meaning { index: meaning, .. } =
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
            let node =
                self.default_node(source, span, value, &earlier, spot, enter);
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
            hir::Kind::Constructor {
                meaning,
                constructor: 0,
                fields: (0..fields.len()).collect(),
            },
        );
        let value = self.source_node(
            source,
            span,
            ty,
            hir::Kind::Call {
                callee,
                slots,
                supplies: Vec::new(),
                defaults,
                open: Vec::new(),
            },
        );
        let predicate = self.source_predicate(source, ty, &mut Vec::new());
        if !enter || trivial(&predicate) {
            return value;
        }
        let Type::Named { name, .. } = ty else {
            unreachable!("record default")
        };
        let entry = hir::Entry {
            path: Vec::new(),
            namespace: self.namespace(&source.home),
            span,
            label: name.name.clone(),
            predicate,
            phase: hir::Phase::Eval,
            frequency: hir::Frequency::PerCall,
            reason: hir::Reason::UnknownInput,
        };
        let entry = self.store.push_entry(entry);
        self.source_node(source, span, ty, hir::Kind::Enter { entry, value })
    }

    fn constant_default(&mut self, node: usize) -> usize {
        let tables = self.store.tables();
        let value = &tables.nodes[node];
        if matches!(value.ty, hir::Type::Function { .. }) {
            return node;
        }
        let same = |index: &usize| {
            let previous = &tables.nodes[*index];
            if previous.ty != value.ty {
                return false;
            }
            match (&previous.kind, &value.kind) {
                (
                    hir::Kind::Literal {
                        form: a,
                        reader: ar,
                    },
                    hir::Kind::Literal {
                        form: b,
                        reader: br,
                    },
                ) => {
                    a == b
                        && match (ar, br) {
                            (None, None) => true,
                            (Some(a), Some(b)) => {
                                tables.nodes[*a].kind == tables.nodes[*b].kind
                                    && tables.nodes[*a].ty
                                        == tables.nodes[*b].ty
                            }
                            _ => false,
                        }
                }
                (
                    hir::Kind::Definition { .. },
                    hir::Kind::Definition { .. },
                )
                | (hir::Kind::Declared(_), hir::Kind::Declared(_)) => {
                    previous.kind == value.kind
                }
                _ => false,
            }
        };
        if let Some(existing) =
            self.constant_defaults.iter().find(|index| same(index))
        {
            return *existing;
        }
        if matches!(
            value.kind,
            hir::Kind::Literal { .. }
                | hir::Kind::Definition { .. }
                | hir::Kind::Declared(_)
        ) {
            self.constant_defaults.push(node);
        }
        node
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
            type_home: source.instance_type_home(origin),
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

/// Whether a predicate tests nothing.
fn trivial(predicate: &hir::Predicate) -> bool {
    matches!(predicate, hir::Predicate::All(parts) if parts.iter().all(trivial))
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
