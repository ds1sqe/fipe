//! Metered HIR copies and iterative cleanup of partially copied patterns and arms.
pub mod tables;

use crate::hir::{
    self,
    owned::{Forest, Predicates},
    Kind as K,
};
use crate::meter::{declarations::Error, PrepareError, RunBound, RunMeter};
use crate::value::typework;
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};

pub fn prepare_error(error: Error, meter: &RunMeter) -> PrepareError {
    meter
        .exhausted()
        .map_or(PrepareError::InvalidDeclarations(error), |bound| {
            PrepareError::LimitExceeded { bound }
        })
}

pub struct Copier {
    pub meter: Rc<RunMeter>,
}
impl Copier {
    pub fn operation(
        &self,
        operation: &hir::host::Operation,
    ) -> Result<hir::host::Operation, RunBound> {
        let hir::host::Operation::SelectedRow {
            block,
            dispatch,
            row,
            receiver,
            bindings,
        } = operation
        else {
            return Ok(operation.clone());
        };
        self.meter.edges(bindings.len())?;
        let mut types = typework::copy_type(receiver, &self.meter)?;
        for (_, ty) in bindings {
            types.0.push(self.ty(ty)?);
        }
        let receiver = types.0.remove(0);
        Ok(hir::host::Operation::SelectedRow {
            block: *block,
            dispatch: *dispatch,
            row: *row,
            receiver,
            bindings: bindings
                .iter()
                .map(|(index, _)| *index)
                .zip(core::mem::take(&mut types.0))
                .collect(),
        })
    }
    pub fn ty(&self, ty: &hir::Type) -> Result<hir::Type, RunBound> {
        Ok(typework::copy_type(ty, &self.meter)?
            .0
            .pop()
            .expect("one copied type"))
    }
    pub fn types(
        &self,
        types: &[hir::Type],
    ) -> Result<Vec<hir::Type>, RunBound> {
        self.meter.edges(types.len())?;
        let mut copied = Forest::default();
        for ty in types {
            copied.0.push(self.ty(ty)?);
        }
        Ok(core::mem::take(&mut copied.0))
    }
    fn predicate(
        &self,
        predicate: &hir::Predicate,
    ) -> Result<hir::Predicate, RunBound> {
        Ok(typework::copy_predicate(predicate, &self.meter)?
            .0
            .pop()
            .expect("one copied predicate"))
    }
    fn text(&self, text: &str) -> Result<String, RunBound> {
        crate::meter::copy_text(&self.meter, text)
    }
    pub fn scalars<T: Clone>(&self, values: &[T]) -> Result<Vec<T>, RunBound> {
        self.meter.edges(values.len())?;
        Ok(values.to_vec())
    }
    pub fn implementation(
        &self,
        target: &hir::Implementation,
    ) -> Result<hir::Implementation, RunBound> {
        self.meter.nodes(1)?;
        Ok(match target {
            hir::Implementation::Field(index) => {
                hir::Implementation::Field(*index)
            }
            hir::Implementation::Declared(index) => {
                hir::Implementation::Declared(*index)
            }
            hir::Implementation::Definition { index, meanings } => {
                hir::Implementation::Definition {
                    index: *index,
                    meanings: self.types(meanings)?,
                }
            }
            hir::Implementation::Derived { kind, ty } => {
                hir::Implementation::Derived {
                    kind: *kind,
                    ty: self.ty(ty)?,
                }
            }
        })
    }
    pub fn row(
        &self,
        row: &hir::DispatchRow,
    ) -> Result<hir::DispatchRow, RunBound> {
        self.meter.nodes(1)?;
        let mut types = typework::copy_type(&row.ty, &self.meter)?;
        types.0.push(self.ty(&row.receiver)?);
        if let Some(argument) = &row.argument {
            types.0.push(self.ty(argument)?);
        }
        let target = self.implementation(&row.target)?;
        let argument = row
            .argument
            .as_ref()
            .map(|_| types.0.pop().expect("row argument"));
        let receiver = types.0.pop().expect("row receiver");
        let ty = types.0.pop().expect("row callable");
        Ok(hir::DispatchRow {
            input_contract: row.input_contract,
            ty,
            declared_arity: row.declared_arity,
            receiver,
            receiver_spot: row.receiver_spot,
            argument,
            target,
        })
    }
    fn receiver(
        &self,
        receiver: &hir::Receiver,
    ) -> Result<hir::Receiver, RunBound> {
        Ok(match receiver {
            hir::Receiver::Value(value) => hir::Receiver::Value(*value),
            hir::Receiver::Meaning(ty) => hir::Receiver::Meaning(self.ty(ty)?),
        })
    }
    fn form(&self, form: &hir::Form) -> Result<hir::Form, RunBound> {
        let magnitude = |n: &crate::token::Magnitude| -> Result<crate::token::Magnitude, RunBound> {
            self.meter.work(u64::try_from(n.bit_length().div_ceil(64)).map_err(|_| RunBound::Work)?)?;
            Ok(n.clone())
        };
        Ok(match form {
            hir::Form::Unit => hir::Form::Unit,
            hir::Form::Whole {
                negative,
                magnitude: n,
                radix,
                digits,
            } => hir::Form::Whole {
                negative: *negative,
                magnitude: magnitude(n)?,
                radix: *radix,
                digits: *digits,
            },
            hir::Form::Fraction {
                negative,
                digits,
                exponent_negative,
                exponent,
            } => hir::Form::Fraction {
                negative: *negative,
                digits: magnitude(digits)?,
                exponent_negative: *exponent_negative,
                exponent: magnitude(exponent)?,
            },
            hir::Form::Text(text) => hir::Form::Text(self.text(text)?),
            hir::Form::Bytes(bytes) => hir::Form::Bytes(self.scalars(bytes)?),
        })
    }

    pub fn pattern(
        &self,
        root: &hir::Pattern,
    ) -> Result<hir::Pattern, RunBound> {
        enum Job<'a> {
            Read(&'a hir::Pattern),
            Finish(&'a hir::Pattern, usize),
        }
        self.meter.edges(1)?;
        let mut pending = alloc::vec![Job::Read(root)];
        let mut done = Patterns::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                Job::Read(pattern) => {
                    let children = self.pattern_children(pattern)?;
                    pending.push(Job::Finish(pattern, children.len()));
                    pending.extend(children.into_iter().rev().map(Job::Read));
                }
                Job::Finish(pattern, count) => {
                    self.finish_pattern(pattern, count, &mut done)?;
                }
            }
        }
        Ok(done.0.pop().expect("one copied pattern"))
    }

    fn pattern_children<'a>(
        &self,
        pattern: &'a hir::Pattern,
    ) -> Result<Vec<&'a hir::Pattern>, RunBound> {
        self.meter.nodes(1)?;
        Ok(match &pattern.kind {
            hir::PatternKind::Constructor { parts, .. }
            | hir::PatternKind::List(parts)
            | hir::PatternKind::Tuple(parts) => {
                self.meter.edges(
                    parts.len().checked_add(1).ok_or(RunBound::Edges)?,
                )?;
                parts.iter().collect()
            }
            hir::PatternKind::Record { fields, .. } => {
                self.meter.edges(
                    fields.len().checked_add(1).ok_or(RunBound::Edges)?,
                )?;
                fields.iter().map(|(_, value)| value).collect()
            }
            hir::PatternKind::Side { payload, .. } => {
                self.meter.edges(usize::from(payload.is_some()) + 1)?;
                payload.iter().map(Box::as_ref).collect()
            }
            hir::PatternKind::Gate { payload, .. }
            | hir::PatternKind::Tag { payload, .. } => {
                self.meter.edges(2)?;
                alloc::vec![payload.as_ref()]
            }
            hir::PatternKind::Any
            | hir::PatternKind::Slot(_)
            | hir::PatternKind::Literal { .. } => Vec::new(),
        })
    }

    fn finish_pattern(
        &self,
        pattern: &hir::Pattern,
        count: usize,
        done: &mut Patterns,
    ) -> Result<(), RunBound> {
        let mut parts = Patterns(done.0.split_off(done.0.len() - count));
        let kind = match &pattern.kind {
            hir::PatternKind::Any => hir::PatternKind::Any,
            hir::PatternKind::Slot(slot) => hir::PatternKind::Slot(*slot),
            hir::PatternKind::Literal {
                value,
                equality,
                self_spot,
            } => hir::PatternKind::Literal {
                value: *value,
                equality: *equality,
                self_spot: *self_spot,
            },
            hir::PatternKind::Constructor {
                meaning,
                constructor,
                ..
            } => hir::PatternKind::Constructor {
                meaning: *meaning,
                constructor: *constructor,
                parts: core::mem::take(&mut parts.0),
            },
            hir::PatternKind::Record {
                meaning,
                constructor,
                fields,
            } => hir::PatternKind::Record {
                meaning: *meaning,
                constructor: *constructor,
                fields: fields
                    .iter()
                    .map(|(field, _)| *field)
                    .zip(core::mem::take(&mut parts.0))
                    .collect(),
            },
            hir::PatternKind::Side { good, .. } => hir::PatternKind::Side {
                good: *good,
                payload: parts.0.pop().map(Box::new),
            },
            hir::PatternKind::Gate { predicate, .. } => {
                hir::PatternKind::Gate {
                    predicate: self.predicate(predicate)?,
                    payload: Box::new(parts.0.pop().expect("gate payload")),
                }
            }
            hir::PatternKind::Tag { meaning, .. } => hir::PatternKind::Tag {
                meaning: *meaning,
                payload: Box::new(parts.0.pop().expect("tag payload")),
            },
            hir::PatternKind::List(_) => {
                hir::PatternKind::List(core::mem::take(&mut parts.0))
            }
            hir::PatternKind::Tuple(_) => {
                hir::PatternKind::Tuple(core::mem::take(&mut parts.0))
            }
        };
        done.0.push(hir::Pattern {
            span: pattern.span,
            kind,
        });
        Ok(())
    }

    fn kind(&self, kind: &hir::Kind) -> Result<hir::Kind, RunBound> {
        self.meter.nodes(1)?;
        Ok(match kind {
            K::Timing { phase, value } => Self::timing(*phase, *value),
            K::Convert {
                callee,
                mode,
                from,
                to,
                parameter,
                target,
            } => self.convert(*callee, *mode, from, to, parameter, target)?,
            K::Literal { form, reader } => self.literal(form, *reader)?,
            K::Local { slot, meanings } => self.local(*slot, meanings)?,
            K::Capture { slot, meanings } => self.capture(*slot, meanings)?,
            K::Definition { index, meanings } => {
                self.definition(*index, meanings)?
            }
            K::Declared(index) => Self::declared(*index),
            K::Derived { kind, ty } => self.derived(*kind, ty)?,
            K::Construct {
                meaning,
                constructor,
                fields,
            } => self.construct(*meaning, *constructor, fields)?,
            K::Constructor {
                meaning,
                constructor,
                fields,
            } => self.constructor(*meaning, *constructor, fields)?,
            K::Ordering { value, accepted } => {
                self.ordering(*value, accepted)?
            }
            K::Field { value, index } => Self::field(*value, *index),
            K::Tuple(parts) => self.tuple(parts)?,
            K::Array(parts) => self.array(parts)?,
            K::Repeat { value, length } => self.repeat(*value, length)?,
            K::Dispatch { receiver, member } => {
                self.dispatch(receiver, *member)?
            }
            K::Call {
                callee,
                slots,
                supplies,
                defaults,
                open,
            } => self.call(*callee, slots, supplies, defaults, open)?,
            K::Function {
                parameters,
                hidden,
                captures,
                arms,
            } => self.function(parameters, hidden, captures, arms)?,
            K::If {
                condition,
                then_body,
                else_body,
            } => Self::if_kind(*condition, *then_body, *else_body),
            K::Block(parts) => self.block(parts)?,
            K::Bind { pattern, value } => self.bind(pattern, *value)?,
            K::With { key, value, body } => Self::with(*key, *value, *body),
            K::Lift {
                pattern,
                value,
                body,
                rebuild,
            } => self.lift(pattern, *value, *body, *rebuild)?,
            K::Pipe { left, stage } => Self::pipe(*left, *stage),
            K::Marked {
                good,
                left,
                stage,
                rebuild,
            } => Self::marked(*good, *left, *stage, *rebuild),
            K::Or { mode, left, right } => Self::or(*mode, *left, *right),
            K::And {
                mode,
                rebuild,
                left,
                right,
            } => Self::and(*mode, *rebuild, *left, *right),
            K::Cast {
                operation,
                row,
                from,
                to,
                value,
            } => self.cast(*operation, *row, from, to, *value)?,
            K::Pack { tag, value } => self.pack(tag, *value)?,
            K::Enter { entry, value } => Self::enter(*entry, *value),
        })
    }

    fn local(
        &self,
        slot: usize,
        meanings: &[hir::Type],
    ) -> Result<K, RunBound> {
        Ok(K::Local {
            slot,
            meanings: self.types(meanings)?,
        })
    }

    fn capture(
        &self,
        slot: usize,
        meanings: &[hir::Type],
    ) -> Result<K, RunBound> {
        Ok(K::Capture {
            slot,
            meanings: self.types(meanings)?,
        })
    }

    fn definition(
        &self,
        index: usize,
        meanings: &[hir::Type],
    ) -> Result<K, RunBound> {
        Ok(K::Definition {
            index,
            meanings: self.types(meanings)?,
        })
    }

    const fn declared(index: usize) -> K {
        K::Declared(index)
    }

    fn derived(
        &self,
        kind: hir::Derived,
        ty: &hir::Type,
    ) -> Result<K, RunBound> {
        Ok(K::Derived {
            kind,
            ty: self.ty(ty)?,
        })
    }

    fn dispatch(
        &self,
        receiver: &hir::Receiver,
        member: usize,
    ) -> Result<K, RunBound> {
        Ok(K::Dispatch {
            receiver: self.receiver(receiver)?,
            member,
        })
    }

    fn literal(
        &self,
        form: &hir::Form,
        reader: Option<usize>,
    ) -> Result<K, RunBound> {
        Ok(K::Literal {
            form: self.form(form)?,
            reader,
        })
    }

    fn construct(
        &self,
        meaning: usize,
        constructor: usize,
        fields: &[usize],
    ) -> Result<K, RunBound> {
        Ok(K::Construct {
            meaning,
            constructor,
            fields: self.scalars(fields)?,
        })
    }

    fn constructor(
        &self,
        meaning: usize,
        constructor: usize,
        fields: &[usize],
    ) -> Result<K, RunBound> {
        Ok(K::Constructor {
            meaning,
            constructor,
            fields: self.scalars(fields)?,
        })
    }

    fn ordering(
        &self,
        value: usize,
        accepted: &[usize],
    ) -> Result<K, RunBound> {
        Ok(K::Ordering {
            value,
            accepted: self.scalars(accepted)?,
        })
    }

    const fn field(value: usize, index: usize) -> K {
        K::Field { value, index }
    }

    fn tuple(&self, parts: &[usize]) -> Result<K, RunBound> {
        Ok(K::Tuple(self.scalars(parts)?))
    }

    fn array(&self, parts: &[usize]) -> Result<K, RunBound> {
        Ok(K::Array(self.scalars(parts)?))
    }

    fn repeat(&self, value: usize, length: &hir::Type) -> Result<K, RunBound> {
        Ok(K::Repeat {
            value,
            length: self.ty(length)?,
        })
    }

    fn call(
        &self,
        callee: usize,
        slots: &[usize],
        supplies: &[hir::Supply],
        defaults: &[(usize, usize)],
        open: &[usize],
    ) -> Result<K, RunBound> {
        Ok(K::Call {
            callee,
            slots: self.scalars(slots)?,
            supplies: self.scalars(supplies)?,
            defaults: self.scalars(defaults)?,
            open: self.scalars(open)?,
        })
    }

    fn function(
        &self,
        parameters: &[usize],
        hidden: &[usize],
        captures: &[usize],
        arms: &[hir::Arm],
    ) -> Result<K, RunBound> {
        Ok(K::Function {
            parameters: self.scalars(parameters)?,
            hidden: self.scalars(hidden)?,
            captures: self.scalars(captures)?,
            arms: self.function_arms(arms)?,
        })
    }

    fn function_arms(
        &self,
        arms: &[hir::Arm],
    ) -> Result<Vec<hir::Arm>, RunBound> {
        self.meter.edges(arms.len())?;
        let mut copied = Arms::default();
        for arm in arms {
            self.meter.nodes(1)?;
            self.meter.edges(arm.patterns.len())?;
            let mut patterns = Patterns::default();
            for pattern in &arm.patterns {
                patterns.0.push(self.pattern(pattern)?);
            }
            copied.0.push(hir::Arm {
                span: arm.span,
                patterns: core::mem::take(&mut patterns.0),
                guard: arm.guard,
                body: arm.body,
            });
        }
        Ok(core::mem::take(&mut copied.0))
    }

    const fn timing(phase: hir::Phase, value: usize) -> K {
        K::Timing { phase, value }
    }

    const fn if_kind(
        condition: usize,
        then_body: usize,
        else_body: usize,
    ) -> K {
        K::If {
            condition,
            then_body,
            else_body,
        }
    }

    fn block(&self, parts: &[usize]) -> Result<K, RunBound> {
        Ok(K::Block(self.scalars(parts)?))
    }

    fn bind(
        &self,
        pattern: &hir::Pattern,
        value: usize,
    ) -> Result<K, RunBound> {
        Ok(K::Bind {
            pattern: self.pattern(pattern)?,
            value,
        })
    }

    const fn with(key: usize, value: usize, body: usize) -> K {
        K::With { key, value, body }
    }

    fn lift(
        &self,
        pattern: &hir::Pattern,
        value: usize,
        body: usize,
        rebuild: hir::Rebuild,
    ) -> Result<K, RunBound> {
        Ok(K::Lift {
            pattern: self.pattern(pattern)?,
            value,
            body,
            rebuild,
        })
    }

    const fn pipe(left: usize, stage: usize) -> K {
        K::Pipe { left, stage }
    }

    const fn marked(
        good: bool,
        left: usize,
        stage: usize,
        rebuild: hir::Rebuild,
    ) -> K {
        K::Marked {
            good,
            left,
            stage,
            rebuild,
        }
    }

    const fn or(mode: hir::Mode, left: usize, right: usize) -> K {
        K::Or { mode, left, right }
    }

    const fn and(
        mode: hir::Mode,
        rebuild: Option<hir::Rebuild>,
        left: usize,
        right: usize,
    ) -> K {
        K::And {
            mode,
            rebuild,
            left,
            right,
        }
    }

    const fn enter(entry: usize, value: usize) -> K {
        K::Enter { entry, value }
    }

    fn convert(
        &self,
        callee: Option<usize>,
        mode: hir::ConversionMode,
        from: &hir::Type,
        to: &hir::Type,
        parameter: &hir::Predicate,
        target: &hir::Predicate,
    ) -> Result<K, RunBound> {
        let mut types = typework::copy_type(from, &self.meter)?;
        types.0.push(self.ty(to)?);
        let mut predicates = typework::copy_predicate(parameter, &self.meter)?;
        predicates.0.push(self.predicate(target)?);
        let target = predicates.0.pop().expect("conversion target");
        let parameter = predicates.0.pop().expect("conversion parameter");
        let to = types.0.pop().expect("conversion target type");
        let from = types.0.pop().expect("conversion source type");
        Ok(K::Convert {
            callee,
            mode,
            from,
            to,
            parameter,
            target,
        })
    }

    fn cast(
        &self,
        operation: Option<usize>,
        row: hir::CastRow,
        from: &hir::Type,
        to: &hir::Type,
        value: usize,
    ) -> Result<K, RunBound> {
        let mut types = typework::copy_type(from, &self.meter)?;
        types.0.push(self.ty(to)?);
        let to = types.0.pop().expect("cast target");
        let from = types.0.pop().expect("cast source");
        Ok(K::Cast {
            operation,
            row,
            from,
            to,
            value,
        })
    }

    fn pack(&self, tag: &hir::Type, value: usize) -> Result<K, RunBound> {
        Ok(K::Pack {
            tag: self.ty(tag)?,
            value,
        })
    }
}

#[derive(Default)]
struct Arms(Vec<hir::Arm>);
impl Drop for Arms {
    fn drop(&mut self) {
        for arm in self.0.drain(..) {
            drop(Patterns(arm.patterns));
        }
    }
}

#[derive(Default)]
pub struct Patterns(pub Vec<hir::Pattern>);
impl Drop for Patterns {
    fn drop(&mut self) {
        while let Some(pattern) = self.0.pop() {
            match pattern.kind {
                hir::PatternKind::Constructor { parts, .. }
                | hir::PatternKind::List(parts)
                | hir::PatternKind::Tuple(parts) => self.0.extend(parts),
                hir::PatternKind::Record { fields, .. } => {
                    self.0.extend(fields.into_iter().map(|(_, value)| value));
                }
                hir::PatternKind::Side { payload, .. } => {
                    self.0.extend(payload.map(|value| *value));
                }
                hir::PatternKind::Gate { predicate, payload } => {
                    drop(Predicates(alloc::vec![predicate]));
                    self.0.push(*payload);
                }
                hir::PatternKind::Tag { payload, .. } => self.0.push(*payload),
                hir::PatternKind::Any
                | hir::PatternKind::Slot(_)
                | hir::PatternKind::Literal { .. } => {}
            }
        }
    }
}
