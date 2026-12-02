mod source_types;
pub mod tables;

use crate::hir::{
    self,
    owned::{Forest, Predicates},
};
use crate::meter::{interface::Error, PrepareError, RunBound, RunMeter};
use crate::value::typework;
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
use tables::TableCopy;

pub struct WithdrawalPreview {
    pub(crate) tables: TableCopy,
    pub(crate) files: Vec<(String, crate::ast::Module)>,
    pub(crate) source: String,
}
pub fn prepare_error(error: Error, meter: &RunMeter) -> PrepareError {
    meter
        .exhausted()
        .map_or(PrepareError::InvalidDeclarations(error), |bound| {
            PrepareError::LimitExceeded { bound }
        })
}

pub struct Copier {
    pub(crate) meter: Rc<RunMeter>,
}
impl Copier {
    pub(crate) fn operation(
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
    pub(crate) fn ty(&self, ty: &hir::Type) -> Result<hir::Type, RunBound> {
        Ok(typework::copy_type(ty, &self.meter)?
            .0
            .pop()
            .expect("one copied type"))
    }
    pub(crate) fn types(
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
        crate::typed::transfer::copy_text(&self.meter, text)
    }
    pub(crate) fn scalars<T: Clone>(
        &self,
        values: &[T],
    ) -> Result<Vec<T>, RunBound> {
        self.meter.edges(values.len())?;
        Ok(values.to_vec())
    }
    pub(crate) fn implementation(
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
    pub(crate) fn row(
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
    #[allow(
        clippy::too_many_lines,
        reason = "one worklist copy with an arm per pattern variant"
    )]
    pub(crate) fn pattern(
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
                    self.meter.nodes(1)?;
                    let children: Vec<_> = match &pattern.kind {
                        hir::PatternKind::Constructor { parts, .. }
                        | hir::PatternKind::List(parts)
                        | hir::PatternKind::Tuple(parts) => {
                            self.meter.edges(
                                parts
                                    .len()
                                    .checked_add(1)
                                    .ok_or(RunBound::Edges)?,
                            )?;
                            parts.iter().collect()
                        }
                        hir::PatternKind::Record { fields, .. } => {
                            self.meter.edges(
                                fields
                                    .len()
                                    .checked_add(1)
                                    .ok_or(RunBound::Edges)?,
                            )?;
                            fields.iter().map(|(_, value)| value).collect()
                        }
                        hir::PatternKind::Side { payload, .. } => {
                            self.meter
                                .edges(usize::from(payload.is_some()) + 1)?;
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
                    };
                    pending.push(Job::Finish(pattern, children.len()));
                    pending.extend(children.into_iter().rev().map(Job::Read));
                }
                Job::Finish(pattern, count) => {
                    let mut parts =
                        Patterns(done.0.split_off(done.0.len() - count));
                    let kind = match &pattern.kind {
                        hir::PatternKind::Any => hir::PatternKind::Any,
                        hir::PatternKind::Slot(slot) => {
                            hir::PatternKind::Slot(*slot)
                        }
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
                        hir::PatternKind::Side { good, .. } => {
                            hir::PatternKind::Side {
                                good: *good,
                                payload: parts.0.pop().map(Box::new),
                            }
                        }
                        hir::PatternKind::Gate { predicate, .. } => {
                            hir::PatternKind::Gate {
                                predicate: self.predicate(predicate)?,
                                payload: Box::new(
                                    parts.0.pop().expect("gate payload"),
                                ),
                            }
                        }
                        hir::PatternKind::Tag { meaning, .. } => {
                            hir::PatternKind::Tag {
                                meaning: *meaning,
                                payload: Box::new(
                                    parts.0.pop().expect("tag payload"),
                                ),
                            }
                        }
                        hir::PatternKind::List(_) => hir::PatternKind::List(
                            core::mem::take(&mut parts.0),
                        ),
                        hir::PatternKind::Tuple(_) => hir::PatternKind::Tuple(
                            core::mem::take(&mut parts.0),
                        ),
                    };
                    done.0.push(hir::Pattern {
                        span: pattern.span,
                        kind,
                    });
                }
            }
        }
        Ok(done.0.pop().expect("one copied pattern"))
    }
    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive copy with an arm per IR node kind"
    )]
    fn kind(&self, kind: &hir::Kind) -> Result<hir::Kind, RunBound> {
        use hir::Kind as K;
        self.meter.nodes(1)?;
        Ok(match kind {
            K::Timing { phase, value } => K::Timing {
                phase: *phase,
                value: *value,
            },
            K::Convert {
                callee,
                mode,
                from,
                to,
                parameter,
                target,
            } => {
                let mut types = typework::copy_type(from, &self.meter)?;
                types.0.push(self.ty(to)?);
                let mut predicates =
                    typework::copy_predicate(parameter, &self.meter)?;
                predicates.0.push(self.predicate(target)?);
                let target = predicates.0.pop().expect("conversion target");
                let parameter =
                    predicates.0.pop().expect("conversion parameter");
                let to = types.0.pop().expect("conversion target type");
                let from = types.0.pop().expect("conversion source type");
                K::Convert {
                    callee: *callee,
                    mode: *mode,
                    from,
                    to,
                    parameter,
                    target,
                }
            }
            K::Literal { form, reader } => K::Literal {
                form: self.form(form)?,
                reader: *reader,
            },
            K::Local { slot, meanings } => K::Local {
                slot: *slot,
                meanings: self.types(meanings)?,
            },
            K::Capture { slot, meanings } => K::Capture {
                slot: *slot,
                meanings: self.types(meanings)?,
            },
            K::Definition { index, meanings } => K::Definition {
                index: *index,
                meanings: self.types(meanings)?,
            },
            K::Declared(index) => K::Declared(*index),
            K::Derived { kind, ty } => K::Derived {
                kind: *kind,
                ty: self.ty(ty)?,
            },
            K::Construct {
                meaning,
                constructor,
                fields,
            } => K::Construct {
                meaning: *meaning,
                constructor: *constructor,
                fields: self.scalars(fields)?,
            },
            K::Constructor {
                meaning,
                constructor,
                fields,
            } => K::Constructor {
                meaning: *meaning,
                constructor: *constructor,
                fields: self.scalars(fields)?,
            },
            K::Ordering { value, accepted } => K::Ordering {
                value: *value,
                accepted: self.scalars(accepted)?,
            },
            K::Field { value, index } => K::Field {
                value: *value,
                index: *index,
            },
            K::Tuple(parts) => K::Tuple(self.scalars(parts)?),
            K::Array(parts) => K::Array(self.scalars(parts)?),
            K::Repeat { value, length } => K::Repeat {
                value: *value,
                length: self.ty(length)?,
            },
            K::Dispatch { receiver, member } => K::Dispatch {
                receiver: self.receiver(receiver)?,
                member: *member,
            },
            K::Call {
                callee,
                slots,
                supplies,
                defaults,
                open,
            } => K::Call {
                callee: *callee,
                slots: self.scalars(slots)?,
                supplies: self.scalars(supplies)?,
                defaults: self.scalars(defaults)?,
                open: self.scalars(open)?,
            },
            K::Function {
                parameters,
                hidden,
                captures,
                arms,
            } => {
                let parameters = self.scalars(parameters)?;
                let hidden = self.scalars(hidden)?;
                let captures = self.scalars(captures)?;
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
                K::Function {
                    parameters,
                    hidden,
                    captures,
                    arms: core::mem::take(&mut copied.0),
                }
            }
            K::If {
                condition,
                then_body,
                else_body,
            } => K::If {
                condition: *condition,
                then_body: *then_body,
                else_body: *else_body,
            },
            K::Block(parts) => K::Block(self.scalars(parts)?),
            K::Bind { pattern, value } => K::Bind {
                pattern: self.pattern(pattern)?,
                value: *value,
            },
            K::With { key, value, body } => K::With {
                key: *key,
                value: *value,
                body: *body,
            },
            K::Lift {
                pattern,
                value,
                body,
                rebuild,
            } => K::Lift {
                pattern: self.pattern(pattern)?,
                value: *value,
                body: *body,
                rebuild: *rebuild,
            },
            K::Pipe { left, stage } => K::Pipe {
                left: *left,
                stage: *stage,
            },
            K::Marked {
                good,
                left,
                stage,
                rebuild,
            } => K::Marked {
                good: *good,
                left: *left,
                stage: *stage,
                rebuild: *rebuild,
            },
            K::Or { mode, left, right } => K::Or {
                mode: *mode,
                left: *left,
                right: *right,
            },
            K::And {
                mode,
                rebuild,
                left,
                right,
            } => K::And {
                mode: *mode,
                rebuild: *rebuild,
                left: *left,
                right: *right,
            },
            K::Cast {
                operation,
                row,
                from,
                to,
                value,
            } => {
                let mut types = typework::copy_type(from, &self.meter)?;
                types.0.push(self.ty(to)?);
                let to = types.0.pop().expect("cast target");
                let from = types.0.pop().expect("cast source");
                K::Cast {
                    operation: *operation,
                    row: *row,
                    from,
                    to,
                    value: *value,
                }
            }
            K::Pack { tag, value } => K::Pack {
                tag: self.ty(tag)?,
                value: *value,
            },
            K::Enter { entry, value } => K::Enter {
                entry: *entry,
                value: *value,
            },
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
pub struct Patterns(pub(crate) Vec<hir::Pattern>);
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

#[cfg(test)]
mod copy_tests;

#[cfg(test)]
mod table_tests;
