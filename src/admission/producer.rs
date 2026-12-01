//! Source-owned snapshots. Copies use the original representations and VM helpers.
use super::{RunBound, RunMeter};
use crate::{
    ir,
    library::SourceContext,
    value::resource::{Forest, Predicates},
};
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};

pub struct WithdrawalPreview {
    pub(crate) tables: TableCopy,
    pub(crate) files: Vec<(String, crate::ast::Module)>,
    pub(crate) source: String,
}
pub fn prepare_error(
    error: super::Error,
    meter: &RunMeter,
) -> super::PrepareError {
    meter
        .exhausted()
        .map_or(super::PrepareError::InvalidDeclarations(error), |bound| {
            super::PrepareError::LimitExceeded { bound }
        })
}

pub struct Copier {
    pub(crate) meter: Rc<RunMeter>,
}
impl Copier {
    pub(crate) fn operation(
        &self,
        operation: &super::Operation,
    ) -> Result<super::Operation, RunBound> {
        let super::Operation::SelectedRow {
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
        let mut types = crate::vm::admission::copy_type(receiver, &self.meter)?;
        for (_, ty) in bindings {
            types.0.push(self.ty(ty)?);
        }
        let receiver = types.0.remove(0);
        Ok(super::Operation::SelectedRow {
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
    pub(crate) fn ty(&self, ty: &ir::Type) -> Result<ir::Type, RunBound> {
        Ok(crate::vm::admission::copy_type(ty, &self.meter)?
            .0
            .pop()
            .expect("one copied type"))
    }
    pub(crate) fn types(
        &self,
        types: &[ir::Type],
    ) -> Result<Vec<ir::Type>, RunBound> {
        self.meter.edges(types.len())?;
        let mut copied = Forest::default();
        for ty in types {
            copied.0.push(self.ty(ty)?);
        }
        Ok(core::mem::take(&mut copied.0))
    }
    fn predicate(
        &self,
        predicate: &ir::Predicate,
    ) -> Result<ir::Predicate, RunBound> {
        Ok(
            crate::vm::admission::copy_predicate(predicate, &self.meter)?
                .0
                .pop()
                .expect("one copied predicate"),
        )
    }
    fn text(&self, text: &str) -> Result<String, RunBound> {
        self.meter
            .work(u64::try_from(text.len()).map_err(|_| RunBound::Work)?)?;
        Ok(String::from(text))
    }
    fn scalars<T: Clone>(&self, values: &[T]) -> Result<Vec<T>, RunBound> {
        self.meter.edges(values.len())?;
        Ok(values.to_vec())
    }
    pub(crate) fn implementation(
        &self,
        target: &ir::Implementation,
    ) -> Result<ir::Implementation, RunBound> {
        self.meter.nodes(1)?;
        Ok(match target {
            ir::Implementation::Field(index) => {
                ir::Implementation::Field(*index)
            }
            ir::Implementation::Declared(index) => {
                ir::Implementation::Declared(*index)
            }
            ir::Implementation::Definition { index, meanings } => {
                ir::Implementation::Definition {
                    index: *index,
                    meanings: self.types(meanings)?,
                }
            }
            ir::Implementation::Derived { kind, ty } => {
                ir::Implementation::Derived {
                    kind: *kind,
                    ty: self.ty(ty)?,
                }
            }
        })
    }
    pub(crate) fn row(
        &self,
        row: &ir::DispatchRow,
    ) -> Result<ir::DispatchRow, RunBound> {
        self.meter.nodes(1)?;
        let mut types = crate::vm::admission::copy_type(&row.ty, &self.meter)?;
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
        Ok(ir::DispatchRow {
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
        receiver: &ir::Receiver,
    ) -> Result<ir::Receiver, RunBound> {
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
            ir::Form::Whole {
                negative,
                magnitude: n,
                radix,
                digits,
            } => ir::Form::Whole {
                negative: *negative,
                magnitude: magnitude(n)?,
                radix: *radix,
                digits: *digits,
            },
            ir::Form::Fraction {
                negative,
                digits,
                exponent_negative,
                exponent,
            } => ir::Form::Fraction {
                negative: *negative,
                digits: magnitude(digits)?,
                exponent_negative: *exponent_negative,
                exponent: magnitude(exponent)?,
            },
            ir::Form::Text(text) => ir::Form::Text(self.text(text)?),
            ir::Form::Bytes(bytes) => ir::Form::Bytes(self.scalars(bytes)?),
        })
    }
    #[allow(
        clippy::too_many_lines,
        reason = "one worklist copy with an arm per pattern variant"
    )]
    pub(crate) fn pattern(
        &self,
        root: &ir::Pattern,
    ) -> Result<ir::Pattern, RunBound> {
        enum Job<'a> {
            Read(&'a ir::Pattern),
            Finish(&'a ir::Pattern, usize),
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
                        ir::PatternKind::Constructor { parts, .. }
                        | ir::PatternKind::List(parts)
                        | ir::PatternKind::Tuple(parts) => {
                            self.meter.edges(
                                parts
                                    .len()
                                    .checked_add(1)
                                    .ok_or(RunBound::Edges)?,
                            )?;
                            parts.iter().collect()
                        }
                        ir::PatternKind::Record { fields, .. } => {
                            self.meter.edges(
                                fields
                                    .len()
                                    .checked_add(1)
                                    .ok_or(RunBound::Edges)?,
                            )?;
                            fields.iter().map(|(_, value)| value).collect()
                        }
                        ir::PatternKind::Side { payload, .. } => {
                            self.meter
                                .edges(usize::from(payload.is_some()) + 1)?;
                            payload.iter().map(Box::as_ref).collect()
                        }
                        ir::PatternKind::Gate { payload, .. }
                        | ir::PatternKind::Tag { payload, .. } => {
                            self.meter.edges(2)?;
                            alloc::vec![payload.as_ref()]
                        }
                        ir::PatternKind::Any
                        | ir::PatternKind::Slot(_)
                        | ir::PatternKind::Literal { .. } => Vec::new(),
                    };
                    pending.push(Job::Finish(pattern, children.len()));
                    pending.extend(children.into_iter().rev().map(Job::Read));
                }
                Job::Finish(pattern, count) => {
                    let mut parts =
                        Patterns(done.0.split_off(done.0.len() - count));
                    let kind = match &pattern.kind {
                        ir::PatternKind::Any => ir::PatternKind::Any,
                        ir::PatternKind::Slot(slot) => {
                            ir::PatternKind::Slot(*slot)
                        }
                        ir::PatternKind::Literal {
                            value,
                            equality,
                            self_spot,
                        } => ir::PatternKind::Literal {
                            value: *value,
                            equality: *equality,
                            self_spot: *self_spot,
                        },
                        ir::PatternKind::Constructor {
                            meaning,
                            constructor,
                            ..
                        } => ir::PatternKind::Constructor {
                            meaning: *meaning,
                            constructor: *constructor,
                            parts: core::mem::take(&mut parts.0),
                        },
                        ir::PatternKind::Record {
                            meaning,
                            constructor,
                            fields,
                        } => ir::PatternKind::Record {
                            meaning: *meaning,
                            constructor: *constructor,
                            fields: fields
                                .iter()
                                .map(|(field, _)| *field)
                                .zip(core::mem::take(&mut parts.0))
                                .collect(),
                        },
                        ir::PatternKind::Side { good, .. } => {
                            ir::PatternKind::Side {
                                good: *good,
                                payload: parts.0.pop().map(Box::new),
                            }
                        }
                        ir::PatternKind::Gate { predicate, .. } => {
                            ir::PatternKind::Gate {
                                predicate: self.predicate(predicate)?,
                                payload: Box::new(
                                    parts.0.pop().expect("gate payload"),
                                ),
                            }
                        }
                        ir::PatternKind::Tag { meaning, .. } => {
                            ir::PatternKind::Tag {
                                meaning: *meaning,
                                payload: Box::new(
                                    parts.0.pop().expect("tag payload"),
                                ),
                            }
                        }
                        ir::PatternKind::List(_) => {
                            ir::PatternKind::List(core::mem::take(&mut parts.0))
                        }
                        ir::PatternKind::Tuple(_) => ir::PatternKind::Tuple(
                            core::mem::take(&mut parts.0),
                        ),
                    };
                    done.0.push(ir::Pattern {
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
    fn kind(&self, kind: &ir::Kind) -> Result<ir::Kind, RunBound> {
        use ir::Kind as K;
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
                let mut types =
                    crate::vm::admission::copy_type(from, &self.meter)?;
                types.0.push(self.ty(to)?);
                let mut predicates = crate::vm::admission::copy_predicate(
                    parameter,
                    &self.meter,
                )?;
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
                    copied.0.push(ir::Arm {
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
                let mut types =
                    crate::vm::admission::copy_type(from, &self.meter)?;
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
struct Arms(Vec<ir::Arm>);
impl Drop for Arms {
    fn drop(&mut self) {
        for arm in self.0.drain(..) {
            drop(Patterns(arm.patterns));
        }
    }
}

#[derive(Default)]
pub struct Patterns(pub(crate) Vec<ir::Pattern>);
impl Drop for Patterns {
    fn drop(&mut self) {
        while let Some(pattern) = self.0.pop() {
            match pattern.kind {
                ir::PatternKind::Constructor { parts, .. }
                | ir::PatternKind::List(parts)
                | ir::PatternKind::Tuple(parts) => self.0.extend(parts),
                ir::PatternKind::Record { fields, .. } => {
                    self.0.extend(fields.into_iter().map(|(_, value)| value));
                }
                ir::PatternKind::Side { payload, .. } => {
                    self.0.extend(payload.map(|value| *value));
                }
                ir::PatternKind::Gate { predicate, payload } => {
                    drop(Predicates(alloc::vec![predicate]));
                    self.0.push(*payload);
                }
                ir::PatternKind::Tag { payload, .. } => self.0.push(*payload),
                ir::PatternKind::Any
                | ir::PatternKind::Slot(_)
                | ir::PatternKind::Literal { .. } => {}
            }
        }
    }
}

pub(super) use crate::types::SourceTypes;
impl Copier {
    pub(crate) fn origin(
        &self,
        origin: &crate::resolve::Origin,
    ) -> Result<crate::resolve::Origin, RunBound> {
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
    #[allow(
        clippy::too_many_lines,
        reason = "one worklist copy with an arm per source type variant"
    )]
    pub(crate) fn source_type(
        &self,
        root: &crate::types::Type,
    ) -> Result<SourceTypes, RunBound> {
        use crate::types::Type as T;
        enum Job<'a> {
            Read(&'a T),
            Finish(&'a T, usize),
        }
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
                            self.meter.work(
                                u64::try_from(n.bit_length().div_ceil(64))
                                    .map_err(|_| RunBound::Work)?,
                            )?;
                            done.0.push(T::Number(n.clone()));
                        }
                        T::Var(var) => done.0.push(T::Var(*var)),
                        T::Rigid(name) => {
                            done.0.push(T::Rigid(self.text(name)?));
                        }
                        T::Named { arguments, .. }
                        | T::Sum(arguments)
                        | T::Tuple(arguments)
                        | T::Either(arguments)
                        | T::Both(arguments) => {
                            self.meter.edges(
                                arguments
                                    .len()
                                    .checked_add(1)
                                    .ok_or(RunBound::Edges)?,
                            )?;
                            pending.push(Job::Finish(ty, arguments.len()));
                            pending
                                .extend(arguments.iter().rev().map(Job::Read));
                        }
                        T::Not(inner) => {
                            self.meter.edges(2)?;
                            pending.push(Job::Finish(ty, 1));
                            pending.push(Job::Read(inner));
                        }
                        T::Limited {
                            name: a,
                            meaning: b,
                        }
                        | T::Array {
                            element: a,
                            length: b,
                        }
                        | T::Function {
                            parameter: a,
                            result: b,
                        } => {
                            self.meter.edges(3)?;
                            pending.push(Job::Finish(ty, 2));
                            pending.push(Job::Read(b));
                            pending.push(Job::Read(a));
                        }
                    }
                }
                Job::Finish(ty, count) => {
                    let mut parts =
                        SourceTypes(done.0.split_off(done.0.len() - count));
                    let copied = match ty {
                        T::Named { name, .. } => {
                            let name = crate::types::TypeName {
                                origin: self.origin(&name.origin)?,
                                name: self.text(&name.name)?,
                            };
                            T::Named {
                                name,
                                arguments: core::mem::take(&mut parts.0),
                            }
                        }
                        T::Sum(_) => T::Sum(core::mem::take(&mut parts.0)),
                        T::Tuple(_) => T::Tuple(core::mem::take(&mut parts.0)),
                        T::Either(_) => {
                            T::Either(core::mem::take(&mut parts.0))
                        }
                        T::Both(_) => T::Both(core::mem::take(&mut parts.0)),
                        T::Not(_) => T::Not(Box::new(
                            parts.0.pop().expect("negated type"),
                        )),
                        T::Limited { .. }
                        | T::Array { .. }
                        | T::Function { .. } => {
                            let b =
                                Box::new(parts.0.pop().expect("second type"));
                            let a =
                                Box::new(parts.0.pop().expect("first type"));
                            match ty {
                                T::Limited { .. } => T::Limited {
                                    name: a,
                                    meaning: b,
                                },
                                T::Array { .. } => T::Array {
                                    element: a,
                                    length: b,
                                },
                                T::Function { .. } => T::Function {
                                    parameter: a,
                                    result: b,
                                },
                                _ => unreachable!("binary type job"),
                            }
                        }
                        T::Unit | T::Number(_) | T::Var(_) | T::Rigid(_) => {
                            unreachable!("leaf type has no finish job")
                        }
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
        let copier = Copier {
            meter: Rc::new(RunMeter::new(ProducerLimits::default())),
        };
        let root = ir::Pattern {
            span: crate::token::Span::default(),
            kind: ir::PatternKind::Tuple(alloc::vec![ir::Pattern {
                span: crate::token::Span::default(),
                kind: ir::PatternKind::Slot(1)
            }]),
        };
        assert_eq!(copier.pattern(&root).unwrap(), root);
        let mut ty = SourceTypes(alloc::vec![crate::types::Type::Unit]);
        for _ in 0..4096 {
            let inner = ty.0.pop().unwrap();
            ty.0.push(crate::types::Type::Not(Box::new(inner)));
        }
        let projected = copier.source_type(&ty.0[0]).unwrap();
        assert_eq!(projected.0.len(), 1);
        drop(projected);
        let short = Copier {
            meter: Rc::new(RunMeter::new(ProducerLimits {
                nodes: 10,
                ..ProducerLimits::default()
            })),
        };
        assert!(short.source_type(&ty.0[0]).is_err());
    }
}

impl Copier {
    pub(crate) fn meaning(
        &self,
        meaning: &ir::Meaning,
    ) -> Result<ir::Meaning, RunBound> {
        self.meter.nodes(1)?;
        let mut owner = TableCopy(ir::Tables::default());
        owner.0.meanings.push(ir::Meaning {
            resource: meaning.resource,
            parameter_kinds: self.scalars(&meaning.parameter_kinds)?,
            label: self.text(&meaning.label)?,
            namespace: meaning.namespace,
            parameters: self.scalars(&meaning.parameters)?,
            constructors: Vec::new(),
        });
        let copied = owner.0.meanings.last_mut().expect("one meaning");
        self.meter.edges(meaning.constructors.len())?;
        for constructor in &meaning.constructors {
            self.meter.nodes(1)?;
            copied.constructors.push(ir::Constructor {
                label: self.text(&constructor.label)?,
                fields: Vec::new(),
            });
            let fields = &mut copied
                .constructors
                .last_mut()
                .expect("constructor")
                .fields;
            self.meter.edges(constructor.fields.len())?;
            for field in &constructor.fields {
                self.meter.nodes(1)?;
                let label = self.text(&field.label)?;
                fields.push(ir::Field {
                    label,
                    ty: self.ty(&field.ty)?,
                });
            }
        }
        Ok(owner.0.meanings.pop().expect("one meaning"))
    }
    pub(crate) fn slot(&self, slot: &ir::Slot) -> Result<ir::Slot, RunBound> {
        self.meter.nodes(1)?;
        let parameters = self.scalars(&slot.parameters)?;
        let hidden = self.scalars(&slot.hidden)?;
        Ok(ir::Slot {
            ty: self.ty(&slot.ty)?,
            parameters,
            hidden,
            definition: slot.definition,
            name: slot.name,
        })
    }
    pub(crate) fn node(&self, node: &ir::Node) -> Result<ir::Node, RunBound> {
        self.meter.nodes(1)?;
        let mut ty = crate::vm::admission::copy_type(&node.ty, &self.meter)?;
        let kind = self.kind(&node.kind)?;
        Ok(ir::Node {
            namespace: node.namespace,
            span: node.span,
            ty: ty.0.pop().expect("node type"),
            kind,
        })
    }
    pub(crate) fn contract_use(
        &self,
        usage: &super::ContractUse,
    ) -> Result<super::ContractUse, RunBound> {
        self.source_use(
            usage.source.rc(),
            &usage.callable,
            &usage.meanings,
            usage.receiver.as_ref(),
        )
    }
    fn source_use(
        &self,
        source: &Rc<super::SourceContract>,
        callable: &crate::types::Type,
        meanings: &[crate::types::Type],
        receiver: Option<&crate::types::Type>,
    ) -> Result<super::ContractUse, RunBound> {
        self.meter.nodes(1)?;
        self.meter.edges(1)?;
        let mut roots = self.source_type(callable)?;
        self.meter.edges(meanings.len())?;
        for ty in meanings {
            roots.0.append(&mut self.source_type(ty)?.0);
        }
        if let Some(receiver) = receiver {
            roots.0.append(&mut self.source_type(receiver)?.0);
        }
        let receiver = receiver.map(|_| roots.0.pop().expect("receiver type"));
        let mut meanings = roots.0.split_off(1);
        let callable = roots.0.pop().expect("callable type");
        Ok(super::ContractUse {
            source: Rc::clone(source).into(),
            callable,
            meanings: core::mem::take(&mut meanings),
            receiver,
        })
    }

    pub(crate) fn usage(
        &self,
        usage: &super::Use,
        source: &Rc<super::SourceContract>,
    ) -> Result<super::Use, RunBound> {
        self.meter.nodes(1)?;
        let origin = self.origin(&usage.origin)?;
        let mut lowered = crate::vm::admission::copy_type(
            &usage.lowered_callable,
            &self.meter,
        )?;
        let mut meanings = Forest(self.types(&usage.lowered_meanings)?);
        let copied = self.source_use(
            source,
            &usage.callable,
            &usage.meanings,
            usage.receiver.as_ref(),
        )?;
        Ok(super::Use {
            source: usage.source,
            origin,
            site: usage.site,
            callable: copied.callable,
            meanings: copied.meanings,
            receiver: copied.receiver,
            lowered_callable: lowered.0.pop().expect("one copied callable"),
            lowered_meanings: core::mem::take(&mut meanings.0),
        })
    }

    /// Every actual indexed table is copied; no public Tables clone or borrowed
    /// mutable producer context can become executable snapshot authority.
    #[allow(
        clippy::too_many_lines,
        reason = "copies every table field in declaration order under one meter"
    )]
    pub(crate) fn tables(
        &self,
        original: &ir::Tables,
    ) -> Result<ir::Tables, RunBound> {
        self.meter.nodes(1)?;
        let mut snapshot = TableCopy(ir::Tables::default());
        snapshot.0.has_resources = original.has_resources;
        snapshot.0.prelude_namespace = original.prelude_namespace;
        self.meter.edges(original.instantiations.len())?;
        for original in &original.instantiations {
            self.meter.nodes(2)?;
            let parameters = self.scalars(&original.bindings.parameters)?;
            self.meter.edges(original.bindings.arguments.0.len())?;
            let mut bindings = ir::InstantiationBindings {
                parameters,
                arguments: Forest::default(),
            };
            for ty in &original.bindings.arguments.0 {
                self.meter.work(1)?;
                bindings.arguments.0.push(self.ty(ty)?);
            }
            snapshot.0.instantiations.push(ir::Instantiation {
                node: original.node,
                target: original.target,
                row: original.row,
                bindings: Rc::new(bindings),
            });
        }
        for namespace in &original.namespaces {
            self.meter.nodes(1)?;
            snapshot.0.namespaces.push(self.text(namespace)?);
        }
        for key in &original.keys {
            self.meter.nodes(1)?;
            snapshot.0.keys.push(self.text(key)?);
        }
        for meaning in &original.meanings {
            snapshot.0.meanings.push(self.meaning(meaning)?);
        }
        for dispatch in &original.dispatch {
            self.meter.nodes(1)?;
            snapshot.0.dispatch.push(ir::Dispatch {
                label: self.text(&dispatch.label)?,
                rows: Vec::new(),
            });
            self.meter.edges(dispatch.rows.len())?;
            let rows = &mut snapshot
                .0
                .dispatch
                .last_mut()
                .expect("copied dispatch")
                .rows;
            for row in &dispatch.rows {
                rows.push(self.row(row)?);
            }
        }
        for definition in &original.definitions {
            self.meter.nodes(1)?;
            let label = self.text(&definition.label)?;
            let parameters = self.scalars(&definition.parameters)?;
            let hidden = self.scalars(&definition.hidden)?;
            snapshot.0.definitions.push(ir::Definition {
                derived_default: definition.derived_default,
                namespace: definition.namespace,
                label,
                span: definition.span,
                parameters,
                hidden,
                ty: self.ty(&definition.ty)?,
                body: definition.body,
                slot: definition.slot,
            });
        }
        for declaration in &original.declarations {
            self.meter.nodes(1)?;
            let label = self.text(&declaration.label)?;
            snapshot.0.declarations.push(ir::Declaration {
                namespace: declaration.namespace,
                index: declaration.index,
                label,
                ty: self.ty(&declaration.ty)?,
                reply: declaration.reply,
            });
        }
        for module in &original.modules {
            self.meter.nodes(1)?;
            snapshot.0.modules.push(ir::Module {
                label: self.text(&module.label)?,
                lines: self.scalars(&module.lines)?,
            });
        }
        for test in &original.tests {
            self.meter.nodes(1)?;
            snapshot.0.tests.push(ir::Test {
                parameters: self.scalars(&test.parameters)?,
                namespace: test.namespace,
                span: test.span,
                body: test.body,
                self_slot: test.self_slot,
            });
        }
        for entry in &original.entries {
            self.meter.nodes(1)?;
            let path = self.scalars(&entry.path)?;
            let label = self.text(&entry.label)?;
            snapshot.0.entries.push(ir::Entry {
                path,
                span: entry.span,
                namespace: entry.namespace,
                label,
                predicate: self.predicate(&entry.predicate)?,
                phase: entry.phase,
                frequency: entry.frequency,
                reason: entry.reason,
            });
        }
        for node in &original.nodes {
            snapshot.0.nodes.push(self.node(node)?);
        }
        for slot in &original.slots {
            snapshot.0.slots.push(self.slot(slot)?);
        }
        for ty in &original.session_meanings {
            self.meter.nodes(1)?;
            snapshot
                .0
                .session_meanings
                .push(ty.as_ref().map(|ty| self.ty(ty)).transpose()?);
        }
        for target in &original.host_targets {
            self.meter.nodes(1)?;
            let origin = self.origin(&target.origin)?;
            snapshot.0.host_targets.push(super::IndexedTarget {
                origin,
                site: target.site,
                target: self.implementation(&target.target)?,
            });
        }
        for usage in &original.host_uses {
            self.meter.nodes(1)?;
            let origin = self.origin(&usage.origin)?;
            let mut lowered =
                crate::vm::admission::copy_type(&usage.callable, &self.meter)?;
            lowered.0.extend(self.types(&usage.meanings)?);
            let source = self.contract_use(&usage.usage)?;
            let meanings = lowered.0.split_off(1);
            snapshot.0.host_uses.push(super::IndexedUse {
                node: usage.node,
                origin,
                site: usage.site,
                usage: source,
                callable: lowered.0.pop().expect("use callable"),
                meanings,
            });
        }
        for row in &original.host_rows {
            self.meter.nodes(1)?;
            let mut lowered =
                crate::vm::admission::copy_type(&row.callable, &self.meter)?;
            lowered.0.extend(self.types(&row.meanings)?);
            let usage = self.contract_use(&row.usage)?;
            let meanings = lowered.0.split_off(1);
            snapshot.0.host_rows.push(super::IndexedRow {
                dispatch: row.dispatch,
                row: row.row,
                usage,
                callable: lowered.0.pop().expect("row callable"),
                meanings,
            });
        }
        self.meter.nodes(original.host_checked.len())?;
        self.meter.edges(original.host_checked.len())?;
        for checked in &original.host_checked {
            snapshot
                .0
                .host_checked
                .push(crate::typed::DeclaredExpression {
                    origin: self.origin(&checked.origin)?,
                    value: checked.value,
                    resolved: Rc::clone(&checked.resolved),
                    typed: Rc::clone(&checked.typed).into(),
                });
        }
        for (node, constant) in &original.prepared {
            self.meter.nodes(1)?;
            snapshot.0.prepared.insert(*node, self.constant(constant)?);
        }
        // No subsequent logical failure may publish a partial original cache.
        snapshot.0.resource_cache = original
            .resource_cache
            .preserving_copy(original.meanings.len(), &self.meter)?;
        Ok(core::mem::take(&mut snapshot.0))
    }
}

#[derive(Default)]
pub struct Constants(pub(crate) Vec<ir::Constant>);
impl Drop for Constants {
    fn drop(&mut self) {
        while let Some(constant) = self.0.pop() {
            match constant {
                ir::Constant::Sequence(parts)
                | ir::Constant::Tuple(parts)
                | ir::Constant::Record { fields: parts, .. } => {
                    self.0.extend(parts);
                }
                ir::Constant::Packed { value, .. } => self.0.push(*value),
                ir::Constant::Unit
                | ir::Constant::Integer { .. }
                | ir::Constant::F32(_)
                | ir::Constant::F64(_)
                | ir::Constant::Text(_) => {}
            }
        }
    }
}
impl Copier {
    #[allow(
        clippy::too_many_lines,
        reason = "one worklist copy with an arm per constant variant"
    )]
    fn constant(&self, root: &ir::Constant) -> Result<ir::Constant, RunBound> {
        enum Job<'a> {
            Read(&'a ir::Constant),
            Finish(&'a ir::Constant, usize),
        }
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
                        ir::Constant::Integer {
                            negative,
                            magnitude,
                        } => {
                            self.meter.work(
                                u64::try_from(
                                    magnitude.bit_length().div_ceil(64),
                                )
                                .map_err(|_| RunBound::Work)?,
                            )?;
                            done.0.push(ir::Constant::Integer {
                                negative: *negative,
                                magnitude: magnitude.clone(),
                            });
                        }
                        ir::Constant::F32(bits) => {
                            done.0.push(ir::Constant::F32(*bits));
                        }
                        ir::Constant::F64(bits) => {
                            done.0.push(ir::Constant::F64(*bits));
                        }
                        ir::Constant::Text(text) => {
                            done.0.push(ir::Constant::Text(self.text(text)?));
                        }
                        ir::Constant::Sequence(parts)
                        | ir::Constant::Tuple(parts)
                        | ir::Constant::Record { fields: parts, .. } => {
                            self.meter.edges(
                                parts
                                    .len()
                                    .checked_add(1)
                                    .ok_or(RunBound::Edges)?,
                            )?;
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
                    let mut parts =
                        Constants(done.0.split_off(done.0.len() - count));
                    let constant = match constant {
                        ir::Constant::Sequence(_) => ir::Constant::Sequence(
                            core::mem::take(&mut parts.0),
                        ),
                        ir::Constant::Tuple(_) => {
                            ir::Constant::Tuple(core::mem::take(&mut parts.0))
                        }
                        ir::Constant::Record {
                            meaning,
                            constructor,
                            ..
                        } => ir::Constant::Record {
                            meaning: *meaning,
                            constructor: *constructor,
                            fields: core::mem::take(&mut parts.0),
                        },
                        ir::Constant::Packed { source, target, .. } => {
                            ir::Constant::Packed {
                                source: Rc::clone(source),
                                target: Rc::clone(target),
                                value: Box::new(
                                    parts
                                        .0
                                        .pop()
                                        .expect("packed constant payload"),
                                ),
                            }
                        }
                        ir::Constant::Unit
                        | ir::Constant::Integer { .. }
                        | ir::Constant::F32(_)
                        | ir::Constant::F64(_)
                        | ir::Constant::Text(_) => {
                            unreachable!("leaf constant has no finish job")
                        }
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
pub struct TableCopy(pub(crate) ir::Tables);
impl Drop for TableCopy {
    fn drop(&mut self) {
        let tables = &mut self.0;
        for field in tables
            .meanings
            .iter_mut()
            .flat_map(|meaning| &mut meaning.constructors)
            .flat_map(|constructor| &mut constructor.fields)
        {
            Forest::drain(&mut field.ty);
        }
        for row in tables
            .dispatch
            .iter_mut()
            .flat_map(|dispatch| &mut dispatch.rows)
        {
            drain_row(row);
        }
        for ty in tables
            .definitions
            .iter_mut()
            .map(|definition| &mut definition.ty)
            .chain(
                tables
                    .declarations
                    .iter_mut()
                    .map(|declaration| &mut declaration.ty),
            )
            .chain(tables.slots.iter_mut().map(|slot| &mut slot.ty))
        {
            Forest::drain(ty);
        }
        for entry in &mut tables.entries {
            Predicates::drain(&mut entry.predicate);
        }
        for node in &mut tables.nodes {
            Forest::drain(&mut node.ty);
            drain_kind(core::mem::replace(
                &mut node.kind,
                ir::Kind::Declared(0),
            ));
        }
        for slot in &mut tables.session_meanings {
            if let Some(ty) = slot.take() {
                drop(Forest(alloc::vec![ty]));
            }
        }
        for target in &mut tables.host_targets {
            drain_implementation(core::mem::replace(
                &mut target.target,
                ir::Implementation::Field(0),
            ));
        }
        for usage in &mut tables.host_uses {
            Forest::drain(&mut usage.callable);
            drop(Forest(core::mem::take(&mut usage.meanings)));
            drain_usage(&mut usage.usage);
        }
        for row in &mut tables.host_rows {
            Forest::drain(&mut row.callable);
            drop(Forest(core::mem::take(&mut row.meanings)));
            drain_usage(&mut row.usage);
        }
        for constant in core::mem::take(&mut tables.prepared).into_values() {
            drop(Constants(alloc::vec![constant]));
        }
    }
}

fn drain_usage(usage: &mut super::ContractUse) {
    SourceTypes::drain(&mut usage.callable);
    drop(SourceTypes(core::mem::take(&mut usage.meanings)));
    if let Some(ty) = usage.receiver.take() {
        drop(SourceTypes(alloc::vec![ty]));
    }
}
fn drain_implementation(target: ir::Implementation) {
    match target {
        ir::Implementation::Definition { meanings, .. } => {
            drop(Forest(meanings));
        }
        ir::Implementation::Derived { ty, .. } => drop(Forest(alloc::vec![ty])),
        ir::Implementation::Field(_) | ir::Implementation::Declared(_) => (),
    }
}
pub fn drain_operation(operation: &mut super::Operation) {
    if let super::Operation::SelectedRow {
        receiver, bindings, ..
    } = operation
    {
        Forest::drain(receiver);
        for (_, ty) in bindings.drain(..) {
            drop(Forest(alloc::vec![ty]));
        }
    }
}
pub fn drain_row(row: &mut ir::DispatchRow) {
    Forest::drain(&mut row.ty);
    Forest::drain(&mut row.receiver);
    if let Some(argument) = row.argument.take() {
        drop(Forest(alloc::vec![argument]));
    }
    drain_implementation(core::mem::replace(
        &mut row.target,
        ir::Implementation::Field(0),
    ));
}
fn drain_kind(kind: ir::Kind) {
    use ir::Kind as K;
    match kind {
        K::Convert {
            from,
            to,
            parameter,
            target,
            ..
        } => {
            drop(Forest(alloc::vec![from, to]));
            drop(Predicates(alloc::vec![parameter, target]));
        }
        K::Local { meanings, .. }
        | K::Capture { meanings, .. }
        | K::Definition { meanings, .. } => drop(Forest(meanings)),
        K::Derived { ty, .. }
        | K::Repeat { length: ty, .. }
        | K::Pack { tag: ty, .. }
        | K::Dispatch {
            receiver: ir::Receiver::Meaning(ty),
            ..
        } => drop(Forest(alloc::vec![ty])),
        K::Function { arms, .. } => {
            for arm in arms {
                drop(Patterns(arm.patterns));
            }
        }
        K::Bind { pattern, .. } | K::Lift { pattern, .. } => {
            drop(Patterns(alloc::vec![pattern]));
        }
        K::Cast { from, to, .. } => drop(Forest(alloc::vec![from, to])),
        K::Timing { .. }
        | K::Literal { .. }
        | K::Declared(_)
        | K::Construct { .. }
        | K::Constructor { .. }
        | K::Ordering { .. }
        | K::Field { .. }
        | K::Tuple(_)
        | K::Array(_)
        | K::Dispatch {
            receiver: ir::Receiver::Value(_),
            ..
        }
        | K::Call { .. }
        | K::If { .. }
        | K::Block(_)
        | K::With { .. }
        | K::Pipe { .. }
        | K::Marked { .. }
        | K::Or { .. }
        | K::And { .. }
        | K::Enter { .. } => {}
    }
}

#[cfg(test)]
mod table_tests {
    use super::*;
    use crate::admission::ProducerLimits;

    #[test]
    fn full_original_tables_copy_seeds_same_nominal_context_after_all_reservations(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub type resource Handle<T>\npub take: () -> (Handle<Integer> * Vec<Handle<String>>)\n").unwrap();
        let module =
            crate::parse::parse(crate::lex::lex("use host\nhost.take ()"))
                .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let original = unit.tables();
        let before = original.resource_cache.len();
        let refused = Copier {
            meter: Rc::new(RunMeter::new(ProducerLimits {
                nodes: 0,
                ..ProducerLimits::default()
            })),
        };
        assert!(refused.tables(&original).is_err());
        assert_eq!(original.resource_cache.len(), before);
        let copied = Copier {
            meter: Rc::new(RunMeter::new(ProducerLimits::default())),
        }
        .tables(&original)
        .unwrap();
        assert_eq!(copied, *original);
        assert_eq!(original.resource_cache.len(), original.meanings.len());
        for index in 0..original.meanings.len() {
            assert!(Rc::ptr_eq(
                &original.resource_cache.stamp(index),
                &copied.resource_cache.stamp(index)
            ));
        }
        #[allow(
            clippy::redundant_clone,
            reason = "a cache clone mints fresh stamps; the clone is what this test checks"
        )]
        let fresh = copied.clone();
        assert!(!Rc::ptr_eq(
            &original.resource_cache.stamp(0),
            &fresh.resource_cache.stamp(0)
        ));
        drop(fresh);
        drop(TableCopy(copied));
    }
}

use crate::{
    check,
    embed::{Outcome, Reply, Request},
    session::{self, Session},
};
use alloc::collections::{BTreeMap, BTreeSet};
use core::cell::{OnceCell, RefCell};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Namespace,
    Key,
    Meaning,
    Dispatch,
    Definition,
    Declaration,
    Module,
    Test,
    Entry,
    Node,
    Slot,
    Session,
}
impl Space {
    const COUNT: usize = 12;
}

/// Creation generations are independent of reusable numeric table positions.
pub struct Generations {
    spaces: Vec<Vec<u64>>,
    rows: Vec<Vec<u64>>,
}
super::cache::codec::codec_struct!(Generations { spaces, rows });
impl Generations {
    pub(crate) fn transfer_copy(
        &self,
        meter: &mut super::transfer::Meter,
    ) -> Result<Self, super::TransferError> {
        meter.node()?;
        let mut spaces = Vec::new();
        let mut rows = Vec::new();
        meter.payload::<Vec<u64>>(self.spaces.len())?;
        meter.payload::<Vec<u64>>(self.rows.len())?;
        meter.grow(&mut spaces, self.spaces.len())?;
        meter.grow(&mut rows, self.rows.len())?;
        for original in &self.spaces {
            meter.payload::<u64>(original.len())?;
            spaces.push(meter.scalars(original)?);
        }
        for original in &self.rows {
            meter.payload::<u64>(original.len())?;
            rows.push(meter.scalars(original)?);
        }
        Ok(Self { spaces, rows })
    }

    fn transfer_valid(
        &self,
        tables: &ir::Tables,
        meter: &mut super::transfer::Meter,
    ) -> Result<bool, super::TransferError> {
        let lengths = [
            tables.namespaces.len(),
            tables.keys.len(),
            tables.meanings.len(),
            tables.dispatch.len(),
            tables.definitions.len(),
            tables.declarations.len(),
            tables.modules.len(),
            tables.tests.len(),
            tables.entries.len(),
            tables.nodes.len(),
            tables.slots.len(),
            tables.session_meanings.len(),
        ];
        meter.work(Space::COUNT)?;
        if self.spaces.len() != Space::COUNT
            || self.rows.len() != tables.dispatch.len()
        {
            return Ok(false);
        }
        if self
            .spaces
            .iter()
            .zip(lengths)
            .any(|(space, length)| space.len() != length)
        {
            return Ok(false);
        }
        meter.work(self.rows.len())?;
        if !self.rows.iter().zip(&tables.dispatch).all(
            |(generations, dispatch)| generations.len() == dispatch.rows.len(),
        ) {
            return Ok(false);
        }
        let mut issued = Vec::new();
        for space in self.spaces.iter().chain(&self.rows) {
            meter.work(space.len())?;
            if space.first() == Some(&0)
                || space.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Ok(false);
            }
            meter.grow(&mut issued, space.len())?;
            issued.extend_from_slice(space);
        }
        // Issuance is global across spaces and rows, with gaps after retirement.
        let comparisons = issued
            .len()
            .checked_mul(
                (usize::BITS - issued.len().leading_zeros()) as usize * 8,
            )
            .ok_or(super::RunBound::Work)?;
        meter.work(comparisons)?;
        issued.sort_unstable();
        Ok(!issued.windows(2).any(|pair| pair[0] == pair[1]))
    }

    #[cfg(test)]
    pub(crate) fn transfer_test_spaces(&mut self) -> &mut [Vec<u64>] {
        &mut self.spaces
    }

    fn extend(
        original: &ir::Tables,
        before: Option<&Self>,
        next: &mut u64,
        meter: &RunMeter,
    ) -> Result<Self, RunBound> {
        let lengths = [
            original.namespaces.len(),
            original.keys.len(),
            original.meanings.len(),
            original.dispatch.len(),
            original.definitions.len(),
            original.declarations.len(),
            original.modules.len(),
            original.tests.len(),
            original.entries.len(),
            original.nodes.len(),
            original.slots.len(),
            original.session_meanings.len(),
        ];
        meter.nodes(1)?;
        meter.edges(Space::COUNT)?;
        let mut spaces = Vec::new();
        let mut copy =
            |length: usize, previous: &[u64]| -> Result<Vec<u64>, RunBound> {
                meter.nodes(length)?;
                meter.edges(length)?;
                let mut generations = Vec::with_capacity(length);
                generations.extend(previous.iter().take(length).copied());
                while generations.len() < length {
                    let generation = *next;
                    *next = next.checked_add(1).ok_or(RunBound::Nodes)?;
                    generations.push(generation);
                }
                Ok(generations)
            };
        for (index, length) in lengths.into_iter().enumerate() {
            spaces.push(copy(
                length,
                before
                    .and_then(|before| before.spaces.get(index))
                    .map_or(&[], Vec::as_slice),
            )?);
        }
        meter.edges(original.dispatch.len())?;
        let mut rows = Vec::new();
        for (index, dispatch) in original.dispatch.iter().enumerate() {
            rows.push(copy(
                dispatch.rows.len(),
                before
                    .and_then(|before| before.rows.get(index))
                    .map_or(&[], Vec::as_slice),
            )?);
        }
        Ok(Self { spaces, rows })
    }
    pub(crate) fn get(&self, space: Space, index: usize) -> Option<u64> {
        self.spaces.get(space as usize)?.get(index).copied()
    }
    pub(crate) fn row(&self, dispatch: usize, row: usize) -> Option<u64> {
        self.rows.get(dispatch)?.get(row).copied()
    }
}

/// The only owner that can release a private executable table allocation.
/// Every checked program retains this owner alongside its private raw Rc.
pub struct Catalog {
    pub(crate) tables: Rc<RefCell<ir::Tables>>,
    pub(crate) interface: Rc<super::Interface>,
    pub(crate) prelude_selectors: Vec<Option<usize>>,
    pub(crate) generations: Generations,
    pub(crate) revision: u64,
    source: String,
}
impl Catalog {
    /// Only sealed transfer reconstruction supplies these owned checked fields.
    /// The packet remains private; this is not a public Program admission API.
    pub(crate) fn transfer_reconstruct(
        tables: Rc<core::cell::RefCell<ir::Tables>>,
        interface: Rc<super::Interface>,
        prelude_selectors: Vec<Option<usize>>,
        generations: Generations,
        revision: u64,
        meter: &mut super::transfer::Meter,
    ) -> Result<Self, super::TransferError> {
        let table = tables.borrow();
        meter.work(table.declarations.len())?;
        let selectors_valid = table.declarations.iter().all(|declaration| {
            Some(declaration.namespace) != table.prelude_namespace
                || declaration.index < prelude_selectors.len()
        });
        if !selectors_valid || !generations.transfer_valid(&table, meter)? {
            return Err(super::TransferError::InvalidPacket {
                at: super::Locator::default(),
            });
        }
        drop(table);
        Ok(Self {
            tables,
            interface,
            prelude_selectors,
            generations,
            revision,
            source: String::new(),
        })
    }

    pub(crate) fn prove_intrinsic(
        &self,
        declaration: usize,
        target: &super::Interface,
        meter: &Rc<RunMeter>,
        at: super::Locator,
    ) -> Result<(), super::RunError> {
        use super::{RunBound, RunError};
        let invalid = || RunError::InvalidContract { at };
        let tables = self.tables.borrow();
        let original =
            tables.declarations.get(declaration).ok_or_else(invalid)?;
        if Some(original.namespace) != tables.prelude_namespace {
            return Err(invalid());
        }
        meter.work(1)?;
        let required = self
            .prelude_selectors
            .get(original.index)
            .copied()
            .flatten()
            .ok_or_else(invalid)?;
        crate::infer::interface::corresponding(
            target,
            &self.interface,
            required,
            super::Limits {
                modules: usize::MAX,
                members: usize::MAX,
                nodes: usize::MAX,
                work: u64::MAX,
            },
            Rc::clone(meter),
        )
        .map_err(|error| {
            if let Some(bound) = meter.exhausted() {
                return RunError::LimitExceeded { bound, at };
            }
            match error {
                super::Error::MissingMember { .. } => {
                    RunError::MissingIntrinsic { declaration, at }
                }
                super::Error::IncompatibleInterface { .. } => {
                    RunError::IncompatibleIntrinsic { declaration, at }
                }
                _ => invalid(),
            }
        })?;
        meter.work(
            u64::try_from(original.label.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if !crate::vm::Natives::known(&original.label) {
            return Err(RunError::MissingIntrinsic { declaration, at });
        }
        Ok(())
    }
}
impl Drop for Catalog {
    fn drop(&mut self) {
        drop(TableCopy(core::mem::take(&mut *self.tables.borrow_mut())));
    }
}
struct Published {
    latest: Option<Rc<Catalog>>,
    next_revision: u64,
    next_generation: u64,
}
/// The interface the producer last committed, with the exact inputs that
/// determine it and the intrinsic comparison verdicts reached against it.
///
/// The key is compared in full: the declarations (Prelude included), every
/// file by stem and syntax tree, and the interface limits. Any difference
/// misses, so a hit returns exactly the interface a rebuild would. Only a
/// successful build is stored, and only when its line or withdrawal
/// commits; comparisons store definite results, never errors.
struct Remembered {
    declarations: crate::decl::Declarations,
    files: Vec<(String, crate::ast::Module)>,
    limits: super::Limits,
    interface: Rc<super::Interface>,
    compared: Compared,
}
impl Remembered {
    fn matches(
        &self,
        declarations: &crate::decl::Declarations,
        files: &[(String, crate::ast::Module)],
        limits: super::Limits,
    ) -> bool {
        self.limits == limits
            && self.files.as_slice() == files
            && self.declarations == *declarations
    }
}
/// The declarations and files an interface was built from.
type InterfaceKey =
    (crate::decl::Declarations, Vec<(String, crate::ast::Module)>);
/// Intrinsic comparisons against one interface: the Prelude builtin labels
/// that passed `compatible_builtin_type`, and the verdict of `corresponding`
/// per Prelude declaration index.
#[derive(Default)]
struct Compared {
    builtins: BTreeSet<String>,
    declarations: BTreeMap<usize, bool>,
}
impl Compared {
    fn absorb(&mut self, other: Self) {
        self.builtins.extend(other.builtins);
        self.declarations.extend(other.declarations);
    }
}
pub struct Producer {
    published: RefCell<Published>,
    pub(crate) intrinsics: Rc<super::Interface>,
    canonical: crate::decl::Declarations,
    remembered: RefCell<Option<Remembered>>,
    transfer_owner: RefCell<Option<Rc<super::transfer::source::SourceOwner>>>,
    /// Tests turn comparison reuse off to measure an attempt that reuses
    /// nothing, as every attempt did before comparisons were kept.
    #[cfg(test)]
    reuse: core::cell::Cell<bool>,
}

pub struct TransferProducerView<'a> {
    pub(crate) latest: Option<Rc<Catalog>>,
    pub(crate) next_revision: u64,
    pub(crate) next_generation: u64,
    pub(crate) intrinsics: &'a Rc<super::Interface>,
    pub(crate) canonical: &'a crate::decl::Declarations,
}
impl Producer {
    pub(crate) fn transfer_catalog_valid(
        &self,
        catalog: &Catalog,
        meter: &super::transfer::Meter,
    ) -> Result<bool, super::TransferError> {
        let published = self.published.borrow();
        if published.next_generation == 0
            || catalog.revision == 0
            || catalog.revision >= published.next_revision
        {
            return Ok(false);
        }
        for space in catalog
            .generations
            .spaces
            .iter()
            .chain(&catalog.generations.rows)
        {
            meter.work(space.len())?;
            if space
                .iter()
                .any(|generation| *generation >= published.next_generation)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(crate) fn transfer_attach(
        &self,
        owner: Rc<super::transfer::source::SourceOwner>,
    ) {
        *self.transfer_owner.borrow_mut() = Some(owner);
    }
    /// Whether decoded transfer nodes are attached to this producer.
    #[cfg(test)]
    pub(crate) fn transfer_attached(&self) -> bool {
        self.transfer_owner.borrow().is_some()
    }
    /// Private authenticated snapshot inspection; no source history or live
    /// checking/cache state is exported and no authority is granted.
    pub(crate) fn transfer_view(
        &self,
        meter: &super::transfer::Meter,
    ) -> Result<TransferProducerView<'_>, super::TransferError> {
        meter.node()?;
        meter.edges(1)?;
        let published = self.published.borrow();
        Ok(TransferProducerView {
            latest: published.latest.as_ref().map(Rc::clone),
            next_revision: published.next_revision,
            next_generation: published.next_generation,
            intrinsics: &self.intrinsics,
            canonical: &self.canonical,
        })
    }

    /// Rebuild a new private owner from a sealed snapshot, without carrying
    /// comparison-cache verdicts, source-machine identity or handler bindings.
    pub(crate) const fn transfer_reconstruct(
        latest: Option<Rc<Catalog>>,
        next_revision: u64,
        next_generation: u64,
        intrinsics: Rc<super::Interface>,
        canonical: crate::decl::Declarations,
    ) -> Self {
        Self {
            published: RefCell::new(Published {
                latest,
                next_revision,
                next_generation,
            }),
            intrinsics,
            canonical,
            transfer_owner: RefCell::new(None),
            remembered: RefCell::new(None),
            #[cfg(test)]
            reuse: core::cell::Cell::new(true),
        }
    }

    /// A fresh producer over valid `declarations`, with nothing published.
    pub(crate) fn new(
        declarations: &crate::decl::Declarations,
        prepared: Option<&crate::library::Prepared>,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<Rc<Self>, super::PrepareError> {
        Self::charged(declarations, prepared, interface_limits, limits)
            .map(|(producer, _)| producer)
    }

    /// As [`Self::new`], with the totals its own meter was charged.
    fn charged(
        declarations: &crate::decl::Declarations,
        prepared: Option<&crate::library::Prepared>,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<(Rc<Self>, super::Charges), super::PrepareError> {
        let meter = Rc::new(RunMeter::new(limits));
        if let Some(prepared) = prepared {
            charge_prepared(prepared, &meter)?;
        }
        crate::infer::interface::preflight_declarations(
            declarations,
            interface_limits,
            Rc::clone(&meter),
        )
        .map_err(|error| prepare_error(error, &meter))?;
        let canonical = crate::decl::Declarations::new();
        let intrinsics = crate::infer::interface::check_context_bounded(
            &canonical,
            SourceContext::raw(&[]),
            interface_limits,
            Rc::clone(&meter),
        )
        .map_err(|error| prepare_error(error, &meter))?;
        let producer = Rc::new(Self {
            published: RefCell::new(Published {
                latest: None,
                next_revision: 1,
                next_generation: 1,
            }),
            intrinsics: Rc::new(intrinsics),
            canonical,
            remembered: RefCell::new(None),
            transfer_owner: RefCell::new(None),
            #[cfg(test)]
            reuse: core::cell::Cell::new(true),
        });
        Ok((producer, meter.charges()))
    }

    /// The committed interface for exactly these inputs, if any.
    fn recall(
        &self,
        declarations: &crate::decl::Declarations,
        files: &[(String, crate::ast::Module)],
        limits: super::Limits,
    ) -> Option<Rc<super::Interface>> {
        self.remembered
            .borrow()
            .as_ref()
            .filter(|entry| entry.matches(declarations, files, limits))
            .map(|entry| Rc::clone(&entry.interface))
    }
    /// Commit what an accepted preparation learned: a freshly built
    /// interface replaces the entry; comparisons against the entry's own
    /// interface are added to it.
    fn commit(&self, context: &CompileContext) {
        let Some(interface) = context.interface.get() else {
            return;
        };
        let compared = context.compared.take();
        let mut slot = self.remembered.borrow_mut();
        if let Some((declarations, files)) = context.built.take() {
            *slot = Some(Remembered {
                declarations,
                files,
                limits: context.limits,
                interface: Rc::clone(interface),
                compared,
            });
        } else if let Some(entry) = slot
            .as_mut()
            .filter(|entry| Rc::ptr_eq(&entry.interface, interface))
        {
            entry.compared.absorb(compared);
        }
    }

    /// Publish a prepared catalog as the latest; its compiled code, if
    /// any, becomes an executable owned by this producer.
    fn publish(
        self: &Rc<Self>,
        (catalog, compiled, roots, next_generation): Prepared,
        unit: Option<&ir::Unit>,
        meter: &RunMeter,
    ) -> Option<Executable> {
        let executable = compiled.map(|mut compiled| {
            // The checked unit's own tables, before the catalog's shared
            // ones replace them.
            let resources = compiled.program.tables.borrow().has_resources;
            compiled.program.tables = Rc::clone(&catalog.tables);
            Executable(
                Rc::new(Code {
                    program: compiled.program,
                    shapes: compiled.shapes,
                    roots,
                    catalog: Rc::clone(&catalog),
                    owner: Rc::clone(self),
                    charges: meter.charges(),
                }),
                unit.and_then(|unit| unit.written_members.clone()),
                None,
                resources,
            )
        });
        self.adopt(catalog, next_generation);
        executable
    }
    fn adopt(&self, catalog: Rc<Catalog>, next_generation: u64) {
        let mut published = self.published.borrow_mut();
        published.next_revision = catalog.revision + 1;
        published.next_generation = next_generation;
        published.latest = Some(catalog);
    }
    /// Adopt a cached script's catalog as its cold publish did: only into
    /// a producer that has published nothing, at the first revision, with
    /// every generation below `next_generation`.
    fn adopt_cached(
        &self,
        catalog: &Rc<Catalog>,
        next_generation: u64,
    ) -> bool {
        let fresh = {
            let published = self.published.borrow();
            published.latest.is_none()
                && published.next_revision == 1
                && published.next_generation == 1
        };
        if !fresh || catalog.revision != 1 || next_generation == 0 {
            return false;
        }
        self.adopt(Rc::clone(catalog), next_generation);
        super::cache::meter()
            .and_then(|meter| self.transfer_catalog_valid(catalog, &meter))
            .unwrap_or(false)
    }

    pub(crate) fn latest(
        &self,
        meter: &RunMeter,
    ) -> Result<Option<Rc<Catalog>>, RunBound> {
        meter.work(1)?;
        meter.edges(1)?;
        Ok(self.published.borrow().latest.as_ref().map(Rc::clone))
    }
}
pub struct Code {
    // The program drops before its catalog owner.
    pub(crate) program: crate::mir::Program,
    pub(crate) shapes: Vec<Rc<crate::compile::admission::BodyShape>>,
    /// Original main IR roots; latest-catalog lowering never replays source/checking.
    pub(crate) roots: Vec<usize>,
    pub(crate) catalog: Rc<Catalog>,
    pub(crate) owner: Rc<Producer>,
    pub(crate) charges: super::Charges,
}
impl Drop for Code {
    fn drop(&mut self) {
        crate::compile::admission::drain_program(&mut self.program);
    }
}
/// Original compiler code, with no conversion from public Unit or Program.
#[derive(Clone)]
pub struct Executable(
    pub(crate) Rc<Code>,
    /// Source-only lowering input; transfer snapshots can hold only Code.
    pub(crate) Option<Rc<Vec<usize>>>,
    /// Fresh script evidence. Retained and reconstructed code has none.
    pub(super) Option<crate::compile::resources::Assessment>,
    /// Whether the program declares resources, read from its tables
    /// before any engine could reach them. Admission reads this, never
    /// the catalog's shared tables, which an external engine can write.
    pub(crate) bool,
);
impl Executable {
    #[must_use]
    pub fn source(&self) -> &str {
        &self.0.catalog.source
    }

    /// Borrow the program for a native backend whose data members are
    /// `members` (`namespace.label` keys): an ordinary program, a data
    /// program whose every Host declaration is a member, or a carried
    /// program, whose resources sit only at closed positions. A backend
    /// runs a carried program at the full resource price, and only
    /// against an admitted run that issues its resources
    /// ([`super::CheckedMachine::begin_external`]);
    /// [`crate::vm::Standalone::for_native`] refuses it.
    ///
    /// The program is the join a [`super::CheckedMachine`] installs for
    /// this code when no earlier run of its producer is installed, as
    /// [`super::CheckedMachine::begin_external`] does on a fresh machine:
    /// body for body the program admission proves. It is joined under
    /// [`super::RunLimits::default`], and no owned program escapes the
    /// borrow.
    ///
    /// # Errors
    /// The source namespace and byte span of an open or unproved
    /// transport position, or of a data position the members do not
    /// cover. Code without fresh script evidence, and code whose join is
    /// refused, is refused at main.
    pub fn for_native<T>(
        &self,
        members: &'static [&'static str],
        emit: impl FnOnce(&crate::mir::Program) -> T,
    ) -> Result<T, (usize, crate::token::Span)> {
        use crate::compile::resources::{data_members, Ingress};
        let main = || {
            let program = &self.0.program;
            let tables = program.tables.borrow();
            let node = &tables.nodes[program.bodies[program.main].node];
            (node.namespace, node.span)
        };
        // The route is the one checking assessed; only a data program's
        // declarations, which `emit` reads as they are, are read here.
        if self.3 {
            let admitted = self.2.filter(|proof| match proof.ingress {
                Ingress::Ordinary | Ingress::Carried => true,
                Ingress::Data => {
                    data_members(&self.0.program.tables.borrow(), members)
                }
                Ingress::Unknown => false,
            });
            if admitted.is_none() {
                return Err(self
                    .2
                    .map_or_else(main, |proof| (proof.namespace, proof.span)));
            }
        }
        let meter = Rc::new(RunMeter::new(super::RunLimits::default()));
        let prepared = self
            .in_latest(&meter)
            .and_then(|code| {
                crate::vm::admission::prepare_program(
                    &crate::vm::Machine::new(None),
                    &code,
                    &[],
                    None,
                    true,
                    &meter,
                )
            })
            .map_err(|_| main())?;
        let program = prepared.program();
        // The shared read borrow stays held: `emit` cannot write the tables.
        let _tables = program.tables.borrow();
        Ok(emit(program))
    }
    #[must_use]
    pub fn preparation_charges(&self) -> super::Charges {
        self.0.charges
    }
    pub(crate) fn in_latest(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, super::RunError> {
        let latest = self
            .0
            .owner
            .latest(meter)?
            .ok_or(super::RunError::MissingProducer)?;
        if Rc::ptr_eq(&latest, &self.0.catalog) {
            meter.edges(1)?;
            return Ok(self.clone());
        }
        for (space, indices) in [
            (Space::Node, self.0.roots.as_slice()),
            (
                Space::Definition,
                self.1.as_deref().map_or(&[], Vec::as_slice),
            ),
        ] {
            meter.work(
                u64::try_from(indices.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            for index in indices {
                let old = self.0.catalog.generations.get(space, *index);
                if old.is_none() || old != latest.generations.get(space, *index)
                {
                    return Err(super::RunError::StaleContext {
                        at: super::Locator {
                            node: (space == Space::Node).then_some(*index),
                            ..super::Locator::default()
                        },
                    });
                }
            }
        }
        meter.edges(self.0.shapes.len())?;
        let shapes = self
            .0
            .shapes
            .iter()
            .map(|shape| Some(Rc::clone(shape)))
            .collect::<Vec<_>>();
        let count = self
            .0
            .program
            .inits
            .len()
            .checked_add(1)
            .ok_or_else(|| meter.refuse(RunBound::Edges))?;
        meter.edges(count)?;
        let mut roots = alloc::vec![self.0.program.main];
        for (module, body) in &self.0.program.inits {
            meter.work(1)?;
            let old = self.0.catalog.generations.get(Space::Module, *module);
            if old.is_none()
                || old != latest.generations.get(Space::Module, *module)
            {
                return Err(super::RunError::StaleContext {
                    at: super::Locator::default(),
                });
            }
            roots.push(*body);
        }
        crate::vm::admission::program_generation_references(
            &self.0.program,
            &shapes,
            &roots,
            crate::vm::admission::ReferenceOrigins::Uniform(&self.0.catalog),
            &latest,
            meter,
        )?;
        let roots = Copier {
            meter: Rc::clone(meter),
        }
        .scalars(&self.0.roots)?;
        meter.nodes(1)?;
        meter.edges(3)?;
        let mut unit = ir::Unit {
            assessment: None,
            tables: Rc::clone(&latest.tables),
            written_members: self.1.clone(),
            main: roots,
            parameters: Vec::new(),
            plan: Vec::new(),
            input: self.0.program.input,
        };
        let compiled =
            crate::compile::admission::compile(&unit, Rc::clone(meter))?;
        Ok(Self(
            Rc::new(Code {
                program: compiled.program,
                shapes: compiled.shapes,
                roots: core::mem::take(&mut unit.main),
                catalog: latest,
                owner: Rc::clone(&self.0.owner),
                charges: meter.charges(),
            }),
            unit.written_members,
            None,
            self.3,
        ))
    }

    /// Check `source` in a fresh session, answering its file requests from
    /// `files_text`.
    ///
    /// # Errors
    ///
    /// Any [`CheckedSession::new`] or [`CheckedSession::reply`] error;
    /// `InvalidState` when the source asks for a host call; `InvalidSource`
    /// at the first diagnostic when the source does not check.
    pub fn check_source(
        source: &str,
        declarations: crate::decl::Declarations,
        mut files_text: Vec<(String, String)>,
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<Self, super::PrepareError> {
        let mut session = CheckedSession::new(
            declarations,
            options,
            interface_limits,
            limits,
        )?;
        let mut outcome = session.line(source);
        loop {
            outcome = match outcome {
                Outcome::Request(Request::File { stem }) => {
                    let text = files_text
                        .iter()
                        .position(|(name, _)| *name == stem)
                        .map(|index| files_text.swap_remove(index).1);
                    session.reply(Reply::File(text))?
                }
                Outcome::Request(Request::Call { .. }) => {
                    return Err(super::PrepareError::InvalidState)
                }
                Outcome::Done(report) => {
                    let report = report?;
                    return report.executable.ok_or_else(|| {
                        super::PrepareError::InvalidSource {
                            site: report
                                .report
                                .diagnostics
                                .first()
                                .map_or_else(
                                    crate::token::Span::default,
                                    diagnostic_span,
                                ),
                        }
                    });
                }
            };
        }
    }
}

impl Executable {
    /// Check `source` as a script, with the semantics of
    /// [`check::check_at`]: the entry is the `main` namespace
    /// (`Origin::This`), `home` is its file stem so `self.child` resolves
    /// beside it, and every module it uses comes from `files_text` (stem,
    /// text), as `check_at` takes them. Unlike [`Self::check_source`],
    /// which checks `source` as one session line, documentation follows
    /// whole-file rules and every diagnostic is returned.
    ///
    /// The report carries the warnings and all diagnostics; its
    /// executable is present exactly when there are none. It has no
    /// accepted line: a script is not a session.
    ///
    /// # Errors
    ///
    /// `InvalidDeclarations` when the host declarations do not form a
    /// valid interface; `LimitExceeded` when checking, lowering or
    /// compiling exceeds `limits`; `InvalidSource` when the checked
    /// source names an incompatible intrinsic.
    pub fn check_script(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        declarations: &crate::decl::Declarations,
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        Self::script(
            source,
            home,
            files_text,
            (declarations, None),
            options,
            interface_limits,
            limits,
        )
    }

    /// Check a script with the declarations and owner-local imports in `prepared`.
    /// Adjacent raw files may have the same name as a row-local spelling:
    /// the owner retains its binding and the entry can import the raw file.
    /// Prepared text is charged once at the file-reply rate.
    ///
    /// # Errors
    ///
    /// As for [`Self::check_script`]. A raw stem equal to a selected
    /// prepared source is refused with `InvalidSource` before parsing.
    pub fn check_prepared_script(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        prepared: &crate::library::Prepared,
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        if !files_text.is_empty() {
            let selected: alloc::collections::BTreeSet<_> =
                prepared.sources().map(|(name, _)| name).collect();
            if files_text
                .iter()
                .any(|(name, _)| selected.contains(name.as_str()))
            {
                return Err(super::PrepareError::InvalidSource {
                    site: crate::token::Span::default(),
                });
            }
        }
        Self::script(
            source,
            home,
            files_text,
            (prepared.declarations(), Some(prepared)),
            options,
            interface_limits,
            limits,
        )
    }

    fn script(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        input: (
            &crate::decl::Declarations,
            Option<&crate::library::Prepared>,
        ),
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        let owner = Producer::new(input.0, None, interface_limits, limits)?;
        Self::script_owned(
            &owner,
            source,
            home,
            files_text,
            input,
            options,
            interface_limits,
            limits,
        )
    }

    /// Check a script as [`Self::check_script`] does, published by `owner`.
    #[expect(
        clippy::too_many_arguments,
        reason = "the script inputs of check_script plus its owner"
    )]
    pub(crate) fn script_owned(
        owner: &Rc<Producer>,
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        input: (
            &crate::decl::Declarations,
            Option<&crate::library::Prepared>,
        ),
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        let (declarations, prepared) = input;
        let meter = Rc::new(RunMeter::new(limits));
        if let Some(prepared) = prepared {
            charge_prepared(prepared, &meter)?;
        }
        // The charges of a session line and of its file replies.
        let charged = (|| {
            let n = u64::try_from(source.len()).map_err(|_| RunBound::Work)?;
            meter.work(n.checked_mul(4).ok_or(RunBound::Work)?)?;
            for (_, text) in &files_text {
                meter.work(
                    u64::try_from(text.len()).map_err(|_| RunBound::Work)?,
                )?;
            }
            Ok(())
        })();
        charged
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        let report = |diagnostics, warnings, executable| {
            script_report(source, diagnostics, warnings, executable)
        };
        let mut diagnostics = Vec::new();
        let module = crate::parse::parse(crate::lex::lex(source))
            .map_err(|errors| {
                diagnostics
                    .extend(errors.into_iter().map(check::Error::Syntax));
            })
            .ok();
        let mut files = alloc::borrow::Cow::Borrowed(
            prepared.map_or(&[][..], crate::library::Prepared::modules),
        );
        for (stem, text) in files_text {
            match crate::parse::parse(crate::lex::lex(&text)) {
                Ok(module) => files.to_mut().push((stem, module)),
                Err(errors) => {
                    diagnostics.extend(errors.into_iter().map(|error| {
                        check::Error::File {
                            stem: stem.clone(),
                            error,
                        }
                    }));
                }
            }
        }
        let Some(module) = module.filter(|_| diagnostics.is_empty()) else {
            return Ok(report(diagnostics, Vec::new(), None));
        };
        let context = CompileContext::new(
            Rc::clone(owner),
            Rc::clone(&meter),
            interface_limits,
        );
        let sources = SourceContext::new(&files, prepared);
        let (unit, warnings) = check::check_at_checked(
            &module,
            declarations,
            sources,
            options,
            Some(home),
            &context,
        );
        if let Some(error) = context.error.borrow_mut().take() {
            return Err(error);
        }
        let unit = match unit {
            Ok(unit) => unit,
            Err(diagnostics) => return Ok(report(diagnostics, warnings, None)),
        };
        let prepared = prepare(
            owner,
            declarations,
            sources,
            Some(&unit.tables()),
            source,
            Some(&unit),
            &context,
        )?;
        let mut executable = owner.publish(prepared, Some(&unit), &meter);
        if let Some(code) = &mut executable {
            code.2 = unit.assessment;
        }
        Ok(report(Vec::new(), warnings, executable))
    }
}

/// A script's report: it has no parsed line and no accepted ticket.
fn script_report(
    source: &str,
    diagnostics: Vec<session::Diagnostic>,
    warnings: Vec<crate::typed::Warning>,
    executable: Option<Executable>,
) -> CheckedReport {
    CheckedReport::new(
        String::from(source),
        session::Report {
            warnings,
            module: None,
            offset: 0,
            diagnostics,
            resolved: None,
            typed: None,
            checks: Vec::new(),
            settled: Vec::new(),
            unit: None,
            accepted: None,
        },
        executable,
        None,
        None,
    )
}

impl Executable {
    /// Check a script as [`Self::check_script`] does, reusing its entries
    /// in `store` from an earlier check with equal inputs on this build.
    ///
    /// A hit returns the report of the cold check that stored it, charged
    /// that check's totals: when they do not fit `limits`, or any entry is
    /// missing, stale, foreign or corrupt, the script is checked cold, so
    /// the result is always the cold one. A cold check stores the fresh
    /// producer's entry, and the context and script entries only when it
    /// has no diagnostic.
    ///
    /// Unlike [`Interface::check_cached`](super::Interface::check_cached),
    /// nothing a caller can read differs on a hit: the report's source,
    /// warnings, diagnostics and entries and the executable's source,
    /// charges and run are the cold ones. The stored entries omit
    /// documentation only inside the executable's code.
    ///
    /// # Errors
    ///
    /// As for [`Self::check_script`].
    #[expect(
        clippy::too_many_arguments,
        reason = "the script inputs of check_script plus its store"
    )]
    pub fn check_script_cached(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        declarations: &crate::decl::Declarations,
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
        store: &dyn super::Store,
    ) -> Result<CheckedReport, super::PrepareError> {
        let keys = super::cache::Keys::script(
            declarations,
            &files_text,
            source,
            home,
            options,
            interface_limits,
        );
        if let Some(report) = Self::reused(&keys, store, source, limits) {
            return Ok(report);
        }
        Self::stored(
            &keys,
            store,
            (source, home, files_text),
            (declarations, None),
            options,
            interface_limits,
            limits,
        )
    }

    /// Check a script as [`Self::check_prepared_script`] does over
    /// `library::prepare_bound(sources, roots, declarations, limits,
    /// bindings)`, reusing its entries in `store` as
    /// [`Self::check_script_cached`] does. The key covers every input,
    /// and a hit does not prepare.
    ///
    /// The sources are the caller's own, so only their count bounds the
    /// preparation (`modules` is `sources.len()`, `source_bytes`
    /// unbounded); `limits` charges their text as
    /// [`Self::check_prepared_script`] does.
    ///
    /// # Errors
    ///
    /// As for [`Self::check_prepared_script`]. A library that does not
    /// prepare is refused as a raw stem that names a prepared source is,
    /// with `InvalidSource` at no site; `prepare_bound` names its error.
    #[expect(
        clippy::too_many_arguments,
        reason = "the inputs of prepare_bound and check_prepared_script plus \
                  the store"
    )]
    pub fn check_bound_script_cached(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        sources: &[crate::library::Source<'_>],
        roots: &[&str],
        bindings: &[crate::library::Binding<'_>],
        declarations: &crate::decl::Declarations,
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
        store: &dyn super::Store,
    ) -> Result<CheckedReport, super::PrepareError> {
        let keys = super::cache::Keys::bound(
            declarations,
            (sources, roots, bindings),
            &files_text,
            source,
            home,
            options,
            interface_limits,
        );
        if let Some(report) = Self::reused(&keys, store, source, limits) {
            return Ok(report);
        }
        let refused = super::PrepareError::InvalidSource {
            site: crate::token::Span::default(),
        };
        let library = crate::library::Limits {
            modules: sources.len(),
            source_bytes: usize::MAX,
        };
        let prepared = crate::library::prepare_bound(
            sources,
            roots,
            declarations,
            library,
            bindings,
        )
        .map_err(|_| refused.clone())?;
        let selected: alloc::collections::BTreeSet<_> =
            prepared.sources().map(|(name, _)| name).collect();
        if files_text
            .iter()
            .any(|(name, _)| selected.contains(name.as_str()))
        {
            return Err(refused);
        }
        Self::stored(
            &keys,
            store,
            (source, home, files_text),
            (prepared.declarations(), Some(&prepared)),
            options,
            interface_limits,
            limits,
        )
    }

    /// The report of the cold check `keys` names in `store`, when every
    /// entry is there and fits `limits`.
    fn reused(
        keys: &super::cache::Keys,
        store: &dyn super::Store,
        source: &str,
        limits: super::ProducerLimits,
    ) -> Option<CheckedReport> {
        let (executable, warnings) = keys
            .load(store)
            .and_then(|decoded| Self::cached(decoded, source, limits))
            .ok()?;
        Some(script_report(
            source,
            Vec::new(),
            warnings,
            Some(executable),
        ))
    }

    /// The cold check of a script on a fresh producer, its entries put
    /// under `keys`: the producer's always, the context and script ones
    /// when it has no diagnostic.
    fn stored(
        keys: &super::cache::Keys,
        store: &dyn super::Store,
        (source, home, files_text): (&str, &str, Vec<(String, String)>),
        input: (
            &crate::decl::Declarations,
            Option<&crate::library::Prepared>,
        ),
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        let (owner, totals) =
            Producer::charged(input.0, None, interface_limits, limits)?;
        // Before the script publishes into it.
        let producing = keys.put_producer(store, &owner, totals);
        let report = Self::script_owned(
            &owner,
            source,
            home,
            files_text,
            input,
            options,
            interface_limits,
            limits,
        )?;
        if let (Some(producing), Some(executable), true) = (
            producing,
            &report.executable,
            report.diagnostics().is_empty(),
        ) {
            let side = super::cache::Side {
                totals: executable.0.charges,
                warnings: report.warnings().to_vec(),
                written: executable.1.as_deref().cloned(),
                ingress: executable.2,
                next_generation: owner.published.borrow().next_generation,
            };
            keys.put_script(store, &producing, &executable.0, &side);
        }
        Ok(report)
    }

    /// The executable a cold check published, from its decoded entries.
    pub(super) fn cached(
        decoded: super::cache::Decoded,
        source: &str,
        limits: super::ProducerLimits,
    ) -> Result<(Self, Vec<crate::typed::Warning>), super::cache::Miss> {
        use super::cache::Miss;
        let super::cache::Decoded {
            producer,
            producer_totals,
            context,
            mut code,
            side,
        } = decoded;
        // A cold check charges `Producer::new` and the script on two fresh
        // meters; a misfit refuses there, so the hit is dropped.
        if !RunMeter::new(limits).fits(producer_totals)
            || !RunMeter::new(limits).fits(code.charges)
        {
            return Err(Miss::Misfit);
        }
        if !Rc::ptr_eq(&code.owner, &producer)
            || !Rc::ptr_eq(&code.catalog.interface, &context)
        {
            return Err(Miss::Shared);
        }
        drop(context);
        // The entry omits the catalog's source; the key holds it.
        Rc::get_mut(&mut code)
            .and_then(|code| Rc::get_mut(&mut code.catalog))
            .ok_or(Miss::Shared)?
            .source = String::from(source);
        if !producer.adopt_cached(&code.catalog, side.next_generation) {
            return Err(Miss::Catalog);
        }
        // Freshly decoded: no engine has reached these tables.
        let resources = code.program.tables.borrow().has_resources;
        Ok((
            Self(code, side.written.map(Rc::new), side.ingress, resources),
            side.warnings,
        ))
    }
}

#[derive(Clone)]
pub struct CheckedAccepted {
    owner: Rc<Producer>,
    revision: u64,
    original: session::Accepted,
}
#[derive(Clone)]
pub struct CheckedWithdrawal {
    pub(crate) owner: Rc<Producer>,
    pub(crate) removed_revision: u64,
    pub(crate) catalog: Rc<Catalog>,
    pub(crate) original: session::Withdrawn,
}
fn charge_prepared(
    prepared: &crate::library::Prepared,
    meter: &RunMeter,
) -> Result<(), super::PrepareError> {
    for (_, text) in prepared.sources() {
        u64::try_from(text.len())
            .map_err(|_| RunBound::Work)
            .and_then(|bytes| meter.work(bytes))
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
    }
    Ok(())
}

fn charge_prelude_declarations(
    declarations: &crate::decl::Declarations,
    meter: &RunMeter,
) -> Result<(), super::PrepareError> {
    for entry in &declarations.prelude.module.entries {
        meter
            .work(1)
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        if let crate::ast::Entry::Item(crate::ast::Item {
            kind: crate::ast::ItemKind::Impl { members, .. },
            ..
        }) = entry
        {
            meter
                .work(u64::try_from(members.len()).map_err(|_| {
                    super::PrepareError::LimitExceeded {
                        bound: meter.refuse(RunBound::Work),
                    }
                })?)
                .map_err(|bound| super::PrepareError::LimitExceeded {
                    bound,
                })?;
        }
    }
    Ok(())
}
fn prelude_selector_at(
    interface: &super::Interface,
    site: crate::token::Span,
    meter: &RunMeter,
) -> Result<Option<usize>, super::PrepareError> {
    let mut selected = None;
    for (index, source) in interface.members().iter().enumerate() {
        meter
            .work(1)
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        if source.member.origin == crate::resolve::Origin::Prelude
            && source.member.declaration == site
            && selected.replace(index).is_some()
        {
            return Err(super::PrepareError::InvalidSource { site });
        }
    }
    Ok(selected)
}
fn capture_prelude_selectors(
    declarations: &crate::decl::Declarations,
    interface: &super::Interface,
    meter: &RunMeter,
) -> Result<Vec<Option<usize>>, super::PrepareError> {
    charge_prelude_declarations(declarations, meter)?;
    meter
        .nodes(1)
        .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
    let mut selected = Vec::new();
    for name in
        crate::check::lower::declaration_names(&declarations.prelude.module)
    {
        meter
            .edges(1)
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        selected.push(prelude_selector_at(interface, name.span, meter)?);
    }
    Ok(selected)
}

struct LastPublished {
    revision: u64,
    original: session::Accepted,
}

/// Selected source results. Neither Unit nor the private table allocation escapes.
pub struct CheckedReport {
    source: String,
    /// The original report with its unit and accepted ticket removed.
    report: session::Report,
    executable: Option<Executable>,
    accepted: Option<CheckedAccepted>,
    /// The scratch session a query checked against, which documentation
    /// lookups read: it holds the files the query loaded.
    scratch: Option<Box<Session>>,
}
impl CheckedReport {
    fn new(
        source: String,
        mut report: session::Report,
        executable: Option<Executable>,
        accepted: Option<CheckedAccepted>,
        scratch: Option<Box<Session>>,
    ) -> Self {
        report.unit = None;
        report.accepted = None;
        Self {
            source,
            report,
            executable,
            accepted,
            scratch,
        }
    }
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.report.offset
    }
    #[must_use]
    pub fn warnings(&self) -> &[crate::typed::Warning] {
        &self.report.warnings
    }
    #[must_use]
    pub fn diagnostics(&self) -> &[session::Diagnostic] {
        &self.report.diagnostics
    }
    /// The line, parsed; `None` when it does not parse or for a script.
    /// Its spans are in the session's source followed by the line.
    #[must_use]
    pub const fn module(&self) -> Option<&crate::ast::Module> {
        self.report.module.as_ref()
    }
    /// The line's own entries of [`Self::module`].
    #[must_use]
    pub fn entries(&self) -> &[crate::ast::Entry] {
        self.report.entries()
    }
    /// Present when the combined module resolved.
    #[must_use]
    pub const fn resolved(&self) -> Option<&crate::resolve::Resolved> {
        self.report.resolved.as_ref()
    }
    /// Present when the combined module resolved and typed.
    #[must_use]
    pub const fn typed(&self) -> Option<&crate::typed::Typed> {
        self.report.typed.as_ref()
    }
    #[must_use]
    pub const fn executable(&self) -> Option<&Executable> {
        self.executable.as_ref()
    }
    #[must_use]
    pub const fn accepted(&self) -> Option<&CheckedAccepted> {
        self.accepted.as_ref()
    }
    #[must_use]
    pub fn into_executable(self) -> Option<Executable> {
        self.executable
    }
}

/// Own the original checking session before any checked unit can be exposed.
pub struct CheckedSession {
    source: Session,
    owner: Rc<Producer>,
    interface_limits: super::Limits,
    limits: super::ProducerLimits,
    pending_source: Option<String>,
    previous_last: Option<session::Last>,
    last: Option<LastPublished>,
    /// A query waiting for a file reply: its text and the scratch copy of
    /// `source` it checks against. Nothing else reads it.
    query: Option<(String, Box<Session>)>,
}
/// A prepared line: its catalog, compiled program, roots and next generation.
type Prepared = (
    Rc<Catalog>,
    Option<crate::compile::admission::Compiled>,
    Vec<usize>,
    u64,
);

impl CheckedSession {
    /// A guarded session over `declarations`.
    ///
    /// # Errors
    ///
    /// `InvalidDeclarations` when the host declarations do not form a valid
    /// interface, or `LimitExceeded` when checking them exceeds `limits`.
    pub fn new(
        declarations: crate::decl::Declarations,
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<Self, super::PrepareError> {
        let owner =
            Producer::new(&declarations, None, interface_limits, limits)?;
        Ok(Self::from_source(
            Session::new(declarations),
            owner,
            options,
            interface_limits,
            limits,
        ))
    }

    /// Start a guarded session under the prepared declarations and import bindings.
    /// Construction charges each selected source byte once at the file-reply rate.
    ///
    /// # Errors
    ///
    /// As for [`Self::new`], including `LimitExceeded` for prepared source text.
    pub fn with_prepared(
        prepared: crate::library::Prepared,
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<Self, super::PrepareError> {
        let owner = Producer::new(
            prepared.declarations(),
            Some(&prepared),
            interface_limits,
            limits,
        )?;
        Ok(Self::from_source(
            Session::with_prepared(prepared),
            owner,
            options,
            interface_limits,
            limits,
        ))
    }

    const fn from_source(
        mut source: Session,
        owner: Rc<Producer>,
        options: check::Options,
        interface_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Self {
        source.strict(options.strict);
        source.compile_budget(options.compile_budget);
        Self {
            source,
            owner,
            interface_limits,
            limits,
            pending_source: None,
            previous_last: None,
            last: None,
            query: None,
        }
    }
    pub fn line(
        &mut self,
        text: &str,
    ) -> Outcome<Result<CheckedReport, super::PrepareError>> {
        let meter = Rc::new(RunMeter::new(self.limits));
        let charge = u64::try_from(text.len())
            .ok()
            .and_then(|n| n.checked_mul(4))
            .ok_or(RunBound::Work)
            .and_then(|n| meter.work(n));
        if let Err(bound) = charge {
            return Outcome::Done(Err(super::PrepareError::LimitExceeded {
                bound,
            }));
        }
        self.query = None;
        if self.pending_source.is_none() {
            self.previous_last = self.source.admission_take_last();
        }
        self.pending_source = Some(String::from(text));
        let context = CompileContext::new(
            Rc::clone(&self.owner),
            meter,
            self.interface_limits,
        );
        let outcome = self.source.admission_line(text, &context);
        self.finish(outcome, &context)
    }
    /// Answer the file request the session is waiting on.
    ///
    /// A valid file retained after an ordinary line diagnostic can exceed the
    /// producer limits and refuse later lines until the session is reset by
    /// replacement.
    ///
    /// # Errors
    ///
    /// `InvalidState` when no file request is owed or `reply` is not a file;
    /// `LimitExceeded` when the file text exceeds the producer limits.
    pub fn reply(
        &mut self,
        reply: Reply,
    ) -> Result<
        Outcome<Result<CheckedReport, super::PrepareError>>,
        super::PrepareError,
    > {
        let query = self
            .query
            .as_ref()
            .is_some_and(|(_, scratch)| scratch.admission_waiting());
        if !(query || self.source.admission_waiting())
            || !matches!(reply, Reply::File(_))
        {
            return Err(super::PrepareError::InvalidState);
        }
        let meter = Rc::new(RunMeter::new(self.limits));
        if let Reply::File(Some(text)) = &reply {
            meter
                .work(u64::try_from(text.len()).map_err(|_| {
                    super::PrepareError::LimitExceeded {
                        bound: RunBound::Work,
                    }
                })?)
                .map_err(|bound| super::PrepareError::LimitExceeded {
                    bound,
                })?;
        }
        let context = CompileContext::new(
            Rc::clone(&self.owner),
            meter,
            self.interface_limits,
        );
        if let Some((text, mut scratch)) = self.query.take_if(|_| query) {
            let outcome = scratch.admission_reply(reply, &context);
            return Ok(self.finish_query(text, scratch, outcome, &context));
        }
        let outcome = self.source.admission_reply(reply, &context);
        Ok(self.finish(outcome, &context))
    }
    fn finish(
        &mut self,
        outcome: Outcome<session::Report>,
        context: &CompileContext,
    ) -> Outcome<Result<CheckedReport, super::PrepareError>> {
        let meter = Rc::clone(&context.meter);
        let mut report = match outcome {
            Outcome::Request(request) => return Outcome::Request(request),
            Outcome::Done(report) => report,
        };
        let source = self.pending_source.take().unwrap_or_default();
        if let Some(error) = context.error.borrow_mut().take() {
            if let Some(accepted) = report.accepted.take() {
                self.source.withdraw(accepted);
            }
            self.source
                .admission_restore_last(self.previous_last.take());
            return Outcome::Done(Err(error));
        }
        let Some(original) = report.accepted.take() else {
            self.source
                .admission_restore_last(self.previous_last.take());
            return Outcome::Done(Ok(CheckedReport::new(
                source, report, None, None, None,
            )));
        };
        if !report.diagnostics.is_empty() {
            self.source.withdraw(original);
            self.source
                .admission_restore_last(self.previous_last.take());
            return Outcome::Done(Ok(CheckedReport::new(
                source, report, None, None, None,
            )));
        }
        let prepared = prepare(
            &self.owner,
            self.source.admission_declarations(),
            self.source.admission_sources(),
            self.source.admission_tables().as_deref(),
            self.source.source(),
            report.unit.as_ref(),
            context,
        );
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                // Use the actual accepted journal; its attempt serial stays monotonic.
                self.source.withdraw(original);
                self.source
                    .admission_restore_last(self.previous_last.take());
                return Outcome::Done(Err(error));
            }
        };
        let revision = prepared.0.revision;
        let executable =
            self.owner.publish(prepared, report.unit.as_ref(), &meter);
        self.owner.commit(context);
        self.previous_last = None;
        self.last = Some(LastPublished { revision, original });
        let accepted = CheckedAccepted {
            owner: Rc::clone(&self.owner),
            revision,
            original,
        };
        Outcome::Done(Ok(CheckedReport::new(
            source,
            report,
            executable,
            Some(accepted),
            None,
        )))
    }
    /// Check a line without accepting it, as [`Session::query`] does: an
    /// expression line is generalized, not defaulted. The query runs on a
    /// scratch copy of the session, so it accepts nothing, publishes
    /// nothing and leaves every later line exactly as it would be without
    /// it; files it loads stay in the copy. A file request is answered with
    /// [`Self::reply`]; a later [`Self::line`] or query that passes its
    /// first charge, or a withdrawal that succeeds, abandons it.
    ///
    /// It pays a fresh meter at the producer limits, before the copy: the
    /// text as a line does, then the copy, with the bytes of text the
    /// session holds, each once (source, lines, declaration modules, loaded
    /// files, absent and withdrawn names, a waiting line's text and stems)
    /// in work and its entries (parsed nodes, bindings, cached and settled
    /// entries, table nodes, a waiting line's file errors, and the type
    /// nodes of the lines, bindings and weak variables) in nodes and as
    /// much work again. Then it pays its checking and compile phase.
    ///
    /// # Errors
    ///
    /// `LimitExceeded` when the query exceeds the producer limits.
    pub fn query(
        &mut self,
        text: &str,
    ) -> Outcome<Result<CheckedReport, super::PrepareError>> {
        let meter = Rc::new(RunMeter::new(self.limits));
        // ponytail: the copy is charged in proportion to what it holds
        // (see `Session::admission_copy_size`), not by its exact
        // allocation; meter the clone itself if a query copy ever needs an
        // exact bound.
        let charge = (|| {
            let n = u64::try_from(text.len()).map_err(|_| RunBound::Work)?;
            meter.work(n.checked_mul(4).ok_or(RunBound::Work)?)?;
            let (bytes, entries) = self.source.admission_copy_size();
            meter.work(u64::try_from(bytes).map_err(|_| RunBound::Work)?)?;
            meter.nodes(entries)
        })();
        if let Err(bound) = charge {
            return Outcome::Done(Err(super::PrepareError::LimitExceeded {
                bound,
            }));
        }
        self.query = None;
        let mut scratch = Box::new(self.source.clone());
        let context = CompileContext::new(
            Rc::clone(&self.owner),
            meter,
            self.interface_limits,
        );
        let outcome = scratch.admission_query(text, &context);
        self.finish_query(String::from(text), scratch, outcome, &context)
    }
    fn finish_query(
        &mut self,
        text: String,
        scratch: Box<Session>,
        outcome: Outcome<session::Report>,
        context: &CompileContext,
    ) -> Outcome<Result<CheckedReport, super::PrepareError>> {
        let report = match outcome {
            Outcome::Request(request) => {
                self.query = Some((text, scratch));
                return Outcome::Request(request);
            }
            Outcome::Done(report) => report,
        };
        if let Some(error) = context.error.borrow_mut().take() {
            return Outcome::Done(Err(error));
        }
        Outcome::Done(Ok(CheckedReport::new(
            text,
            report,
            None,
            None,
            Some(scratch),
        )))
    }

    /// Reject open implicit entries in later lines and queries, as
    /// [`Session::strict`]. Accepted lines keep their earlier checks.
    /// No cached interface or comparison depends on it.
    pub fn strict(&mut self, enabled: bool) {
        self.source.strict(enabled);
        if let Some((_, scratch)) = &mut self.query {
            scratch.strict(enabled);
        }
    }

    /// The charge units each compile-time evaluation of later lines and
    /// queries may spend, as [`Session::compile_budget`]. No cached
    /// interface or comparison depends on it.
    pub fn compile_budget(&mut self, units: u64) {
        self.source.compile_budget(units);
        if let Some((_, scratch)) = &mut self.query {
            scratch.compile_budget(units);
        }
    }

    /// The accepted lines, each followed by a blank line.
    #[must_use]
    pub fn source(&self) -> &str {
        self.source.source()
    }

    /// Accepted lines in order, as [`Session::lines`].
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.source.lines()
    }

    /// Whether a withdrawn line bound `name`, as [`Session::withdrawn`].
    #[must_use]
    pub fn withdrawn(&self, name: &str) -> bool {
        self.source.withdrawn(name)
    }

    /// Open checks of accepted lines, or of the latest binding named
    /// `name`, as [`Session::checks`].
    #[must_use]
    pub fn checks(&self, name: Option<&str>) -> Vec<crate::typed::Check> {
        self.source.checks(name)
    }

    /// Entries the compile phase proved in accepted lines, or in the
    /// latest binding named `name`, as [`Session::settled`].
    #[must_use]
    pub fn settled(&self, name: Option<&str>) -> Vec<check::Settled> {
        self.source.settled(name)
    }

    /// Logical documentation on a binding or resolved name of `report`,
    /// as [`Session::documentation_view`]. A query's report reads the
    /// scratch copy it checked against.
    #[must_use]
    pub fn documentation_view<'a>(
        &'a self,
        report: &'a CheckedReport,
        id: crate::ast::ExprId,
    ) -> Vec<crate::documentation::LogicalBlock<'a>> {
        report
            .scratch
            .as_deref()
            .unwrap_or(&self.source)
            .documentation_view(&report.report, id)
    }

    /// Withdraw the last accepted line.
    ///
    /// # Errors
    ///
    /// `InvalidTicket` when `accepted` is not this session's last accepted
    /// line; `InvalidDeclarations` or `LimitExceeded` when rebuilding the
    /// earlier catalog fails.
    pub fn withdraw(
        &mut self,
        accepted: &CheckedAccepted,
    ) -> Result<Option<CheckedWithdrawal>, super::PrepareError> {
        if !Rc::ptr_eq(&self.owner, &accepted.owner)
            || self.last.as_ref().is_none_or(|last| {
                last.revision != accepted.revision
                    || last.original != accepted.original
            })
        {
            return Err(super::PrepareError::InvalidTicket);
        }
        let meter = Rc::new(RunMeter::new(self.limits));
        let Some(mut preview) = self.source.admission_withdraw_preview(
            accepted.original,
            self.previous_last.as_ref(),
            self.interface_limits,
            &meter,
        )?
        else {
            return Err(super::PrepareError::InvalidTicket);
        };
        let recalled = self.owner.recall(
            self.source.admission_declarations(),
            &preview.files,
            self.interface_limits,
        );
        let built = recalled.is_none();
        let interface = match recalled {
            Some(interface) => interface,
            None => Rc::new(
                crate::infer::interface::check_context_bounded(
                    self.source.admission_declarations(),
                    SourceContext::new(
                        &preview.files,
                        self.source.admission_sources().prepared,
                    ),
                    self.interface_limits,
                    Rc::clone(&meter),
                )
                .map_err(|error| prepare_error(error, &meter))?,
            ),
        };
        let mut state = self.owner.published.borrow_mut();
        let revision = state.next_revision;
        let next_revision = revision
            .checked_add(1)
            .ok_or(super::PrepareError::RevisionExhausted)?;
        let mut next = state.next_generation;
        let generations = Generations::extend(
            &preview.tables.0,
            state.latest.as_ref().map(|catalog| &catalog.generations),
            &mut next,
            &meter,
        )
        .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        let prelude_selectors = capture_prelude_selectors(
            self.source.admission_declarations(),
            &interface,
            &meter,
        )?;
        let catalog = Rc::new(Catalog {
            prelude_selectors,
            tables: Rc::new(RefCell::new(core::mem::take(
                &mut preview.tables.0,
            ))),
            interface: Rc::clone(&interface),
            generations,
            revision,
            source: preview.source,
        });
        if self.pending_source.is_some() {
            self.source
                .admission_restore_last(self.previous_last.take());
        }
        self.source.admission_abandon();
        let Some(original) = self.source.withdraw(accepted.original) else {
            return Err(super::PrepareError::InvalidTicket);
        };
        // A waiting query's copy still holds the withdrawn line.
        self.query = None;
        state.latest = Some(Rc::clone(&catalog));
        state.next_revision = next_revision;
        state.next_generation = next;
        if built {
            *self.owner.remembered.borrow_mut() = Some(Remembered {
                declarations: self.source.admission_declarations().clone(),
                files: preview.files,
                limits: self.interface_limits,
                interface,
                compared: Compared::default(),
            });
        }
        self.last = None;
        self.pending_source = None;
        Ok(Some(CheckedWithdrawal {
            owner: Rc::clone(&self.owner),
            removed_revision: accepted.revision,
            catalog,
            original,
        }))
    }
}
/// Copy the checked tables into a new catalog under `owner`'s next
/// revision and compile `unit`'s roots against them. Publishes nothing.
fn prepare(
    owner: &Producer,
    declarations: &crate::decl::Declarations,
    sources: SourceContext<'_>,
    tables: Option<&ir::Tables>,
    source: &str,
    unit: Option<&ir::Unit>,
    context: &CompileContext,
) -> Result<Prepared, super::PrepareError> {
    let meter = Rc::clone(&context.meter);
    let interface = context.original(declarations, sources)?;
    let roots = unit
        .map(|unit| {
            Copier {
                meter: Rc::clone(&meter),
            }
            .scalars(&unit.main)
        })
        .transpose()
        .map_err(|bound| super::PrepareError::LimitExceeded { bound })?
        .unwrap_or_default();
    let mut compiled = unit
        .map(|unit| crate::compile::admission::compile(unit, Rc::clone(&meter)))
        .transpose()
        .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
    let prepared = (|| {
        let copied = tables
            .map_or_else(
                || {
                    Copier {
                        meter: Rc::clone(&meter),
                    }
                    .tables(&ir::Tables::default())
                },
                |tables| {
                    Copier {
                        meter: Rc::clone(&meter),
                    }
                    .tables(tables)
                },
            )
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        let mut copied = TableCopy(copied);
        let state = owner.published.borrow();
        let revision = state.next_revision;
        revision
            .checked_add(1)
            .ok_or(super::PrepareError::RevisionExhausted)?;
        let mut next = state.next_generation;
        let generations = Generations::extend(
            &copied.0,
            state.latest.as_ref().map(|catalog| &catalog.generations),
            &mut next,
            &meter,
        )
        .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        meter
            .work(u64::try_from(source.len()).unwrap_or(u64::MAX))
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        let prelude_selectors =
            capture_prelude_selectors(declarations, &interface, &meter)?;
        let catalog = Rc::new(Catalog {
            prelude_selectors,
            tables: Rc::new(RefCell::new(core::mem::take(&mut copied.0))),
            interface,
            generations,
            revision,
            source: String::from(source),
        });
        Ok((catalog, next))
    })();
    match prepared {
        Ok((catalog, next)) => Ok((catalog, compiled, roots, next)),
        Err(error) => {
            if let Some(compiled) = &mut compiled {
                crate::compile::admission::drain_program(&mut compiled.program);
            }
            Err(error)
        }
    }
}

const fn diagnostic_span(
    diagnostic: &session::Diagnostic,
) -> crate::token::Span {
    match diagnostic {
        check::Error::Syntax(error) | check::Error::File { error, .. } => {
            error.span
        }
        check::Error::Resolve(error)
        | check::Error::FileResolve { error, .. } => error.span,
        check::Error::Type(error) | check::Error::FileType { error, .. } => {
            error.span
        }
        check::Error::Compile { span, .. } => *span,
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;
    use crate::admission::{Limits, PrepareError, ProducerLimits};

    fn new() -> CheckedSession {
        CheckedSession::new(
            crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap()
    }
    fn done(
        outcome: Outcome<Result<CheckedReport, PrepareError>>,
    ) -> Result<CheckedReport, PrepareError> {
        let Outcome::Done(report) = outcome else {
            panic!("source unexpectedly requested a file")
        };
        report
    }
    fn files(session: &CheckedSession) -> Vec<(String, crate::ast::Module)> {
        session.source.admission_files().to_vec()
    }

    fn ordinary(session: &mut CheckedSession) {
        let report = done(session.line("1")).unwrap();
        assert!(report.diagnostics().is_empty());
        value(session, &report, 1);
    }

    fn value(session: &CheckedSession, report: &CheckedReport, expected: i64) {
        let interface = crate::admission::Interface::check(
            session.source.admission_declarations(),
            &[],
            Limits::default(),
        )
        .unwrap();
        let profile: crate::admission::Profile<'static, (), Reply> =
            crate::admission::Profile::new(
                interface,
                Vec::new(),
                crate::admission::ProfileLimits::default(),
            )
            .unwrap();
        let mut machine = crate::admission::CheckedMachine::new(
            Rc::new(profile),
            Some(100_000),
        );
        assert_eq!(
            machine.run(
                report.executable().unwrap(),
                super::super::RunLimits::default()
            ),
            Ok(Outcome::Done(Ok(crate::value::Value::Int(expected))))
        );
    }

    fn request(
        session: &mut CheckedSession,
        query: bool,
        text: &str,
        name: &str,
    ) {
        let outcome = if query {
            session.query(text)
        } else {
            session.line(text)
        };
        assert!(
            matches!(outcome, Outcome::Request(Request::File { stem }) if stem == name)
        );
    }

    #[test]
    fn compile_limit_refusal_rolls_back_the_public_session_journal() {
        let mut session = new();
        let interface = crate::admission::Interface::check(
            &crate::decl::Declarations::new(),
            &[],
            Limits::default(),
        )
        .unwrap();
        let profile: crate::admission::Profile<'static, (), Reply> =
            crate::admission::Profile::new(
                interface,
                Vec::new(),
                crate::admission::ProfileLimits::default(),
            )
            .unwrap();
        let mut machine = crate::admission::CheckedMachine::new(
            Rc::new(profile),
            Some(100_000),
        );
        let lines = [
            "a = [1, 2, 3, 4, 5, 6, 7, 8]",
            "b = [a, a, a, a, a, a, a, a]",
            "c = [b, b, b, b, b, b, b, b]",
            "d = [c, c, c, c, c, c, c, c]",
            "e = [d, d, d, d, d, d, d, d]",
            "g = [e, e, e, e, e, e, e, e]",
        ];
        for line in &lines {
            let report = done(session.line(line)).unwrap();
            assert!(report.diagnostics().is_empty());
            assert!(report.accepted().is_some());
            assert!(matches!(
                machine.run(
                    report.executable().unwrap(),
                    super::super::RunLimits::default()
                ),
                Ok(Outcome::Done(Ok(_)))
            ));
        }
        let source = String::from(session.source());
        let tables = session.source.admission_tables().unwrap().clone();
        for _ in 0..2 {
            let result = done(session.line("xg = Compile (g)"));
            assert!(
                matches!(
                    result,
                    Err(PrepareError::LimitExceeded {
                        bound: RunBound::Edges
                    })
                ),
                "{:?}",
                result.as_ref().map(CheckedReport::diagnostics)
            );
            assert_eq!(session.source(), source);
            assert_eq!(session.lines().collect::<Vec<_>>(), lines);
        }
        assert_eq!(*session.source.admission_tables().unwrap(), tables);
        for (line, expected) in [("1", 1), ("a | sum", 36)] {
            let report = done(session.line(line)).unwrap();
            assert!(report.diagnostics().is_empty());
            assert_eq!(
                machine.run(
                    report.executable().unwrap(),
                    super::super::RunLimits::default()
                ),
                Ok(Outcome::Done(Ok(crate::value::Value::Int(expected))))
            );
        }
    }

    #[test]
    fn invalid_file_graph_undo_drops_cached_field_defaults() {
        let mut session = new();
        ordinary(&mut session);
        let before = session.source.admission_copy_size();
        request(&mut session, false, "use raw\nuse bad\n(raw.P {}).n", "raw");
        assert!(matches!(
            session.reply(Reply::File(Some(
                "pub type P { pub n: Integer = 5 }".into()
            ))).unwrap(),
            Outcome::Request(Request::File { stem }) if stem == "bad"
        ));
        let report = done(
            session
                .reply(Reply::File(Some("pub value: Integer = True".into())))
                .unwrap(),
        )
        .unwrap();
        assert!(!report.diagnostics().is_empty());
        assert!(report.accepted().is_none());
        assert!(files(&session).is_empty());
        // Guard against charging query copies for declarations from withdrawn files.
        assert_eq!(session.source.admission_copy_size(), before);
        request(&mut session, false, "use raw\n(raw.P {}).n", "raw");
        let report = done(
            session
                .reply(Reply::File(Some(
                    "pub type P { pub n: Integer = 6 }".into(),
                )))
                .unwrap(),
        )
        .unwrap();
        assert!(report.diagnostics().is_empty());
        value(&session, &report, 6);
    }

    #[test]
    fn oversized_file_refusal_restores_files_and_allows_different_replies() {
        let mut session = new();
        let before = files(&session);
        let oversized =
            alloc::format!("pub value = 7\n{}", "# x\n".repeat(1_000_000));
        for query in [false, true, false] {
            request(&mut session, query, "use raw\nraw.value", "raw");
            let result = done(
                session.reply(Reply::File(Some(oversized.clone()))).unwrap(),
            );
            assert!(matches!(
                result,
                Err(PrepareError::LimitExceeded {
                    bound: RunBound::Nodes
                })
            ));
            assert_eq!(files(&session), before);
            ordinary(&mut session);
        }
        request(&mut session, false, "use raw\nraw.value", "raw");
        let report = done(
            session
                .reply(Reply::File(Some("pub value = 23".into())))
                .unwrap(),
        )
        .unwrap();
        assert!(report.diagnostics().is_empty());
        assert!(report.executable().is_some());
        assert_eq!(session.source.admission_files()[0].0, "raw");
        value(&session, &report, 23);
    }

    #[test]
    fn checked_invalid_file_replies_never_poison_a_line_or_query() {
        for prior in [false, true] {
            for query in [false, true] {
                for text in [
                    "pub type resource Fake",
                    "pub value = (",
                    "pub value: Integer = True",
                ] {
                    let mut session = new();
                    if prior {
                        ordinary(&mut session);
                    }
                    let before = files(&session);
                    request(&mut session, query, "use raw\nraw.value", "raw");
                    let report = done(
                        session.reply(Reply::File(Some(text.into()))).unwrap(),
                    )
                    .unwrap();
                    assert!(!report.diagnostics().is_empty(), "{text}");
                    assert!(report.accepted().is_none());
                    assert_eq!(files(&session), before);
                    ordinary(&mut session);
                    request(&mut session, query, "use raw\nraw.value", "raw");
                    let report = done(
                        session
                            .reply(Reply::File(Some("pub value = 23".into())))
                            .unwrap(),
                    )
                    .unwrap();
                    assert!(
                        report.diagnostics().is_empty(),
                        "{text}: {:?}",
                        report.diagnostics()
                    );
                    assert_eq!(report.executable().is_some(), !query);
                }
            }
        }
    }

    #[test]
    fn invalid_file_graph_undo_keeps_earlier_files_and_their_ticket() {
        let mut session = new();
        request(&mut session, false, "use earlier\nearlier.value", "earlier");
        let report = done(
            session
                .reply(Reply::File(Some("pub value = 9".into())))
                .unwrap(),
        )
        .unwrap();
        let ticket = report.accepted().unwrap().clone();
        let before = files(&session);
        request(
            &mut session,
            false,
            "use earlier\nuse parent\nparent.value",
            "parent",
        );
        assert!(
            matches!(session.reply(Reply::File(Some("use child\npub value = child.value".into()))).unwrap(), Outcome::Request(Request::File { stem }) if stem == "child")
        );
        let report = done(
            session
                .reply(Reply::File(Some("pub value: Integer = True".into())))
                .unwrap(),
        )
        .unwrap();
        assert!(!report.diagnostics().is_empty());
        assert_eq!(files(&session), before);
        assert!(session.withdraw(&ticket).unwrap().is_some());
        assert!(files(&session).is_empty());
        ordinary(&mut session);
    }

    #[test]
    fn terminal_context_errors_undo_the_file_graph_and_preserve_old_tickets() {
        for error in [
            PrepareError::InvalidDeclarations(
                crate::admission::Error::InvalidContract {
                    module: 0,
                    site: crate::token::Span { start: 0, end: 0 },
                },
            ),
            PrepareError::InvalidSource {
                site: crate::token::Span { start: 0, end: 0 },
            },
            PrepareError::LimitExceeded {
                bound: RunBound::Nodes,
            },
            PrepareError::RevisionExhausted,
        ] {
            let mut session = new();
            let previous = done(session.line("saved = 9")).unwrap();
            let ticket = previous.accepted().unwrap().clone();
            request(&mut session, false, "use parent\nparent.value", "parent");
            assert!(matches!(
                session
                    .reply(Reply::File(Some(
                        "use child\npub value = child.value".into()
                    )))
                    .unwrap(),
                Outcome::Request(_)
            ));
            let context = CompileContext::new(
                Rc::clone(&session.owner),
                Rc::new(RunMeter::new(session.limits)),
                session.interface_limits,
            );
            context.failed(error.clone());
            let result = session.source.admission_reply(
                Reply::File(Some("pub value = 7".into())),
                &context,
            );
            assert!(
                matches!(session.finish(result, &context), Outcome::Done(Err(ref actual)) if *actual == error)
            );
            assert!(files(&session).is_empty());
            assert!(session.withdraw(&ticket).unwrap().is_some());
            ordinary(&mut session);
        }
    }

    #[test]
    fn producer_refusal_restores_prepared_sharing_and_earlier_owned_files() {
        use crate::library::{self, Source};
        let prepared = library::prepare_bound(
            &[Source {
                name: "prepared",
                text: "pub value = 3",
                dependencies: &[],
            }],
            &["prepared"],
            &crate::decl::Declarations::new(),
            library::Limits {
                modules: 2,
                source_bytes: 1024,
            },
            &[],
        )
        .unwrap();
        for owned in [false, true] {
            let mut session = new();
            session.source = Session::with_prepared(prepared.clone());
            if owned {
                request(
                    &mut session,
                    false,
                    "use earlier\nearlier.value",
                    "earlier",
                );
                done(
                    session
                        .reply(Reply::File(Some("pub value = 9".into())))
                        .unwrap(),
                )
                .unwrap();
            }
            let before = files(&session);
            request(&mut session, false, "use raw\nraw.value", "raw");
            let context = CompileContext::new(
                Rc::clone(&session.owner),
                Rc::new(RunMeter::new(session.limits)),
                session.interface_limits,
            );
            context.failed(PrepareError::LimitExceeded {
                bound: RunBound::Nodes,
            });
            let outcome = session.source.admission_reply(
                Reply::File(Some("pub value = 7".into())),
                &context,
            );
            assert!(matches!(
                session.finish(outcome, &context),
                Outcome::Done(Err(_))
            ));
            assert_eq!(files(&session), before);
            if !owned {
                assert_eq!(
                    session.source.admission_files().as_ptr(),
                    prepared.modules().as_ptr()
                );
            }
            ordinary(&mut session);
        }
    }

    #[test]
    fn withdrawing_an_earlier_prepared_line_keeps_later_valid_cached_files() {
        let prepared = crate::library::prepare_bound(
            &[crate::library::Source {
                name: "prepared",
                text: "pub value = 3",
                dependencies: &[],
            }],
            &["prepared"],
            &crate::decl::Declarations::new(),
            crate::library::Limits {
                modules: 2,
                source_bytes: 1024,
            },
            &[],
        )
        .unwrap();
        let mut session = new();
        session.source = Session::with_prepared(prepared);
        let report = done(session.line("saved = 9")).unwrap();
        let ticket = report.accepted().unwrap().clone();
        request(&mut session, false, "use raw\nmissing_name", "raw");
        let report = done(
            session
                .reply(Reply::File(Some("pub value = 7".into())))
                .unwrap(),
        )
        .unwrap();
        assert!(!report.diagnostics().is_empty());
        assert_eq!(files(&session).len(), 2);
        assert!(session.withdraw(&ticket).unwrap().is_some());
        assert_eq!(files(&session).len(), 2);
        assert!(done(session.line("use raw\nraw.value"))
            .unwrap()
            .executable()
            .is_some());
    }

    #[test]
    fn failed_file_attempt_keeps_stored_values_and_later_written_members() {
        let mut session = new();
        let interface = super::super::Interface::check(
            &crate::decl::Declarations::new(),
            &[],
            Limits::default(),
        )
        .unwrap();
        let profile: super::super::Profile<'static, (), Reply> =
            super::super::Profile::new(
                interface,
                Vec::new(),
                super::super::ProfileLimits::default(),
            )
            .unwrap();
        let mut machine =
            super::super::CheckedMachine::new(Rc::new(profile), Some(100_000));
        for line in [
            "type Leaf: Default { n: Integer = 5 }",
            "saved = 9\ng = u => (Leaf.default).n",
            "impl Leaf: Default { default = Leaf 73 }",
        ] {
            let report = done(session.line(line)).unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            assert!(matches!(
                machine.run(
                    report.executable().unwrap(),
                    super::super::RunLimits::default()
                ),
                Ok(Outcome::Done(Ok(_)))
            ));
        }
        let before = session.source.admission_tables().unwrap().clone();
        request(&mut session, false, "use raw\nraw.value", "raw");
        let context = CompileContext::new(
            Rc::clone(&session.owner),
            Rc::new(RunMeter::new(session.limits)),
            session.interface_limits,
        );
        context.failed(PrepareError::LimitExceeded {
            bound: RunBound::Nodes,
        });
        let outcome = session.source.admission_reply(
            Reply::File(Some("pub value = 7".into())),
            &context,
        );
        assert!(matches!(
            session.finish(outcome, &context),
            Outcome::Done(Err(_))
        ));
        assert_eq!(*session.source.admission_tables().unwrap(), before);
        let report = done(session.line("(g ()) + saved")).unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        assert_eq!(
            machine.run(
                report.executable().unwrap(),
                super::super::RunLimits::default()
            ),
            Ok(Outcome::Done(Ok(crate::value::Value::Int(82))))
        );
    }

    #[test]
    fn retryable_boundary_errors_keep_the_request_and_do_not_poison_later_lines(
    ) {
        let mut session = new();
        assert!(matches!(
            session.reply(Reply::File(None)),
            Err(PrepareError::InvalidState)
        ));
        ordinary(&mut session);
        let mut other = new();
        let foreign = done(other.line("9")).unwrap();
        assert!(matches!(
            session.withdraw(foreign.accepted().unwrap()),
            Err(PrepareError::InvalidTicket)
        ));
        ordinary(&mut session);
        request(&mut session, false, "use raw\nraw.value", "raw");
        assert!(matches!(
            session.reply(Reply::Value(Ok(crate::value::Value::Unit))),
            Err(PrepareError::InvalidState)
        ));
        assert!(session.source.admission_waiting());
        ordinary(&mut session);
        assert!(files(&session).is_empty());
    }

    #[test]
    fn ordinary_line_diagnostics_keep_valid_files_without_another_request() {
        for line in [
            "use raw\nmissing_name",
            "use raw\n1 + True",
            "use raw\nCompile (1.0 / 0.0)",
        ] {
            let mut session = new();
            request(&mut session, false, line, "raw");
            let report = done(
                session
                    .reply(Reply::File(Some("pub value = 7".into())))
                    .unwrap(),
            )
            .unwrap();
            assert!(!report.diagnostics().is_empty());
            assert_eq!(files(&session).len(), 1);
            ordinary(&mut session);
            let report = done(session.line("use raw\nraw.value")).unwrap();
            assert!(report.executable().is_some());
        }
    }

    #[test]
    fn abandoning_a_partial_file_graph_undoes_only_that_attempt() {
        for query in [false, true] {
            let mut session = new();
            request(
                &mut session,
                false,
                "use earlier\nearlier.value",
                "earlier",
            );
            done(
                session
                    .reply(Reply::File(Some("pub value = 9".into())))
                    .unwrap(),
            )
            .unwrap();
            let before = files(&session);
            request(&mut session, false, "use parent\nparent.value", "parent");
            let parent = alloc::format!(
                "use child\npub value = child.value\n{}",
                "# x\n".repeat(1_000_000)
            );
            assert!(
                matches!(session.reply(Reply::File(Some(parent))).unwrap(), Outcome::Request(Request::File { stem }) if stem == "child")
            );
            if query {
                let report = done(session.query("1")).unwrap();
                assert!(report.diagnostics().is_empty());
                assert!(
                    session.source.admission_waiting(),
                    "query preserves the live request"
                );
                assert_eq!(files(&session).len(), before.len() + 1);
            }
            ordinary(&mut session);
            assert_eq!(files(&session), before);
            request(&mut session, false, "use parent\nparent.value", "parent");
            assert!(done(
                session
                    .reply(Reply::File(Some("pub value = 23".into())))
                    .unwrap()
            )
            .unwrap()
            .executable()
            .is_some());
        }
    }

    #[test]
    fn early_reply_limit_is_retryable_with_the_same_partial_graph() {
        let mut session = new();
        request(&mut session, false, "use parent\nparent.value", "parent");
        assert!(matches!(
            session
                .reply(Reply::File(Some(
                    "use child\npub value = child.value".into()
                )))
                .unwrap(),
            Outcome::Request(_)
        ));
        let before = files(&session);
        session.limits.work = 10_000_000;
        assert!(matches!(
            session.reply(Reply::File(Some("# x\n".repeat(2_500_001)))),
            Err(PrepareError::LimitExceeded {
                bound: RunBound::Work
            })
        ));
        assert!(session.source.admission_waiting());
        assert_eq!(files(&session), before);
        let report = done(
            session
                .reply(Reply::File(Some("pub value = 7".into())))
                .unwrap(),
        )
        .unwrap();
        assert!(report.diagnostics().is_empty());
        assert!(report.executable().is_some());
        assert_eq!(files(&session).len(), 2);
        ordinary(&mut session);
    }

    #[test]
    fn successful_withdrawal_abandons_an_unvalidated_pending_graph() {
        let mut session = new();
        let report = done(session.line("saved = 9")).unwrap();
        let ticket = report.accepted().unwrap().clone();
        request(&mut session, false, "use parent\nparent.value", "parent");
        let parent = alloc::format!(
            "use child\npub value = child.value\n{}",
            "# x\n".repeat(1_000_000)
        );
        assert!(matches!(
            session.reply(Reply::File(Some(parent))).unwrap(),
            Outcome::Request(_)
        ));
        assert!(session.withdraw(&ticket).unwrap().is_some());
        assert!(files(&session).is_empty());
        assert!(!session.source.admission_waiting());
        ordinary(&mut session);
    }

    #[test]
    fn known_limitation_ordinary_diagnostic_caches_an_over_budget_file() {
        // Known limitation: ordinary line diagnostics skip producer validation.
        // Change these refusal expectations when cached-file admission changes.
        let mut session = new();
        request(&mut session, false, "use raw\nmissing_name", "raw");
        let text =
            alloc::format!("pub value = 7\n{}", "# x\n".repeat(1_000_000));
        let report =
            done(session.reply(Reply::File(Some(text))).unwrap()).unwrap();
        assert!(
            matches!(report.diagnostics(), [check::Error::Resolve(error)] if error.reason == crate::resolve::Reason::UnknownName)
        );
        assert!(report.accepted().is_none());
        let retained = files(&session);
        assert_eq!(retained.len(), 1);
        for _ in 0..2 {
            assert!(matches!(
                done(session.line("1")),
                Err(PrepareError::LimitExceeded {
                    bound: RunBound::Nodes
                })
            ));
            assert_eq!(files(&session), retained);
            assert_eq!(session.source.lines().count(), 0);
            assert!(session.owner.published.borrow().latest.is_none());
            assert_eq!(session.owner.published.borrow().next_revision, 1);
        }
        // Core resets its immutable source context by replacement.
        session = new();
        assert!(files(&session).is_empty());
        ordinary(&mut session);
    }

    #[test]
    fn source_owner_freezes_original_code_and_rejects_forged_metadata() {
        let mut session = new();
        let report = done(session.line("x = 1\nx + 2")).unwrap();
        assert!(report.diagnostics().is_empty());
        let executable = report.executable().unwrap();
        let original = session.source.admission_tables().unwrap();
        let snapshot = executable.0.catalog.tables.borrow();
        assert!(!core::ptr::eq(&raw const *original, &raw const *snapshot));
        assert!(executable.preparation_charges().nodes > 0);
        assert_eq!(
            executable.0.shapes.len(),
            executable.0.program.bodies.len()
        );
        assert!(!executable.0.roots.is_empty());
        assert_eq!(
            executable.0.roots.last().copied(),
            Some(executable.0.program.bodies[executable.0.program.main].node)
        );
        for root in &executable.0.roots {
            assert!(executable
                .0
                .catalog
                .generations
                .get(Space::Node, *root)
                .is_some());
        }
        let latest = executable
            .0
            .owner
            .latest(&RunMeter::new(super::super::RunLimits::default()))
            .unwrap()
            .unwrap();
        assert!(Rc::ptr_eq(&latest, &executable.0.catalog));
        let mut declarations = crate::decl::Declarations::new();
        declarations.prelude.values[0].name.push_str("forged");
        assert!(matches!(
            CheckedSession::new(
                declarations,
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default()
            ),
            Err(PrepareError::InvalidDeclarations(_))
        ));
    }
    #[test]
    fn genuine_file_reply_and_typed_wrong_state() {
        let mut session = new();
        assert!(matches!(
            session.reply(Reply::File(None)),
            Err(PrepareError::InvalidState)
        ));
        let Outcome::Request(Request::File { stem }) =
            session.line("use definitions\ndefinitions.answer")
        else {
            panic!("genuine file request")
        };
        assert_eq!(stem, "definitions");
        assert!(matches!(
            session.reply(Reply::Value(Ok(crate::value::Value::Unit))),
            Err(PrepareError::InvalidState)
        ));
        assert!(session.source.admission_waiting());
        let report = done(
            session
                .reply(Reply::File(Some("pub answer = 7".into())))
                .unwrap(),
        )
        .unwrap();
        assert!(report.diagnostics().is_empty());
        assert!(report.executable().is_some());
        assert!(report.accepted().is_some());
        assert!(!session.source.admission_waiting());
        assert!(matches!(
            session.reply(Reply::File(None)),
            Err(PrepareError::InvalidState)
        ));
    }
    #[test]
    fn absent_and_malformed_source_files_do_not_publish_code() {
        for text in [None, Some("pub answer = (".into())] {
            let mut session = new();
            assert!(matches!(
                session.line("use definitions\ndefinitions.answer"),
                Outcome::Request(Request::File { .. })
            ));
            let report =
                done(session.reply(Reply::File(text)).unwrap()).unwrap();
            assert!(!report.diagnostics().is_empty());
            assert!(report.executable().is_none());
            assert!(report.accepted().is_none());
            assert!(session.owner.published.borrow().latest.is_none());
        }
    }
    #[test]
    fn late_semantic_catalog_failure_rolls_back_the_actual_accepted_journal() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub bad: Missing").unwrap();
        let mut session = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        assert!(matches!(
            done(session.line("1")),
            Err(PrepareError::InvalidDeclarations(_))
        ));
        assert_eq!(session.source.source(), "");
        assert!(session.owner.published.borrow().latest.is_none());
        assert!(session.last.is_none());
        assert!(!session.source.admission_waiting());
    }
    #[test]
    fn unaccepted_preparation_keeps_loaded_file_and_old_withdrawal_ticket() {
        let mut session = new();
        let report = done(session.line("x = 1")).unwrap();
        let accepted = report.accepted().unwrap().clone();
        assert!(matches!(
            session.line("use definitions\nmissing_name"),
            Outcome::Request(Request::File { .. })
        ));
        let report = done(
            session
                .reply(Reply::File(Some("pub answer = 7".into())))
                .unwrap(),
        )
        .unwrap();
        assert!(!report.diagnostics().is_empty());
        assert!(report.accepted().is_none());
        assert!(session
            .source
            .admission_files()
            .iter()
            .any(|(stem, _)| stem == "definitions"));
        let cut = session.withdraw(&accepted).unwrap().unwrap();
        assert_eq!(cut.removed_revision, accepted.revision);
        assert_eq!(session.source.source(), "");
        assert!(session
            .source
            .admission_files()
            .iter()
            .any(|(stem, _)| stem == "definitions"));
        assert!(matches!(
            session.withdraw(&accepted),
            Err(PrepareError::InvalidTicket)
        ));
        let report =
            done(session.line("use definitions\ndefinitions.answer")).unwrap();
        assert!(report.executable().is_some());
    }
    #[test]
    fn pending_file_withdrawal_abandons_that_request_after_the_pure_plan() {
        let mut session = new();
        let report = done(session.line("x = 1")).unwrap();
        let accepted = report.accepted().unwrap().clone();
        assert!(matches!(
            session.line("use definitions\ndefinitions.answer"),
            Outcome::Request(Request::File { .. })
        ));
        assert!(session.withdraw(&accepted).unwrap().is_some());
        assert!(!session.source.admission_waiting());
        assert!(matches!(
            session.reply(Reply::File(Some("pub answer = 7".into()))),
            Err(PrepareError::InvalidState)
        ));
        assert_eq!(session.source.source(), "");
    }
    #[test]
    fn foreign_tickets_do_not_withdraw_an_equal_original_serial() {
        let mut first = new();
        let first_report = done(first.line("x = 1")).unwrap();
        let ticket = first_report.accepted().unwrap();
        let mut second = new();
        let second_report = done(second.line("x = 1")).unwrap();
        assert!(matches!(
            second.withdraw(ticket),
            Err(PrepareError::InvalidTicket)
        ));
        assert_eq!(second.source.source(), "x = 1\n\n");
        assert!(second
            .withdraw(second_report.accepted().unwrap())
            .unwrap()
            .is_some());
    }
    #[test]
    fn late_snapshot_limit_preserves_prefix_catalog_cache_and_old_ticket() {
        let mut measured = new();
        let report = done(measured.line("x = 1")).unwrap();
        let first = report.executable().unwrap().preparation_charges();
        // Construction is this same default context plus its independent prefix.
        // Twice the measured work covers both, while staying below defaults.
        let cap = first
            .work
            .saturating_mul(2)
            .min(ProducerLimits::default().work);
        // The first line built and paid for the interface; the line under test
        // recalls it (C9), so size it from a measured recalling line instead.
        let report = done(measured.line("text = \"a\"")).unwrap();
        let baseline = report.executable().unwrap().preparation_charges();
        assert!(baseline.work < first.work);
        let mut session = CheckedSession::new(
            crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits {
                work: cap,
                ..ProducerLimits::default()
            },
        )
        .unwrap();
        let report = done(session.line("x = 1")).unwrap();
        let accepted = report.accepted().unwrap().clone();
        let catalog = Rc::clone(
            session.owner.published.borrow().latest.as_ref().unwrap(),
        );
        // Four copies are reserved before checking; the original literal and
        // frozen source require two more. Fail in that real post-accept copy,
        // without making the ordinary checker process a huge list of nodes.
        let length = usize::try_from((cap - baseline.work) / 5).unwrap() + 64;
        // The text charge and the recalled line's own work still fit, so the
        // limit is reached only after acceptance.
        assert!(baseline.work + 4 * u64::try_from(length).unwrap() < cap);
        let mut source = String::from("text = \"");
        source.extend(core::iter::repeat_n('a', length));
        source.push('"');
        assert!(matches!(
            done(session.line(&source)),
            Err(PrepareError::LimitExceeded {
                bound: RunBound::Work
            })
        ));
        assert_eq!(session.source.source(), "x = 1\n\n");
        assert!(Rc::ptr_eq(
            session.owner.published.borrow().latest.as_ref().unwrap(),
            &catalog
        ));
        let original = session.source.admission_tables().unwrap();
        let snapshot = catalog.tables.borrow();
        assert_eq!(*original, *snapshot);
        for index in 0..original.meanings.len() {
            assert!(Rc::ptr_eq(
                &original.resource_cache.stamp(index),
                &snapshot.resource_cache.stamp(index)
            ));
        }
        drop(original);
        drop(snapshot);
        assert!(session.withdraw(&accepted).unwrap().is_some());
    }
}

/// One preparation attempt shares its original checked context between the
/// original compile evaluator and publication; loaded replies create a new one.
pub struct CompileContext {
    owner: Rc<Producer>,
    meter: Rc<RunMeter>,
    limits: super::Limits,
    interface: OnceCell<Rc<super::Interface>>,
    /// The key of `interface` when this attempt built it rather than
    /// recalling it; committed to the producer only if the attempt is.
    built: RefCell<Option<InterfaceKey>>,
    /// Comparisons this attempt passed against `interface`, also staged.
    compared: RefCell<Compared>,
    prelude: OnceCell<Rc<crate::value::Prelude>>,
    natives: OnceCell<Rc<crate::vm::Natives>>,
    error: RefCell<Option<super::PrepareError>>,
}
impl CompileContext {
    const fn new(
        owner: Rc<Producer>,
        meter: Rc<RunMeter>,
        limits: super::Limits,
    ) -> Self {
        Self {
            owner,
            meter,
            limits,
            interface: OnceCell::new(),
            built: RefCell::new(None),
            compared: RefCell::new(Compared {
                builtins: BTreeSet::new(),
                declarations: BTreeMap::new(),
            }),
            prelude: OnceCell::new(),
            natives: OnceCell::new(),
            error: RefCell::new(None),
        }
    }
    fn remember(&self, error: super::PrepareError) {
        let mut first = self.error.borrow_mut();
        if first.is_none() {
            *first = Some(error);
        }
    }
    fn original(
        &self,
        declarations: &crate::decl::Declarations,
        sources: SourceContext<'_>,
    ) -> Result<Rc<super::Interface>, super::PrepareError> {
        if let Some(interface) = self.interface.get() {
            return Ok(Rc::clone(interface));
        }
        // A recalled interface was built and paid for by the line that
        // committed it; this attempt pays nothing for it (C9).
        if let Some(interface) =
            self.owner.recall(declarations, sources.files, self.limits)
        {
            let _ = self.interface.set(Rc::clone(&interface));
            return Ok(interface);
        }
        let interface = crate::infer::interface::check_context_bounded(
            declarations,
            sources,
            self.limits,
            Rc::clone(&self.meter),
        )
        .map_err(|error| prepare_error(error, &self.meter))?;
        let interface = Rc::new(interface);
        let _ = self.interface.set(Rc::clone(&interface));
        *self.built.borrow_mut() =
            Some((declarations.clone(), sources.files.to_vec()));
        Ok(interface)
    }
    /// Whether a comparison against `interface` is already known from the
    /// producer's committed entry. This attempt's own staged comparisons
    /// are never consulted: an attempt pays for every comparison it makes,
    /// repeats included, exactly as if nothing were kept (C9).
    fn known<T>(
        &self,
        interface: &super::Interface,
        find: impl Fn(&Compared) -> Option<T>,
    ) -> Option<T> {
        #[cfg(test)]
        if !self.owner.reuse.get() {
            return None;
        }
        let remembered = self.owner.remembered.borrow();
        remembered
            .as_ref()
            .filter(|entry| {
                core::ptr::eq(Rc::as_ptr(&entry.interface), interface)
            })
            .and_then(|entry| find(&entry.compared))
    }
    /// Stage a comparison for `commit`, only when it was reached against
    /// this attempt's own interface.
    fn stage(
        &self,
        interface: &super::Interface,
        record: impl FnOnce(&mut Compared),
    ) {
        if self
            .interface
            .get()
            .is_some_and(|own| core::ptr::eq(Rc::as_ptr(own), interface))
        {
            record(&mut self.compared.borrow_mut());
        }
    }
    fn prelude(
        &self,
        tables: &ir::Tables,
    ) -> Result<Rc<crate::value::Prelude>, super::PrepareError> {
        if let Some(prelude) = self.prelude.get() {
            return Ok(Rc::clone(prelude));
        }
        let prelude =
            crate::vm::admission::checked_prelude(tables, &self.meter)
                .map_err(|bound| super::PrepareError::LimitExceeded {
                    bound,
                })?;
        let _ = self.prelude.set(Rc::clone(&prelude));
        Ok(prelude)
    }
    fn source_selector(
        &self,
        declarations: &crate::decl::Declarations,
        interface: &super::Interface,
        declaration: &ir::Declaration,
    ) -> Result<usize, super::PrepareError> {
        charge_prelude_declarations(declarations, &self.meter)?;
        let original = crate::check::lower::declaration_names(
            &declarations.prelude.module,
        )
        .nth(declaration.index)
        .ok_or_else(|| super::PrepareError::InvalidSource {
            site: crate::token::Span::default(),
        })?;
        prelude_selector_at(interface, original.span, &self.meter)?.ok_or(
            super::PrepareError::InvalidSource {
                site: original.span,
            },
        )
    }
    fn compatible_declaration(
        &self,
        declarations: &crate::decl::Declarations,
        interface: &super::Interface,
        declaration: &ir::Declaration,
    ) -> Result<bool, super::PrepareError> {
        if let Some(known) = self.known(interface, |compared| {
            compared.declarations.get(&declaration.index).copied()
        }) {
            return Ok(known);
        }
        let known =
            self.compare_declaration(declarations, interface, declaration)?;
        self.stage(interface, |compared| {
            compared.declarations.insert(declaration.index, known);
        });
        Ok(known)
    }
    fn compare_declaration(
        &self,
        declarations: &crate::decl::Declarations,
        interface: &super::Interface,
        declaration: &ir::Declaration,
    ) -> Result<bool, super::PrepareError> {
        let selected =
            self.source_selector(declarations, interface, declaration)?;
        match crate::infer::interface::corresponding(
            &self.owner.intrinsics,
            interface,
            selected,
            self.limits,
            Rc::clone(&self.meter),
        ) {
            Ok(_) => Ok(true),
            Err(
                super::Error::MissingMember { .. }
                | super::Error::IncompatibleInterface { .. },
            ) => Ok(false),
            Err(error) => Err(prepare_error(error, &self.meter)),
        }
    }
    pub(crate) fn representations(
        &self,
        unit: &ir::Unit,
        declarations: &crate::decl::Declarations,
        sources: SourceContext<'_>,
    ) -> Result<(), super::PrepareError> {
        let interface = self.original(declarations, sources)?;
        let tables = unit.tables();
        let prelude = self.prelude(&tables)?;
        for index in crate::vm::admission::prelude_indices(&prelude)
            .into_iter()
            .flatten()
        {
            self.meter.work(1).map_err(|bound| {
                super::PrepareError::LimitExceeded { bound }
            })?;
            let meaning = &tables.meanings[index];
            if self
                .known(&interface, |compared| {
                    compared.builtins.contains(&meaning.label).then_some(())
                })
                .is_some()
            {
                continue;
            }
            crate::infer::interface::compatible_builtin_type(
                declarations,
                sources,
                &interface,
                &self.owner.canonical,
                &self.owner.intrinsics,
                &meaning.label,
                &mut super::Meter::with_run(
                    self.limits,
                    Rc::clone(&self.meter),
                ),
            )
            .map_err(|error| prepare_error(error, &self.meter))?;
            self.stage(&interface, |compared| {
                compared.builtins.insert(meaning.label.clone());
            });
        }
        // Prepared literals still depend on their original intrinsic contracts.
        for node in &tables.nodes {
            self.meter.work(1).map_err(|bound| {
                super::PrepareError::LimitExceeded { bound }
            })?;
            if let ir::Kind::Literal {
                reader: Some(reader),
                ..
            } = &node.kind
            {
                if let ir::Kind::Declared(index) = tables.nodes[*reader].kind {
                    let declaration = &tables.declarations[index];
                    if Some(declaration.namespace) == tables.prelude_namespace
                        && !self.compatible_declaration(
                            declarations,
                            &interface,
                            declaration,
                        )?
                    {
                        return Err(super::PrepareError::InvalidSource {
                            site: node.span,
                        });
                    }
                }
            }
        }
        Ok(())
    }
    pub(crate) fn install(
        &self,
        machine: &mut crate::vm::Machine,
        program: &crate::mir::Program,
        declarations: &crate::decl::Declarations,
        sources: SourceContext<'_>,
    ) -> Result<(), super::PrepareError> {
        let natives = if let Some(natives) = self.natives.get() {
            Rc::clone(natives)
        } else {
            let interface = self.original(declarations, sources)?;
            let tables = program.tables.borrow();
            self.meter
                .edges(tables.declarations.len())
                .map_err(|bound| super::PrepareError::LimitExceeded {
                    bound,
                })?;
            let mut selected = Vec::new();
            for (index, declaration) in tables.declarations.iter().enumerate() {
                self.meter.work(1).map_err(|bound| {
                    super::PrepareError::LimitExceeded { bound }
                })?;
                if Some(declaration.namespace) == tables.prelude_namespace
                    && crate::vm::Natives::known(&declaration.label)
                    && self.compatible_declaration(
                        declarations,
                        &interface,
                        declaration,
                    )?
                {
                    selected.push(index);
                }
            }
            let natives = crate::vm::admission::checked_natives(
                &tables,
                &selected,
                Rc::clone(&self.meter),
            )
            .map_err(|error| match error {
                crate::vm::admission::CheckedNativeError::Work(()) => {
                    super::PrepareError::LimitExceeded {
                        bound: self.meter.exhausted().unwrap_or(RunBound::Work),
                    }
                }
                crate::vm::admission::CheckedNativeError::InvalidReference(
                    _,
                )
                | crate::vm::admission::CheckedNativeError::Unknown(_) => {
                    super::PrepareError::InvalidSource {
                        site: crate::token::Span::default(),
                    }
                }
            })?;
            let _ = self.natives.set(Rc::clone(&natives));
            natives
        };
        let prelude = self.prelude(&program.tables.borrow())?;
        crate::vm::admission::install_meter(machine, Rc::clone(&self.meter));
        crate::vm::admission::install_natives(machine, program, natives);
        crate::vm::admission::install_prelude(machine, program, prelude);
        Ok(())
    }
    pub(crate) fn meter(&self) -> &RunMeter {
        &self.meter
    }
    pub(crate) fn shared_meter(&self) -> Rc<RunMeter> {
        Rc::clone(&self.meter)
    }
    pub(crate) fn is_failed(&self) -> bool {
        self.error.borrow().is_some()
    }
    pub(crate) fn failed(&self, error: super::PrepareError) {
        self.remember(error);
    }
}

#[cfg(test)]
mod source_owner_tests {
    extern crate std;
    use super::*;
    use crate::admission::{Limits, ProducerLimits};

    #[test]
    fn genuine_checked_defaults_release_both_last_owner_orders() {
        const CHILD: &str = "FIPE_CHECKED_SOURCE_OWNER_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "admission::producer::source_owner_tests::genuine_checked_defaults_release_both_last_owner_orders", "--nocapture"])
                .env(CHILD, "small").status().unwrap();
            assert!(status.success(), "checked source owner child: {status}");
            return;
        }
        std::thread::Builder::new().stack_size(512 * 1024).spawn(|| {
            for source_first in [true, false] {
                let mut declarations = crate::decl::Declarations::new();
                declarations.module("host", "pub type R<T> { pub items: Vec<T>, checked: Integer = (helper items) }\nhelper: Vec<a> -> Integer = xs => 0\nimpl R<T> { build: Vec<T> -> Self = xs => R { items: xs } }\npub read: R<a> -> Integer").unwrap();
                let mut session = CheckedSession::new(declarations, check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
                let Outcome::Done(Ok(report)) = session.line("use host\nmake = xs => host.R.build xs\n(host.read (make [1]), host.read (make [\"s\"]))") else { panic!("authentic supplied default") };
                assert!(report.diagnostics().is_empty(), "{:?}", report.diagnostics());
                let code = report.into_executable().unwrap();
                let mut limited = CheckedSession::new(session.source.admission_declarations().clone(), check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
                limited.limits.nodes = code.preparation_charges().nodes - 1;
                assert!(matches!(limited.line(code.source()), Outcome::Done(Err(super::super::PrepareError::LimitExceeded { bound: RunBound::Nodes }))));
                assert!(limited.source.source().is_empty());
                assert!(limited.owner.published.borrow().latest.is_none());
                limited.limits = ProducerLimits::default();
                let Outcome::Done(Ok(healthy)) = limited.line(code.source()) else { panic!("healthy after partial preparation limit") };
                assert!(healthy.diagnostics().is_empty() && healthy.executable().is_some());
                let limited_typed = Rc::downgrade(&healthy.executable().unwrap().0.program.host_contracts.as_ref().unwrap().checked_expressions()[0].typed);
                drop(limited);
                assert!(limited_typed.upgrade().is_some());
                drop(healthy);
                assert!(limited_typed.upgrade().is_none());
                let requirements = code.0.program.host_contracts.as_ref().unwrap();
                assert!(!requirements.checked_expressions().is_empty());
                let mut copied = Some(requirements.copied(&Copier {
                    meter: Rc::new(RunMeter::new(super::super::RunLimits::default())),
                }).unwrap());
                let captured = copied.as_ref().unwrap();
                assert_eq!(captured.checked_expressions().len(), requirements.checked_expressions().len());
                for (left, right) in captured.checked_expressions().iter().zip(requirements.checked_expressions()) {
                    assert_eq!(left.origin, right.origin);
                    assert_eq!(left.value, right.value);
                    assert!(Rc::ptr_eq(&left.resolved, &right.resolved));
                    assert!(Rc::ptr_eq(&left.typed, &right.typed));
                }
                assert_eq!(captured.sources().len(), requirements.sources().len());
                for (left, right) in captured.sources().iter().zip(requirements.sources()) {
                    assert!(Rc::ptr_eq(left, right));
                }
                assert_eq!(captured.uses(), requirements.uses());
                assert_eq!(captured.rows(), requirements.rows());
                let checked = Rc::downgrade(&requirements.checked_expressions()[0].typed);
                let source = Rc::downgrade(requirements.sources().iter().find(|source| source.member.name == "build").expect("written helper contract"));
                let before = String::from(session.source.source());
                let Outcome::Done(Ok(refused)) = session.line("x = host.R.build [2]\nx + true") else { panic!("genuine type refusal") };
                assert!(!refused.diagnostics().is_empty());
                assert!(refused.executable().is_none());
                assert_eq!(session.source.source(), before);
                drop(refused);
                assert!(checked.upgrade().is_some() && source.upgrade().is_some());
                if !source_first { drop(copied.take()); }
                if source_first {
                    drop(session);
                    assert!(checked.upgrade().is_some() && source.upgrade().is_some());
                    assert!(!code.source().is_empty());
                    drop(code);
                } else {
                    drop(code);
                    assert!(checked.upgrade().is_some() && source.upgrade().is_some());
                    let Outcome::Done(Ok(healthy)) = session.line("host.R.build [3]") else { panic!("surviving Session") };
                    assert!(healthy.diagnostics().is_empty(), "{:?}", healthy.diagnostics());
                    assert!(healthy.executable().is_some());
                    drop(healthy);
                    drop(session);
                }
                if source_first {
                    assert!(checked.upgrade().is_some() && source.upgrade().is_some());
                    drop(copied.take());
                }
                assert!(checked.upgrade().is_none() && source.upgrade().is_none());
            }
        }).unwrap().join().unwrap();
    }
}

#[cfg(test)]
fn execute_metered(
    session: &CheckedSession,
    code: &Code,
    context: &CompileContext,
    limits: super::RunLimits,
) -> (
    Outcome<Result<crate::value::Value, crate::vm::Fault>>,
    u64,
    Rc<RunMeter>,
) {
    let meter = Rc::new(RunMeter::new(limits));
    let mut machine = crate::vm::Machine::new(None);
    let outcome = crate::vm::admission::evaluate_prepared(
        &mut machine,
        &code.program,
        |machine, program, mapping| {
            crate::vm::admission::install_shapes(
                machine,
                program,
                mapping,
                &code.shapes,
                context.meter(),
            )?;
            context.install(
                machine,
                program,
                session.source.admission_declarations(),
                session.source.admission_sources(),
            )?;
            crate::vm::admission::install_meter(machine, Rc::clone(&meter));
            Ok::<_, super::PrepareError>(())
        },
    )
    .unwrap();
    (outcome, machine.charged(), meter)
}

#[cfg(test)]
mod immediate_allocation_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits, RunLimits},
        value::Value,
        vm::Machine,
    };
    #[test]
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn genuine_leaf_show_and_concat_keep_values_fuel_and_exact_quotas() {
        let big = "9".repeat(512);
        for (source, expected) in [
            (alloc::format!("show {big}"), Value::Text(Rc::new(big))),
            (
                String::from(r#"show "é\n\t\"""#),
                Value::Text(Rc::new(String::from("\"é\\n\\t\\\"\""))),
            ),
            (
                String::from(r#""é" ++ "雪""#),
                Value::Text(Rc::new(String::from("é雪"))),
            ),
            (
                String::from(r#""" ++ "é""#),
                Value::Text(Rc::new(String::from("é"))),
            ),
            (
                String::from(r#""é" ++ """#),
                Value::Text(Rc::new(String::from("é"))),
            ),
            (
                String::from("[1, 2] ++ [3]"),
                Value::seq(alloc::vec![
                    Value::Int(1),
                    Value::Int(2),
                    Value::Int(3)
                ]),
            ),
            (
                String::from("xs: [Integer; 0] = []\nxs ++ [3]"),
                Value::seq(alloc::vec![Value::Int(3)]),
            ),
            (
                String::from("xs: [Integer; 0] = []\n[3] ++ xs"),
                Value::seq(alloc::vec![Value::Int(3)]),
            ),
            (
                String::from("\"x\\ny\\n\" | lines"),
                Value::seq(alloc::vec![Value::text("x"), Value::text("y")]),
            ),
            (
                String::from("\"a b  c\" | words"),
                Value::seq(alloc::vec![
                    Value::text("a"),
                    Value::text("b"),
                    Value::text("c")
                ]),
            ),
            (
                String::from("\"a,b\" | split --at \",\""),
                Value::seq(alloc::vec![Value::text("a"), Value::text("b")]),
            ),
            (
                String::from("\"é\" | split --at \"\""),
                Value::seq(alloc::vec![
                    Value::text(""),
                    Value::text("é"),
                    Value::text("")
                ]),
            ),
            (
                String::from("\"\" | split --at \"\""),
                Value::seq(alloc::vec![Value::text(""), Value::text("")]),
            ),
            (
                String::from("[\"é\", \"雪\"] | join --sep \"-\""),
                Value::text("é-雪"),
            ),
            (String::from("\"ΟΣ\" | lower"), Value::text("ος")),
            (String::from("\"İ\" | lower"), Value::text("i̇")),
            (String::from("\"ßﬃ\" | upper"), Value::text("SSFFI")),
            (
                String::from("\"ab\" | replace --from \"\" --to \"é\""),
                Value::text("éaébé"),
            ),
            (
                String::from("\"hé\" | bytes"),
                Value::seq(alloc::vec![
                    Value::Int(104),
                    Value::Int(195),
                    Value::Int(169)
                ]),
            ),
            (
                String::from(
                    "x: Vec<Vec<Integer>> = [[1,2],[],[3]]\nx | flatten",
                ),
                Value::seq(alloc::vec![
                    Value::Int(1),
                    Value::Int(2),
                    Value::Int(3)
                ]),
            ),
            (
                String::from("[1,2,3] | reverse"),
                Value::seq(alloc::vec![
                    Value::Int(3),
                    Value::Int(2),
                    Value::Int(1)
                ]),
            ),
            (
                String::from("[1,2,3] | take 2"),
                Value::seq(alloc::vec![Value::Int(1), Value::Int(2)]),
            ),
            (
                String::from("[1,2,3] | drop 2"),
                Value::seq(alloc::vec![Value::Int(3)]),
            ),
            (String::from("len \"é雪\""), Value::Int(2)),
            (
                alloc::format!("({big} + 1) - {big}", big = "9".repeat(80)),
                Value::Int(1),
            ),
            (
                alloc::format!("({big} * 3) / {big}", big = "9".repeat(80)),
                Value::Int(3),
            ),
            (
                alloc::format!("({big} * 3 + 7) % {big}", big = "9".repeat(80)),
                Value::Int(7),
            ),
        ] {
            check(&source, |value, _| assert_eq!(*value, expected, "{source}"));
        }
    }

    #[test]
    fn genuine_numeric_read_and_literal_outputs_keep_exact_quotas() {
        for (source, expected) in [
            (r#""7" | read<Integer>"#, "Ok 7"),
            (
                r#""x" | read<Integer>"#,
                r#"Err (ParseError "not an integer: \"x\"")"#,
            ),
            (r#""1.5" | read<F64>"#, "Ok 1.5"),
            (
                r#""NaN" | read<F64>"#,
                r#"Err (ParseError "not a number: \"NaN\"")"#,
            ),
            ("x: Integer = 2e3\nx", "2000"),
            ("x: Integer = 250e-1\nx", "25"),
            ("x: F64 = 1.25\nx", "1.25"),
        ] {
            check(source, |value, tables| {
                assert_eq!(
                    crate::value::structural::show(value, tables),
                    expected,
                    "{source}"
                );
            });
        }
    }

    #[test]
    fn genuine_native_wrappers_and_pending_starts_keep_known_outputs() {
        for (source, expected) in [
            (r#""hé" | bytes | utf8"#, r#"Ok "hé""#),
            ("x: Vec<U8> = [104,255]\nx | utf8", "Err (Utf8Error 1)"),
            (r#""é雪" | contains "雪""#, "True"),
            (r#""é雪" | starts_with "é""#, "True"),
            (r#""é雪" | ends_with "é""#, "False"),
            ("[1,2] | enumerate", "[(0, 1), (1, 2)]"),
            (r#"zip [1,2] ["x"]"#, r#"[(1, "x")]"#),
            ("[Ok 1, Ok 2] | collect", "Ok [1, 2]"),
            (r#"[Ok 1, Err "no", Err "late"] | collect"#, r#"Err "no""#),
            ("[1,2] | map (x => x + 1)", "[2, 3]"),
            ("[1,2] | fold 0 (a b => a + b)", "3"),
            ("[1,2,3] | filter (x => x > 1)", "[2, 3]"),
            ("[1,2,3] | sum", "6"),
            ("[3,1,2] | sort", "[1, 2, 3]"),
            ("[1,2,1] | count", "[Count 1 2, Count 2 1]"),
            (r#"[["b"],["a"]] | sort"#, r#"[["a"], ["b"]]"#),
            ("[[1],[2],[1]] | count", "[Count [1] 2, Count [2] 1]"),
            ("small = _ => 200\nx: U8 = small ()\nx", "200"),
            ("f: U8 -> U8 = n => n\ng = n => map f [n]\ng 3", "[3]"),
            ("[1,2] | map to<U8>", "[1, 2]"),
            ("[1,2] | map try<U8>", "[Ok 1, Ok 2]"),
            ("type Box { value: () }\nBox {}", "Box ()"),
        ] {
            check(source, |value, tables| {
                assert_eq!(
                    crate::value::structural::show(value, tables),
                    expected,
                    "{source}"
                );
            });
        }
    }

    fn check(source: &str, expected: impl Fn(&Value, &ir::Tables)) {
        let mut session = CheckedSession::new(
            crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report)) = session.line(source) else {
            panic!("genuine source: {source}")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{source}: {:?}",
            report.diagnostics()
        );
        let code = &report.executable().unwrap().0;
        let context = CompileContext::new(
            Rc::clone(&session.owner),
            Rc::new(RunMeter::new(ProducerLimits::default())),
            Limits::default(),
        );
        let verify = |outcome| {
            let Outcome::Done(Ok(value)) = outcome else {
                panic!("source must finish: {source}")
            };
            expected(&value, &code.program.tables.borrow());
        };
        let mut legacy = Machine::new(None);
        verify(legacy.run(&code.program));
        let (outcome, fuel, meter) =
            execute_metered(&session, code, &context, RunLimits::default());
        verify(outcome);
        assert_eq!(fuel, legacy.charged());
        let charges = meter.charges();
        let exact = RunLimits {
            nodes: charges.nodes,
            edges: charges.edges,
            members: charges.members,
            work: charges.work,
        };
        verify(execute_metered(&session, code, &context, exact).0);
        for (limits, bound) in [
            (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
            (
                RunLimits {
                    nodes: exact.nodes - 1,
                    ..exact
                },
                RunBound::Nodes,
            ),
            (RunLimits { edges: 0, ..exact }, RunBound::Edges),
            (
                RunLimits {
                    edges: exact.edges - 1,
                    ..exact
                },
                RunBound::Edges,
            ),
            (RunLimits { work: 0, ..exact }, RunBound::Work),
            (
                RunLimits {
                    work: exact.work - 1,
                    ..exact
                },
                RunBound::Work,
            ),
        ] {
            let (outcome, _, meter) =
                execute_metered(&session, code, &context, limits);
            assert!(matches!(
                outcome,
                Outcome::Done(Err(crate::vm::Fault {
                    reason: crate::value::Reason::Budget,
                    ..
                }))
            ));
            assert_eq!(meter.exhausted(), Some(bound));
        }
        verify(
            execute_metered(&session, code, &context, RunLimits::default()).0,
        );
    }
}

#[cfg(test)]
mod frame_allocation_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits, RunLimits},
        value::Value,
        vm::Machine,
    };

    #[test]
    fn genuine_globals_repeat_and_captured_closure_keep_values_fuel_and_exact_quotas(
    ) {
        let mut session = CheckedSession::new(
            crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report)) = session.line("type Box { xs: [Maybe<Integer>; 32] }\nmake = x => { y => x + y }\nf = make 3\nk = 6\nm = k * 7\nb: Box = Box\n(b, f 4, m)") else { panic!("genuine source") };
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = &report.executable().unwrap().0;
        let nothing =
            crate::value::Prelude::new(&code.program.tables.borrow()).nothing();
        let verify = |outcome| {
            let Outcome::Done(Ok(Value::Tuple(parts))) = outcome else {
                panic!("source must finish")
            };
            assert_eq!(&parts[1..], &[Value::Int(7), Value::Int(42)]);
            let Value::Record(record) = &parts[0] else {
                panic!("Box")
            };
            let Value::Seq(parts) = &record.fields[0] else {
                panic!("repeated array")
            };
            assert_eq!(parts.len(), 32);
            assert!(parts.iter().all(|value| *value == nothing));
        };
        let mut legacy = Machine::new(None);
        verify(legacy.run(&code.program));
        let context = CompileContext::new(
            Rc::clone(&session.owner),
            Rc::new(RunMeter::new(ProducerLimits::default())),
            Limits::default(),
        );
        let execute =
            |limits| execute_metered(&session, code, &context, limits);
        let (outcome, fuel, meter) = execute(RunLimits::default());
        verify(outcome);
        assert_eq!(fuel, legacy.charged());
        let charges = meter.charges();
        let exact = RunLimits {
            nodes: charges.nodes,
            edges: charges.edges,
            members: charges.members,
            work: charges.work,
        };
        verify(execute(exact).0);
        for (limits, bound) in [
            (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
            (
                RunLimits {
                    nodes: exact.nodes - 1,
                    ..exact
                },
                RunBound::Nodes,
            ),
            (RunLimits { edges: 0, ..exact }, RunBound::Edges),
            (
                RunLimits {
                    edges: exact.edges - 1,
                    ..exact
                },
                RunBound::Edges,
            ),
            (RunLimits { work: 0, ..exact }, RunBound::Work),
            (
                RunLimits {
                    work: exact.work - 1,
                    ..exact
                },
                RunBound::Work,
            ),
        ] {
            let (outcome, _, meter) = execute(limits);
            assert!(matches!(
                outcome,
                Outcome::Done(Err(crate::vm::Fault {
                    reason: crate::value::Reason::Budget,
                    ..
                }))
            ));
            assert_eq!(meter.exhausted(), Some(bound));
        }
        verify(execute(RunLimits::default()).0);
    }
}

#[cfg(test)]
mod capture_quota_tests {
    use super::*;
    use crate::{
        admission::{Charges, RunLimits},
        embed::Outcome,
    };
    use core::fmt::Write as _;

    #[test]
    fn original_selected_contract_capture_keeps_exact_quotas_and_source_tables()
    {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub type Probe where self.inspect: Integer\npub type resource Rd<T>\npub open: Rd<Integer>\nimpl Rd<a>: Probe { inspect: (self: Self) -> Integer }").unwrap();
        let module = crate::parse::parse(crate::lex::lex(
            "g: host.Probe -> Integer = x => x.inspect\ng host.open",
        ))
        .unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let ordinary = crate::compile::compile(&unit);
        let before = alloc::format!("{:?}", unit.tables.borrow().host_uses);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let checked =
            crate::compile::admission::compile(&unit, Rc::clone(&meter))
                .unwrap();
        let expected = alloc::format!("{:?}", ordinary.host_contracts);
        assert_eq!(
            alloc::format!("{:?}", checked.program.host_contracts),
            expected
        );
        assert!(!checked
            .program
            .host_contracts
            .as_ref()
            .unwrap()
            .rows()
            .is_empty());
        let Charges {
            nodes,
            edges,
            members,
            work,
        } = meter.charges();
        let exact = RunLimits {
            nodes,
            edges,
            members,
            work,
        };
        assert!(crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(exact))
        )
        .is_ok());
        for (limits, bound) in [
            (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
            (
                RunLimits {
                    nodes: nodes - 1,
                    ..exact
                },
                RunBound::Nodes,
            ),
            (RunLimits { edges: 0, ..exact }, RunBound::Edges),
            (
                RunLimits {
                    edges: edges - 1,
                    ..exact
                },
                RunBound::Edges,
            ),
            (RunLimits { work: 0, ..exact }, RunBound::Work),
            (
                RunLimits {
                    work: work - 1,
                    ..exact
                },
                RunBound::Work,
            ),
        ] {
            assert!(
                matches!(crate::compile::admission::compile(&unit, Rc::new(RunMeter::new(limits))), Err(actual) if actual == bound)
            );
            assert_eq!(
                alloc::format!("{:?}", unit.tables.borrow().host_uses),
                before
            );
        }
        let healthy = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert_eq!(
            alloc::format!("{:?}", healthy.program.host_contracts),
            expected
        );
    }

    #[test]
    fn genuine_unused_session_rows_cost_scan_work_without_becoming_requirements(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        let mut host = String::new();
        let mut source = String::from("(");
        for n in 0..32 {
            let _ = write!(host, "pub type resource Rd{n}<T>\npub first{n}: Rd{n}<()>\nimpl Rd{n}<a>: Show {{ show: (self: Self) -> String }}\n");
            let _ = write!(source, "show [host.first{n}],");
        }
        source.push(')');
        declarations.module("host", &host).unwrap();
        let mut session = Session::new(declarations);
        let Outcome::Done(first) = session.line(&source) else {
            panic!("source request")
        };
        assert!(first.diagnostics.is_empty(), "{:?}", first.diagnostics);
        let Outcome::Done(pure) = session.line("42") else {
            panic!("source request")
        };
        assert!(pure.diagnostics.is_empty());
        let tables = pure.unit.as_ref().unwrap().tables();
        let rows = tables.host_rows.len();
        assert!(rows >= 32, "genuine source must retain unused rows");
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let empty =
            super::super::Requirements::capture(&tables, &[], Some(&meter))
                .unwrap();
        assert!(empty.sources().is_empty() && empty.rows().is_empty());
        let work = meter.charges().work;
        assert!(work >= rows as u64);
        for limit in [0, work - 1] {
            let meter = Rc::new(RunMeter::new(RunLimits {
                work: limit,
                ..RunLimits::default()
            }));
            assert!(matches!(
                super::super::Requirements::capture(&tables, &[], Some(&meter)),
                Err(RunBound::Work)
            ));
            assert_eq!(tables.host_rows.len(), rows);
        }
        let meter = Rc::new(RunMeter::new(RunLimits {
            work,
            ..RunLimits::default()
        }));
        let healthy =
            super::super::Requirements::capture(&tables, &[], Some(&meter))
                .unwrap();
        assert!(healthy.sources().is_empty() && healthy.rows().is_empty());
    }
}

#[cfg(test)]
mod compile_policy_tests {
    use super::*;
    use crate::admission::{Limits, ProducerLimits};

    fn session(prelude: &str) -> CheckedSession {
        let mut declarations = crate::decl::Declarations::new();
        declarations.prelude =
            crate::decl::Namespace::parse("prelude", prelude).unwrap();
        CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap()
    }
    fn report(
        session: &mut CheckedSession,
        source: &str,
    ) -> Result<CheckedReport, super::super::PrepareError> {
        let Outcome::Done(report) = session.line(source) else {
            panic!("unexpected source request")
        };
        report
    }
    #[test]
    fn compile_demand_uses_checked_native_cache_with_unused_extras() {
        let prelude = alloc::format!(
            "{}\npub mystery: Integer -> Integer\n",
            crate::decl::prelude_source()
        );
        let mut checked = session(&prelude);
        let valid = report(&mut checked, "Compile (1 + 2)").unwrap();
        assert!(valid.diagnostics().is_empty(), "{:?}", valid.diagnostics());
        assert!(valid.executable().is_some());
        let old = valid.accepted().unwrap().clone();
        let missing = report(&mut checked, "Compile (mystery 2)").unwrap();
        assert!(!missing.diagnostics().is_empty());
        assert!(missing.executable().is_none());
        assert!(checked.withdraw(&old).unwrap().is_some());
    }
    #[test]
    fn reached_changed_intrinsic_is_refused_without_publication() {
        let prelude = crate::decl::prelude_source().replacen(
            "pub show: Show a => a -> String",
            "pub show: Show a => a -> Integer",
            1,
        );
        let mut checked = session(&prelude);
        let result = report(&mut checked, "Compile (show 1)");
        assert!(result.map_or(true, |report| report.executable().is_none()
            && !report.diagnostics().is_empty()));
        assert!(checked.owner.published.borrow().latest.is_none());
    }
}

#[cfg(test)]
mod supplied_shape_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits},
        value::{Prelude, Record, Value},
        vm::Machine,
    };
    use core::fmt::Write as _;

    #[test]
    fn actual_generic_read_keeps_arguments_results_and_witnesses() {
        supplied_shapes("read");
    }
    #[test]
    fn actual_generic_default_keeps_arguments_results_and_witnesses() {
        supplied_shapes("default");
    }
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn supplied_shapes(operation: &str) {
        for order in [["Integer", "String"], ["String", "Integer"]] {
            let mut declarations = crate::decl::Declarations::new();
            declarations.module("host", "pub type Token<T>: Read & Default { value: Bool }\nimpl Token<a>: Read { read: String -> Result<Self, ParseError> }\nimpl Token<a>: Default { default: Self }").unwrap();
            let mut checked = CheckedSession::new(
                declarations,
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap();
            let mut source = String::from("use host\n");
            for (index, ty) in order.iter().enumerate() {
                if operation == "read" {
                    let _ = writeln!(source, "v{index}: Result<host.Token<{ty}>, ParseError> = read \"{ty}\"");
                } else {
                    let _ = writeln!(
                        source,
                        "v{index}: host.Token<{ty}> = host.Token.default"
                    );
                }
            }
            source.push_str("(v0, v1)");
            let Outcome::Done(Ok(report)) = checked.line(&source) else {
                panic!("genuine checked source")
            };
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            let code = &report.executable().unwrap().0;
            let context = CompileContext::new(
                Rc::clone(&checked.owner),
                Rc::new(RunMeter::new(ProducerLimits::default())),
                Limits::default(),
            );
            let mut machine = Machine::new(None);
            let mut outcome = crate::vm::admission::evaluate_prepared(
                &mut machine,
                &code.program,
                |machine, program, mapping| {
                    crate::vm::admission::install_shapes(
                        machine,
                        program,
                        mapping,
                        &code.shapes,
                        context.meter(),
                    )?;
                    context.install(
                        machine,
                        program,
                        checked.source.admission_declarations(),
                        checked.source.admission_sources(),
                    )
                },
            )
            .unwrap();
            let mut actual_calls = 0;
            for expected in order {
                let Outcome::Request(Request::Call {
                    declaration,
                    arguments,
                    ..
                }) = outcome
                else {
                    panic!("actual supplied {operation} request: {outcome:?}")
                };
                let tables = code.program.tables.borrow();
                assert_eq!(tables.declarations[declaration].label, operation);
                let (parameters, result, witnesses) =
                    crate::vm::admission::pending_shape(&machine)
                        .expect("actual selected invocation");
                if operation == "read" {
                    assert_eq!(parameters.len(), 1);
                    assert!(
                        matches!(&parameters[0], ir::Type::Meaning { index, .. } if tables.meanings[*index].label == "String")
                    );
                    assert!(
                        matches!(arguments.as_slice(), [Value::Text(text)] if text.as_str() == expected)
                    );
                } else {
                    assert!(parameters.is_empty());
                    assert!(arguments.is_empty());
                }
                let token = if operation == "read" {
                    let ir::Type::Meaning { arguments, .. } = result else {
                        panic!("actual Result")
                    };
                    &arguments[0]
                } else {
                    result
                };
                let ir::Type::Meaning {
                    index: token_index,
                    arguments: types,
                } = token
                else {
                    panic!("actual Token")
                };
                assert_eq!(tables.meanings[*token_index].label, "Token");
                assert!(
                    matches!(types.as_slice(), [ir::Type::Meaning { index, .. }] if tables.meanings[*index].label == expected)
                );
                assert_eq!(
                    witnesses.len(),
                    1,
                    "one actual source binder, not duplicate operation records"
                );
                assert!(
                    matches!(&witnesses[0], ir::Type::Meaning { index, .. } if tables.meanings[*index].label == expected)
                );
                // This handler mutates real state and returns the actual row's type.
                actual_calls += 1;
                let prelude = Prelude::new(&tables);
                let value = Value::Record(Rc::new(Record {
                    meaning: *token_index,
                    constructor: 0,
                    fields: alloc::vec![prelude.bool(actual_calls % 2 == 0)],
                }));
                let reply = if operation == "read" {
                    prelude.ok(value)
                } else {
                    value
                };
                drop(tables);
                outcome = machine.reply(&code.program, Reply::Value(Ok(reply)));
            }
            assert_eq!(actual_calls, 2);
            assert!(matches!(outcome, Outcome::Done(Ok(Value::Tuple(_)))));
        }
    }
}

#[cfg(test)]
mod binder_identity_tests {
    use super::*;
    use crate::admission::{Limits, ProducerLimits};
    #[test]
    fn independent_source_binders_remain_distinct_when_instantiated_equally() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub type Pair<A, B> { pub left: A, pub right: B }\nimpl Pair<a, b> { pub stamp: (self: Self) -> Integer }\npub pair: a -> b -> (a * b)").unwrap();
        let mut checked = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report)) = checked.line("use host\np: host.Pair<Integer, Integer> = host.Pair 1 2\nhost.pair 1 2\np.stamp") else { panic!("genuine equal-instantiation source") };
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = &report.executable().unwrap().0;
        let requirements = code.program.host_contracts.as_ref().unwrap();
        let tables = code.program.tables.borrow();
        for name in ["pair", "stamp"] {
            assert!(requirements.uses().iter().any(|usage| {
                let source = &requirements.sources()[usage.source];
                source.member.name == name && source.scheme.variables.len() == 2 && usage.lowered_meanings.len() == 2 && usage.lowered_meanings.iter().all(|ty| matches!(ty, ir::Type::Meaning { index, arguments } if tables.meanings[*index].label == "Integer" && arguments.is_empty()))
            }), "both original {name} binders must survive equal actual types");
        }
    }
}

#[cfg(test)]
mod accounting_tests {
    use super::*;
    use crate::{
        admission::{Limits, PrepareError, ProducerLimits, RunLimits},
        value::Value,
        vm::Machine,
    };
    #[test]
    fn original_compile_fuel_zero_exact_and_one_less_are_independent_of_proofs()
    {
        let declarations = crate::decl::Declarations::new();
        let text = "Compile (1 + 2)";
        let module = crate::parse::parse(crate::lex::lex(text)).unwrap();
        let exact = (0..128)
            .find(|budget| {
                check::check(
                    &module,
                    &declarations,
                    &[],
                    check::Options {
                        compile_budget: *budget,
                        ..check::Options::default()
                    },
                )
                .is_ok()
            })
            .expect("bounded ordinary fuel control");
        assert!(exact > 0);
        let mut checked = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(prefix)) = checked.line("x = 1") else {
            panic!("original prefix")
        };
        let ticket = prefix.accepted().unwrap().clone();
        let catalog = Rc::clone(
            checked.owner.published.borrow().latest.as_ref().unwrap(),
        );
        for budget in [0, exact - 1] {
            checked.source.compile_budget(budget);
            let Outcome::Done(Ok(report)) = checked.line(text) else {
                panic!("fuel is not a preparation quota error")
            };
            assert!(report.executable().is_none());
            assert!(report.diagnostics().iter().any(|error| matches!(
                error,
                check::Error::Compile {
                    reason: crate::value::Reason::Budget,
                    ..
                }
            )));
            assert_eq!(checked.source.source(), "x = 1\n\n");
            assert!(Rc::ptr_eq(
                checked.owner.published.borrow().latest.as_ref().unwrap(),
                &catalog
            ));
        }
        let limits = checked.limits;
        checked.limits = ProducerLimits { work: 0, ..limits };
        assert!(matches!(
            checked.line(text),
            Outcome::Done(Err(PrepareError::LimitExceeded {
                bound: RunBound::Work
            }))
        ));
        assert_eq!(checked.source.source(), "x = 1\n\n");
        assert!(Rc::ptr_eq(
            checked.owner.published.borrow().latest.as_ref().unwrap(),
            &catalog
        ));
        checked.limits = limits;
        assert!(checked.withdraw(&ticket).unwrap().is_some());
        checked.source.compile_budget(exact);
        let Outcome::Done(Ok(report)) = checked.line(text) else {
            panic!("exact ordinary fuel")
        };
        assert!(
            report.diagnostics().is_empty(),
            "exact fuel={exact}: {:?}",
            report.diagnostics()
        );
        assert!(report.executable().is_some());
    }

    #[test]
    fn repeated_resource_free_packs_share_proof_quota_without_changing_fuel() {
        let mut checked = CheckedSession::new(
            crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let source = "type Key where self.inspect: Integer\ntype A: Key { n: Integer }\nimpl A: Key { inspect = self => self.n }\nf: Key -> Key = x => x\n(f (A 1), f (A 2))";
        let Outcome::Done(Ok(report)) = checked.line(source) else {
            panic!("genuine pack source")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = &report.executable().unwrap().0;
        assert!(!code.program.tables.borrow().has_resources);
        let mut legacy = Machine::new(None);
        assert!(matches!(
            legacy.run(&code.program),
            Outcome::Done(Ok(Value::Tuple(_)))
        ));
        let context = CompileContext::new(
            Rc::clone(&checked.owner),
            Rc::new(RunMeter::new(ProducerLimits::default())),
            Limits::default(),
        );
        let execute =
            |limits| execute_metered(&checked, code, &context, limits);
        let (outcome, fuel, meter) = execute(RunLimits::default());
        assert!(matches!(outcome, Outcome::Done(Ok(Value::Tuple(_)))));
        assert_eq!(fuel, legacy.charged());
        let exact = meter.charges();
        assert!(exact.nodes > 0 && exact.edges > 0 && exact.work > 0);
        let exact_limits = RunLimits {
            nodes: exact.nodes,
            edges: exact.edges,
            members: exact.members,
            work: exact.work,
        };
        assert!(matches!(
            execute(exact_limits).0,
            Outcome::Done(Ok(Value::Tuple(_)))
        ));
        for limits in [
            RunLimits {
                nodes: 0,
                ..RunLimits::default()
            },
            RunLimits {
                nodes: exact.nodes - 1,
                ..RunLimits::default()
            },
            RunLimits {
                edges: exact.edges - 1,
                ..RunLimits::default()
            },
            RunLimits {
                work: exact.work - 1,
                ..RunLimits::default()
            },
        ] {
            let (outcome, _, meter) = execute(limits);
            assert!(matches!(outcome, Outcome::Done(Err(_))));
            assert!(meter.exhausted().is_some());
        }
    }
}

#[cfg(test)]
mod nested_shape_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits},
        value::{Prelude, Value},
        vm::Machine,
    };
    use core::fmt::Write as _;
    #[test]
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn nested_show_eq_cmp_sort_and_count_keep_original_generic_types() {
        for order in [["Integer", "String"], ["String", "Integer"]] {
            let mut declarations = crate::decl::Declarations::new();
            declarations.module("host", "pub type Token<T>: Eq & Ord & Show { pub value: Bool }\nimpl Token<a>: Eq { eq: Self -> (self: Self) -> Bool }\nimpl Token<a>: Ord { cmp: Self -> (self: Self) -> Ordering }\nimpl Token<a>: Show { show: (self: Self) -> String }").unwrap();
            let mut checked = CheckedSession::new(
                declarations,
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap();
            let mut source = String::from(
                "use host\ntype Box<T: Ord & Show>: Eq & Ord & Show { value: T }\n",
            );
            for (index, ty) in order.iter().enumerate() {
                let _ = write!(source, "x{index}: host.Token<{ty}> = host.Token\ny{index}: host.Token<{ty}> = host.Token\nv{index} = (show ([Box x{index}], (x{index}, x{index})), (Box x{index}, 1) == (Box y{index}, 1), [Box x{index}] < [Box y{index}], [x{index}, y{index}] | sort --by (x => Box x), [x{index}, y{index}] | count)\n");
            }
            source.push_str("(v0, v1)");
            let Outcome::Done(Ok(report)) = checked.line(&source) else {
                panic!("genuine nested source")
            };
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            let code = &report.executable().unwrap().0;
            let context = CompileContext::new(
                Rc::clone(&checked.owner),
                Rc::new(RunMeter::new(ProducerLimits::default())),
                Limits::default(),
            );
            let mut machine = Machine::new(None);
            let mut outcome = crate::vm::admission::evaluate_prepared(
                &mut machine,
                &code.program,
                |machine, program, mapping| {
                    crate::vm::admission::install_shapes(
                        machine,
                        program,
                        mapping,
                        &code.shapes,
                        context.meter(),
                    )?;
                    context.install(
                        machine,
                        program,
                        checked.source.admission_declarations(),
                        checked.source.admission_sources(),
                    )
                },
            )
            .unwrap();
            let mut calls = [0_usize; 2];
            let mut operations = [0_usize; 3];
            while let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            {
                let tables = code.program.tables.borrow();
                let name = tables.declarations[declaration].label.as_str();
                let operation = ["show", "eq", "cmp"]
                    .iter()
                    .position(|candidate| *candidate == name)
                    .expect("actual supplied structural operation");
                let (parameters, result, witnesses) =
                    crate::vm::admission::pending_shape(&machine)
                        .expect("actual nested invocation shape");
                assert_eq!(parameters.len(), arguments.len());
                assert_eq!(
                    witnesses.len(),
                    1,
                    "one original Token source binder"
                );
                let ir::Type::Meaning { index, arguments } = &witnesses[0]
                else {
                    panic!("actual generic witness")
                };
                assert!(arguments.is_empty());
                let expected = order
                    .iter()
                    .position(|label| *label == tables.meanings[*index].label)
                    .expect("Integer or String witness");
                for parameter in parameters {
                    let ir::Type::Meaning { index, arguments } = parameter
                    else {
                        panic!("nested Token formal")
                    };
                    assert_eq!(tables.meanings[*index].label, "Token");
                    assert!(
                        matches!(arguments.as_slice(), [ir::Type::Meaning { index, arguments }] if tables.meanings[*index].label == order[expected] && arguments.is_empty())
                    );
                }
                let ir::Type::Meaning { index, arguments } = result else {
                    panic!("actual scalar result")
                };
                assert_eq!(
                    tables.meanings[*index].label,
                    ["String", "Bool", "Ordering"][operation]
                );
                assert!(arguments.is_empty());
                calls[expected] += 1;
                operations[operation] += 1;
                let prelude = Prelude::new(&tables);
                let reply = match operation {
                    0 => Value::text("token word"),
                    1 => prelude.bool(false),
                    _ => prelude.ordering(core::cmp::Ordering::Less),
                };
                drop(tables);
                outcome = machine.reply(&code.program, Reply::Value(Ok(reply)));
            }
            assert!(
                matches!(outcome, Outcome::Done(Ok(Value::Tuple(_)))),
                "nested execution must finish"
            );
            assert!(
                calls.iter().all(|count| *count >= 7),
                "both actual instantiations reached nested handlers: {calls:?}"
            );
            assert!(operations.iter().all(|count| *count > 0));
        }
    }
}

#[cfg(test)]
mod machine_release_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits},
        value::{resource::Values, Value},
        vm::Machine,
    };

    #[test]
    fn genuine_global_replacement_withdraw_and_context_reset_release_old_values(
    ) {
        let mut session = CheckedSession::new(
            crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report)) =
            session.line("make = n => [n, n + 1]\nk = make 1\nk")
        else {
            panic!("source")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let accepted = report.accepted().unwrap().clone();
        let code = &report.executable().unwrap().0;
        let mut machine = Machine::new(None);
        let run = |machine: &mut Machine| {
            let Outcome::Done(Ok(value)) = machine.run(&code.program) else {
                panic!("known array")
            };
            assert!(
                matches!(&value,Value::Seq(parts) if parts.as_slice()==[Value::Int(1),Value::Int(2)])
            );
            Values::drain(value);
            machine
                .globals()
                .find_map(|(_, value)| {
                    if let Value::Seq(parts) = value {
                        Some(Rc::downgrade(parts))
                    } else {
                        None
                    }
                })
                .unwrap()
        };
        let first = run(&mut machine);
        let second = run(&mut machine);
        assert!(
            first.upgrade().is_none(),
            "original Store retired the previous runtime array"
        );
        assert!(second.upgrade().is_some());
        let withdrawal = session.withdraw(&accepted).unwrap().unwrap();
        machine.withdraw(&withdrawal.original);
        assert_eq!(machine.globals().count(), 0);
        let Outcome::Done(Ok(report)) = session.line("7") else {
            panic!("new context")
        };
        assert!(report.diagnostics().is_empty());
        assert!(matches!(
            machine.run(&report.executable().unwrap().0.program),
            Outcome::Done(Ok(Value::Int(7)))
        ));
        assert!(
            second.upgrade().is_none(),
            "reset retires retained old line values"
        );
    }

    #[test]
    fn genuine_environment_pop_and_fault_cleanup_keep_request_order() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub inspect: () -> Integer").unwrap();
        let mut session = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report)) =
            session.line("with marker [1,2] { inspect () }\ninspect ()")
        else {
            panic!("source")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = &report.executable().unwrap().0;
        let mut machine = Machine::new(None);
        let Outcome::Request(Request::Call {
            arguments,
            environment,
            ..
        }) = machine.run(&code.program)
        else {
            panic!("first request")
        };
        assert_eq!(arguments, [Value::Unit]);
        assert_eq!(environment.len(), 1);
        assert!(
            matches!(&environment[0].1,Value::Seq(parts) if parts.as_slice()==[Value::Int(1),Value::Int(2)])
        );
        let weak = if let Value::Seq(parts) = &environment[0].1 {
            Rc::downgrade(parts)
        } else {
            unreachable!()
        };
        for (_, value) in environment {
            Values::drain(value);
        }
        let Outcome::Request(Request::Call {
            arguments,
            environment,
            ..
        }) = machine.reply(&code.program, Reply::Value(Ok(Value::Int(7))))
        else {
            panic!("second request")
        };
        assert_eq!(arguments, [Value::Unit]);
        assert!(
            environment.is_empty(),
            "Pop removed the actual with environment"
        );
        assert!(
            matches!(machine.reply(&code.program,Reply::Value(Err(String::from("stop")))),Outcome::Done(Err(crate::vm::Fault {reason:crate::value::Reason::Host(message),..})) if message=="stop")
        );
        assert!(machine.frames().is_empty());
        assert!(weak.upgrade().is_none(), "fault/end retired the original local as well as the popped environment alias");
    }
}

#[cfg(test)]
mod default_callback_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits},
        value::{Record, Value},
        vm::Machine,
    };

    #[test]
    fn genuine_zero_length_array_default_still_calls_element_default_once() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host","pub type Token<T>: Default { value: Bool }\nimpl Token<a>: Default { default: Self }").unwrap();
        let mut checked = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report))=checked.line("use host\ntype Holder: Default { xs: [host.Token<Integer>; 0] }\nHolder.default") else {panic!("source")};
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = &report.executable().unwrap().0;
        let context = CompileContext::new(
            Rc::clone(&checked.owner),
            Rc::new(RunMeter::new(ProducerLimits::default())),
            Limits::default(),
        );
        let mut machine = Machine::new(None);
        let outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &code.program,
            |machine, program, mapping| {
                crate::vm::admission::install_shapes(
                    machine,
                    program,
                    mapping,
                    &code.shapes,
                    context.meter(),
                )?;
                context.install(
                    machine,
                    program,
                    checked.source.admission_declarations(),
                    checked.source.admission_sources(),
                )
            },
        )
        .unwrap();
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            environment,
        }) = outcome
        else {
            panic!("element default must run before empty array result")
        };
        assert!(arguments.is_empty() && environment.is_empty());
        let tables = code.program.tables.borrow();
        assert_eq!(tables.declarations[declaration].label, "default");
        let (parameters, result, witnesses) =
            crate::vm::admission::pending_shape(&machine).unwrap();
        assert!(parameters.is_empty());
        assert_eq!(witnesses.len(), 1);
        let ir::Type::Meaning { index, arguments } = result else {
            panic!("Token result")
        };
        assert_eq!(tables.meanings[*index].label, "Token");
        assert!(
            matches!(arguments.as_slice(),[ir::Type::Meaning {index,..}] if tables.meanings[*index].label=="Integer")
        );
        let prelude = crate::value::Prelude::new(&tables);
        let reply = Value::Record(Rc::new(Record {
            meaning: *index,
            constructor: 0,
            fields: alloc::vec![prelude.bool(true)],
        }));
        let weak = if let Value::Record(record) = &reply {
            Rc::downgrade(record)
        } else {
            unreachable!()
        };
        drop(tables);
        let outcome = machine.reply(&code.program, Reply::Value(Ok(reply)));
        let Outcome::Done(Ok(Value::Record(holder))) = outcome else {
            panic!("one callback then finished Holder")
        };
        assert!(
            matches!(holder.fields.as_slice(),[Value::Seq(parts)] if parts.is_empty())
        );
        assert!(
            weak.upgrade().is_none(),
            "completed element was evaluated, then retired"
        );
    }
}

#[cfg(test)]
mod environment_provenance_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits, RunError, RunLimits},
        value::{resource::Values, Value},
        vm::{Frame, Machine},
    };

    /// Body, block, statement and local, capture and meaning counts.
    type FrameShape = (usize, usize, usize, usize, usize, usize);

    fn frames(machine: &Machine) -> Vec<Option<FrameShape>> {
        machine
            .frames()
            .iter()
            .map(|frame| match frame {
                Frame::Body(frame) => Some((
                    frame.body,
                    frame.block,
                    frame.statement,
                    frame.locals.len(),
                    frame.captures.len(),
                    frame.meanings.len(),
                )),
                Frame::Native(_) => None,
            })
            .collect()
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn actual_generic_captured_shadowed_with_projects_original_types_while_suspended(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub inspect: () -> Integer").unwrap();
        let mut checked = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let source="bounce = _ => inspect ()\ncapture = x => { _ => with marker x { bounce () } }\nwalk = x => with marker x { (capture (x, \"inner\")) () }\nwith marker \"outer\" { walk 7 }\nwith marker \"second\" { walk \"s\" }";
        let Outcome::Done(Ok(report)) = checked.line(source) else {
            panic!("genuine With source")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = &report.executable().unwrap().0;
        let context = CompileContext::new(
            Rc::clone(&checked.owner),
            Rc::new(RunMeter::new(ProducerLimits::default())),
            Limits::default(),
        );
        let execution = Rc::new(RunMeter::new(RunLimits::default()));
        let mut machine = Machine::new(None);
        let mut outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &code.program,
            |machine, program, mapping| {
                crate::vm::admission::install_shapes(
                    machine,
                    program,
                    mapping,
                    &code.shapes,
                    context.meter(),
                )?;
                context.install(
                    machine,
                    program,
                    checked.source.admission_declarations(),
                    checked.source.admission_sources(),
                )?;
                crate::vm::admission::install_meter(
                    machine,
                    Rc::clone(&execution),
                );
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        for (position, scalar) in ["Integer", "String"].into_iter().enumerate()
        {
            let Outcome::Request(Request::Call {
                arguments,
                environment,
                ..
            }) = outcome
            else {
                panic!("actual suspended inspect request")
            };
            assert_eq!(arguments, [Value::Unit]);
            assert_eq!(environment.len(), 3);
            assert!(
                environment.iter().all(|(key, _)| *key == environment[0].0),
                "nested scopes shadow one original key"
            );
            let program = machine.program().unwrap();
            let before_frames = frames(&machine);
            let before_fuel = machine.charged();
            let before_execution = execution.charges();
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let mut visited = 0;
            crate::vm::admission::visit_environment(&machine,program,&meter,|key,value,ty| {
                assert_eq!(key,environment[visited].0);
                assert_eq!(value,&environment[visited].1);
                let tables=program.tables.borrow();
                let named=|ty:&ir::Type,label:&str| matches!(ty,ir::Type::Meaning {index,arguments} if arguments.is_empty() && tables.meanings[*index].label==label);
                match visited {
                    0=>assert!(named(&ty.0[0],"String")),
                    1=>assert!(named(&ty.0[0],scalar),"expected {scalar}, projected {:?}; frames {:?}",ty.0,machine.frames().iter().filter_map(|frame|if let Frame::Body(frame)=frame {Some((frame.body,program.bodies[frame.body].hidden.as_slice(),frame.meanings.as_slice()))}else{None}).collect::<Vec<_>>()),
                    2=>assert!(matches!(&ty.0[0],ir::Type::Tuple(parts) if parts.len()==2 && named(&parts[0],scalar) && named(&parts[1],"String"))),
                    _=>panic!("one root per original With"),
                }
                visited+=1;
                Ok(())
            }).unwrap();
            assert_eq!(visited, 3);
            let charges = meter.charges();
            let exact = RunLimits {
                nodes: charges.nodes,
                edges: charges.edges,
                members: charges.members,
                work: charges.work,
            };
            crate::vm::admission::visit_environment(
                &machine,
                program,
                &Rc::new(RunMeter::new(exact)),
                |_, _, _| Ok(()),
            )
            .unwrap();
            for (limits, bound) in [
                (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
                (
                    RunLimits {
                        nodes: exact.nodes - 1,
                        ..exact
                    },
                    RunBound::Nodes,
                ),
                (RunLimits { edges: 0, ..exact }, RunBound::Edges),
                (
                    RunLimits {
                        edges: exact.edges - 1,
                        ..exact
                    },
                    RunBound::Edges,
                ),
                (RunLimits { work: 0, ..exact }, RunBound::Work),
                (
                    RunLimits {
                        work: exact.work - 1,
                        ..exact
                    },
                    RunBound::Work,
                ),
            ] {
                assert!(
                    matches!(crate::vm::admission::visit_environment(&machine,program,&Rc::new(RunMeter::new(limits)),|_,_,_|Ok(())),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
                assert_eq!(frames(&machine), before_frames);
                assert_eq!(machine.charged(), before_fuel);
                assert_eq!(execution.charges(), before_execution);
                assert!(crate::vm::admission::pending_shape(&machine).is_some());
            }
            drop(Values(arguments));
            for (_, value) in environment {
                Values::drain(value);
            }
            outcome = machine.reply(
                &code.program,
                Reply::Value(Ok(Value::Int(if position == 0 {
                    7
                } else {
                    42
                }))),
            );
        }
        assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(42)))));
        assert!(machine.frames().is_empty());
        crate::vm::admission::visit_environment(
            &machine,
            machine.program().unwrap(),
            &Rc::new(RunMeter::new(RunLimits::default())),
            |_, _, _| panic!("Pop retired every entry"),
        )
        .unwrap();
    }
}

#[cfg(test)]
mod erased_witness_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits, RunLimits},
        value::{resource::Values, Value},
        vm::Machine,
    };

    #[test]
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn stored_closure_identity_initializer_and_original_fuel_survive_checked_witnesses(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub tick: () -> Integer").unwrap();
        let mut checked = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report))=checked.line("cached = { ignored = tick ()\n x => x }\n(cached, cached, cached 7, cached \"s\")") else {panic!("source")};
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = &report.executable().unwrap().0;
        let run = |guarded: bool, budget: Option<u64>| {
            let mut machine = Machine::new(budget);
            let mut outcome = if guarded {
                let context = CompileContext::new(
                    Rc::clone(&checked.owner),
                    Rc::new(RunMeter::new(ProducerLimits::default())),
                    Limits::default(),
                );
                crate::vm::admission::evaluate_prepared(
                    &mut machine,
                    &code.program,
                    |machine, program, mapping| {
                        crate::vm::admission::install_shapes(
                            machine,
                            program,
                            mapping,
                            &code.shapes,
                            context.meter(),
                        )?;
                        context.install(
                            machine,
                            program,
                            checked.source.admission_declarations(),
                            checked.source.admission_sources(),
                        )?;
                        crate::vm::admission::install_meter(
                            machine,
                            Rc::new(RunMeter::new(RunLimits::default())),
                        );
                        Ok::<_, crate::admission::PrepareError>(())
                    },
                )
                .unwrap()
            } else {
                machine.run(&code.program)
            };
            let mut ticks = 0;
            loop {
                match outcome {
                    Outcome::Request(Request::Call {
                        arguments,
                        environment,
                        ..
                    }) => {
                        assert_eq!(arguments, [Value::Unit]);
                        assert!(environment.is_empty());
                        ticks += 1;
                        drop(Values(arguments));
                        outcome = machine.reply(
                            &code.program,
                            Reply::Value(Ok(Value::Int(0))),
                        );
                    }
                    Outcome::Done(result) => {
                        return (result, machine.charged(), ticks)
                    }
                    Outcome::Request(_) => panic!("only genuine tick"),
                }
            }
        };
        let (ordinary, fuel, ticks) = run(false, None);
        assert_eq!(ticks, 1, "stored initializer runs once");
        let validate = |value: Value| {
            let Value::Tuple(parts) = &value else {
                panic!("known result")
            };
            let (Value::Function(first), Value::Function(second)) =
                (&parts[0], &parts[1])
            else {
                panic!("shared closure")
            };
            assert!(
                Rc::ptr_eq(first, second),
                "metadata must not recreate the stored function"
            );
            assert_eq!(parts[2], Value::Int(7));
            assert_eq!(parts[3], Value::text("s"));
            Values::drain(value);
        };
        validate(ordinary.unwrap());
        for guarded in [false, true] {
            for budget in [None, Some(fuel)] {
                let (result, charged, ticks) = run(guarded, budget);
                validate(result.unwrap());
                assert_eq!(charged, fuel);
                assert_eq!(ticks, 1);
            }
            for budget in [0, fuel - 1] {
                let (result, charged, ticks) = run(guarded, Some(budget));
                assert!(matches!(
                    result,
                    Err(crate::vm::Fault {
                        reason: crate::value::Reason::Budget,
                        ..
                    })
                ));
                assert_eq!(charged, budget);
                let (ordinary, ordinary_charged, ordinary_ticks) =
                    run(false, Some(budget));
                assert!(matches!(
                    ordinary,
                    Err(crate::vm::Fault {
                        reason: crate::value::Reason::Budget,
                        ..
                    })
                ));
                assert_eq!(charged, ordinary_charged);
                assert_eq!(ticks, ordinary_ticks);
            }
        }
    }

    #[test]
    fn actual_captured_partial_returned_and_native_callback_with_types_survive_erasure(
    ) {
        for (case,source,expected,roots) in [
            (0,"make = x => { y z => with marker (x, y, z) { inspect () } }\nf = make 7\np = f \"s\"\n(p True, (make 8) \"t\" False)","(42, 42)",2),
            (1,"use_value = x => with marker x { inspect () }\n(map use_value [7,8], map use_value [\"s\",\"t\"])","([42, 42], [42, 42])",4),
            (2,"make = x => { y => with marker (x, y) { inspect () } }\nmap (make 7) [\"s\",\"t\"]","[42, 42]",2),
            (3,"make = x => { _ => with marker x { inspect () } }\nfs = map make [7,8]\nmap (f => f ()) fs","[42, 42]",2),
            (4,"type Token<T> { unit: () }\nx: Token<Integer> = Token ()\ny: Token<String> = Token ()\nuse_value = x => with marker x { inspect () }\n(use_value x, use_value y)","(42, 42)",2),
            (6,"(Just 7).then (x => with marker x { n = inspect ()\nJust n })","Just 42",1),
            (7,"fold 0 (acc x => with marker (acc, x) { inspect () }) [1,2]","42",2),
            (8,"filter (x => with marker x { n = inspect ()\nn == 42 }) [7,8]","[7, 8]",2),
            (9,"[7,8] | sort --by (x => with marker x { inspect () })","[7, 8]",2),
        ] {callback_source(case,source,expected,roots);}
    }

    #[test]
    fn local_annotation_keeps_its_fresh_phantom_read_distinct_from_owner() {
        callback_source(10,"type W<T> { unit: () }\nimpl W<a> { probe: () -> Integer = _ => { token: W<a> = W ()\nwith marker token { inspect () } }, call: Self -> Integer = self => Self.probe () }\nx: W<Integer> = W ()\ny: W<String> = W ()\n(x.call, y.call)","(42, 42)",2);
    }

    #[test]
    fn direct_owner_instantiation_survives_a_receiverless_call() {
        callback_source(5,"type W<T> { unit: () }\nimpl W<a> { probe: () -> Integer = _ => with marker (W<a> ()) { inspect () }, call: Self -> Integer = self => Self.probe () }\nx: W<Integer> = W ()\ny: W<String> = W ()\n(x.call, y.call)","(42, 42)",2);
    }

    #[test]
    fn local_phantom_annotation_quantifies_its_own_fresh_read() {
        let source="type W<T> { unit: () }\nimpl W<a> { probe: () -> Integer = _ => { token: W<a> = W ()\nwith marker token { inspect () } }, call: Self -> Integer = self => Self.probe () }\nx: W<Integer> = W ()\ny: W<String> = W ()\n(x.call, y.call)";
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub inspect: () -> Integer").unwrap();
        let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
        let resolved =
            crate::resolve::resolve(&module, &declarations, &[]).unwrap();
        let (typed, errors) =
            crate::infer::infer_partial(&module, &resolved, &declarations, &[]);
        assert!(errors.is_empty(), "{errors:?}");
        let (_,scheme)=typed.bindings().find(|(id,_)|matches!(&module.expressions[id.0].kind,crate::ast::ExprKind::Bind {pattern,..} if matches!(&module.patterns[pattern.0].kind,crate::ast::PatternKind::Name(name) if name.segments.as_slice()==["token"])) ).expect("original token binding");
        assert_eq!(
            scheme.variables.len(),
            1,
            "the local annotation quantifies its a"
        );
        let crate::types::Type::Named { arguments, .. } = &scheme.ty else {
            panic!("W scheme")
        };
        assert_eq!(
            arguments.as_slice(),
            [crate::types::Type::Var(scheme.variables[0])]
        );
        let read=module.expressions.iter().enumerate().find_map(|(index,expression)|matches!(&expression.kind,crate::ast::ExprKind::Name(name) if name.segments.as_slice()==["token"]).then_some(crate::ast::ExprId(index))).unwrap();
        let crate::types::Type::Named { arguments, .. } =
            typed.expr(read).unwrap()
        else {
            panic!("W read")
        };
        // The read instantiates the local scheme, not the impl owner; its
        // fresh variable is phantom only, so the line settles it to Unit.
        assert_eq!(arguments.as_slice(), [crate::types::Type::Unit]);
        let span = module.expressions[read.0].span;
        assert_eq!(
            typed.meaning_arguments[&(span.start, span.end)].as_slice(),
            arguments.as_slice()
        );
    }

    const WRITTEN_ROW:&str="type Token<T>: Eq { unit: () }\nimpl Token<a>: Eq { eq = other self => with marker (Token<a> ()) { ignored = inspect ()\nTrue } }\nsame = a b => a == b\nx: Token<Integer> = Token ()\ny: Token<Integer> = Token ()\ns: Token<String> = Token ()\nt: Token<String> = Token ()\n(same x y, same s t)";

    #[test]
    fn written_generic_row_keeps_original_binders_at_real_callbacks() {
        callback_source(11, WRITTEN_ROW, "(True, True)", 2);
    }

    fn row_record(code: &Code, label: &str) -> ir::Instantiation {
        let tables = code.catalog.tables.borrow();
        let record=tables.instantiations.iter().find(|record|record.row.is_some_and(|(member,row)|matches!(&tables.dispatch[member].rows[row].receiver,ir::Type::Meaning {index,..} if tables.meanings[*index].label==label))).expect("original generic row evidence").clone();
        let (member, row) = record.row.unwrap();
        let ir::InstantiationTarget::Definition(index) = record.target else {
            panic!("written row definition")
        };
        assert!(
            matches!(tables.nodes[record.node].kind,ir::Kind::Definition {index:actual,..} if actual==index)
        );
        assert!(
            matches!(tables.dispatch[member].rows[row].target,ir::Implementation::Definition {index:actual,..} if actual==index)
        );
        assert_eq!(
            record.bindings.parameters,
            tables.definitions[index].parameters
        );
        assert_eq!(record.bindings.parameters.len(), 1);
        let ir::Type::Meaning { arguments, .. } =
            &tables.dispatch[member].rows[row].receiver
        else {
            unreachable!()
        };
        assert_eq!(
            record.bindings.arguments.0.as_slice(),
            arguments.as_slice(),
            "actual row receiver binder, not a label-based reconstruction"
        );
        record
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn row_evidence_withdraw_reuse_and_limit_rollback_keep_original_snapshots()
    {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub inspect: () -> Integer").unwrap();
        let mut session = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let done = |outcome: Outcome<
            Result<CheckedReport, crate::admission::PrepareError>,
        >| {
            let Outcome::Done(Ok(report)) = outcome else {
                panic!("accepted source")
            };
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            report
        };
        let base = done(session.line("identity = x => x\nidentity 7"));
        let base_code = base.executable().unwrap().clone();
        assert!(!base_code
            .0
            .catalog
            .tables
            .borrow()
            .instantiations
            .is_empty());
        let old = done(session.line(WRITTEN_ROW));
        let old_code = old.executable().unwrap().clone();
        let old_record = row_record(&old_code.0, "Token");
        let old_ticket = old.accepted().unwrap().clone();
        session.withdraw(&old_ticket).unwrap().unwrap();
        assert!(session
            .source
            .admission_tables()
            .unwrap()
            .instantiations
            .iter()
            .all(|record| record.row != old_record.row));
        let replacement = WRITTEN_ROW.replace("Token", "Other");
        let new = done(session.line(&replacement));
        let new_code = new.executable().unwrap().clone();
        let new_record = row_record(&new_code.0, "Other");
        assert_eq!(
            old_record.node, new_record.node,
            "original numeric node slot reused"
        );
        assert_eq!(
            old_record.row, new_record.row,
            "original numeric row slot reused"
        );
        let (member, row) = old_record.row.unwrap();
        assert_ne!(
            old_code.0.catalog.generations.row(member, row),
            new_code.0.catalog.generations.row(member, row)
        );
        assert_ne!(
            old_code
                .0
                .catalog
                .generations
                .get(Space::Node, old_record.node),
            new_code
                .0
                .catalog
                .generations
                .get(Space::Node, new_record.node)
        );
        assert!(!Rc::ptr_eq(&old_record.bindings, &new_record.bindings));
        row_record(&old_code.0, "Token");
        let before = session
            .source
            .admission_tables()
            .unwrap()
            .instantiations
            .clone();
        let before_generation =
            session.owner.published.borrow().next_generation;
        let ticket = new.accepted().unwrap().clone();
        let baseline = new_code.preparation_charges().work;
        let cap = baseline
            .saturating_mul(2)
            .min(ProducerLimits::default().work);
        session.limits.work = cap;
        let length = usize::try_from((cap - baseline) / 5).unwrap() + 64;
        let mut refused = String::from("ignored = identity 7\ntext = \"");
        refused.extend(core::iter::repeat_n('a', length));
        refused.push('"');
        assert!(matches!(
            session.line(&refused),
            Outcome::Done(Err(crate::admission::PrepareError::LimitExceeded {
                bound: RunBound::Work
            }))
        ));
        assert!(Rc::ptr_eq(
            session.owner.published.borrow().latest.as_ref().unwrap(),
            &new_code.0.catalog
        ));
        assert_eq!(
            session.owner.published.borrow().next_generation,
            before_generation
        );
        let tables = session.source.admission_tables().unwrap();
        assert_eq!(tables.instantiations.len(), before.len());
        for (actual, original) in tables.instantiations.iter().zip(&before) {
            assert_eq!(
                (actual.node, actual.target, actual.row),
                (original.node, original.target, original.row)
            );
            assert!(Rc::ptr_eq(&actual.bindings, &original.bindings));
        }
        drop(tables);
        session.limits = ProducerLimits::default();
        session.withdraw(&ticket).unwrap().unwrap();
        row_record(&old_code.0, "Token");
        row_record(&new_code.0, "Other");
        assert!(!base_code
            .0
            .catalog
            .tables
            .borrow()
            .instantiations
            .is_empty());
    }

    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn callback_source(
        case: usize,
        source: &str,
        expected: &str,
        roots: usize,
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub inspect: () -> Integer").unwrap();
        let mut checked = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report)) = checked.line(source) else {
            panic!("source")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{source}: {:?}",
            report.diagnostics()
        );
        let code = &report.executable().unwrap().0;
        if case == 11 {
            row_record(code, "Token");
        }
        let mut original_fuel = None;
        for guarded in [false, true] {
            let mut machine = Machine::new(None);
            let mut outcome = if guarded {
                let context = CompileContext::new(
                    Rc::clone(&checked.owner),
                    Rc::new(RunMeter::new(ProducerLimits::default())),
                    Limits::default(),
                );
                crate::vm::admission::evaluate_prepared(
                    &mut machine,
                    &code.program,
                    |machine, program, mapping| {
                        crate::vm::admission::install_shapes(
                            machine,
                            program,
                            mapping,
                            &code.shapes,
                            context.meter(),
                        )?;
                        context.install(
                            machine,
                            program,
                            checked.source.admission_declarations(),
                            checked.source.admission_sources(),
                        )?;
                        crate::vm::admission::install_meter(
                            machine,
                            Rc::new(RunMeter::new(RunLimits::default())),
                        );
                        Ok::<_, crate::admission::PrepareError>(())
                    },
                )
                .unwrap()
            } else {
                machine.run(&code.program)
            };
            let mut calls = 0;
            loop {
                match outcome {
                    Outcome::Request(Request::Call {
                        arguments,
                        environment,
                        ..
                    }) => {
                        assert_eq!(arguments, [Value::Unit]);
                        assert_eq!(environment.len(), 1);
                        if guarded {
                            let mut visited = 0;
                            crate::vm::admission::visit_environment(&machine,machine.program().unwrap(),&Rc::new(RunMeter::new(RunLimits::default())),|_,value,ty| {
                                assert_eq!(value,&environment[0].1);
                                let program=machine.program().unwrap();
                                let tables=program.tables.borrow();
                                let named=|ty:&ir::Type,label:&str|matches!(ty,ir::Type::Meaning {index,arguments} if arguments.is_empty() && tables.meanings[*index].label==label);
                                match case {
                                    0=>assert!(matches!(&ty.0[0],ir::Type::Tuple(parts) if parts.len()==3 && named(&parts[0],"Integer") && named(&parts[1],"String") && named(&parts[2],"Bool"))),
                                    1=>assert!(named(&ty.0[0],if calls<2 {"Integer"} else {"String"})),
                                    2=>assert!(matches!(&ty.0[0],ir::Type::Tuple(parts) if parts.len()==2 && named(&parts[0],"Integer") && named(&parts[1],"String"))),
                                    3 | 6|8|9=>assert!(named(&ty.0[0],"Integer")),
                                    4|5|11=>assert!(matches!(&ty.0[0],ir::Type::Meaning {index,arguments} if tables.meanings[*index].label==if case==4 || case==11 {"Token"} else {"W"} && arguments.len()==1 && named(&arguments[0],if calls==0 {"Integer"} else {"String"})),"actual phantom argument: {:?}",ty.0),
                                    10=>{
                                        let record=tables.instantiations.iter().find(|record|matches!(record.target,ir::InstantiationTarget::Slot(slot) if tables.slots[slot].name.is_some_and(|(_,span)|source.get(span.start..span.end)==Some("token")))).expect("original token read evidence");
                                        // The local read's phantom argument settles to Unit, never the owner's Integer/String.
                                        assert_eq!(record.bindings.arguments.0.as_slice(),[ir::Type::Unit]);
                                        assert_eq!(record.bindings.parameters.len(),1);
                                        assert!(matches!(&ty.0[0],ir::Type::Meaning {index,arguments} if tables.meanings[*index].label=="W" && arguments.as_slice()==[ir::Type::Unit]),"settled phantom argument: {:?}",ty.0);
                                    }
                                    7=>assert!(matches!(&ty.0[0],ir::Type::Tuple(parts) if parts.len()==2 && parts.iter().all(|ty|named(ty,"Integer")))),
                                    _=>unreachable!(),
                                }
                                visited+=1;
                                Ok(())
                            }).unwrap();
                            assert_eq!(visited, 1);
                        }
                        calls += 1;
                        drop(Values(arguments));
                        for (_, value) in environment {
                            Values::drain(value);
                        }
                        outcome = machine.reply(
                            &code.program,
                            Reply::Value(Ok(Value::Int(42))),
                        );
                    }
                    Outcome::Done(Ok(value)) => {
                        assert_eq!(
                            crate::value::structural::show(
                                &value,
                                &machine.program().unwrap().tables.borrow()
                            ),
                            expected
                        );
                        Values::drain(value);
                        break;
                    }
                    Outcome::Done(Err(fault)) => panic!("{source}: {fault:?}"),
                    _ => panic!("only inspect calls"),
                }
            }
            assert_eq!(calls, roots);
            if let Some(fuel) = original_fuel {
                assert_eq!(machine.charged(), fuel, "original callback fuel");
            }
            original_fuel = Some(machine.charged());
        }
    }
}

#[cfg(test)]
mod nominal_role_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits},
        embed::Outcome,
    };

    fn session() -> CheckedSession {
        CheckedSession::new(
            crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap()
    }
    fn report(
        outcome: Outcome<Result<CheckedReport, super::super::PrepareError>>,
    ) -> CheckedReport {
        let Outcome::Done(Ok(report)) = outcome else {
            panic!("genuine checked source")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        report
    }
    #[test]
    fn nominal_roles_survive_bounded_copy_and_physical_program_use() {
        let mut session = session();
        let checked = report(session.line(
            "type Ring<T,n> { value: T }\nx: Ring<Integer,3> = Ring 7\nx",
        ));
        let code = &checked.executable().unwrap().0;
        let tables = code.catalog.tables.borrow();
        assert!(tables
            .meanings
            .iter()
            .all(|meaning| meaning.parameters.len()
                == meaning.parameter_kinds.len()));
        let original = tables
            .meanings
            .iter()
            .find(|meaning| meaning.label == "Ring")
            .unwrap();
        assert_eq!(original.parameter_kinds, [true, false]);
        let meter = Rc::new(RunMeter::new(ProducerLimits::default()));
        let copied = Copier {
            meter: Rc::clone(&meter),
        }
        .meaning(original)
        .unwrap();
        assert_eq!(&copied, original);
        let used = meter.charges();
        let exact = ProducerLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        assert_eq!(
            Copier {
                meter: Rc::new(RunMeter::new(exact))
            }
            .meaning(original)
            .unwrap(),
            copied
        );
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => limits.nodes -= 1,
                RunBound::Edges => limits.edges -= 1,
                RunBound::Work => limits.work -= 1,
                RunBound::Members => unreachable!(),
            }
            assert_eq!(
                Copier {
                    meter: Rc::new(RunMeter::new(limits))
                }
                .meaning(original),
                Err(bound)
            );
        }
        drop(tables);
        let mut machine = crate::vm::Machine::new(None);
        let outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &code.program,
            |_, program, _| {
                assert!(program
                    .tables
                    .borrow()
                    .meanings
                    .iter()
                    .any(|meaning| meaning.label == "Ring"
                        && meaning.parameter_kinds == [true, false]));
                Ok::<_, super::super::PrepareError>(())
            },
        )
        .unwrap();
        assert!(matches!(
            outcome,
            Outcome::Done(Ok(crate::value::Value::Record(_)))
        ));
    }
    #[test]
    fn role_precharge_failure_preserves_original_acceptance_and_index() {
        let mut session = session();
        let base = report(session.line("seed = 7\nseed"));
        let ticket = base.accepted().unwrap().clone();
        let code = base.executable().unwrap();
        let before_source = String::from(session.source.source());
        let before_lines = session.source.lines().count();
        let before = Copier {
            meter: Rc::new(RunMeter::new(ProducerLimits::default())),
        }
        .tables(&session.source.admission_tables().unwrap())
        .unwrap();
        let before_revision = session.owner.published.borrow().next_revision;
        let before_generation =
            session.owner.published.borrow().next_generation;
        let context = CompileContext::new(
            Rc::clone(&session.owner),
            Rc::new(RunMeter::new(ProducerLimits {
                edges: 0,
                ..ProducerLimits::default()
            })),
            Limits::default(),
        );
        let source="type Phantom<T,n> { value: T }\nx: Phantom<Integer,3> = Phantom 7\nx";
        let mut generous = CheckedSession::new(
            crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let _positive = report(generous.line(source));
        let Outcome::Done(raw) =
            session.source.admission_line(source, &context)
        else {
            panic!("no file request")
        };
        assert!(context.is_failed());
        assert!(raw.accepted.is_none());
        assert!(raw.unit.is_none());
        assert_eq!(context.meter().exhausted(), Some(RunBound::Edges));
        assert_eq!(session.source.source(), before_source);
        assert_eq!(session.source.lines().count(), before_lines);
        assert_eq!(&*session.source.admission_tables().unwrap(), &before);
        assert!(Rc::ptr_eq(
            session.owner.published.borrow().latest.as_ref().unwrap(),
            &code.0.catalog
        ));
        assert_eq!(
            session.owner.published.borrow().next_revision,
            before_revision
        );
        assert_eq!(
            session.owner.published.borrow().next_generation,
            before_generation
        );
        assert!(
            session.withdraw(&ticket).unwrap().is_some(),
            "original Last and accepted ticket survive exact precharge refusal"
        );
    }
    #[test]
    fn nominal_roles_follow_shared_table_meanings_across_body_join() {
        let mut source =
            crate::session::Session::new(crate::decl::Declarations::new());
        let mut machine = crate::vm::Machine::new(None);
        let Outcome::Done(first) = source.line(
            "type Earlier<n> { value: Integer }\nx: Earlier<2> = Earlier 7\nx",
        ) else {
            panic!("original first source")
        };
        assert!(first.diagnostics.is_empty(), "{:?}", first.diagnostics);
        let first = crate::compile::admission::compile(
            first.unit.as_ref().unwrap(),
            Rc::new(RunMeter::new(ProducerLimits::default())),
        )
        .unwrap();
        assert!(matches!(
            machine.run(&first.program),
            Outcome::Done(Ok(crate::value::Value::Record(_)))
        ));
        let (earlier, roles) = {
            let tables = machine.program().unwrap().tables.borrow();
            let index = tables
                .meanings
                .iter()
                .position(|meaning| meaning.label == "Earlier")
                .unwrap();
            (index, tables.meanings[index].parameter_kinds.clone())
        };
        assert_eq!(roles, [false]);
        let Outcome::Done(second) = source.line(
            "type Ring<T,n> { value: T }\ny: Ring<Integer,3> = Ring 8\ny",
        ) else {
            panic!("original second source")
        };
        assert!(second.diagnostics.is_empty(), "{:?}", second.diagnostics);
        let second = crate::compile::admission::compile(
            second.unit.as_ref().unwrap(),
            Rc::new(RunMeter::new(ProducerLimits::default())),
        )
        .unwrap();
        let original_tables = Rc::clone(&first.program.tables);
        assert!(
            Rc::ptr_eq(&original_tables, &second.program.tables),
            "genuine source lines share the original table owner"
        );
        let mut remapped = false;
        let outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &second.program,
            |_, program, mapping| {
                assert!(Rc::ptr_eq(&original_tables, &program.tables));
                remapped =
                    mapping.iter().enumerate().any(|(original, physical)| {
                        physical.is_some_and(|physical| physical != original)
                    });
                let tables = program.tables.borrow();
                assert_eq!(tables.meanings[earlier].parameter_kinds, roles);
                assert!(tables
                    .meanings
                    .iter()
                    .any(|meaning| meaning.label == "Ring"
                        && meaning.parameter_kinds == [true, false]));
                Ok::<_, super::super::PrepareError>(())
            },
        )
        .unwrap();
        assert!(
            remapped,
            "nonempty machine joins real compiler bodies into physical indices"
        );
        assert!(matches!(
            outcome,
            Outcome::Done(Ok(crate::value::Value::Record(_)))
        ));
    }
}

#[cfg(test)]
mod remembered_interface_tests {
    use super::*;
    use crate::admission::{Limits, PrepareError, ProducerLimits};
    use alloc::format;

    /// Ten steps: plain lines, a diagnostic, and a file reply that changes
    /// the file set mid-session.
    const LINES: [&str; 10] = [
        "a1 = 1",
        "a2 = a1 + 1",
        "s = \"text\"",
        "missing_name",
        "use definitions\ndefinitions.answer",
        "a3 = a2 + definitions.answer",
        "make = n => [n, n + 1]\nk = make a3\nk",
        "pair = (s, 1.5)",
        "a4 = a3 * 7",
        "(a4, pair, k)",
    ];
    const FILE: &str = "pub answer = 7";

    fn session(limits: ProducerLimits) -> CheckedSession {
        CheckedSession::new(
            crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            limits,
        )
        .unwrap()
    }
    fn forget(session: &CheckedSession) {
        *session.owner.remembered.borrow_mut() = None;
    }
    fn remembered(
        session: &CheckedSession,
    ) -> Option<Rc<super::super::Interface>> {
        session
            .owner
            .remembered
            .borrow()
            .as_ref()
            .map(|entry| Rc::clone(&entry.interface))
    }
    fn compared(session: &CheckedSession) -> (Vec<String>, Vec<(usize, bool)>) {
        session.owner.remembered.borrow().as_ref().map_or_else(
            Default::default,
            |entry| {
                (
                    entry.compared.builtins.iter().cloned().collect(),
                    entry
                        .compared
                        .declarations
                        .iter()
                        .map(|(k, v)| (*k, *v))
                        .collect(),
                )
            },
        )
    }
    /// One step to its report, answering the file request; `cold` forgets
    /// the producer's entry before every check so each one rebuilds.
    fn step(
        session: &mut CheckedSession,
        text: &str,
        cold: bool,
    ) -> Result<CheckedReport, PrepareError> {
        if cold {
            forget(session);
        }
        match session.line(text) {
            Outcome::Done(report) => report,
            Outcome::Request(Request::File { .. }) => {
                if cold {
                    forget(session);
                }
                match session.reply(Reply::File(Some(FILE.into()))).unwrap() {
                    Outcome::Done(report) => report,
                    Outcome::Request(_) => panic!("second request"),
                }
            }
            Outcome::Request(_) => panic!("host call"),
        }
    }
    #[test]
    fn prepared_session_reuses_then_rebuilds_its_interface() {
        use crate::library::{self, Binding, Source};
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module(
                "h",
                "use owner.value\npub get: (n: Integer = value) -> Integer",
            )
            .unwrap();
        let input = library::prepare_bound(
            &[
                Source {
                    name: "owner",
                    text: "use leaf\npub value = leaf.value",
                    dependencies: &["target"],
                },
                Source {
                    name: "target",
                    text: "pub value = 7",
                    dependencies: &[],
                },
            ],
            &["owner"],
            &declarations,
            library::Limits {
                modules: 2,
                source_bytes: 1000,
            },
            &[Binding {
                owner: "owner",
                local: "leaf",
                target: "target",
            }],
        )
        .unwrap();
        let mut session = CheckedSession::with_prepared(
            input,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut accept = |line| {
            let report = step(&mut session, line, false).unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            remembered(&session).unwrap()
        };
        let first = accept("use owner");
        assert!(Rc::ptr_eq(&first, &accept("owner.value")));
        let changed = accept("use definitions");
        assert!(!Rc::ptr_eq(&first, &changed));
        assert!(Rc::ptr_eq(&changed, &accept("owner.value")));
    }

    fn rebuilt(session: &CheckedSession) -> String {
        format!(
            "{:?}",
            crate::infer::interface::check_context_bounded(
                session.source.admission_declarations(),
                SourceContext::raw(session.source.admission_files()),
                Limits::default(),
                Rc::new(RunMeter::new(ProducerLimits::default())),
            )
            .unwrap()
        )
    }
    fn at_most(
        charges: super::super::Charges,
        bound: super::super::Charges,
    ) -> bool {
        charges.nodes <= bound.nodes
            && charges.edges <= bound.edges
            && charges.members <= bound.members
            && charges.work <= bound.work
    }

    #[test]
    fn remembered_interface_and_comparisons_match_rebuilding_every_step() {
        let mut warm = session(ProducerLimits::default());
        let mut cold = session(ProducerLimits::default());
        let mut previous = None;
        for (index, text) in LINES.into_iter().enumerate() {
            let hot = step(&mut warm, text, false).unwrap();
            let rebuilt_report = step(&mut cold, text, true).unwrap();
            assert_eq!(hot.source(), rebuilt_report.source());
            assert_eq!(
                format!("{:?}", hot.diagnostics()),
                format!("{:?}", rebuilt_report.diagnostics()),
                "line {index}"
            );
            assert_eq!(
                format!("{:?}", hot.warnings()),
                format!("{:?}", rebuilt_report.warnings())
            );
            assert_eq!(
                hot.accepted().is_some(),
                rebuilt_report.accepted().is_some()
            );
            assert_eq!(
                hot.executable().is_some(),
                rebuilt_report.executable().is_some()
            );
            assert_eq!(warm.source.source(), cold.source.source());
            let interface = remembered(&warm).unwrap();
            // A cold executable's catalog holds the interface its step just
            // built; other steps compare against a fresh build here.
            if let (Some(hot), Some(rebuilt_executable)) =
                (hot.executable(), rebuilt_report.executable())
            {
                assert!(Rc::ptr_eq(&hot.0.catalog.interface, &interface));
                assert_eq!(
                    format!("{:?}", hot.0.catalog.interface),
                    format!("{:?}", rebuilt_executable.0.catalog.interface)
                );
                assert_eq!(
                    *hot.0.catalog.tables.borrow(),
                    *rebuilt_executable.0.catalog.tables.borrow()
                );
                assert_eq!(
                    hot.0.catalog.prelude_selectors,
                    rebuilt_executable.0.catalog.prelude_selectors
                );
                // Recalling only removes charges; it never adds any.
                assert!(at_most(
                    hot.preparation_charges(),
                    rebuilt_executable.preparation_charges()
                ));
            } else {
                assert_eq!(format!("{interface:?}"), rebuilt(&warm));
            }
            match index {
                0 => assert!(previous.is_none()),
                // The file reply changed the file set: that step must miss.
                4 => {
                    assert!(!Rc::ptr_eq(
                        previous.as_ref().unwrap(),
                        &interface
                    ));
                }
                _ => {
                    assert!(Rc::ptr_eq(previous.as_ref().unwrap(), &interface));
                }
            }
            previous = Some(interface);
        }
        comparisons_match_fresh_ones(&warm);
    }
    /// Every remembered comparison is the verdict a fresh comparison gives.
    fn comparisons_match_fresh_ones(warm: &CheckedSession) {
        let interface = remembered(warm).unwrap();
        let (builtins, declarations) = compared(warm);
        assert!(!builtins.is_empty());
        assert!(!declarations.is_empty());
        let intrinsics = &warm.owner.intrinsics;
        for label in &builtins {
            crate::infer::interface::compatible_builtin_type(
                warm.source.admission_declarations(),
                SourceContext::raw(warm.source.admission_files()),
                &interface,
                &warm.owner.canonical,
                intrinsics,
                label,
                &mut super::super::Meter::with_run(
                    Limits::default(),
                    Rc::new(RunMeter::new(ProducerLimits::default())),
                ),
            )
            .unwrap();
        }
        let context = CompileContext::new(
            Rc::clone(&warm.owner),
            Rc::new(RunMeter::new(ProducerLimits::default())),
            Limits::default(),
        );
        for (index, verdict) in declarations {
            let declaration = ir::Declaration {
                index,
                ..warm
                    .source
                    .admission_tables()
                    .unwrap()
                    .declarations
                    .iter()
                    .find(|d| d.index == index)
                    .unwrap()
                    .clone()
            };
            assert_eq!(
                context
                    .compare_declaration(
                        warm.source.admission_declarations(),
                        &interface,
                        &declaration,
                    )
                    .unwrap(),
                verdict
            );
        }
    }

    #[test]
    fn any_change_to_the_key_misses() {
        let mut warm = session(ProducerLimits::default());
        step(&mut warm, LINES[4], false).unwrap();
        let declarations = warm.source.admission_declarations().clone();
        let files = warm.source.admission_files().to_vec();
        let owner = &warm.owner;
        assert!(owner
            .recall(&declarations, &files, Limits::default())
            .is_some());
        assert!(owner
            .recall(&declarations, &[], Limits::default())
            .is_none());
        let mut edited = files.clone();
        edited[0].1 =
            crate::parse::parse(crate::lex::lex("pub answer = 8")).unwrap();
        assert!(owner
            .recall(&declarations, &edited, Limits::default())
            .is_none());
        let mut renamed = files.clone();
        renamed[0].0 = "other".into();
        assert!(owner
            .recall(&declarations, &renamed, Limits::default())
            .is_none());
        let mut host = declarations.clone();
        host.module("host", "pub extra: Integer").unwrap();
        assert!(owner.recall(&host, &files, Limits::default()).is_none());
        let tighter = Limits {
            work: Limits::default().work - 1,
            ..Limits::default()
        };
        assert!(owner.recall(&declarations, &files, tighter).is_none());
    }

    #[test]
    fn first_line_at_the_interface_limit_is_refused_as_before() {
        let charged =
            step(&mut session(ProducerLimits::default()), "x = 1", false)
                .unwrap()
                .executable()
                .unwrap()
                .preparation_charges();
        // Construction uses its own meter; only the line's meter is limited.
        let limited = |limits| {
            let mut session = session(ProducerLimits::default());
            session.limits = limits;
            session
        };
        // Exactly the charged quota admits the building line.
        let exact = ProducerLimits {
            nodes: charged.nodes,
            edges: charged.edges,
            members: charged.members,
            work: charged.work,
        };
        let mut admitted = limited(exact);
        let report = step(&mut admitted, "x = 1", false).unwrap();
        assert_eq!(report.executable().unwrap().preparation_charges(), charged);
        assert!(remembered(&admitted).is_some());
        // One less in any charged counter refuses it, remembering nothing.
        for (bound, charge, limit) in [
            (
                RunBound::Nodes,
                charged.nodes,
                ProducerLimits {
                    nodes: charged.nodes.saturating_sub(1),
                    ..exact
                },
            ),
            (
                RunBound::Edges,
                charged.edges,
                ProducerLimits {
                    edges: charged.edges.saturating_sub(1),
                    ..exact
                },
            ),
            (
                RunBound::Members,
                charged.members,
                ProducerLimits {
                    members: charged.members.saturating_sub(1),
                    ..exact
                },
            ),
            (
                RunBound::Work,
                usize::try_from(charged.work).unwrap(),
                ProducerLimits {
                    work: charged.work.saturating_sub(1),
                    ..exact
                },
            ),
        ] {
            if charge == 0 {
                continue;
            }
            let mut refused = limited(limit);
            assert!(
                matches!(
                    step(&mut refused, "x = 1", false),
                    Err(PrepareError::LimitExceeded { bound: refused_bound }) if refused_bound == bound
                ),
                "{bound:?}"
            );
            assert!(remembered(&refused).is_none());
            assert_eq!(refused.source.source(), "");
            assert!(refused.owner.published.borrow().latest.is_none());
        }
    }

    #[test]
    fn a_recalling_line_is_refused_wherever_its_rebuilding_twin_is() {
        let mut warm = session(ProducerLimits::default());
        let mut cold = session(ProducerLimits::default());
        step(&mut warm, "x = 1", false).unwrap();
        step(&mut cold, "x = 1", false).unwrap();
        let text = "y = x + 1";
        let hit = step(&mut warm, text, false)
            .unwrap()
            .executable()
            .unwrap()
            .preparation_charges();
        let miss = step(&mut cold, text, true)
            .unwrap()
            .executable()
            .unwrap()
            .preparation_charges();
        assert!(hit.nodes <= miss.nodes && hit.edges <= miss.edges);
        assert!(hit.members <= miss.members && hit.work < miss.work);
        // Below the recalling line's own charge in any counter, both the
        // recalling and the rebuilding line are refused, and neither changes
        // the session or the remembered interface.
        let full = ProducerLimits::default();
        for (bound, limits) in [
            (
                RunBound::Nodes,
                ProducerLimits {
                    nodes: hit.nodes - 1,
                    ..full
                },
            ),
            (
                RunBound::Edges,
                ProducerLimits {
                    edges: hit.edges - 1,
                    ..full
                },
            ),
            (
                RunBound::Work,
                ProducerLimits {
                    work: hit.work - 1,
                    ..full
                },
            ),
        ] {
            for recall in [true, false] {
                let mut limited = session(full);
                step(&mut limited, "x = 1", false).unwrap();
                // Tighten only the later line's meter.
                limited.limits = limits;
                let before = remembered(&limited).unwrap();
                let compared_before = compared(&limited);
                let source = String::from(limited.source.source());
                assert!(
                    matches!(
                        step(&mut limited, text, !recall),
                        Err(PrepareError::LimitExceeded { bound: refused }) if refused == bound
                    ),
                    "{bound:?} recall={recall}"
                );
                assert_eq!(limited.source.source(), source);
                if recall {
                    assert!(Rc::ptr_eq(
                        &remembered(&limited).unwrap(),
                        &before
                    ));
                    assert_eq!(compared(&limited), compared_before);
                } else {
                    assert!(remembered(&limited).is_none());
                }
            }
        }
        // Exactly the recalling line's charge admits it.
        let mut exact = session(ProducerLimits::default());
        step(&mut exact, "x = 1", false).unwrap();
        exact.limits = ProducerLimits {
            nodes: hit.nodes,
            edges: hit.edges,
            members: hit.members,
            work: hit.work,
        };
        assert_eq!(
            step(&mut exact, text, false)
                .unwrap()
                .executable()
                .unwrap()
                .preparation_charges(),
            hit
        );
    }

    /// Charges of `text` as the first line of a fresh session; `reuse:
    /// false` turns comparison reuse off, as every attempt was before.
    fn first_line(
        text: &str,
        reuse: bool,
        limits: ProducerLimits,
    ) -> Result<super::super::Charges, PrepareError> {
        let mut session = session(ProducerLimits::default());
        session.owner.reuse.set(reuse);
        // Construction uses its own meter; only the line's meter is limited.
        session.limits = limits;
        let charged = step(&mut session, text, false)
            .map(|report| report.executable().unwrap().preparation_charges());
        if charged.is_err() {
            assert!(remembered(&session).is_none());
            assert_eq!(session.source.source(), "");
        }
        charged
    }
    fn script(
        text: &str,
        limits: ProducerLimits,
    ) -> Result<super::super::Charges, PrepareError> {
        Executable::check_script(
            text,
            "main",
            Vec::new(),
            &crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            limits,
        )
        .map(|report| report.executable().unwrap().preparation_charges())
    }
    /// Exactly `charged` admits `run`; one less in any counter refuses it
    /// at that counter.
    fn refused_just_below(
        charged: super::super::Charges,
        run: impl Fn(ProducerLimits) -> Result<super::super::Charges, PrepareError>,
    ) {
        let exact = ProducerLimits {
            nodes: charged.nodes,
            edges: charged.edges,
            members: charged.members,
            work: charged.work,
        };
        assert_eq!(run(exact).unwrap(), charged);
        for (bound, limits) in [
            (
                RunBound::Nodes,
                ProducerLimits {
                    nodes: charged.nodes - 1,
                    ..exact
                },
            ),
            (
                RunBound::Edges,
                ProducerLimits {
                    edges: charged.edges - 1,
                    ..exact
                },
            ),
            (
                RunBound::Members,
                ProducerLimits {
                    members: charged.members - 1,
                    ..exact
                },
            ),
            (
                RunBound::Work,
                ProducerLimits {
                    work: charged.work - 1,
                    ..exact
                },
            ),
        ] {
            assert!(
                matches!(
                    run(limits),
                    Err(PrepareError::LimitExceeded { bound: refused }) if refused == bound
                ),
                "{bound:?}"
            );
        }
    }

    /// Repeated literals, compile-time units and declarations each repeat
    /// an intrinsic comparison within one attempt. A building line and a
    /// script pay for every repeat, exactly as with nothing reused.
    #[test]
    fn repeated_comparisons_in_one_attempt_are_each_charged() {
        let full = ProducerLimits::default();
        for text in [
            "x = 1 + 2 + 3 + 4 + 5",
            "Compile (1 + 2)\nCompile (3 + 4)",
            "u: U8 = 3\nv: U8 = 4\nw: U8 = 5",
        ] {
            assert_eq!(
                first_line(text, true, full).unwrap(),
                first_line(text, false, full).unwrap(),
                "{text:?}"
            );
        }
        let text = "x = 1 + 2 + 3 + 4 + 5";
        let base = first_line(text, false, full).unwrap();
        refused_just_below(base, |limits| first_line(text, true, limits));
        // A script differs from a session line by a fixed source charge
        // only, which `x = 1` (no repeated comparison) measures. Its
        // construction meters separately under the same limits, so only
        // the charges are compared.
        let line = first_line("x = 1", false, full).unwrap();
        let single = script("x = 1", full).unwrap();
        assert_eq!(
            (single.nodes, single.edges, single.members),
            (line.nodes, line.edges, line.members)
        );
        assert_eq!(
            script(text, full).unwrap(),
            super::super::Charges {
                work: base.work - (line.work - single.work),
                ..base
            }
        );
    }

    /// Verdicts kept against another interface are never used: a planted
    /// entry whose interface is not this attempt's, with every Prelude
    /// verdict false, leaves the line admitted.
    #[test]
    fn verdicts_against_another_interface_are_ignored() {
        let mut session = session(ProducerLimits::default());
        let declarations = session.source.admission_declarations().clone();
        let count = crate::check::lower::declaration_names(
            &declarations.prelude.module,
        )
        .count();
        let other = Rc::new(
            crate::infer::interface::check_context_bounded(
                &declarations,
                SourceContext::raw(&[]),
                Limits::default(),
                Rc::new(RunMeter::new(ProducerLimits::default())),
            )
            .unwrap(),
        );
        *session.owner.remembered.borrow_mut() = Some(Remembered {
            declarations,
            files: alloc::vec![(
                "other".into(),
                crate::parse::parse(crate::lex::lex("pub z = 1")).unwrap(),
            )],
            limits: Limits::default(),
            interface: Rc::clone(&other),
            compared: Compared {
                builtins: BTreeSet::new(),
                declarations: (0..count).map(|index| (index, false)).collect(),
            },
        });
        let report = step(&mut session, "x = 1 + 2", false).unwrap();
        assert!(report.executable().is_some());
        assert!(!Rc::ptr_eq(&remembered(&session).unwrap(), &other));
        let (_, verdicts) = compared(&session);
        assert!(verdicts.iter().any(|(_, verdict)| *verdict));
    }

    /// Only comparisons against the attempt's own interface are staged.
    #[test]
    fn only_comparisons_against_the_own_interface_are_staged() {
        let session = session(ProducerLimits::default());
        let context = CompileContext::new(
            Rc::clone(&session.owner),
            Rc::new(RunMeter::new(ProducerLimits::default())),
            Limits::default(),
        );
        let own = context
            .original(
                session.source.admission_declarations(),
                SourceContext::raw(&[]),
            )
            .unwrap();
        let record = |compared: &mut Compared| {
            compared.builtins.insert("Integer".into());
            compared.declarations.insert(0, true);
        };
        context.stage(&session.owner.intrinsics, record);
        assert!(context.compared.borrow().builtins.is_empty());
        assert!(context.compared.borrow().declarations.is_empty());
        context.stage(&own, record);
        assert_eq!(context.compared.borrow().builtins.len(), 1);
        assert_eq!(context.compared.borrow().declarations.len(), 1);
    }

    /// A withdrawal that rebuilds and is then refused by a later step keeps
    /// the committed entry, the source and the latest catalog.
    #[test]
    fn a_withdrawal_refused_after_its_rebuild_keeps_the_entry() {
        let mut session = session(ProducerLimits::default());
        step(&mut session, "x = 0", false).unwrap();
        let ticket = step(&mut session, LINES[4], false)
            .unwrap()
            .accepted()
            .unwrap()
            .clone();
        let entry = remembered(&session).unwrap();
        // Withdrawing drops the file: a miss that rebuilds. Allow exactly
        // the preview and the rebuild, so a later step is refused.
        let meter = Rc::new(RunMeter::new(ProducerLimits::default()));
        let preview = session
            .source
            .admission_withdraw_preview(
                ticket.original,
                session.previous_last.as_ref(),
                session.interface_limits,
                &meter,
            )
            .unwrap()
            .unwrap();
        assert!(preview.files.is_empty());
        crate::infer::interface::check_context_bounded(
            session.source.admission_declarations(),
            SourceContext::raw(&preview.files),
            session.interface_limits,
            Rc::clone(&meter),
        )
        .unwrap();
        let source = String::from(session.source.source());
        let latest = session.owner.published.borrow().latest.clone().unwrap();
        session.limits = ProducerLimits {
            work: meter.charges().work,
            ..ProducerLimits::default()
        };
        assert!(matches!(
            session.withdraw(&ticket),
            Err(PrepareError::LimitExceeded { .. })
        ));
        assert!(Rc::ptr_eq(&remembered(&session).unwrap(), &entry));
        assert_eq!(session.source.source(), source);
        assert!(Rc::ptr_eq(
            session.owner.published.borrow().latest.as_ref().unwrap(),
            &latest
        ));
        session.limits = ProducerLimits::default();
        assert!(session.withdraw(&ticket).unwrap().is_some());
        assert!(!Rc::ptr_eq(&remembered(&session).unwrap(), &entry));
    }
}

#[cfg(test)]
mod query_charge_tests {
    use super::*;
    use crate::admission::{Limits, PrepareError, ProducerLimits};
    use alloc::format;

    const HELPER: &str = "pub double = n => n * 2\n";

    fn session() -> CheckedSession {
        CheckedSession::new(
            crate::decl::Declarations::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap()
    }
    fn done(
        outcome: Outcome<Result<CheckedReport, PrepareError>>,
    ) -> Result<CheckedReport, PrepareError> {
        match outcome {
            Outcome::Done(report) => report,
            Outcome::Request(_) => panic!("unexpected request"),
        }
    }
    /// A session that loaded one file of about `bytes` bytes: one
    /// definition under a long doc block, so the file grows in bytes only.
    fn with_file(bytes: usize) -> (CheckedSession, usize) {
        let mut file = String::from("##\n\n## ");
        file.push_str(&"word ".repeat(bytes / 5));
        file.push('\n');
        file.push_str(HELPER);
        let mut s = session();
        assert!(matches!(s.line("use big"), Outcome::Request(_)));
        let report =
            done(s.reply(Reply::File(Some(file.clone()))).unwrap()).unwrap();
        assert!(report.accepted().is_some(), "{:?}", report.diagnostics());
        (s, file.len())
    }
    /// The least work limit at which the query `)` is admitted. A syntax
    /// error does no metered work after the copy, so this is the text and
    /// copy charge.
    fn cut(s: &mut CheckedSession) -> u64 {
        let admitted = |s: &mut CheckedSession, work| {
            s.limits = ProducerLimits {
                work,
                ..ProducerLimits::default()
            };
            let result = done(s.query(")"));
            s.limits = ProducerLimits::default();
            match result {
                Ok(_) => true,
                Err(PrepareError::LimitExceeded {
                    bound: RunBound::Work,
                }) => false,
                Err(error) => panic!("{error:?}"),
            }
        };
        let (mut low, mut high) = (0, ProducerLimits::default().work);
        assert!(admitted(s, high));
        while low < high {
            let mid = low + (high - low) / 2;
            if admitted(s, mid) {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        low
    }

    /// The copy is paid, before it is made, in proportion to the files the
    /// session holds: refused one unit below the charge with nothing
    /// changed, admitted at it, and a larger file costs its extra bytes.
    #[test]
    fn a_query_pays_its_copy_by_the_files_the_session_holds() {
        let (mut small, small_bytes) = with_file(1_000);
        let (mut large, large_bytes) = with_file(200_000);
        let mut charges = Vec::new();
        for s in [&mut small, &mut large] {
            let charge = cut(s);
            let (bytes, entries) = s.source.admission_copy_size();
            assert_eq!(
                charge,
                4 + u64::try_from(bytes + entries).unwrap(),
                "text, copy bytes and entries"
            );
            s.limits.work = charge - 1;
            assert!(matches!(
                done(s.query(")")),
                Err(PrepareError::LimitExceeded {
                    bound: RunBound::Work
                })
            ));
            s.limits.work = charge;
            let report = done(s.query(")")).unwrap();
            assert!(!report.diagnostics().is_empty());
            s.limits = ProducerLimits::default();
            assert_eq!(s.source(), "use big\n\n");
            charges.push(charge);
        }
        let grown = charges[1] - charges[0];
        let file = u64::try_from(large_bytes - small_bytes).unwrap();
        assert!(grown >= file, "{}", format!("{grown} < {file}"));
    }

    /// A line or query refused at its first charge keeps a waiting query;
    /// one that passes it abandons the waiting query even when it is
    /// refused later.
    #[test]
    fn a_waiting_query_survives_a_call_refused_at_its_first_charge() {
        let mut s = session();
        assert!(done(s.line("x = 1")).unwrap().accepted().is_some());
        let waiting = "use helper\nhelper.double x";
        assert!(matches!(s.query(waiting), Outcome::Request(_)));
        s.limits.work = 1_000;
        let long = "1".repeat(300);
        for refused in [s.line(&long), s.query(&long)] {
            assert!(matches!(
                done(refused),
                Err(PrepareError::LimitExceeded {
                    bound: RunBound::Work
                })
            ));
        }
        s.limits = ProducerLimits::default();
        let report =
            done(s.reply(Reply::File(Some(HELPER.into()))).unwrap()).unwrap();
        assert!(report.diagnostics().is_empty() && report.accepted().is_none());
        assert!(report.source().contains("double x"));
        // A query that pays its copy and is refused while checking has
        // abandoned the waiting one.
        assert!(matches!(s.query(waiting), Outcome::Request(_)));
        let compile = "Compile (1 + 2)";
        s.limits.work = cut_of(&s, compile) + 50;
        assert!(matches!(
            done(s.query(compile)),
            Err(PrepareError::LimitExceeded { .. })
        ));
        s.limits = ProducerLimits::default();
        assert!(s.query.is_none());
        assert!(matches!(
            s.reply(Reply::File(None)),
            Err(PrepareError::InvalidState)
        ));
        assert_eq!(s.source(), "x = 1\n\n");
    }
    /// The text and copy charge of `text`, from the same size the query
    /// reads.
    fn cut_of(s: &CheckedSession, text: &str) -> u64 {
        let (bytes, entries) = s.source.admission_copy_size();
        u64::try_from(4 * text.len() + bytes + entries).unwrap()
    }

    /// A session of `n` accepted lines of one width.
    fn with_lines(n: usize) -> CheckedSession {
        let mut s = session();
        for k in 0..n {
            let line = format!("v{k:04} = {k:04}");
            assert!(done(s.line(&line)).unwrap().accepted().is_some());
        }
        s
    }

    /// The copy charge grows linearly with the session's lines: the
    /// second hundred lines cost what the first hundred did, within one
    /// line's worth.
    #[test]
    fn a_query_copy_charge_is_linear_in_the_session_lines() {
        let n = 100;
        let charges: Vec<u64> =
            [0, n, 2 * n].map(|k| cut(&mut with_lines(k))).to_vec();
        let (first, second) =
            (charges[1] - charges[0], charges[2] - charges[1]);
        let line = first / u64::try_from(n).unwrap();
        assert!(line > 0);
        assert!(
            first.abs_diff(second) <= line,
            "{}",
            format!("first {first}, second {second}, a line {line}")
        );
    }

    /// A line waiting for a file holds its replied files' syntax errors;
    /// a query copies them and pays one entry and the stem's bytes for
    /// each, in work.
    #[test]
    fn a_query_pays_for_a_waiting_lines_file_errors() {
        let mut charges = Vec::new();
        let mut counts = Vec::new();
        for reps in [10, 10_000] {
            let junk = "\u{1} ".repeat(reps);
            counts.push(
                crate::parse::parse(crate::lex::lex(&junk))
                    .unwrap_err()
                    .len(),
            );
            let mut s = session();
            let line = "use bad\nuse other\nbad.x";
            assert!(matches!(s.line(line), Outcome::Request(_)));
            let waiting = s.reply(Reply::File(Some(junk))).unwrap();
            assert!(matches!(waiting, Outcome::Request(_)));
            charges.push(cut(&mut s));
        }
        let errors = u64::try_from(counts[1] - counts[0]).unwrap();
        assert!(errors >= 9_990);
        assert_eq!(charges[1] - charges[0], errors * (1 + "bad".len() as u64));
    }

    /// A withdrawal refused, by its ticket or by a limit, keeps a waiting
    /// query; only one that succeeds abandons it.
    #[test]
    fn a_refused_withdrawal_keeps_a_waiting_query() {
        let mut s = session();
        assert!(done(s.line("x = 1")).unwrap().accepted().is_some());
        let first = done(s.line("y = 2")).unwrap();
        let line = done(s.line("z = 3")).unwrap();
        assert!(matches!(
            s.query("use helper\nhelper.double x"),
            Outcome::Request(_)
        ));
        assert!(matches!(
            s.withdraw(first.accepted().unwrap()),
            Err(PrepareError::InvalidTicket)
        ));
        s.limits.work = 1;
        assert!(matches!(
            s.withdraw(line.accepted().unwrap()),
            Err(PrepareError::LimitExceeded { .. })
        ));
        s.limits = ProducerLimits::default();
        assert!(s.query.is_some());
        let report =
            done(s.reply(Reply::File(Some(HELPER.into()))).unwrap()).unwrap();
        assert!(report.diagnostics().is_empty() && report.accepted().is_none());
        assert_eq!(s.source(), "x = 1\n\ny = 2\n\nz = 3\n\n");
    }
}
