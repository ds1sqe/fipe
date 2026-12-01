use super::Copier;
use crate::{meter::RunBound, types::SourceTypes};
use alloc::boxed::Box;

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
