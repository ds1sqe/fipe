//! Source-owned snapshots. Copies use the original representations and VM helpers.
use crate::meter::{transfer::TransferMeter, RunBound, RunMeter};
use crate::typed::contract::{IndexedRow, IndexedTarget, IndexedUse};
use crate::{
    check,
    embed::{Outcome, Reply, Request},
    ir,
    resolve::sources::SourceContext,
    session::{self, Session},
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
#[path = "producer_copy_tests.rs"]
mod copy_tests;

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
            snapshot.0.host_targets.push(IndexedTarget {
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
            snapshot.0.host_uses.push(IndexedUse {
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
            snapshot.0.host_rows.push(IndexedRow {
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
#[path = "producer_table_tests.rs"]
mod table_tests;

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
crate::codec::codec_struct!(Generations { spaces, rows });
impl Generations {
    pub(crate) fn transfer_copy(
        &self,
        meter: &mut TransferMeter,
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
        meter: &mut TransferMeter,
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
        meter: &mut TransferMeter,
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
        meter: &TransferMeter,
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
        meter: &TransferMeter,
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
    pub(super) Option<ir::Assessment>,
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
    /// [`crate::check::Standalone::for_native`] refuses it.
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
        use crate::{compile::resources::data_members, ir::Ingress};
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
#[path = "producer_session_tests.rs"]
mod session_tests;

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
                &mut crate::meter::interface::InterfaceMeter::with_run(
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
#[path = "producer_source_owner_tests.rs"]
mod source_owner_tests;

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
#[path = "producer_immediate_allocation_tests.rs"]
mod immediate_allocation_tests;

#[cfg(test)]
#[path = "producer_frame_allocation_tests.rs"]
mod frame_allocation_tests;

#[cfg(test)]
#[path = "producer_capture_quota_tests.rs"]
mod capture_quota_tests;

#[cfg(test)]
#[path = "producer_compile_policy_tests.rs"]
mod compile_policy_tests;

#[cfg(test)]
#[path = "producer_supplied_shape_tests.rs"]
mod supplied_shape_tests;

#[cfg(test)]
#[path = "producer_binder_identity_tests.rs"]
mod binder_identity_tests;

#[cfg(test)]
#[path = "producer_accounting_tests.rs"]
mod accounting_tests;

#[cfg(test)]
#[path = "producer_nested_shape_tests.rs"]
mod nested_shape_tests;

#[cfg(test)]
#[path = "producer_machine_release_tests.rs"]
mod machine_release_tests;

#[cfg(test)]
#[path = "producer_default_callback_tests.rs"]
mod default_callback_tests;

#[cfg(test)]
#[path = "producer_environment_provenance_tests.rs"]
mod environment_provenance_tests;

#[cfg(test)]
#[path = "producer_erased_witness_tests.rs"]
mod erased_witness_tests;

#[cfg(test)]
#[path = "producer_nominal_role_tests.rs"]
mod nominal_role_tests;

#[cfg(test)]
#[path = "producer_remembered_interface_tests.rs"]
mod remembered_interface_tests;

#[cfg(test)]
#[path = "producer_query_charge_tests.rs"]
mod query_charge_tests;
