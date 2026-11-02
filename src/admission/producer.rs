//! Source-owned snapshots. Copies use the original representations and VM helpers.
use super::{RunBound, RunMeter};
use crate::{ir, value::resource::{Forest, Predicates}};
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};

pub(crate) struct Copier {
    pub(crate) meter: Rc<RunMeter>,
}
impl Copier {
    pub(crate) fn ty(&self, ty: &ir::Type) -> Result<ir::Type, RunBound> {
        Ok(crate::vm::admission::copy_type(ty, Rc::clone(&self.meter))?
            .0.pop().expect("one copied type"))
    }
    fn types(&self, types: &[ir::Type]) -> Result<Vec<ir::Type>, RunBound> {
        self.meter.edges(types.len())?;
        let mut copied = Forest::default();
        for ty in types { copied.0.push(self.ty(ty)?); }
        Ok(core::mem::take(&mut copied.0))
    }
    fn predicate(&self, predicate: &ir::Predicate) -> Result<ir::Predicate, RunBound> {
        Ok(crate::vm::admission::copy_predicate(predicate, Rc::clone(&self.meter))?
            .0.pop().expect("one copied predicate"))
    }
    fn text(&self, text: &str) -> Result<String, RunBound> {
        self.meter.work(u64::try_from(text.len()).map_err(|_| RunBound::Work)?)?;
        Ok(String::from(text))
    }
    fn scalars<T: Clone>(&self, values: &[T]) -> Result<Vec<T>, RunBound> {
        self.meter.edges(values.len())?;
        Ok(values.to_vec())
    }
    pub(crate) fn implementation(&self, target: &ir::Implementation) -> Result<ir::Implementation, RunBound> {
        self.meter.nodes(1)?;
        Ok(match target {
            ir::Implementation::Field(index) => ir::Implementation::Field(*index),
            ir::Implementation::Declared(index) => ir::Implementation::Declared(*index),
            ir::Implementation::Definition { index, meanings } => ir::Implementation::Definition { index: *index, meanings: self.types(meanings)? },
            ir::Implementation::Derived { kind, ty } => ir::Implementation::Derived { kind: *kind, ty: self.ty(ty)? },
        })
    }
    pub(crate) fn row(&self, row: &ir::DispatchRow) -> Result<ir::DispatchRow, RunBound> {
        self.meter.nodes(1)?;
        let mut types = crate::vm::admission::copy_type(&row.ty, Rc::clone(&self.meter))?;
        types.0.push(self.ty(&row.receiver)?);
        if let Some(argument) = &row.argument { types.0.push(self.ty(argument)?); }
        let target = self.implementation(&row.target)?;
        let argument = row.argument.as_ref().map(|_| types.0.pop().expect("row argument"));
        let receiver = types.0.pop().expect("row receiver");
        let ty = types.0.pop().expect("row callable");
        Ok(ir::DispatchRow { input_contract: row.input_contract, ty, declared_arity: row.declared_arity, receiver, receiver_spot: row.receiver_spot, argument, target })
    }
    fn receiver(&self, receiver: &ir::Receiver) -> Result<ir::Receiver, RunBound> {
        Ok(match receiver {
            ir::Receiver::Value(value) => ir::Receiver::Value(*value),
            ir::Receiver::Meaning(ty) => ir::Receiver::Meaning(self.ty(ty)?),
        })
    }
    fn form(&self, form: &ir::Form) -> Result<ir::Form, RunBound> {
        let magnitude = |n: &crate::token::Magnitude| -> Result<crate::token::Magnitude, RunBound> {
            self.meter.work(u64::try_from(n.bit_length().div_ceil(64)).map_err(|_| RunBound::Work)?)?;
            Ok(n.clone())
        };
        Ok(match form {
            ir::Form::Unit => ir::Form::Unit,
            ir::Form::Whole { negative, magnitude: n, radix, digits } => ir::Form::Whole { negative: *negative, magnitude: magnitude(n)?, radix: *radix, digits: *digits },
            ir::Form::Fraction { negative, digits, exponent_negative, exponent } => ir::Form::Fraction { negative: *negative, digits: magnitude(digits)?, exponent_negative: *exponent_negative, exponent: magnitude(exponent)? },
            ir::Form::Text(text) => ir::Form::Text(self.text(text)?),
            ir::Form::Bytes(bytes) => ir::Form::Bytes(self.scalars(bytes)?),
        })
    }
    fn pattern(&self, root: &ir::Pattern) -> Result<ir::Pattern, RunBound> {
        enum Job<'a> { Read(&'a ir::Pattern), Finish(&'a ir::Pattern, usize) }
        self.meter.edges(1)?;
        let mut pending = alloc::vec![Job::Read(root)];
        let mut done = Patterns::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                Job::Read(pattern) => {
                    self.meter.nodes(1)?;
                    let children: Vec<_> = match &pattern.kind {
                        ir::PatternKind::Constructor { parts, .. } | ir::PatternKind::List(parts) | ir::PatternKind::Tuple(parts) => {
                            self.meter.edges(parts.len().checked_add(1).ok_or(RunBound::Edges)?)?;
                            parts.iter().collect()
                        }
                        ir::PatternKind::Record { fields, .. } => {
                            self.meter.edges(fields.len().checked_add(1).ok_or(RunBound::Edges)?)?;
                            fields.iter().map(|(_, value)| value).collect()
                        }
                        ir::PatternKind::Side { payload, .. } => {
                            self.meter.edges(usize::from(payload.is_some()) + 1)?;
                            payload.iter().map(Box::as_ref).collect()
                        }
                        ir::PatternKind::Gate { payload, .. } | ir::PatternKind::Tag { payload, .. } => {
                            self.meter.edges(2)?;
                            alloc::vec![payload.as_ref()]
                        }
                        ir::PatternKind::Any | ir::PatternKind::Slot(_) | ir::PatternKind::Literal { .. } => Vec::new(),
                    };
                    pending.push(Job::Finish(pattern, children.len()));
                    pending.extend(children.into_iter().rev().map(Job::Read));
                }
                Job::Finish(pattern, count) => {
                    let mut parts = Patterns(done.0.split_off(done.0.len() - count));
                    let kind = match &pattern.kind {
                        ir::PatternKind::Any => ir::PatternKind::Any,
                        ir::PatternKind::Slot(slot) => ir::PatternKind::Slot(*slot),
                        ir::PatternKind::Literal { value, equality, self_spot } => ir::PatternKind::Literal { value: *value, equality: *equality, self_spot: *self_spot },
                        ir::PatternKind::Constructor { meaning, constructor, .. } => ir::PatternKind::Constructor { meaning: *meaning, constructor: *constructor, parts: core::mem::take(&mut parts.0) },
                        ir::PatternKind::Record { meaning, constructor, fields } => ir::PatternKind::Record { meaning: *meaning, constructor: *constructor, fields: fields.iter().map(|(field, _)| *field).zip(core::mem::take(&mut parts.0)).collect() },
                        ir::PatternKind::Side { good, .. } => ir::PatternKind::Side { good: *good, payload: parts.0.pop().map(Box::new) },
                        ir::PatternKind::Gate { predicate, .. } => ir::PatternKind::Gate { predicate: self.predicate(predicate)?, payload: Box::new(parts.0.pop().expect("gate payload")) },
                        ir::PatternKind::Tag { meaning, .. } => ir::PatternKind::Tag { meaning: *meaning, payload: Box::new(parts.0.pop().expect("tag payload")) },
                        ir::PatternKind::List(_) => ir::PatternKind::List(core::mem::take(&mut parts.0)),
                        ir::PatternKind::Tuple(_) => ir::PatternKind::Tuple(core::mem::take(&mut parts.0)),
                    };
                    done.0.push(ir::Pattern { span: pattern.span, kind });
                }
            }
        }
        Ok(done.0.pop().expect("one copied pattern"))
    }
    fn kind(&self, kind: &ir::Kind) -> Result<ir::Kind, RunBound> {
        use ir::Kind as K;
        self.meter.nodes(1)?;
        Ok(match kind {
            K::Timing { phase, value } => K::Timing { phase: *phase, value: *value },
            K::Convert { callee, mode, from, to, parameter, target } => {
                let mut types = crate::vm::admission::copy_type(from, Rc::clone(&self.meter))?;
                types.0.push(self.ty(to)?);
                let mut predicates = crate::vm::admission::copy_predicate(parameter, Rc::clone(&self.meter))?;
                predicates.0.push(self.predicate(target)?);
                let target = predicates.0.pop().expect("conversion target");
                let parameter = predicates.0.pop().expect("conversion parameter");
                let to = types.0.pop().expect("conversion target type");
                let from = types.0.pop().expect("conversion source type");
                K::Convert { callee: *callee, mode: *mode, from, to, parameter, target }
            },
            K::Literal { form, reader } => K::Literal { form: self.form(form)?, reader: *reader },
            K::Local { slot, meanings } => K::Local { slot: *slot, meanings: self.types(meanings)? },
            K::Capture { slot, meanings } => K::Capture { slot: *slot, meanings: self.types(meanings)? },
            K::Definition { index, meanings } => K::Definition { index: *index, meanings: self.types(meanings)? },
            K::Declared(index) => K::Declared(*index),
            K::Derived { kind, ty } => K::Derived { kind: *kind, ty: self.ty(ty)? },
            K::Construct { meaning, constructor, fields } => K::Construct { meaning: *meaning, constructor: *constructor, fields: self.scalars(fields)? },
            K::Constructor { meaning, constructor, fields } => K::Constructor { meaning: *meaning, constructor: *constructor, fields: self.scalars(fields)? },
            K::Ordering { value, accepted } => K::Ordering { value: *value, accepted: self.scalars(accepted)? },
            K::Field { value, index } => K::Field { value: *value, index: *index },
            K::Tuple(parts) => K::Tuple(self.scalars(parts)?),
            K::Array(parts) => K::Array(self.scalars(parts)?),
            K::Repeat { value, length } => K::Repeat { value: *value, length: self.ty(length)? },
            K::Dispatch { receiver, member } => K::Dispatch { receiver: self.receiver(receiver)?, member: *member },
            K::Call { callee, slots, supplies, defaults, open } => K::Call { callee: *callee, slots: self.scalars(slots)?, supplies: self.scalars(supplies)?, defaults: self.scalars(defaults)?, open: self.scalars(open)? },
            K::Function { parameters, hidden, captures, arms } => {
                let parameters = self.scalars(parameters)?;
                let hidden = self.scalars(hidden)?;
                let captures = self.scalars(captures)?;
                self.meter.edges(arms.len())?;
                let mut copied = Arms::default();
                for arm in arms {
                    self.meter.nodes(1)?;
                    self.meter.edges(arm.patterns.len())?;
                    let mut patterns = Patterns::default();
                    for pattern in &arm.patterns { patterns.0.push(self.pattern(pattern)?); }
                    copied.0.push(ir::Arm { span: arm.span, patterns: core::mem::take(&mut patterns.0), guard: arm.guard, body: arm.body });
                }
                K::Function { parameters, hidden, captures, arms: core::mem::take(&mut copied.0) }
            }
            K::If { condition, then_body, else_body } => K::If { condition: *condition, then_body: *then_body, else_body: *else_body },
            K::Block(parts) => K::Block(self.scalars(parts)?),
            K::Bind { pattern, value } => K::Bind { pattern: self.pattern(pattern)?, value: *value },
            K::With { key, value, body } => K::With { key: *key, value: *value, body: *body },
            K::Lift { pattern, value, body, rebuild } => K::Lift { pattern: self.pattern(pattern)?, value: *value, body: *body, rebuild: *rebuild },
            K::Pipe { left, stage } => K::Pipe { left: *left, stage: *stage },
            K::Marked { good, left, stage, rebuild } => K::Marked { good: *good, left: *left, stage: *stage, rebuild: *rebuild },
            K::Or { mode, left, right } => K::Or { mode: *mode, left: *left, right: *right },
            K::And { mode, rebuild, left, right } => K::And { mode: *mode, rebuild: *rebuild, left: *left, right: *right },
            K::Cast { operation, row, from, to, value } => {
                let mut types = crate::vm::admission::copy_type(from, Rc::clone(&self.meter))?;
                types.0.push(self.ty(to)?);
                let to = types.0.pop().expect("cast target");
                let from = types.0.pop().expect("cast source");
                K::Cast { operation: *operation, row: *row, from, to, value: *value }
            },
            K::Pack { tag, value } => K::Pack { tag: self.ty(tag)?, value: *value },
            K::Enter { entry, value } => K::Enter { entry: *entry, value: *value },
        })
    }
}

#[derive(Default)]
struct Arms(Vec<ir::Arm>);
impl Drop for Arms {
    fn drop(&mut self) {
        for arm in self.0.drain(..) { drop(Patterns(arm.patterns)); }
    }
}

#[derive(Default)]
struct Patterns(Vec<ir::Pattern>);
impl Drop for Patterns {
    fn drop(&mut self) {
        while let Some(pattern) = self.0.pop() {
            match pattern.kind {
                ir::PatternKind::Constructor { parts, .. } | ir::PatternKind::List(parts) | ir::PatternKind::Tuple(parts) => self.0.extend(parts),
                ir::PatternKind::Record { fields, .. } => self.0.extend(fields.into_iter().map(|(_, value)| value)),
                ir::PatternKind::Side { payload, .. } => self.0.extend(payload.map(|value| *value)),
                ir::PatternKind::Gate { predicate, payload } => { drop(Predicates(alloc::vec![predicate])); self.0.push(*payload); }
                ir::PatternKind::Tag { payload, .. } => self.0.push(*payload),
                ir::PatternKind::Any | ir::PatternKind::Slot(_) | ir::PatternKind::Literal { .. } => {},
            }
        }
    }
}

#[derive(Default)]
struct SourceTypes(Vec<crate::types::Type>);
impl Drop for SourceTypes {
    fn drop(&mut self) {
        use crate::types::Type as T;
        while let Some(ty) = self.0.pop() {
            match ty {
                T::Named { arguments, .. } | T::Sum(arguments) | T::Tuple(arguments) | T::Either(arguments) | T::Both(arguments) => self.0.extend(arguments),
                T::Not(inner) => self.0.push(*inner),
                T::Limited { name, meaning } => { self.0.push(*name); self.0.push(*meaning); }
                T::Array { element, length } => { self.0.push(*element); self.0.push(*length); }
                T::Function { parameter, result } => { self.0.push(*parameter); self.0.push(*result); }
                T::Unit | T::Number(_) | T::Var(_) | T::Rigid(_) => {},
            }
        }
    }
}
impl Copier {
    fn origin(&self, origin: &crate::resolve::Origin) -> Result<crate::resolve::Origin, RunBound> {
        use crate::resolve::Origin as O;
        Ok(match origin {
            O::This => O::This,
            O::Prelude => O::Prelude,
            O::Commands => O::Commands,
            O::Host(name) => O::Host(self.text(name)?),
            O::File(name) => O::File(self.text(name)?),
            O::Line(line) => O::Line(*line),
        })
    }
    fn source_type(&self, root: &crate::types::Type) -> Result<SourceTypes, RunBound> {
        use crate::types::Type as T;
        enum Job<'a> { Read(&'a T), Finish(&'a T, usize) }
        self.meter.edges(1)?;
        let mut pending = alloc::vec![Job::Read(root)];
        let mut done = SourceTypes::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                Job::Read(ty) => {
                    self.meter.nodes(1)?;
                    match ty {
                        T::Unit => done.0.push(T::Unit),
                        T::Number(n) => {
                            self.meter.work(u64::try_from(n.bit_length().div_ceil(64)).map_err(|_| RunBound::Work)?)?;
                            done.0.push(T::Number(n.clone()));
                        }
                        T::Var(var) => done.0.push(T::Var(*var)),
                        T::Rigid(name) => done.0.push(T::Rigid(self.text(name)?)),
                        T::Named { arguments, .. } | T::Sum(arguments) | T::Tuple(arguments) | T::Either(arguments) | T::Both(arguments) => {
                            self.meter.edges(arguments.len().checked_add(1).ok_or(RunBound::Edges)?)?;
                            pending.push(Job::Finish(ty, arguments.len()));
                            pending.extend(arguments.iter().rev().map(Job::Read));
                        }
                        T::Not(inner) => {
                            self.meter.edges(2)?;
                            pending.push(Job::Finish(ty, 1));
                            pending.push(Job::Read(inner));
                        }
                        T::Limited { name: a, meaning: b } | T::Array { element: a, length: b } | T::Function { parameter: a, result: b } => {
                            self.meter.edges(3)?;
                            pending.push(Job::Finish(ty, 2));
                            pending.push(Job::Read(b));
                            pending.push(Job::Read(a));
                        }
                    }
                }
                Job::Finish(ty, count) => {
                    let mut parts = SourceTypes(done.0.split_off(done.0.len() - count));
                    let copied = match ty {
                        T::Named { name, .. } => {
                            let name = crate::types::TypeName { origin: self.origin(&name.origin)?, name: self.text(&name.name)? };
                            T::Named { name, arguments: core::mem::take(&mut parts.0) }
                        }
                        T::Sum(_) => T::Sum(core::mem::take(&mut parts.0)),
                        T::Tuple(_) => T::Tuple(core::mem::take(&mut parts.0)),
                        T::Either(_) => T::Either(core::mem::take(&mut parts.0)),
                        T::Both(_) => T::Both(core::mem::take(&mut parts.0)),
                        T::Not(_) => T::Not(Box::new(parts.0.pop().expect("negated type"))),
                        T::Limited { .. } | T::Array { .. } | T::Function { .. } => {
                            let b = Box::new(parts.0.pop().expect("second type"));
                            let a = Box::new(parts.0.pop().expect("first type"));
                            match ty {
                                T::Limited { .. } => T::Limited { name: a, meaning: b },
                                T::Array { .. } => T::Array { element: a, length: b },
                                T::Function { .. } => T::Function { parameter: a, result: b },
                                _ => unreachable!("binary type job"),
                            }
                        }
                        T::Unit | T::Number(_) | T::Var(_) | T::Rigid(_) => unreachable!("leaf type has no finish job"),
                    };
                    done.0.push(copied);
                }
            }
        }
        Ok(done)
    }
}

#[cfg(test)]
mod copy_tests {
    use super::*;
    use crate::admission::ProducerLimits;

    #[test]
    fn original_ir_pattern_and_source_type_copy_limits() {
        let copier = Copier { meter: Rc::new(RunMeter::new(ProducerLimits::default())) };
        let root = ir::Pattern { span: crate::token::Span::default(), kind: ir::PatternKind::Tuple(alloc::vec![ir::Pattern { span: crate::token::Span::default(), kind: ir::PatternKind::Slot(1) }]) };
        assert_eq!(copier.pattern(&root).unwrap(), root);
        let mut ty = SourceTypes(alloc::vec![crate::types::Type::Unit]);
        for _ in 0..4096 {
            let inner = ty.0.pop().unwrap();
            ty.0.push(crate::types::Type::Not(Box::new(inner)));
        }
        let copied = copier.source_type(&ty.0[0]).unwrap();
        assert_eq!(copied.0.len(), 1);
        drop(copied);
        let short = Copier { meter: Rc::new(RunMeter::new(ProducerLimits { nodes: 10, ..ProducerLimits::default() })) };
        assert!(short.source_type(&ty.0[0]).is_err());
    }
}

impl Copier {
    fn contract_use(&self, usage: &super::ContractUse) -> Result<super::ContractUse, RunBound> {
        self.meter.nodes(1)?;
        self.meter.edges(1)?;
        let mut roots = self.source_type(&usage.callable)?;
        self.meter.edges(usage.meanings.len())?;
        for ty in &usage.meanings { roots.0.append(&mut self.source_type(ty)?.0); }
        if let Some(receiver) = &usage.receiver { roots.0.append(&mut self.source_type(receiver)?.0); }
        let receiver = usage.receiver.as_ref().map(|_| roots.0.pop().expect("receiver type"));
        let mut meanings = roots.0.split_off(1);
        let callable = roots.0.pop().expect("callable type");
        Ok(super::ContractUse { source: Rc::clone(&usage.source), callable, meanings: core::mem::take(&mut meanings), receiver })
    }

    /// Every actual indexed table is copied; no public Tables clone or borrowed
    /// mutable producer context can become executable snapshot authority.
    pub(crate) fn tables(&self, original: &ir::Tables) -> Result<ir::Tables, RunBound> {
        let mut snapshot = TableCopy(ir::Tables::default());
        snapshot.0.has_resources = original.has_resources;
        snapshot.0.prelude_namespace = original.prelude_namespace;
        for namespace in &original.namespaces {
            self.meter.nodes(1)?;
            snapshot.0.namespaces.push(self.text(namespace)?);
        }
        for key in &original.keys { self.meter.nodes(1)?; snapshot.0.keys.push(self.text(key)?); }
        for meaning in &original.meanings {
            self.meter.nodes(1)?;
            let copied = ir::Meaning { resource: meaning.resource, label: self.text(&meaning.label)?, namespace: meaning.namespace, parameters: self.scalars(&meaning.parameters)?, constructors: Vec::new() };
            snapshot.0.meanings.push(copied);
            let copied = snapshot.0.meanings.last_mut().expect("copied meaning");
            self.meter.edges(meaning.constructors.len())?;
            for constructor in &meaning.constructors {
                self.meter.nodes(1)?;
                copied.constructors.push(ir::Constructor { label: self.text(&constructor.label)?, fields: Vec::new() });
                let fields = &mut copied.constructors.last_mut().expect("copied constructor").fields;
                self.meter.edges(constructor.fields.len())?;
                for field in &constructor.fields {
                    self.meter.nodes(1)?;
                    let label = self.text(&field.label)?;
                    fields.push(ir::Field { label, ty: self.ty(&field.ty)? });
                }
            }
        }
        for dispatch in &original.dispatch {
            self.meter.nodes(1)?;
            snapshot.0.dispatch.push(ir::Dispatch { label: self.text(&dispatch.label)?, rows: Vec::new() });
            self.meter.edges(dispatch.rows.len())?;
            let rows = &mut snapshot.0.dispatch.last_mut().expect("copied dispatch").rows;
            for row in &dispatch.rows { rows.push(self.row(row)?); }
        }
        for definition in &original.definitions {
            self.meter.nodes(1)?;
            let label = self.text(&definition.label)?;
            let parameters = self.scalars(&definition.parameters)?;
            let hidden = self.scalars(&definition.hidden)?;
            snapshot.0.definitions.push(ir::Definition { namespace: definition.namespace, label, span: definition.span, parameters, hidden, ty: self.ty(&definition.ty)?, body: definition.body, slot: definition.slot });
        }
        for declaration in &original.declarations {
            self.meter.nodes(1)?;
            let label = self.text(&declaration.label)?;
            snapshot.0.declarations.push(ir::Declaration { namespace: declaration.namespace, index: declaration.index, label, ty: self.ty(&declaration.ty)? });
        }
        for module in &original.modules {
            self.meter.nodes(1)?;
            snapshot.0.modules.push(ir::Module { label: self.text(&module.label)?, lines: self.scalars(&module.lines)? });
        }
        for test in &original.tests {
            self.meter.nodes(1)?;
            snapshot.0.tests.push(ir::Test { parameters: self.scalars(&test.parameters)?, namespace: test.namespace, span: test.span, body: test.body, self_slot: test.self_slot });
        }
        for entry in &original.entries {
            self.meter.nodes(1)?;
            let path = self.scalars(&entry.path)?;
            let label = self.text(&entry.label)?;
            snapshot.0.entries.push(ir::Entry { path, span: entry.span, namespace: entry.namespace, label, predicate: self.predicate(&entry.predicate)?, phase: entry.phase, frequency: entry.frequency, reason: entry.reason });
        }
        for node in &original.nodes {
            self.meter.nodes(1)?;
            let mut ty = crate::vm::admission::copy_type(&node.ty, Rc::clone(&self.meter))?;
            let kind = self.kind(&node.kind)?;
            snapshot.0.nodes.push(ir::Node { namespace: node.namespace, span: node.span, ty: ty.0.pop().expect("node type"), kind });
        }
        for slot in &original.slots {
            self.meter.nodes(1)?;
            let parameters = self.scalars(&slot.parameters)?;
            let hidden = self.scalars(&slot.hidden)?;
            snapshot.0.slots.push(ir::Slot { ty: self.ty(&slot.ty)?, parameters, hidden, definition: slot.definition, name: slot.name });
        }
        for ty in &original.session_meanings {
            self.meter.nodes(1)?;
            snapshot.0.session_meanings.push(ty.as_ref().map(|ty| self.ty(ty)).transpose()?);
        }
        for target in &original.host_targets {
            self.meter.nodes(1)?;
            let origin = self.origin(&target.origin)?;
            snapshot.0.host_targets.push(super::IndexedTarget { origin, site: target.site, target: self.implementation(&target.target)? });
        }
        for usage in &original.host_uses {
            self.meter.nodes(1)?;
            let origin = self.origin(&usage.origin)?;
            let mut lowered = crate::vm::admission::copy_type(&usage.callable, Rc::clone(&self.meter))?;
            lowered.0.extend(self.types(&usage.meanings)?);
            let source = self.contract_use(&usage.usage)?;
            let meanings = lowered.0.split_off(1);
            snapshot.0.host_uses.push(super::IndexedUse { node: usage.node, origin, site: usage.site, usage: source, callable: lowered.0.pop().expect("use callable"), meanings });
        }
        for row in &original.host_rows {
            self.meter.nodes(1)?;
            let mut lowered = crate::vm::admission::copy_type(&row.callable, Rc::clone(&self.meter))?;
            lowered.0.extend(self.types(&row.meanings)?);
            let usage = self.contract_use(&row.usage)?;
            let meanings = lowered.0.split_off(1);
            snapshot.0.host_rows.push(super::IndexedRow { dispatch: row.dispatch, row: row.row, usage, callable: lowered.0.pop().expect("row callable"), meanings });
        }
        self.meter.nodes(original.host_checked.len())?;
        self.meter.edges(original.host_checked.len())?;
        for checked in &original.host_checked {
            snapshot.0.host_checked.push(crate::typed::DeclaredExpression { origin: self.origin(&checked.origin)?, value: checked.value, resolved: Rc::clone(&checked.resolved), typed: Rc::clone(&checked.typed) });
        }
        for (node, constant) in &original.prepared {
            self.meter.nodes(1)?;
            snapshot.0.prepared.insert(*node, self.constant(constant)?);
        }
        // No subsequent logical failure may publish a partial original cache.
        snapshot.0.resource_cache = original.resource_cache.preserving_copy(original.meanings.len(), &self.meter)?;
        Ok(core::mem::take(&mut snapshot.0))
    }
}

#[derive(Default)]
struct Constants(Vec<ir::Constant>);
impl Drop for Constants {
    fn drop(&mut self) {
        while let Some(constant) = self.0.pop() {
            match constant {
                ir::Constant::Sequence(parts) | ir::Constant::Tuple(parts) | ir::Constant::Record { fields: parts, .. } => self.0.extend(parts),
                ir::Constant::Packed { value, .. } => self.0.push(*value),
                ir::Constant::Unit | ir::Constant::Integer { .. } | ir::Constant::F32(_) | ir::Constant::F64(_) | ir::Constant::Text(_) => {},
            }
        }
    }
}
impl Copier {
    fn constant(&self, root: &ir::Constant) -> Result<ir::Constant, RunBound> {
        enum Job<'a> { Read(&'a ir::Constant), Finish(&'a ir::Constant, usize) }
        self.meter.edges(1)?;
        let mut pending = alloc::vec![Job::Read(root)];
        let mut done = Constants::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                Job::Read(constant) => {
                    self.meter.nodes(1)?;
                    match constant {
                        ir::Constant::Unit => done.0.push(ir::Constant::Unit),
                        ir::Constant::Integer { negative, magnitude } => {
                            self.meter.work(u64::try_from(magnitude.bit_length().div_ceil(64)).map_err(|_| RunBound::Work)?)?;
                            done.0.push(ir::Constant::Integer { negative: *negative, magnitude: magnitude.clone() });
                        }
                        ir::Constant::F32(bits) => done.0.push(ir::Constant::F32(*bits)),
                        ir::Constant::F64(bits) => done.0.push(ir::Constant::F64(*bits)),
                        ir::Constant::Text(text) => done.0.push(ir::Constant::Text(self.text(text)?)),
                        ir::Constant::Sequence(parts) | ir::Constant::Tuple(parts) | ir::Constant::Record { fields: parts, .. } => {
                            self.meter.edges(parts.len().checked_add(1).ok_or(RunBound::Edges)?)?;
                            pending.push(Job::Finish(constant, parts.len()));
                            pending.extend(parts.iter().rev().map(Job::Read));
                        }
                        ir::Constant::Packed { value, .. } => {
                            self.meter.edges(2)?;
                            pending.push(Job::Finish(constant, 1));
                            pending.push(Job::Read(value));
                        }
                    }
                }
                Job::Finish(constant, count) => {
                    let mut parts = Constants(done.0.split_off(done.0.len() - count));
                    let constant = match constant {
                        ir::Constant::Sequence(_) => ir::Constant::Sequence(core::mem::take(&mut parts.0)),
                        ir::Constant::Tuple(_) => ir::Constant::Tuple(core::mem::take(&mut parts.0)),
                        ir::Constant::Record { meaning, constructor, .. } => ir::Constant::Record { meaning: *meaning, constructor: *constructor, fields: core::mem::take(&mut parts.0) },
                        ir::Constant::Packed { source, target, .. } => ir::Constant::Packed { source: Rc::clone(source), target: Rc::clone(target), value: Box::new(parts.0.pop().expect("packed constant payload")) },
                        ir::Constant::Unit | ir::Constant::Integer { .. } | ir::Constant::F32(_) | ir::Constant::F64(_) | ir::Constant::Text(_) => unreachable!("leaf constant has no finish job"),
                    };
                    done.0.push(constant);
                }
            }
        }
        Ok(done.0.pop().expect("one copied constant"))
    }
}

/// Own partially built tables until every fallible reservation succeeds.
/// Any failed deep copy destroys its accumulated recursive syntax iteratively.
struct TableCopy(ir::Tables);
impl Drop for TableCopy {
    fn drop(&mut self) {
        let tables = &mut self.0;
        let mut types = Forest::default();
        let mut predicates = Predicates::default();
        let mut source_types = SourceTypes::default();
        for meaning in &mut tables.meanings {
            for constructor in &mut meaning.constructors {
                for field in &mut constructor.fields { types.0.push(core::mem::replace(&mut field.ty, ir::Type::Unit)); }
            }
        }
        for dispatch in &mut tables.dispatch {
            for row in &mut dispatch.rows {
                types.0.push(core::mem::replace(&mut row.ty, ir::Type::Unit));
                types.0.push(core::mem::replace(&mut row.receiver, ir::Type::Unit));
                types.0.extend(row.argument.take());
                drain_implementation(core::mem::replace(&mut row.target, ir::Implementation::Field(0)), &mut types);
            }
        }
        for definition in &mut tables.definitions { types.0.push(core::mem::replace(&mut definition.ty, ir::Type::Unit)); }
        for declaration in &mut tables.declarations { types.0.push(core::mem::replace(&mut declaration.ty, ir::Type::Unit)); }
        for entry in &mut tables.entries { predicates.0.push(core::mem::replace(&mut entry.predicate, ir::Predicate::All(Vec::new()))); }
        for node in &mut tables.nodes {
            types.0.push(core::mem::replace(&mut node.ty, ir::Type::Unit));
            drain_kind(core::mem::replace(&mut node.kind, ir::Kind::Declared(0)), &mut types, &mut predicates);
        }
        for slot in &mut tables.slots { types.0.push(core::mem::replace(&mut slot.ty, ir::Type::Unit)); }
        for slot in &mut tables.session_meanings { types.0.extend(slot.take()); }
        for target in &mut tables.host_targets { drain_implementation(core::mem::replace(&mut target.target, ir::Implementation::Field(0)), &mut types); }
        for usage in &mut tables.host_uses {
            types.0.push(core::mem::replace(&mut usage.callable, ir::Type::Unit));
            types.0.append(&mut usage.meanings);
            drain_usage(&mut usage.usage, &mut source_types);
        }
        for row in &mut tables.host_rows {
            types.0.push(core::mem::replace(&mut row.callable, ir::Type::Unit));
            types.0.append(&mut row.meanings);
            drain_usage(&mut row.usage, &mut source_types);
        }
        drop(Constants(core::mem::take(&mut tables.prepared).into_values().collect()));
    }
}
fn drain_usage(usage: &mut super::ContractUse, types: &mut SourceTypes) {
    types.0.push(core::mem::replace(&mut usage.callable, crate::types::Type::Unit));
    types.0.append(&mut usage.meanings);
    types.0.extend(usage.receiver.take());
}
fn drain_implementation(target: ir::Implementation, types: &mut Forest) {
    match target {
        ir::Implementation::Definition { meanings, .. } => types.0.extend(meanings),
        ir::Implementation::Derived { ty, .. } => types.0.push(ty),
        ir::Implementation::Field(_) | ir::Implementation::Declared(_) => {},
    }
}
fn drain_kind(kind: ir::Kind, types: &mut Forest, predicates: &mut Predicates) {
    use ir::Kind as K;
    match kind {
        K::Convert { from, to, parameter, target, .. } => { types.0.extend([from, to]); predicates.0.extend([parameter, target]); }
        K::Local { meanings, .. } | K::Capture { meanings, .. } | K::Definition { meanings, .. } => types.0.extend(meanings),
        K::Derived { ty, .. } | K::Repeat { length: ty, .. } | K::Pack { tag: ty, .. } => types.0.push(ty),
        K::Dispatch { receiver: ir::Receiver::Meaning(ty), .. } => types.0.push(ty),
        K::Function { arms, .. } => { for arm in arms { drop(Patterns(arm.patterns)); } }
        K::Bind { pattern, .. } | K::Lift { pattern, .. } => drop(Patterns(alloc::vec![pattern])),
        K::Cast { from, to, .. } => types.0.extend([from, to]),
        K::Timing { .. } | K::Literal { .. } | K::Declared(_) | K::Construct { .. } | K::Constructor { .. } | K::Ordering { .. } | K::Field { .. } | K::Tuple(_) | K::Array(_) | K::Dispatch { receiver: ir::Receiver::Value(_), .. } | K::Call { .. } | K::If { .. } | K::Block(_) | K::With { .. } | K::Pipe { .. } | K::Marked { .. } | K::Or { .. } | K::And { .. } | K::Enter { .. } => {},
    }
}

#[cfg(test)]
mod table_tests {
    use super::*;
    use crate::admission::ProducerLimits;

    #[test]
    fn full_original_tables_copy_seeds_same_nominal_context_after_all_reservations() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub type resource Handle<T>\npub take: () -> (Handle<Integer>, Vec<Handle<String>>)\n").unwrap();
        let module = crate::parse::parse(crate::lex::lex("use host\nhost.take ()")).unwrap();
        let unit = crate::check::check(&module, &declarations, &[], crate::check::Options::default()).unwrap();
        let original = unit.tables();
        let before = original.resource_cache.len();
        let refused = Copier { meter: Rc::new(RunMeter::new(ProducerLimits { nodes: 0, ..ProducerLimits::default() })) };
        assert!(refused.tables(&original).is_err());
        assert_eq!(original.resource_cache.len(), before);
        let copied = Copier { meter: Rc::new(RunMeter::new(ProducerLimits::default())) }.tables(&original).unwrap();
        assert_eq!(copied, *original);
        assert_eq!(original.resource_cache.len(), original.meanings.len());
        for index in 0..original.meanings.len() {
            assert!(Rc::ptr_eq(&original.resource_cache.stamp(index), &copied.resource_cache.stamp(index)));
        }
        assert!(!Rc::ptr_eq(&original.resource_cache.stamp(0), &copied.clone().resource_cache.stamp(0)));
        drop(TableCopy(copied));
    }
}
