use super::{
    call_head, construction_fields, spot_test, Entry, Error, ExprId, ExprKind,
    ItemKind, Limit, Origin, Pass, PipeOp, Span, String, Target, Type,
    TypeName, TypeReason, Vec,
};
use crate::typed::known::Known;
use crate::typed::lowering::{Derived, Projection};
use crate::typed::plan::{CheckRole, Frequency, Phase};
impl Pass<'_> {
    pub(super) fn construction_entry(&mut self, id: ExprId, known: &mut Known) {
        let ready = known.demanded || known.phase == Phase::Compile;
        let entry_ready = core::mem::replace(&mut self.entry_ready, ready);
        self.construction_entries(id, known);
        self.entry_ready = entry_ready;
    }

    fn construction_entries(&mut self, id: ExprId, known: &mut Known) {
        let span = self.module.expressions[id.0].span;
        let frequency = self.frequency(span);
        // A type default is its constructor applied to nothing
        // (03-types §Defaults), so it tests as a construction.
        if let Some(value) = self
            .typed
            .derived_defaults
            .get(&(span.start, span.end))
            .cloned()
        {
            let facts = self.default_entry(&value, span, frequency);
            if known.parts.is_empty() {
                known.parts = facts.parts;
            }
            known.names.extend(facts.names);
            return;
        }
        // A default selected in a member chain (`R.default.n`) is built
        // by its derived body, which tests it when it runs; here it is
        // proved or refuted before anything runs.
        let site = (span.start, span.end);
        let chained: Vec<_> = self
            .typed
            .roots
            .get(&site)
            .map(|root| &root.selected)
            .into_iter()
            .chain(
                self.typed
                    .accesses
                    .get(&site)
                    .into_iter()
                    .flatten()
                    .map(|step| &step.selected),
            )
            .filter_map(|selected| match selected {
                crate::typed::Selected::Derived {
                    kind: Derived::Default,
                    ty,
                } => Some(ty.clone()),
                _ => None,
            })
            .collect();
        let start = self.typed.checks.len();
        for ty in chained {
            self.default_entry(
                &crate::typed::DefaultValue::Type(ty),
                span,
                frequency,
            );
        }
        // The chain's node is not the default, so nothing is entered
        // here; an open test is the body's.
        for check in &mut self.typed.checks[start..] {
            check.role = CheckRole::CallerReport;
        }
        let kind = &self.module.expressions[id.0].kind;
        let constructor = |pass: &Self, callee: Option<ExprId>| {
            matches!(
                callee.and_then(|callee| pass.resolved.expr(callee)),
                Some(Target::Constructor { .. } | Target::SelfType)
            )
        };
        let constructs = match kind {
            ExprKind::Record { .. } => true,
            ExprKind::Call { .. }
            | ExprKind::Pipe {
                op: PipeOp::Plain, ..
            } => constructor(self, call_head(self.module, id)),
            // A bare constructor whose spots all default.
            ExprKind::Name(_) => {
                constructor(self, Some(id))
                    && self.typed.supplied.contains_key(&(span.start, span.end))
            }
            _ => false,
        };
        if !constructs {
            return;
        }
        let Some(Type::Named { name, arguments }) =
            self.typed.expr(id).cloned()
        else {
            return;
        };
        if matches!(kind, ExprKind::Name(_)) {
            known.parts = self.supplied_facts(span);
        }
        self.named_entry(
            &name,
            &arguments,
            known,
            span,
            frequency,
            &mut Vec::new(),
        );
        if self.has_test(&name) {
            self.named_facts(&name, known, &mut Vec::new());
        }
        if let Some(stage) = self.binding_stage(id) {
            self.spot_default_entries(stage, span, frequency);
        }
    }

    fn has_test(&self, name: &TypeName) -> bool {
        self.declaration(name).is_some_and(|(_, _, limits)| {
            limits.iter().any(|l| matches!(l, Limit::Test(_)))
        })
    }

    /// A construction's spots left to a type default construct those
    /// defaults, each entered at its field of the constructed value.
    fn spot_default_entries(
        &mut self,
        stage: Span,
        place: Span,
        frequency: Frequency,
    ) {
        let key = (stage.start, stage.end);
        let Some(bound) = self.typed.bound.get(&key) else {
            return;
        };
        let fields = self.typed.constructor_fields.get(&key);
        let defaults: Vec<_> = bound
            .defaults
            .iter()
            .map(|(spot, value)| {
                let field = fields.and_then(|f| f.get(*spot)).copied();
                (field.unwrap_or(*spot), value.clone())
            })
            .collect();
        for (field, value) in defaults {
            self.path.push(Projection::Field(field));
            self.default_entry(&value, place, frequency);
            self.path.pop();
        }
    }

    /// Enter each record a type default constructs, nested ones at their
    /// path within the value (06-limits §Gates: a test runs at each
    /// construction, the derived constructor's too), and return what is
    /// known of the default. A declared field default is an expression
    /// checked where it is written, and a written `default` member
    /// constructs its value in its own body.
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn default_entry(
        &mut self,
        value: &crate::typed::DefaultValue,
        place: Span,
        frequency: Frequency,
    ) -> Known {
        use crate::typed::DefaultValue;
        match value {
            DefaultValue::Record {
                ty: Type::Named { name, arguments },
                fields: values,
            } => {
                let Some(module) = self.owner(&name.origin) else {
                    return Known::default();
                };
                let declared: Vec<_> =
                    construction_fields(module, &name.name, &name.name)
                        .into_iter()
                        .map(|field| {
                            (field.name.segments.last().cloned(), field.default)
                        })
                        .collect();
                let mut parts: Vec<(String, Known)> = Vec::new();
                if declared.len() == values.len() {
                    for (index, ((label, default), (_, _, value))) in
                        declared.into_iter().zip(values).enumerate()
                    {
                        let fact = if let Some(default) = default {
                            self.owner(&name.origin)
                                .map_or_else(Known::default, |module| {
                                    spot_test(module, default, &parts)
                                })
                        } else {
                            self.path.push(Projection::Field(index));
                            let fact =
                                self.default_entry(value, place, frequency);
                            self.path.pop();
                            fact
                        };
                        parts.push((label.unwrap_or_default(), fact));
                    }
                }
                let mut known = Known {
                    parts,
                    ..Known::default()
                };
                if self.in_own_test(name, place) {
                    return known;
                }
                self.named_entry(
                    name,
                    arguments,
                    &known,
                    place,
                    frequency,
                    &mut Vec::new(),
                );
                if self.has_test(name) {
                    self.named_facts(name, &mut known, &mut Vec::new());
                }
                known
            }
            // A default the machine builds when it runs, by the type's
            // derived body. That body enters each record it builds, so a
            // run-time test not proved here is reported, not entered
            // again; a compile-phase one is entered here to be decided.
            DefaultValue::Type(ty @ Type::Named { name, .. })
                if !self.in_own_test(name, place)
                    && self.path.len() <= crate::parse::MAX_NESTING =>
            {
                let Some(value) = self.typed.derived_body(ty).cloned() else {
                    return Known::default();
                };
                let start = self.typed.checks.len();
                let known = self.default_entry(&value, place, frequency);
                for check in &mut self.typed.checks[start..] {
                    if check.phase != Phase::Compile {
                        check.role = CheckRole::CallerReport;
                    }
                }
                known
            }
            DefaultValue::Array { element, .. } => {
                self.path.push(Projection::Element);
                self.default_entry(element, place, frequency);
                self.path.pop();
                Known::default()
            }
            _ => Known::default(),
        }
    }

    /// Whether `place` stands in a test of `name` itself, where its
    /// default (`self.default`) is the value under test, not entered.
    fn in_own_test(&self, name: &TypeName, place: Span) -> bool {
        name.origin == Origin::This
            && self.module.entries.iter().any(|entry| {
                let Entry::Item(item) = entry else {
                    return false;
                };
                let ItemKind::Type {
                    name: declared,
                    limits,
                    ..
                } = &item.kind
                else {
                    return false;
                };
                declared.segments.last() == Some(&name.name)
                    && limits.iter().any(|limit| {
                        matches!(limit, Limit::Test(id) if {
                            let test = self.module.expressions[id.0].span;
                            test.start <= place.start && place.end <= test.end
                        })
                    })
            })
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(super) fn check_purity(&mut self) {
        for entry in &self.module.entries {
            if let Entry::Item(item) = entry {
                if let ItemKind::Type { limits, .. } = &item.kind {
                    for limit in limits {
                        if let Limit::Test(id) = limit {
                            if self.typed.expr(*id).is_some()
                                && !self.pure_test(*id)
                            {
                                self.errors.push(Error {
                                    span: self.module.expressions[id.0].span,
                                    reason: TypeReason::Limit {
                                        message: String::from(
                                            "a limit test must be pure",
                                        ),
                                    },
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn frequency(&self, span: Span) -> Frequency {
        self.contexts
            .get(&span.start)
            .map_or(Frequency::Once, |context| context.1)
    }
    pub(super) fn entry_owner(&self, span: Span) -> Option<String> {
        self.contexts
            .get(&span.start)
            .and_then(|context| context.2.clone())
    }
    pub(super) fn expression_holding(
        &mut self,
        id: ExprId,
        entry: Option<&Type>,
    ) {
        if let Some(ty) = entry.or_else(|| self.typed.expr(id)).cloned() {
            self.instantiated_holding(&ty, self.module.expressions[id.0].span);
        }
    }
}
