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
        Ok(ir::DispatchRow {
            input_contract: row.input_contract,
            ty: self.ty(&row.ty)?,
            declared_arity: row.declared_arity,
            receiver: self.ty(&row.receiver)?,
            receiver_spot: row.receiver_spot,
            argument: row.argument.as_ref().map(|ty| self.ty(ty)).transpose()?,
            target: self.implementation(&row.target)?,
        })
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
            K::Convert { callee, mode, from, to, parameter, target } => K::Convert { callee: *callee, mode: *mode, from: self.ty(from)?, to: self.ty(to)?, parameter: self.predicate(parameter)?, target: self.predicate(target)? },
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
                self.meter.edges(arms.len())?;
                let mut copied = Vec::new();
                for arm in arms {
                    self.meter.nodes(1)?;
                    self.meter.edges(arm.patterns.len())?;
                    let mut patterns = Patterns::default();
                    for pattern in &arm.patterns { patterns.0.push(self.pattern(pattern)?); }
                    copied.push(ir::Arm { span: arm.span, patterns: core::mem::take(&mut patterns.0), guard: arm.guard, body: arm.body });
                }
                K::Function { parameters: self.scalars(parameters)?, hidden: self.scalars(hidden)?, captures: self.scalars(captures)?, arms: copied }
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
            K::Cast { operation, row, from, to, value } => K::Cast { operation: *operation, row: *row, from: self.ty(from)?, to: self.ty(to)?, value: *value },
            K::Pack { tag, value } => K::Pack { tag: self.ty(tag)?, value: *value },
            K::Enter { entry, value } => K::Enter { entry: *entry, value: *value },
        })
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
