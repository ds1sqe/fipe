//! Charged type operations from program/value/src/value/typework.rs.
use super::units;
use crate::ops::{calls, dispatch, pay, Ctx, Faulted};
use fipe_base::token;
use fipe_hir::hir::{self, Type};

/// A row's type with its bindings in place (`substitute_bindings`), at
/// the run's price.
pub(in crate::ops) fn bound(
    ctx: &Ctx,
    ty: &Type,
    bindings: &[(usize, Type)],
    node: usize,
) -> Result<Type, Faulted> {
    if ctx.charges {
        substitute(&ctx.tables(), ty, bindings, node)
    } else {
        Ok(dispatch::substitute(ty, bindings))
    }
}

/// A plain copy of a type (`materialize` with no bindings), at the run's
/// price.
pub(in crate::ops) fn copied(
    ctx: &Ctx,
    ty: &Type,
    node: usize,
) -> Result<Type, Faulted> {
    if ctx.charges {
        copy(&ctx.tables(), ty, &[], &[], node)
    } else {
        Ok(dispatch::copy(ty))
    }
}

/// `materialize` over `tables`: the parameters' count, then the copy.
pub(in crate::ops) fn copy(
    tables: &hir::Tables,
    ty: &Type,
    parameters: &[usize],
    arguments: &[Type],
    node: usize,
) -> Result<Type, Faulted> {
    pay(units(parameters.len()), node)?;
    let bindings: Vec<_> =
        parameters.iter().copied().zip(arguments.iter()).collect();
    let mut done =
        calls::type_mode((tables, &mut Ok), ty, &bindings, (true, true), node)?;
    Ok(done.0.pop().expect("copied type"))
}

/// `substitute_bindings`: the bindings' count, then the copy.
pub(in crate::ops) fn substitute(
    tables: &hir::Tables,
    ty: &Type,
    bindings: &[(usize, Type)],
    node: usize,
) -> Result<Type, Faulted> {
    pay(units(bindings.len()), node)?;
    let borrowed: Vec<_> = bindings
        .iter()
        .map(|(parameter, ty)| (*parameter, ty))
        .collect();
    let mut done =
        calls::type_mode((tables, &mut Ok), ty, &borrowed, (true, true), node)?;
    Ok(done.0.pop().expect("substituted type"))
}

pub(super) fn limbs(a: &token::Magnitude, b: &token::Magnitude) -> u64 {
    units(a.bit_length().max(b.bit_length()).div_ceil(64))
}

/// `equal`, `nominal` deciding (and paying for) two meaning indices.
pub(super) fn equal(
    a: &Type,
    b: &Type,
    node: usize,
    nominal: &mut impl FnMut(usize, usize) -> Result<bool, Faulted>,
) -> Result<bool, Faulted> {
    let mut nodes = vec![(a, b)];
    while let Some((a, b)) = nodes.pop() {
        pay(1, node)?;
        match (a, b) {
            (
                Type::Meaning {
                    index: i,
                    arguments: a,
                },
                Type::Meaning {
                    index: j,
                    arguments: b,
                },
            ) => {
                if !nominal(*i, *j)? || a.len() != b.len() {
                    return Ok(false);
                }
                pay(units(a.len()), node)?;
                nodes.extend(a.iter().zip(b));
            }
            (Type::Tuple(a), Type::Tuple(b))
            | (Type::Packed(a), Type::Packed(b))
            | (Type::All(a), Type::All(b))
            | (Type::Sum(a), Type::Sum(b)) => {
                if a.len() != b.len() {
                    return Ok(false);
                }
                pay(units(a.len()), node)?;
                nodes.extend(a.iter().zip(b));
            }
            (
                Type::Array {
                    element: a,
                    length: n,
                },
                Type::Array {
                    element: b,
                    length: m,
                },
            )
            | (
                Type::Function {
                    parameter: a,
                    result: n,
                },
                Type::Function {
                    parameter: b,
                    result: m,
                },
            ) => {
                nodes.push((a, b));
                nodes.push((n, m));
            }
            (Type::Not(a), Type::Not(b)) => nodes.push((a, b)),
            (Type::Unit, Type::Unit) => {}
            (Type::Parameter(a), Type::Parameter(b))
            | (Type::Session(a), Type::Session(b))
                if a == b => {}
            (Type::Number(a), Type::Number(b)) => {
                pay(limbs(a, b), node)?;
                if a != b {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}

pub(super) fn equal_current(
    a: &Type,
    b: &Type,
    node: usize,
) -> Result<bool, Faulted> {
    equal(a, b, node, &mut |i, j| Ok(i == j))
}
