//! Callable copies from value/typework.rs and guarded closures from vm/resource.rs.
use crate::ops::{dispatch, fail, pay, predicates, Ctx, Faulted, Frame};
use fipe_hir::hir;
use fipe_value::value::{Closure, Reason};

pub(in crate::ops) fn copied_guarded_closure(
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
pub(in crate::ops) fn copied_callable(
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
pub(in crate::ops) fn copied_predicate_type<'a>(
    ctx: &Ctx,
    ty: &'a hir::Type,
    bindings: &[(usize, &'a hir::Type)],
    sessions: bool,
    node: usize,
) -> Result<dispatch::Types, Faulted> {
    predicate_type_mode(ctx, ty, bindings, sessions, node, true)
}

pub(in crate::ops) fn prepare_predicate_type(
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
pub(in crate::ops) type IndexMap<'m> =
    &'m mut dyn FnMut(usize) -> Result<usize, Faulted>;

/// The Core materializer's schedule over `tables`, `map` translating each
/// nominal index when its node is read (`typework::materialize_bound`).
pub(in crate::ops) fn type_mode<'a>(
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
                Reason::Defect("nonconcrete resource identity".into()),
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
