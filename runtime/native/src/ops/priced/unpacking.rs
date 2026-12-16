//! Operand preflight, charged unpacking, comparison operands and the resource pair copied from `backend/vm/src/vm/dispatch.rs`.
use super::{
    current, data_only, defect, equal_current, packed_link, packed_type,
    receiver::{fit, retained_receiver},
    substitute, validate_current,
};
use crate::ops::{dispatch::Types, fail, Faulted};
use fipe_hir::hir::{self, Type};
use fipe_value::value::{Prelude, Reason, Value};

/// Both metadata roots of each layer, before any priority return.
pub(super) fn preflight(
    value: &Value,
    tables: &hir::Tables,
    node: usize,
) -> Result<(), Faulted> {
    validate_current(value, tables, node)?;
    let mut value = value;
    while let Value::Packed(packed) = value {
        drop(packed_type(packed, false, tables, node)?);
        drop(packed_type(packed, true, tables, node)?);
        value = packed.value();
    }
    Ok(())
}

/// `dispatch::unpack` at the full price: every operand preflighted, the
/// receiver opened to the selected row, a comparison's other operands
/// opened alike; the operands change only when admitted.
pub(super) fn unpack(
    args: &mut [Value],
    spot: usize,
    (row, bindings): (&hir::DispatchRow, &[(usize, Type)]),
    (eq, cmp): (bool, bool),
    (tables, prelude): (&hir::Tables, &Prelude),
    node: usize,
) -> Result<bool, Faulted> {
    let receiver =
        Types(vec![substitute(tables, &row.receiver, bindings, node)?]);
    for value in args.iter() {
        preflight(value, tables, node)?;
    }
    if spot >= args.len() {
        return Ok(true);
    }
    let field = matches!(row.target, hir::Implementation::Field(_));
    let Some((opened, retained)) =
        open_for(&args[spot], &receiver.0[0], field, tables, prelude, node)?
    else {
        return Err(defect(
            node,
            "packed receiver does not fit its selected row",
        ));
    };
    let mut replacements = vec![(spot, opened.clone())];
    if (eq || cmp)
        && !comparison_operands(
            args,
            spot,
            &receiver.0[0],
            (eq, retained),
            (tables, prelude),
            &mut replacements,
            node,
        )?
    {
        return Ok(false);
    }
    for (index, value) in replacements {
        args[index] = value;
    }
    Ok(true)
}

fn open_for<'a>(
    value: &'a Value,
    receiver: &Type,
    field: bool,
    tables: &hir::Tables,
    prelude: &Prelude,
    node: usize,
) -> Result<Option<(&'a Value, bool)>, Faulted> {
    let mut value = value;
    while let Value::Packed(packed) = value {
        let target = packed_type(packed, true, tables, node)?;
        let source = packed_type(packed, false, tables, node)?;
        if equal_current(receiver, &target.0[0], node)?
            && retained_receiver(value, receiver, field, tables, prelude, node)?
        {
            return Ok(Some((value, true)));
        }
        if !fit(packed.value(), &source.0[0], tables, prelude, node)? {
            return Ok(None);
        }
        if let Value::Packed(inner) = packed.value() {
            if !packed_link(packed, inner, node)? {
                return Ok(None);
            }
            value = packed.value();
        } else {
            return if equal_current(receiver, &source.0[0], node)? {
                Ok(Some((packed.value(), false)))
            } else {
                Ok(None)
            };
        }
    }
    Ok(Some((value, false)))
}

fn comparison_operands(
    args: &[Value],
    spot: usize,
    receiver: &Type,
    (eq, retained): (bool, bool),
    (tables, prelude): (&hir::Tables, &Prelude),
    replace: &mut Vec<(usize, Value)>,
    node: usize,
) -> Result<bool, Faulted> {
    let value = &args[spot];
    if retained {
        return retained_operands(
            args,
            spot,
            receiver,
            (tables, prelude),
            replace,
            node,
        );
    }
    comparison_sources(args, spot, tables, prelude, node)?;
    for (index, other) in args.iter().enumerate() {
        if index == spot {
            continue;
        }
        if resource_pair(value, other, tables, node)? == Some(false) {
            return if eq {
                Ok(false)
            } else {
                Err(fail(
                    node,
                    Reason::Message(
                        "different resource types have no intrinsic ordering"
                            .into(),
                    ),
                ))
            };
        }
        if !packed_sources_match(value, other, eq, node)? {
            return Ok(false);
        }
        let opened = paired_operand(other, receiver, tables, prelude, node)?;
        let Some(opened) = opened else {
            let message = if matches!(other, Value::Packed(_)) {
                "different structural sources have no intrinsic ordering"
            } else {
                "different sources have no intrinsic ordering"
            };
            return if eq {
                Ok(false)
            } else {
                Err(fail(node, Reason::Message(message.into())))
            };
        };
        if matches!(other, Value::Packed(_)) {
            replace.push((index, opened.clone()));
        }
    }
    Ok(true)
}

fn retained_operands(
    args: &[Value],
    spot: usize,
    receiver: &Type,
    (tables, prelude): (&hir::Tables, &Prelude),
    replace: &mut Vec<(usize, Value)>,
    node: usize,
) -> Result<bool, Faulted> {
    for (index, other) in args.iter().enumerate() {
        if index == spot {
            continue;
        }
        if matches!(other, Value::Packed(_)) {
            let Some((opened, true)) =
                open_for(other, receiver, false, tables, prelude, node)?
            else {
                return Err(defect(
                    node,
                    "packed comparison operand does not fit its wrapper",
                ));
            };
            replace.push((index, opened.clone()));
        } else if !retained_receiver(
            other, receiver, false, tables, prelude, node,
        )? {
            return Err(defect(
                node,
                "comparison operand does not fit its wrapper",
            ));
        }
    }
    Ok(true)
}

fn comparison_sources(
    args: &[Value],
    spot: usize,
    tables: &hir::Tables,
    prelude: &Prelude,
    node: usize,
) -> Result<(), Faulted> {
    for (index, other) in args.iter().enumerate() {
        if index == spot {
            continue;
        }
        if let Value::Packed(other) = other {
            let source = packed_type(other, false, tables, node)?;
            if !fit(other.value(), &source.0[0], tables, prelude, node)? {
                return Err(defect(
                    node,
                    "packed comparison source has no valid receiver",
                ));
            }
        }
    }
    Ok(())
}

fn packed_sources_match(
    value: &Value,
    other: &Value,
    eq: bool,
    node: usize,
) -> Result<bool, Faulted> {
    if let (Value::Packed(this), Value::Packed(that)) = (value, other) {
        if eq {
            return equal_current(this.source_type(), that.source_type(), node);
        }
    }
    Ok(true)
}

fn paired_operand<'a>(
    other: &'a Value,
    receiver: &Type,
    tables: &hir::Tables,
    prelude: &Prelude,
    node: usize,
) -> Result<Option<&'a Value>, Faulted> {
    if matches!(other, Value::Packed(_)) {
        return Ok(open_for(other, receiver, false, tables, prelude, node)?
            .map(|(opened, _)| opened));
    }
    Ok(fit(other, receiver, tables, prelude, node)?.then_some(other))
}

/// `dispatch::resource_pair`: whether two values that are not both
/// data have the same current resource type, a resource's or a pack's
/// source; `None` when neither has one.
pub(in crate::ops) fn resource_pair(
    a: &Value,
    b: &Value,
    tables: &hir::Tables,
    node: usize,
) -> Result<Option<bool>, Faulted> {
    if data_only(a, node)? && data_only(b, node)? {
        return Ok(None);
    }
    validate_current(a, tables, node)?;
    validate_current(b, tables, node)?;
    let current = |value: &Value| -> Result<Option<Types>, Faulted> {
        match value {
            Value::Resource(x) => {
                Ok(Some(Types(vec![current(x, tables, node)?])))
            }
            Value::Packed(x) => packed_type(x, false, tables, node).map(Some),
            _ => Ok(None),
        }
    };
    match (current(a)?, current(b)?) {
        (Some(a), Some(b)) => equal_current(&a.0[0], &b.0[0], node).map(Some),
        (None, None) => Ok(None),
        _ => Ok(Some(false)),
    }
}
