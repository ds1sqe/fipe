//! Type trees and runtime faults on the wire.
use super::{bytes, number, Error, Reader};
use fipe_base::token::{Magnitude, Span};
use fipe_hir::hir;
use fipe_value::value::Reason;
use fipe_vm::vm::Fault;

pub(super) fn type_into(out: &mut Vec<u8>, ty: &hir::Type) {
    let mut work = vec![ty];
    while let Some(ty) = work.pop() {
        match ty {
            hir::Type::Unit => number(out, 0),
            hir::Type::Parameter(i) => {
                number(out, 1);
                number(out, *i as u64);
            }
            hir::Type::Session(i) => {
                number(out, 2);
                number(out, *i as u64);
            }
            hir::Type::Number(n) => {
                number(out, 3);
                bytes(out, n.to_string().as_bytes());
            }
            hir::Type::Meaning { index, arguments } => {
                number(out, 4);
                number(out, *index as u64);
                number(out, arguments.len() as u64);
                work.extend(arguments.iter().rev());
            }
            hir::Type::Tuple(p)
            | hir::Type::Packed(p)
            | hir::Type::All(p)
            | hir::Type::Sum(p) => {
                number(
                    out,
                    match ty {
                        hir::Type::Tuple(_) => 5,
                        hir::Type::Packed(_) => 8,
                        hir::Type::All(_) => 9,
                        _ => 11,
                    },
                );
                number(out, p.len() as u64);
                work.extend(p.iter().rev());
            }
            hir::Type::Array { element, length } => {
                number(out, 6);
                work.push(length);
                work.push(element);
            }
            hir::Type::Function { parameter, result } => {
                number(out, 7);
                work.push(result);
                work.push(parameter);
            }
            hir::Type::Not(inner) => {
                number(out, 10);
                work.push(inner);
            }
        }
    }
}

// Partial decode/copy roots have the same iterative last-owner behavior as Meaning.
#[derive(Default)]
pub(super) struct TypeForest(pub(super) Vec<hir::Type>);
impl Drop for TypeForest {
    fn drop(&mut self) {
        while let Some(ty) = self.0.pop() {
            match ty {
                hir::Type::Meaning { arguments, .. }
                | hir::Type::Tuple(arguments)
                | hir::Type::Packed(arguments)
                | hir::Type::All(arguments)
                | hir::Type::Sum(arguments) => self.0.extend(arguments),
                hir::Type::Array { element, length } => {
                    self.0.push(*element);
                    self.0.push(*length);
                }
                hir::Type::Function { parameter, result } => {
                    self.0.push(*parameter);
                    self.0.push(*result);
                }
                hir::Type::Not(inner) => self.0.push(*inner),
                hir::Type::Unit
                | hir::Type::Parameter(_)
                | hir::Type::Session(_)
                | hir::Type::Number(_) => {}
            }
        }
    }
}
#[derive(Clone, Copy)]
enum TypeShape {
    Meaning(usize),
    Tuple,
    Array,
    Function,
    Packed,
    All,
    Not,
    Sum,
}
fn finish_type(shape: TypeShape, n: usize, done: &mut TypeForest) {
    let mut p = TypeForest(done.0.split_off(done.0.len() - n));
    let ty = match shape {
        TypeShape::Meaning(index) => hir::Type::Meaning {
            index,
            arguments: std::mem::take(&mut p.0),
        },
        TypeShape::Tuple => hir::Type::Tuple(std::mem::take(&mut p.0)),
        TypeShape::Packed => hir::Type::Packed(std::mem::take(&mut p.0)),
        TypeShape::All => hir::Type::All(std::mem::take(&mut p.0)),
        TypeShape::Sum => hir::Type::Sum(std::mem::take(&mut p.0)),
        TypeShape::Array => {
            let length = Box::new(p.0.pop().unwrap());
            let element = Box::new(p.0.pop().unwrap());
            hir::Type::Array { element, length }
        }
        TypeShape::Function => {
            let result = Box::new(p.0.pop().unwrap());
            let parameter = Box::new(p.0.pop().unwrap());
            hir::Type::Function { parameter, result }
        }
        TypeShape::Not => hir::Type::Not(Box::new(p.0.pop().unwrap())),
    };
    done.0.push(ty);
}

pub(super) fn fault_into(out: &mut Vec<u8>, fault: &Fault) {
    number(out, fault.span.start as u64);
    number(out, fault.span.end as u64);
    number(out, fault.namespace as u64);
    let text = |out: &mut Vec<u8>, tag, message: &str| {
        number(out, tag);
        bytes(out, message.as_bytes());
    };
    match &fault.reason {
        Reason::Budget => number(out, 0),
        Reason::DivideByZero => number(out, 1),
        Reason::NotFinite => number(out, 2),
        Reason::NotExact { value, target } => {
            text(out, 3, value);
            bytes(out, target.as_bytes());
        }
        Reason::Failed { entry, value } => {
            text(out, 4, value);
            number(out, *entry as u64);
        }
        Reason::Cast => number(out, 5),
        Reason::Defect(message) => text(out, 6, message),
        Reason::Host(message) => text(out, 7, message),
        Reason::Message(message) => text(out, 8, message),
    }
}

impl Reader<'_> {
    pub(super) fn type_root(&mut self) -> Result<hir::Type, Error> {
        enum Job {
            Read,
            Finish(TypeShape, usize),
        }
        let mut work = vec![Job::Read];
        let mut reads = 1_usize;
        let mut done = TypeForest::default();
        while let Some(job) = work.pop() {
            match job {
                Job::Finish(shape, n) => finish_type(shape, n, &mut done),
                Job::Read => {
                    reads -= 1;
                    let (shape, n) = match self.number()? {
                        0 => {
                            done.0.push(hir::Type::Unit);
                            continue;
                        }
                        1 => {
                            done.0.push(hir::Type::Parameter(self.index()?));
                            continue;
                        }
                        2 => {
                            done.0.push(hir::Type::Session(self.index()?));
                            continue;
                        }
                        3 => {
                            let n = Magnitude::parse(&self.text()?, 10)
                                .ok_or(Error::Malformed)?;
                            done.0.push(hir::Type::Number(n));
                            continue;
                        }
                        4 => {
                            let i = self.index()?;
                            (TypeShape::Meaning(i), self.index()?)
                        }
                        5 => (TypeShape::Tuple, self.index()?),
                        6 => (TypeShape::Array, 2),
                        7 => (TypeShape::Function, 2),
                        8 => (TypeShape::Packed, self.index()?),
                        9 => (TypeShape::All, self.index()?),
                        10 => (TypeShape::Not, 1),
                        11 => (TypeShape::Sum, self.index()?),
                        tag => return Err(Error::Tag(tag)),
                    };
                    // Each outstanding child needs at least one tag; include siblings.
                    reads = reads
                        .checked_add(n)
                        .filter(|total| *total <= self.0.len() / 8)
                        .ok_or(Error::Short)?;
                    work.push(Job::Finish(shape, n));
                    work.extend((0..n).map(|_| Job::Read));
                }
            }
        }
        Ok(done.0.pop().expect("decoded root"))
    }

    pub(super) fn fault(&mut self) -> Result<Fault, Error> {
        let span = Span {
            start: self.index()?,
            end: self.index()?,
        };
        let namespace = self.index()?;
        let reason = match self.number()? {
            0 => Reason::Budget,
            1 => Reason::DivideByZero,
            2 => Reason::NotFinite,
            3 => Reason::NotExact {
                value: self.text()?,
                target: self.text()?,
            },
            4 => {
                let value = self.text()?;
                Reason::Failed {
                    entry: self.index()?,
                    value,
                }
            }
            5 => Reason::Cast,
            6 => Reason::Defect(self.text()?),
            7 => Reason::Host(self.text()?),
            8 => Reason::Message(self.text()?),
            tag => return Err(Error::Tag(tag)),
        };
        Ok(Fault {
            span,
            namespace,
            reason,
        })
    }
}
