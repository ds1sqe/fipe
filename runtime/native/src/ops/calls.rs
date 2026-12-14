//! Callee kinds and native calls from `backend/vm/src/vm/calls.rs`, call
//! terminators from `backend/vm/src/vm/step.rs`, running an `Invoke` from
//! `backend/vm/src/vm/drive.rs`, and host calls, replies and initialization
//! from `backend/vm/src/vm.rs`. The runtime calls machine code where the VM
//! pushes a frame and waits for its value.
//!
//! `calls/rows.rs` handles selected rows and definitions from
//! `backend/vm/src/vm/calls/rows.rs`. `calls/values.rs` applies closures with
//! guards from `backend/vm/src/vm/calls/values.rs`. `calls/callables.rs`
//! copies callable types and guarded closures.
mod callables;
mod rows;
mod values;

#[cfg(test)]
use super::predicates;
use super::{
    dispatch, entries, fail, field, fits, immediate, operands, priced, walk,
    Ctx, Faulted, Frame, Site,
};
use crate::start;
pub(super) use callables::{
    copied_callable, copied_guarded_closure, copied_predicate_type,
    prepare_predicate_type, type_mode,
};
use fipe_embed::embed::Request;
use fipe_hir::hir;
#[cfg(test)]
use fipe_mir::mir;
use fipe_mir::mir::{Callee, Terminator, Witness};
use fipe_value::value::{self, Reason, Value};
#[cfg(test)]
use fipe_value::value::{Closure, Guard};
pub use rows::definition_invoke;
use rows::dispatched;
pub(super) use rows::{supplied, supplied_target};
use std::rc::Rc;
pub use values::call_value;
pub(super) use values::{admit_receiver, GuardJobs};

/// What an operation asks the program to run (`calls::Invoke`).
pub enum Invoke {
    /// A function value applied to arguments, by eval/apply.
    Function(Value, Vec<Value>),
    /// A body entered with its spots and witnesses.
    Body {
        body: usize,
        args: Vec<Value>,
        meanings: dispatch::Types,
    },
    /// An unset monomorphic value member, computed into its global slot.
    Global(usize),
    /// A supplied Host declaration with its actual caller result.
    Declared {
        declaration: usize,
        args: Vec<Value>,
        result: dispatch::Types,
    },
    /// A value already in hand.
    Value(Value),
}

/// Run what an operation at `node` asked for: its value.
pub fn invoke(
    ctx: &Ctx,
    invoke: Invoke,
    node: usize,
) -> Result<Value, Faulted> {
    match invoke {
        Invoke::Function(function, args) => {
            call_value(ctx, &function, args, node)
        }
        Invoke::Body {
            body,
            args,
            meanings,
        } => enter(body, &args, &[], &meanings.0),
        Invoke::Declared {
            declaration,
            args,
            mut result,
        } => native(ctx, (declaration, None), args, result.0.pop(), node),
        Invoke::Value(value) => Ok(value),
        Invoke::Global(definition) => {
            super::slots::global_at(definition, || node)
        }
    }
}

/// Enter a body's machine code with its spots, captures and witnesses;
/// its result.
///
/// # Errors
///
/// When the body Faults; the Fault is kept.
pub fn enter(
    body: usize,
    args: &[Value],
    captures: &[Value],
    meanings: &[hir::Type],
) -> Result<Value, Faulted> {
    let hidden: Vec<Value> = meanings
        .iter()
        .map(|ty| {
            Value::Meaning(Rc::new(value::Meaning::new(dispatch::copy(ty))))
        })
        .collect();
    crate::abi::invoke(body, args, captures, &hidden)
}

/// A module's init body, run before the main; its value is dropped.
///
/// # Errors
///
/// When the body Faults; the Fault is kept.
pub fn init(body: usize) -> Result<(), Faulted> {
    enter(body, &[], &[], &[]).map(drop)
}

/// The result of the site's `Call`, performed by the runtime: its
/// arguments, then its callee's operand, read by the generated code;
/// `hidden` the calling frame's witnesses.
///
/// # Errors
///
/// When the callee Faults; the Fault is kept.
///
/// # Panics
///
/// At another terminator, a defect of the lowering.
pub fn call(
    site: Site,
    mut values: Vec<Value>,
    hidden: &[Value],
) -> Result<Value, Faulted> {
    let ctx = Ctx::get();
    let frame = Frame::new(site.body, hidden);
    let node = ctx.node(site);
    let program = Rc::clone(&ctx.program);
    let block = &program.bodies[site.body].blocks[site.block];
    let Terminator::Call {
        callee,
        meanings,
        dest,
        ..
    } = &block.terminator
    else {
        unreachable!("a call site")
    };
    let operand = operands::callee(callee)
        .map(|_| values.pop().expect("the callee's operand"));
    // The call's witnesses, then its result, as the VM's terminator
    // substitutes them; a value dispatch's first is its checked callable.
    let callable = matches!(
        callee,
        Callee::Dispatch {
            witness: Witness::Value(_),
            ..
        }
    );
    let mut copied = dispatch::Types::default();
    for (position, ty) in meanings.iter().enumerate() {
        if position == 0 && callable {
            copied
                .0
                .push(copied_callable(&ctx, Some(&frame), ty, true, node)?);
        } else if ctx.charges || matches!(callee, Callee::Body(_)) {
            copied.0.push(frame.substitute_priced(&ctx, ty, node)?);
        }
    }
    let mut result =
        dispatch::Types(vec![frame.local_type_priced(&ctx, *dest, node)?]);
    let args = values;
    match callee {
        Callee::Body(body) => enter(*body, &args, &[], &copied.0),
        Callee::Native(op) => {
            native(&ctx, (*op, Some(&frame)), args, result.0.pop(), node)
        }
        Callee::Host(declaration) => host(
            &ctx,
            &frame.witnesses().0,
            *declaration,
            args,
            &result.0[0],
            node,
        ),
        Callee::Derived { kind, ty } => {
            let ty = frame.substitute_priced(&ctx, ty, node)?;
            walk::derived(&ctx, *kind, args, ty, node)
        }
        Callee::Dispatch { .. } => dispatched(
            &ctx,
            &frame,
            (&block.terminator, copied),
            operand.as_ref(),
            args,
            result,
            node,
        ),
        Callee::Value(_) => {
            let function = operand.expect("the function value");
            call_value(&ctx, &function, args, node)
        }
    }
}

/// A native: its value, a host's declaration among them a host call,
/// made from `frame` at a call terminator (none elsewhere, where the std
/// host's machine admits no call).
pub fn native(
    ctx: &Ctx,
    (op, frame): (usize, Option<&Frame>),
    args: Vec<Value>,
    result: Option<hir::Type>,
    node: usize,
) -> Result<Value, Faulted> {
    let result = dispatch::Types(result.into_iter().collect());
    // A declared row of a host's namespace is a host call.
    let Some(native) = ctx.natives.get(op) else {
        return host(
            ctx,
            &frame.map(Frame::witnesses).unwrap_or_default().0,
            op,
            args,
            result.0.first().expect("a host call has a result type"),
            node,
        );
    };
    start::with(|state| state.pay_native(native, &args))
        .map_err(|reason| fail(node, reason))?;
    immediate::immediate(ctx, native, args, result.0.first(), node)
}

/// Hand a host call to the host and wait for its reply, whose value
/// must have the shape of `ty`, the call's result type; `node` is the
/// call terminator's, which the std host's machine admitted, and
/// `meanings` the calling frame's witnesses, with which it checks `ty`.
fn host(
    ctx: &Ctx,
    meanings: &[hir::Type],
    declaration: usize,
    arguments: Vec<Value>,
    ty: &hir::Type,
    node: usize,
) -> Result<Value, Faulted> {
    // At the full price the expectation is frozen, and paid, first.
    let expected = if ctx.charges {
        Some(priced::Frozen::capture(ctx, ty, node)?)
    } else {
        None
    };
    let reply = start::with(|state| {
        let request = Request::Call {
            declaration,
            arguments,
            environment: state.environment.clone(),
        };
        let program = Rc::clone(&state.program);
        let tables = program.tables.borrow();
        state
            .host
            .call(&request, (node, ty, meanings), &state.lines, &tables)
    });
    match reply {
        Ok(Ok(value)) => {
            if let Some(expected) = &expected {
                if !expected.fits(&value, &ctx.tables(), node)? {
                    let message =
                        format!("the reply is not {}", expected.named());
                    return Err(fail(node, Reason::Host(message)));
                }
                return Ok(value);
            }
            let misfit = {
                let tables = ctx.tables();
                let matched = fits::fits(
                    &value,
                    ty,
                    &tables,
                    &ctx.prelude,
                    &mut |units| start::with(|state| state.pay(units)),
                )
                .map_err(|reason| fail(node, reason))?;
                (!matched).then(|| fits::named(ty, &tables))
            };
            if let Some(named) = misfit {
                let message = format!("the reply is not {named}");
                return Err(fail(node, Reason::Host(message)));
            }
            Ok(value)
        }
        Ok(Err(message)) => Err(fail(node, Reason::Host(message))),
        Err(error) => Err(fail(node, Reason::Host(error.to_string()))),
    }
}

#[cfg(test)]
#[path = "calls_tests.rs"]
mod copy_work_tests;
