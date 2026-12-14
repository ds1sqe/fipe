//! Literals, reads and defaults copied from `vm/immediate/construction.rs`.
use super::{fail, Ctx, Faulted, Native};
use crate::ops::{calls, natives::Of};
use fipe_hir::hir;
use fipe_value::value::{arith, float, Reason, Value};

pub(super) fn construct(
    native: Native,
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    result: Option<&hir::Type>,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    match native {
        Native::Literal(of) => {
            let form = arg(0);
            match of {
                Of::Integer => arith::literal(&form).map_err(at),
                Of::F32 => float::literal(&form, false).map_err(at),
                Of::F64 => float::literal(&form, true).map_err(at),
                Of::Text | Of::Bytes | Of::Seq => match &form {
                    Value::Record(record) => Ok(record.fields[0].clone()),
                    other => unreachable!("a form, not {other:?}"),
                },
                other => unreachable!("a literal of {other:?}"),
            }
        }
        Native::Read(of) => read(ctx, of, arg(0), result, node),
        Native::Zero(of) => Ok(match of {
            Of::F32 => Value::F32(0.0),
            Of::F64 => Value::F64(0.0),
            _ => arith::zero(),
        }),
        Native::Default(_) => Ok(Value::seq(Vec::new())),
        _ => unreachable!(),
    }
}

/// The free `read` reads the meaning its call's result holds: a number
/// by its reader, a program's meaning by its member.
fn read(
    ctx: &Ctx,
    of: Of,
    text: Value,
    result: Option<&hir::Type>,
    node: usize,
) -> Result<Value, Faulted> {
    let target = result.and_then(read_target);
    let of = match target {
        Some(ty) => match super::natives::of_type(ty, &ctx.tables()) {
            Of::Other => {
                if let Some(call) = written_read(ctx, ty, &text, result, node)?
                {
                    return calls::invoke(ctx, call, node);
                }
                Of::Other
            }
            of => of,
        },
        None => of,
    };
    let Value::Text(text) = text else {
        unreachable!("text")
    };
    let prelude = &*ctx.prelude;
    Ok(match of {
        Of::F32 => float::read(&text, false, prelude),
        Of::F64 => float::read(&text, true, prelude),
        _ => arith::read(&text, prelude),
    })
}

/// The meaning `read` produces: `T` of its result `Result<T, ParseError>`.
fn read_target(result: &hir::Type) -> Option<&hir::Type> {
    match result {
        hir::Type::Meaning { arguments, .. } => arguments.first(),
        _ => None,
    }
}

/// A program's `read` for a meaning that claims `Read` by one, called
/// with the text; `None` for a meaning the prelude reads.
fn written_read(
    ctx: &Ctx,
    ty: &hir::Type,
    text: &Value,
    result: Option<&hir::Type>,
    node: usize,
) -> Result<Option<calls::Invoke>, Faulted> {
    let hir::Type::Meaning { index, .. } = ty else {
        return Ok(None);
    };
    let Some(member) = ctx.natives.members.read else {
        return Ok(None);
    };
    if ctx.charges {
        // The VM's selection and supplied row, at the full price.
        let Some(selected) =
            super::priced::selected(ctx, member, Some(ty), None, node)?
        else {
            return Ok(None);
        };
        let tables = ctx.tables();
        return calls::supplied_target(
            ctx,
            &tables.dispatch[member].rows[selected.row].target,
            &selected.bindings,
            vec![text.clone()],
            result,
            node,
        );
    }
    let (index, meanings) = {
        let tables = ctx.tables();
        let Some(selected) =
            super::dispatch::select_by_head(&tables, member, *index)
        else {
            return Ok(None);
        };
        let hir::Implementation::Definition { index, meanings } =
            &tables.dispatch[member].rows[selected.row].target
        else {
            return Ok(None);
        };
        (*index, meanings.clone())
    };
    Ok(Some(calls::definition_invoke(
        ctx,
        index,
        vec![text.clone()],
        meanings,
    )))
}
