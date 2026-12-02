use crate::hir::{self, Type};
use alloc::vec::Vec;
use core::fmt;

/// An owned type forest that always destroys recursive syntax iteratively.
#[derive(Default)]
pub struct Forest(pub(crate) Vec<Type>);
impl Forest {
    pub(crate) fn drain(ty: &mut Type) {
        drop(Self(alloc::vec![core::mem::replace(ty, Type::Unit)]));
    }
}
impl fmt::Debug for Forest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TypeForest")
    }
}
impl Drop for Forest {
    fn drop(&mut self) {
        while let Some(ty) = self.0.pop() {
            drain(ty, &mut self.0);
        }
    }
}
fn drain(ty: Type, work: &mut Vec<Type>) {
    match ty {
        Type::Meaning { arguments, .. }
        | Type::Tuple(arguments)
        | Type::Packed(arguments)
        | Type::All(arguments)
        | Type::Sum(arguments) => work.extend(arguments),
        Type::Array { element, length } => {
            work.push(*element);
            work.push(*length);
        }
        Type::Function { parameter, result } => {
            work.push(*parameter);
            work.push(*result);
        }
        Type::Not(inner) => work.push(*inner),
        Type::Unit
        | Type::Parameter(_)
        | Type::Session(_)
        | Type::Number(_) => {}
    }
}

/// Descriptive equality of type syntax, independent of any private authority.
pub fn type_equal(a: &Type, b: &Type) -> bool {
    let mut pending = alloc::vec![(a, b)];
    while let Some((a, b)) = pending.pop() {
        match (a, b) {
            (
                Type::Meaning {
                    index: a,
                    arguments: x,
                },
                Type::Meaning {
                    index: b,
                    arguments: y,
                },
            ) => {
                if a != b || x.len() != y.len() {
                    return false;
                }
                pending.extend(x.iter().zip(y));
            }
            (Type::Tuple(x), Type::Tuple(y))
            | (Type::Packed(x), Type::Packed(y))
            | (Type::All(x), Type::All(y))
            | (Type::Sum(x), Type::Sum(y)) => {
                if x.len() != y.len() {
                    return false;
                }
                pending.extend(x.iter().zip(y));
            }
            (
                Type::Array {
                    element: a,
                    length: x,
                },
                Type::Array {
                    element: b,
                    length: y,
                },
            )
            | (
                Type::Function {
                    parameter: a,
                    result: x,
                },
                Type::Function {
                    parameter: b,
                    result: y,
                },
            ) => {
                pending.push((a, b));
                pending.push((x, y));
            }
            (Type::Not(a), Type::Not(b)) => pending.push((a, b)),
            (Type::Unit, Type::Unit) => {}
            (Type::Parameter(a), Type::Parameter(b))
            | (Type::Session(a), Type::Session(b))
                if a == b => {}
            (Type::Number(a), Type::Number(b)) if a == b => {}
            _ => return false,
        }
    }
    true
}

/// Owned predicate syntax, always destroyed without recursive tree drops.
#[derive(Default)]
pub struct Predicates(pub(crate) Vec<crate::hir::Predicate>);
impl Predicates {
    pub(crate) fn drain(predicate: &mut crate::hir::Predicate) {
        drop(Self(alloc::vec![core::mem::replace(
            predicate,
            crate::hir::Predicate::All(Vec::new())
        )]));
    }
}
impl fmt::Debug for Predicates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PredicateForest")
    }
}
impl Drop for Predicates {
    fn drop(&mut self) {
        use crate::hir::Predicate;
        while let Some(predicate) = self.0.pop() {
            match predicate {
                Predicate::All(parts) | Predicate::Any(parts) => {
                    self.0.extend(parts);
                }
                Predicate::Function { parameter, result } => {
                    self.0.push(*parameter);
                    self.0.push(*result);
                }
                Predicate::Not(inner) => self.0.push(*inner),
                Predicate::Test { meanings, .. } => drop(Forest(meanings)),
                Predicate::Nonzero { .. } => (),
            }
        }
    }
}

/// An owned hidden type witness, not a resource identity or authorization.
///
/// Cloning its `Rc` preserves aliases; the last owner drops the type iteratively.
pub struct Meaning {
    ty: hir::Type,
}
impl Meaning {
    /// Own an existing type tree as a hidden witness.
    #[must_use]
    pub const fn new(ty: hir::Type) -> Self {
        Self { ty }
    }
    /// Borrow the underlying type without cloning its tree.
    #[must_use]
    pub const fn as_type(&self) -> &hir::Type {
        &self.ty
    }
}
impl fmt::Debug for Meaning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.ty, f)
    }
}
impl Drop for Meaning {
    fn drop(&mut self) {
        let root = core::mem::replace(&mut self.ty, hir::Type::Unit);
        drop(Forest(alloc::vec![root]));
    }
}
impl PartialEq for Meaning {
    fn eq(&self, other: &Self) -> bool {
        type_equal(&self.ty, &other.ty)
    }
}
impl Eq for Meaning {}
