//! The callees, copied from `backend/vm/src/vm/calls.rs` (the callee kinds, a
//! selected row, eval/apply of a function value with its guards, a
//! definition's invocation), `backend/vm/src/vm/step.rs` (a call terminator)
//! and `backend/vm/src/vm.rs` (a host call and its reply). Where the VM pushes
//! a frame and waits for its value, the runtime calls machine code, which
//! returns it.
use super::{
    dispatch, fail, fits, immediate, operands, pay, predicates, priced, walk,
    Ctx, Faulted, Frame, Site,
};
use crate::start;
use fipe_embed::embed::Request;
use fipe_hir::hir;
use fipe_mir::mir::{self, Callee, Operand, Terminator, Witness};
use fipe_value::value::{self, Closure, Guard, Reason, Value};
use std::rc::Rc;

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

/// Dispatch the checked call without changing its caller witness or receiver order.
fn dispatched(
    ctx: &Ctx,
    frame: &Frame,
    (terminator, mut copied): (&Terminator, dispatch::Types),
    operand: Option<&Value>,
    mut args: Vec<Value>,
    mut result: dispatch::Types,
    node: usize,
) -> Result<Value, Faulted> {
    let program = &ctx.program;
    let Terminator::Call {
        callee: Callee::Dispatch { member, witness },
        args: source_args,
        ..
    } = terminator
    else {
        unreachable!("a dispatch call site")
    };
    // Call.meanings carries the checked caller C for every value
    // dispatch, even when the selected row will not retain it.
    let mut transported = dispatch::Types::default();
    if matches!(witness, Witness::Value(_)) {
        assert!(!copied.0.is_empty(), "checked dispatch callable");
        transported.0.push(copied.0.swap_remove(0));
    }
    let ty = dispatch::Types(match witness {
        Witness::Value(Operand::Local(local)) => {
            vec![frame.local_type_priced(ctx, *local, node)?]
        }
        Witness::Value(_) => Vec::new(),
        Witness::Meaning(ty) => vec![frame.substitute_priced(ctx, ty, node)?],
    });
    let selected = priced::selected(ctx, *member, ty.0.first(), operand, node)?;
    let Some(selected) = selected else {
        let label = ctx.tables().dispatch[*member].label.clone();
        return Err(fail(
            node,
            Reason::Message(format!(
                "no implementation of {label} for the value"
            )),
        ));
    };
    if let Witness::Value(receiver) = witness {
        let mut positions =
            source_args
                .iter()
                .enumerate()
                .filter_map(|(spot, operand)| {
                    (operand == receiver).then_some(spot)
                });
        let from = positions.next().expect("a receiver is an argument");
        assert!(positions.next().is_none(), "a receiver operand is unique");
        if let Some(adapter) =
            program.receiver_adapters.iter().find(|adapter| {
                adapter.member == *member && adapter.row == selected.row
            })
        {
            return adapter_call(
                ctx,
                adapter,
                &selected,
                &mut transported,
                args,
                from,
                node,
            );
        }
        let to = ctx.tables().dispatch[*member].rows[selected.row]
            .receiver_spot
            .expect("a value row has a receiver");
        if from < to {
            args[from..=to].rotate_left(1);
        } else {
            args[to..=from].rotate_right(1);
        }
    }
    row(
        ctx,
        *member,
        &selected,
        args,
        result.0.pop().expect("result"),
        node,
    )
}

/// Keep the selected table borrow and temporary guards through adapter invocation.
fn adapter_call(
    ctx: &Ctx,
    adapter: &mir::ReceiverAdapter,
    selected: &dispatch::Selected,
    transported: &mut dispatch::Types,
    mut args: Vec<Value>,
    from: usize,
    node: usize,
) -> Result<Value, Faulted> {
    let program = &ctx.program;
    let context = program.receiver_contexts[adapter.body]
        .as_ref()
        .expect("adapter context");
    let mut callable = dispatch::Types::default();
    if context.protocol_result.is_some() {
        callable
            .0
            .push(transported.0.pop().expect("transported callable"));
    }
    let tables = ctx.tables();
    let row = &tables.dispatch[adapter.member].rows[selected.row];
    let mut meanings = dispatch::Types(vec![priced::bound(
        ctx,
        &row.receiver,
        &selected.bindings,
        node,
    )?]);
    let mut operation = dispatch::Types::default();
    if let hir::Implementation::Definition { meanings: raw, .. } = &row.target {
        for ty in raw {
            operation
                .0
                .push(priced::bound(ctx, ty, &selected.bindings, node)?);
        }
    } else {
        let end = context
            .protocol_result
            .as_ref()
            .map_or(program.bodies[adapter.body].hidden.len(), |result| {
                result.meaning
            });
        let hidden = &program.bodies[adapter.body].hidden[1..end];
        for id in &context.input_parameters {
            pay(
                u64::try_from(selected.bindings.len()).unwrap_or(u64::MAX),
                node,
            )?;
            if !selected.bindings.iter().any(|(bound, _)| bound == id) {
                return Err(fail(
                    node,
                    Reason::Host("missing predicate witness".into()),
                ));
            }
        }
        pay(u64::try_from(hidden.len()).unwrap_or(u64::MAX), node)?;
        for id in hidden.iter().copied() {
            operation.0.push(priced::bound(
                ctx,
                &hir::Type::Parameter(id),
                &selected.bindings,
                node,
            )?);
        }
    }
    pay(u64::try_from(operation.0.len()).unwrap_or(u64::MAX), node)?;
    meanings.0.append(&mut operation.0);
    if context.protocol_result.is_some() {
        pay(1, node)?;
        meanings.0.push(callable.0.pop().expect("checked callable"));
    }
    args[..=from].rotate_right(1);
    let function = super::entries::receiver_closure(
        ctx,
        Closure {
            body: adapter.body,
            captures: Vec::new(),
            meanings: std::mem::take(&mut meanings.0),
            filled: Vec::new(),
            guards: Vec::new(),
        },
        node,
    )?;
    call_value(ctx, &function, args, node)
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

/// A selected row's target with the arguments in hand.
fn row(
    ctx: &Ctx,
    member: usize,
    selected: &dispatch::Selected,
    mut args: Vec<Value>,
    result: hir::Type,
    node: usize,
) -> Result<Value, Faulted> {
    let mut result = dispatch::Types(vec![result]);
    let eq = ctx.natives.members.eq == Some(member);
    let cmp = ctx.natives.members.cmp == Some(member);
    let (target, receiver_spot, unpacked) = {
        let tables = ctx.tables();
        let row = &tables.dispatch[member].rows[selected.row];
        let unpacked = priced::unpacked(
            ctx,
            &mut args,
            row.receiver_spot.unwrap_or(0),
            (row, &selected.bindings),
            (eq, cmp),
            node,
        );
        (row.target.clone(), row.receiver_spot, unpacked)
    };
    if !unpacked? {
        return Ok(ctx.prelude.bool(false));
    }
    match target {
        hir::Implementation::Field(index) => {
            let receiver = args.remove(receiver_spot.unwrap_or(0));
            let value = super::field(&receiver, index);
            if args.is_empty() {
                Ok(value)
            } else {
                call_value(ctx, &value, args, node)
            }
        }
        hir::Implementation::Declared(declaration) => {
            native(ctx, (declaration, None), args, result.0.pop(), node)
        }
        hir::Implementation::Derived { kind, ty } => {
            let ty = priced::bound(ctx, &ty, &selected.bindings, node)?;
            walk::derived(ctx, kind, args, ty, node)
        }
        hir::Implementation::Definition { index, meanings } => {
            let mut copied = dispatch::Types::default();
            for ty in &meanings {
                copied.0.push(priced::bound(
                    ctx,
                    ty,
                    &selected.bindings,
                    node,
                )?);
            }
            let call = definition_invoke(
                ctx,
                index,
                args,
                std::mem::take(&mut copied.0),
            );
            invoke(ctx, call, node)
        }
    }
}

/// Supplied rows exclude intrinsic declarations and derived fallbacks.
pub(super) fn supplied(ctx: &Ctx, target: &hir::Implementation) -> bool {
    matches!(target, hir::Implementation::Definition { .. })
        || matches!(target, hir::Implementation::Declared(op) if ctx.natives.get(*op).is_none())
}

/// A supplied row uses the caller's actual result, never a cached signature.
pub(super) fn supplied_target(
    ctx: &Ctx,
    target: &hir::Implementation,
    bindings: &[(usize, hir::Type)],
    args: Vec<Value>,
    result: Option<&hir::Type>,
    node: usize,
) -> Result<Option<Invoke>, Faulted> {
    match target {
        hir::Implementation::Definition { index, meanings } => {
            let mut copied = dispatch::Types::default();
            for ty in meanings {
                copied.0.push(priced::bound(ctx, ty, bindings, node)?);
            }
            Ok(Some(definition_invoke(
                ctx,
                *index,
                args,
                std::mem::take(&mut copied.0),
            )))
        }
        hir::Implementation::Declared(declaration)
            if ctx.natives.get(*declaration).is_none() =>
        {
            let result = result.ok_or_else(|| {
                fail(
                    node,
                    Reason::Message(
                        "missing actual supplied member result".into(),
                    ),
                )
            })?;
            let result = dispatch::Types(vec![copied_callable(
                ctx, None, result, true, node,
            )?]);
            Ok(Some(Invoke::Declared {
                declaration: *declaration,
                args,
                result,
            }))
        }
        _ => Ok(None),
    }
}

pub(super) struct GuardJobs {
    pub(super) owner: Option<Rc<Closure>>,
    pub(super) indices: Vec<(usize, usize)>,
}
impl GuardJobs {
    pub(super) fn select(
        closure: &Rc<Closure>,
        node: usize,
        mut select: impl FnMut(&Guard) -> Option<usize>,
    ) -> Result<Self, Faulted> {
        pay(
            u64::try_from(closure.guards.len()).unwrap_or(u64::MAX),
            node,
        )?;
        let mut indices = Vec::new();
        for (index, guard) in closure.guards.iter().enumerate() {
            if let Some(spot) = select(guard) {
                pay(1, node)?;
                indices.push((index, spot));
            }
        }
        let owner = if indices.is_empty() {
            None
        } else {
            pay(1, node)?;
            Some(closure.clone())
        };
        Ok(Self { owner, indices })
    }
    pub(super) const fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Preserve prefix filling and the original closure's guarded witness copies.
fn partial_call(
    ctx: &Ctx,
    closure: &Rc<Closure>,
    mut args: Vec<Value>,
    node: usize,
) -> Result<Value, Faulted> {
    let mut meanings = dispatch::Types::default();
    for (position, ty) in closure.meanings.iter().enumerate() {
        if ctx
            .program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
            .and_then(|context| context.protocol_result.as_ref())
            .is_some_and(|result| result.meaning == position)
        {
            meanings.0.push(copied_callable(ctx, None, ty, true, node)?);
        } else if !closure.guards.is_empty() {
            let mut copied = copied_predicate_type(ctx, ty, &[], true, node)?;
            meanings.0.push(copied.0.pop().expect("partial meaning"));
        } else {
            meanings.0.push(priced::copied(ctx, ty, node)?);
        }
    }
    if !closure.guards.is_empty() {
        pay(1, node)?;
        pay(
            u64::try_from(closure.captures.len()).unwrap_or(u64::MAX),
            node,
        )?;
        pay(
            u64::try_from(closure.filled.len().saturating_add(args.len()))
                .unwrap_or(u64::MAX),
            node,
        )?;
    }
    let mut filled = closure.filled.clone();
    filled.append(&mut args);
    if ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.input_contract)
        .is_some_and(|entry| {
            closure.guards.iter().any(|guard| {
                guard.entry == entry
                    && guard.spot >= closure.filled.len()
                    && guard.spot < filled.len()
            })
        })
        && !admit_receiver(ctx, closure, &mut filled, node)?
    {
        return Ok(ctx.prelude.bool(false));
    }
    let guards = predicates::copy_guards(ctx, &closure.guards, node)?;
    let input = ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.input_contract);
    let jobs = GuardJobs::select(closure, node, |guard| {
        (input == Some(guard.entry)
            && guard.spot >= closure.filled.len()
            && guard.spot < filled.len())
        .then_some(guard.spot)
    })?;
    let mut partial = Closure {
        body: closure.body,
        captures: closure.captures.clone(),
        meanings: std::mem::take(&mut meanings.0),
        filled,
        guards,
    };
    if let Some(owner) = jobs.owner {
        for (index, spot) in jobs.indices {
            let value = &mut partial.filled[spot];
            *value = super::entries::admit_argument(
                ctx,
                &owner.guards[index],
                value.clone(),
                node,
            )?;
        }
    }
    Ok(Value::Function(Rc::new(partial)))
}

/// Admit the assembled receiver before result projection or effectful guards.
pub(super) fn admit_receiver(
    ctx: &Ctx,
    closure: &Closure,
    spots: &mut [Value],
    node: usize,
) -> Result<bool, Faulted> {
    if let Some(context) = ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
    {
        let mut expected = dispatch::Types(vec![priced::copied(
            ctx,
            &closure.meanings[context.receiver_meaning],
            node,
        )?]);
        let mut row = hir::DispatchRow {
            input_contract: None,
            ty: hir::Type::Unit,
            declared_arity: None,
            receiver: expected.0.pop().expect("receiver witness"),
            receiver_spot: Some(0),
            argument: None,
            target: hir::Implementation::Derived {
                kind: hir::Derived::Default,
                ty: hir::Type::Unit,
            },
        };
        let admitted = priced::unpacked(
            ctx,
            spots,
            0,
            (&row, &[]),
            (
                context.comparison == mir::ReceiverComparison::Eq,
                context.comparison == mir::ReceiverComparison::Cmp,
            ),
            node,
        );
        expected
            .0
            .push(std::mem::replace(&mut row.receiver, hir::Type::Unit));
        return admitted;
    }
    Ok(true)
}

/// Peel only after receiver admission, retaining every discarded type guard.
fn peel_protocol_result(
    projected: &mut dispatch::Types,
    arity: usize,
    node: usize,
) -> Result<(), Faulted> {
    let mut discarded = dispatch::Types::default();
    for _ in 0..arity {
        pay(2, node)?;
        match std::mem::replace(&mut projected.0[0], hir::Type::Unit) {
            hir::Type::Function { parameter, result } => {
                discarded.0.push(*parameter);
                projected.0[0] = *result;
            }
            other => {
                projected.0[0] = other;
                return Err(fail(
                    node,
                    Reason::Host("the method callable is not known".into()),
                ));
            }
        }
    }
    Ok(())
}

/// Eval/apply: fewer arguments than the closure still needs fill it
/// into a new closure; equal enter its body; more enter with the first
/// and apply the rest to the result. A full call tests its guarded
/// arguments first, the first guard first; a guard past the body's
/// parameters moves to the function the body returns.
///
/// # Errors
///
/// When a guard refutes its argument or the body Faults.
pub fn call_value(
    ctx: &Ctx,
    function: &Value,
    mut args: Vec<Value>,
    node: usize,
) -> Result<Value, Faulted> {
    let Value::Function(closure) = function else {
        unreachable!("a function value, not {function:?}")
    };
    let arity = ctx.program.bodies[closure.body].arity;
    let remaining = arity - closure.filled.len();
    if args.len() < remaining {
        return partial_call(ctx, closure, args, node);
    }
    let mut projected = dispatch::Types::default();
    let protocol = ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.protocol_result.as_ref());
    let mut copied = priced_meanings(ctx, closure, protocol, node)?;
    if let Some(result) = protocol {
        projected.0.push(if ctx.charges {
            std::mem::replace(&mut copied.0[result.meaning], hir::Type::Unit)
        } else {
            let ty = &closure.meanings[result.meaning];
            copied_callable(ctx, None, ty, true, node)?
        });
    }
    let rest = args.split_off(remaining);
    let mut spots = closure.filled.clone();
    spots.append(&mut args);
    if !admit_receiver(ctx, closure, &mut spots, node)? {
        return Ok(ctx.prelude.bool(false));
    }
    if let Some(result) = protocol {
        peel_protocol_result(&mut projected, result.arity, node)?;
    }
    let beyond = GuardJobs::select(closure, node, |guard| {
        (guard.spot >= arity).then(|| guard.spot - arity)
    })?;
    let input = ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.input_contract);
    let jobs = GuardJobs::select(closure, node, |guard| {
        ((input != Some(guard.entry) || guard.spot >= closure.filled.len())
            && guard.spot < spots.len())
        .then_some(guard.spot)
    })?;
    if let Some(owner) = jobs.owner {
        for (index, spot) in jobs.indices {
            let value = &mut spots[spot];
            *value = super::entries::admit_argument(
                ctx,
                &owner.guards[index],
                value.clone(),
                node,
            )?;
        }
    }
    let mut meanings = dispatch::Types::default();
    let hidden = if ctx.charges {
        if let Some(result) = protocol {
            copied.0[result.meaning] =
                projected.0.pop().expect("protocol result");
        }
        &copied.0
    } else {
        protocol.map_or_else(
            || &closure.meanings,
            |result| {
                for (position, ty) in closure.meanings.iter().enumerate() {
                    if position == result.meaning {
                        meanings
                            .0
                            .push(projected.0.pop().expect("protocol result"));
                    } else {
                        meanings.0.push(dispatch::copy(ty));
                    }
                }
                &meanings.0
            },
        )
    };
    let returned = enter(closure.body, &spots, &closure.captures, hidden)?;
    let returned = match returned {
        Value::Function(closure) if !beyond.is_empty() => {
            let mut closure = copied_guarded_closure(ctx, &closure, node)?;
            append_deferred_guards(ctx, &mut closure, beyond, node)?;
            Value::Function(Rc::new(closure))
        }
        value => value,
    };
    if rest.is_empty() {
        Ok(returned)
    } else {
        call_value(ctx, &returned, rest, node)
    }
}

/// `call_meanings` at the full price: every witness copied before
/// admission, the checked callable among them; none at the ordinary price.
fn priced_meanings(
    ctx: &Ctx,
    closure: &Closure,
    protocol: Option<&mir::ReceiverResult>,
    node: usize,
) -> Result<dispatch::Types, Faulted> {
    let mut copied = dispatch::Types::default();
    if ctx.charges {
        for (position, ty) in closure.meanings.iter().enumerate() {
            copied.0.push(
                if protocol.is_some_and(|result| result.meaning == position) {
                    copied_callable(ctx, None, ty, true, node)?
                } else {
                    priced::copied(ctx, ty, node)?
                },
            );
        }
    }
    Ok(copied)
}

fn append_deferred_guards(
    ctx: &Ctx,
    closure: &mut Closure,
    beyond: GuardJobs,
    node: usize,
) -> Result<(), Faulted> {
    let filled = closure.filled.len();
    if let Some(owner) = beyond.owner {
        for (index, spot) in beyond.indices {
            let mut guard =
                predicates::copy_guard(ctx, &owner.guards[index], node)?;
            guard.spot = spot.checked_add(filled).ok_or_else(|| {
                fail(node, Reason::Host("guard spot overflow".into()))
            })?;
            closure.guards.push(guard);
        }
    }
    Ok(())
}

/// How a definition row runs: its body with the arguments, or its
/// stored value applied to them (a member written as a value).
pub fn definition_invoke(
    ctx: &Ctx,
    index: usize,
    args: Vec<Value>,
    meanings: Vec<hir::Type>,
) -> Invoke {
    let mut meanings = dispatch::Types(meanings);
    if let Some(body) = ctx.program.definitions[index] {
        if args.len() != ctx.program.bodies[body].arity {
            return Invoke::Function(
                Value::Function(Rc::new(Closure {
                    body,
                    captures: Vec::new(),
                    meanings: std::mem::take(&mut meanings.0),
                    filled: Vec::new(),
                    guards: Vec::new(),
                })),
                args,
            );
        }
        return Invoke::Body {
            body,
            args,
            meanings,
        };
    }
    let stored = start::with(|state| state.globals.get(index).cloned());
    // Generic values need each use's witnesses; monomorphic ones share
    // the same global slot as a statically selected read.
    if let (Some(None) | None, Some(body)) =
        (&stored, ctx.program.globals[index])
    {
        if args.is_empty() {
            let tables = ctx.tables();
            let definition = &tables.definitions[index];
            if definition.parameters.is_empty() && definition.hidden.is_empty()
            {
                return Invoke::Global(index);
            }
            return Invoke::Body {
                body,
                args,
                meanings,
            };
        }
    }
    let value = stored
        .flatten()
        .unwrap_or_else(|| panic!("definition {index} has a body or a value"));
    if args.is_empty() {
        Invoke::Value(value)
    } else {
        Invoke::Function(value, args)
    }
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

pub(super) fn copied_guarded_closure(
    ctx: &Ctx,
    closure: &Closure,
    node: usize,
) -> Result<Closure, Faulted> {
    copied_closure_mode(ctx, closure, node, true)
}
fn copied_closure_mode(
    ctx: &Ctx,
    closure: &Closure,
    node: usize,
    guarded: bool,
) -> Result<Closure, Faulted> {
    if guarded {
        pay(1, node)?;
        pay(
            u64::try_from(closure.captures.len()).unwrap_or(u64::MAX),
            node,
        )?;
        pay(
            u64::try_from(closure.filled.len()).unwrap_or(u64::MAX),
            node,
        )?;
    }
    let callable = ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.protocol_result.as_ref())
        .map(|result| result.meaning);
    let mut meanings = dispatch::Types::default();
    for (position, ty) in closure.meanings.iter().enumerate() {
        meanings.0.push(if callable == Some(position) {
            copied_callable(ctx, None, ty, true, node)?
        } else if guarded {
            let mut copied = copied_predicate_type(ctx, ty, &[], true, node)?;
            copied.0.pop().expect("guarded closure meaning")
        } else {
            dispatch::copy(ty)
        });
    }
    let guards = predicates::copy_guards(ctx, &closure.guards, node)?;
    Ok(Closure {
        body: closure.body,
        captures: closure.captures.clone(),
        meanings: std::mem::take(&mut meanings.0),
        filled: closure.filled.clone(),
        guards,
    })
}

#[derive(Clone, Copy)]
enum CallableShape {
    Meaning(usize),
    Tuple,
    Packed,
    All,
    Sum,
    Array,
    Function,
    Not,
}
enum CallableCopy<'a> {
    Read(&'a hir::Type, bool),
    Finish(CallableShape, usize),
}

/// Copy only the new C witness with the Core materializer's work schedule.
pub(super) fn copied_callable(
    ctx: &Ctx,
    frame: Option<&Frame>,
    ty: &hir::Type,
    sessions: bool,
    node: usize,
) -> Result<hir::Type, Faulted> {
    let hidden = frame.map_or(&[][..], |frame| {
        ctx.program.bodies[frame.body].hidden.as_slice()
    });
    pay(u64::try_from(hidden.len()).unwrap_or(u64::MAX), node)?;
    let bindings: Vec<_> = hidden
        .iter()
        .enumerate()
        .map(|(position, id)| {
            (
                *id,
                frame.expect("hidden frame").meanings[position].as_type(),
            )
        })
        .collect();
    let mut done = copied_predicate_type(ctx, ty, &bindings, sessions, node)?;
    Ok(done.0.pop().expect("copied callable"))
}

/// The caller pays the binding count before allocating its borrowed bindings.
/// Completed roots stay guarded through the caller's next fallible payment.
pub(super) fn copied_predicate_type<'a>(
    ctx: &Ctx,
    ty: &'a hir::Type,
    bindings: &[(usize, &'a hir::Type)],
    sessions: bool,
    node: usize,
) -> Result<dispatch::Types, Faulted> {
    predicate_type_mode(ctx, ty, bindings, sessions, node, true)
}

pub(super) fn prepare_predicate_type(
    ctx: &Ctx,
    ty: &hir::Type,
    node: usize,
) -> Result<(), Faulted> {
    predicate_type_mode(ctx, ty, &[], false, node, false).map(|_| ())
}

fn predicate_type_mode<'a>(
    ctx: &Ctx,
    ty: &'a hir::Type,
    bindings: &[(usize, &'a hir::Type)],
    sessions: bool,
    node: usize,
    output: bool,
) -> Result<dispatch::Types, Faulted> {
    let tables = ctx.tables();
    type_mode((&tables, &mut Ok), ty, bindings, (sessions, output), node)
}

/// A nominal index as a type copy reads it, translated or refused.
pub(super) type IndexMap<'m> =
    &'m mut dyn FnMut(usize) -> Result<usize, Faulted>;

/// The Core materializer's schedule over `tables`, `map` translating each
/// nominal index when its node is read (`typework::materialize_bound`).
pub(super) fn type_mode<'a>(
    context: (&'a hir::Tables, IndexMap<'_>),
    ty: &'a hir::Type,
    bindings: &[(usize, &'a hir::Type)],
    (sessions, output): (bool, bool),
    node: usize,
) -> Result<dispatch::Types, Faulted> {
    let (tables, map) = context;
    let mut jobs = vec![CallableCopy::Read(ty, true)];
    let mut done = dispatch::Types::default();
    while let Some(job) = jobs.pop() {
        pay(1, node)?;
        match job {
            CallableCopy::Read(ty, substitute) => read_callable(
                ty,
                substitute,
                (bindings, tables, &mut *map),
                sessions,
                output,
                node,
                (&mut jobs, &mut done),
            )?,
            CallableCopy::Finish(shape, count) => {
                if output {
                    finish_callable(shape, count, &mut done);
                }
            }
        }
    }
    Ok(done)
}

fn fixed_callable_session<'a>(
    ty: &'a hir::Type,
    tables: &'a hir::Tables,
    node: usize,
) -> Result<&'a hir::Type, Faulted> {
    use hir::Type;
    let mut next = ty;
    let mut seen = Vec::new();
    while let Type::Session(index) = next {
        pay(
            u64::try_from(seen.len())
                .unwrap_or(u64::MAX)
                .saturating_add(1),
            node,
        )?;
        if seen.contains(index) {
            return Err(fail(
                node,
                Reason::Host("nonconcrete resource identity".into()),
            ));
        }
        seen.push(*index);
        if let Some(Some(fixed)) = tables.session_meanings.get(*index) {
            next = fixed;
        } else {
            break;
        }
    }
    Ok(next)
}

fn read_callable<'a>(
    ty: &'a hir::Type,
    substitute: bool,
    environment: (&[(usize, &'a hir::Type)], &'a hir::Tables, IndexMap<'_>),
    sessions: bool,
    output: bool,
    node: usize,
    builders: (&mut Vec<CallableCopy<'a>>, &mut dispatch::Types),
) -> Result<(), Faulted> {
    use hir::Type;
    let (bindings, tables, map) = environment;
    let (jobs, done) = builders;
    if substitute {
        if let Type::Parameter(parameter) = ty {
            pay(u64::try_from(bindings.len()).unwrap_or(u64::MAX), node)?;
            if let Some((_, actual)) =
                bindings.iter().find(|(id, _)| id == parameter)
            {
                jobs.push(CallableCopy::Read(actual, false));
                return Ok(());
            }
        }
    }
    if let Type::Session(slot) = ty {
        if sessions {
            let next = fixed_callable_session(ty, tables, node)?;
            if matches!(next, Type::Session(_)) {
                if output {
                    done.0.push(Type::Session(*slot));
                }
            } else {
                jobs.push(CallableCopy::Read(next, substitute));
            }
        } else if output {
            done.0.push(Type::Session(*slot));
        }
        return Ok(());
    }
    let arity = match ty {
        Type::Meaning { arguments, .. }
        | Type::Tuple(arguments)
        | Type::Packed(arguments)
        | Type::All(arguments)
        | Type::Sum(arguments) => arguments.len(),
        Type::Array { .. } | Type::Function { .. } => 2,
        Type::Not(_) => 1,
        _ => 0,
    };
    pay(u64::try_from(arity).unwrap_or(u64::MAX), node)?;
    let (shape, parts): (_, Vec<&Type>) = match ty {
        Type::Unit => {
            if output {
                done.0.push(Type::Unit);
            }
            return Ok(());
        }
        Type::Parameter(parameter) => {
            if output {
                done.0.push(Type::Parameter(*parameter));
            }
            return Ok(());
        }
        Type::Number(number) => {
            pay(
                u64::try_from(number.bit_length().div_ceil(64))
                    .unwrap_or(u64::MAX),
                node,
            )?;
            if output {
                done.0.push(Type::Number(number.clone()));
            }
            return Ok(());
        }
        Type::Meaning { index, arguments } => (
            CallableShape::Meaning(map(*index)?),
            arguments.iter().collect(),
        ),
        Type::Tuple(parts) => (CallableShape::Tuple, parts.iter().collect()),
        Type::Packed(parts) => (CallableShape::Packed, parts.iter().collect()),
        Type::All(parts) => (CallableShape::All, parts.iter().collect()),
        Type::Sum(parts) => (CallableShape::Sum, parts.iter().collect()),
        Type::Array { element, length } => {
            (CallableShape::Array, vec![element, length])
        }
        Type::Function { parameter, result } => {
            (CallableShape::Function, vec![parameter, result])
        }
        Type::Not(inner) => (CallableShape::Not, vec![inner]),
        Type::Session(_) => unreachable!(),
    };
    jobs.push(CallableCopy::Finish(shape, parts.len()));
    jobs.extend(
        parts
            .into_iter()
            .rev()
            .map(|part| CallableCopy::Read(part, substitute)),
    );
    Ok(())
}

fn finish_callable(
    shape: CallableShape,
    count: usize,
    done: &mut dispatch::Types,
) {
    use hir::Type;
    let mut parts = dispatch::Types(done.0.split_off(done.0.len() - count));
    let copied = match shape {
        CallableShape::Meaning(index) => Type::Meaning {
            index,
            arguments: std::mem::take(&mut parts.0),
        },
        CallableShape::Tuple => Type::Tuple(std::mem::take(&mut parts.0)),
        CallableShape::Packed => Type::Packed(std::mem::take(&mut parts.0)),
        CallableShape::All => Type::All(std::mem::take(&mut parts.0)),
        CallableShape::Sum => Type::Sum(std::mem::take(&mut parts.0)),
        CallableShape::Array => {
            let length = Box::new(parts.0.pop().unwrap());
            let element = Box::new(parts.0.pop().unwrap());
            Type::Array { element, length }
        }
        CallableShape::Function => {
            let result = Box::new(parts.0.pop().unwrap());
            let parameter = Box::new(parts.0.pop().unwrap());
            Type::Function { parameter, result }
        }
        CallableShape::Not => Type::Not(Box::new(parts.0.pop().unwrap())),
    };
    done.0.push(copied);
}

#[cfg(test)]
#[path = "calls_tests.rs"]
mod copy_work_tests;
