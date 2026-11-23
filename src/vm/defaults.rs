//! The default of a type, built part by part with an explicit stack;
//! a meaning with a written `default` row is called for its value.
use super::natives::{Ctx, Step};
use super::walk::{Build, Shape};
use crate::{
    ir,
    value::{structural, Reason, Record, Value},
};
use alloc::{rc::Rc, string::String, vec::Vec};

/// Build the default of a type part by part; a meaning with a written
/// `default` row is called for its value.
/// A finished build's value from its built parts.
fn assemble(mut completed: Build, ctx: &Ctx<'_>) -> Result<Value, Reason> {
    let count = match completed.shape {
        Shape::Array(length) => length,
        _ => completed.built.len(),
    };
    if !matches!(completed.shape, Shape::Top) {
        ctx.work.allocation(1, count, count)?;
    }
    let shape = core::mem::replace(&mut completed.shape, Shape::Top);
    let built = core::mem::take(&mut completed.built);
    Ok(match shape {
        Shape::Top => built.into_iter().next().expect("one"),
        Shape::Tuple => Value::Tuple(Rc::new(built)),
        Shape::Array(length) => {
            let element = built.into_iter().next().expect("the element");
            if length == 0 {
                crate::value::resource::Values::drain(element);
                Value::seq(Vec::new())
            } else {
                Value::seq(alloc::vec![element; length])
            }
        }
        Shape::Record {
            meaning,
            constructor,
        } => Value::Record(Rc::new(Record {
            meaning,
            constructor,
            fields: built,
        })),
    })
}

pub(super) fn selection(
    tables: &ir::Tables,
    prelude: &crate::value::Prelude,
    member: Option<usize>,
    ty: &ir::Type,
    work: &super::resource::Work,
) -> Result<Option<(usize, super::resource::Selection)>, Reason> {
    let Some(member) = member else {
        return Ok(None);
    };
    super::dispatch::select_for(tables, prelude, member, Some(ty), None, work)
        .map(|selected| selected.map(|selected| (member, selected)))
}

/// The written `default` row of a meaning: its definition and meanings.
fn written(
    ctx: &Ctx<'_>,
    ty: &ir::Type,
) -> Result<Option<super::calls::Invoke>, Reason> {
    let Some((member, selected)) = selection(
        ctx.tables,
        ctx.prelude,
        ctx.natives.members.default,
        ty,
        ctx.work,
    )?
    else {
        return Ok(None);
    };
    super::pending::supplied_target(
        ctx,
        &ctx.tables.dispatch[member].rows[selected.row],
        &selected.bindings,
        Vec::new(),
        Some(ty),
        (member, selected.row),
    )
}

pub(super) fn array_length(length: &ir::Type) -> Option<usize> {
    let ir::Type::Number(length) = length else {
        return None;
    };
    Some(usize::try_from(length.to_u64().unwrap_or(0)).unwrap_or(0))
}

pub(super) fn parts<'a>(
    parts: impl Iterator<Item = &'a ir::Type>,
    parameters: &[usize],
    arguments: &[ir::Type],
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<crate::value::resource::Forest, Reason> {
    let mut copied = crate::value::resource::Forest::default();
    for ty in parts {
        work.edges(1)?;
        let ordinary = work.independent();
        let paid = if work.charges_resources(tables) {
            work
        } else {
            &ordinary
        };
        let mut result = super::resource::materialize(
            ty, parameters, arguments, tables, paid, &mut Ok,
        )?;
        copied.0.push(result.0.pop().expect("default type"));
    }
    Ok(copied)
}

fn copy_parts<'a>(
    values: impl Iterator<Item = &'a ir::Type>,
    parameters: &[usize],
    arguments: &[ir::Type],
    ctx: &Ctx<'_>,
) -> Result<Vec<ir::Type>, Reason> {
    let mut copied =
        parts(values, parameters, arguments, ctx.tables, ctx.work)?;
    Ok(core::mem::take(&mut copied.0))
}

fn meaning_default(
    work: &mut Vec<Build>,
    ctx: &Ctx<'_>,
    ty: &ir::Type,
) -> Option<Step> {
    let ir::Type::Meaning { index, arguments } = ty else {
        unreachable!("nominal default")
    };
    let meaning = &ctx.tables.meanings[*index];
    let written = match written(ctx, ty) {
        Ok(written) => written,
        Err(reason) => return Some(Step::Fault(reason)),
    };
    if let Some(invoke) = written {
        return Some(Step::Call(invoke));
    }
    let prelude = ctx.prelude;
    let known = [
        prelude.integer,
        prelude.f32,
        prelude.f64,
        prelude.string,
        prelude.vec,
        prelude.deque,
        prelude.maybe,
        prelude.bool,
    ]
    .contains(&Some(*index));
    if known || meaning.constructors.len() != 1 {
        if ctx.work.is_bounded() {
            let length = match ctx.work.sum(meaning.label.len(), 15) {
                Ok(length) => length,
                Err(reason) => return Some(Step::Fault(reason)),
            };
            if let Err(reason) = ctx.work.allocation(1, length, length) {
                return Some(Step::Fault(reason));
            }
        }
        match structural::default(ty, ctx.tables, prelude) {
            Ok(value) => {
                work.last_mut().expect("current build").built.push(value);
            }
            Err(reason) => return Some(Step::Fault(reason)),
        }
        return None;
    }
    if meaning.resource {
        return Some(Step::Fault(Reason::Message(
            "resource has no intrinsic default".into(),
        )));
    }
    if let Err(reason) = ctx.work.allocation(2, 1, 1) {
        return Some(Step::Fault(reason));
    }
    let parts = match copy_parts(
        meaning.constructors[0].fields.iter().map(|field| &field.ty),
        &meaning.parameters,
        arguments,
        ctx,
    ) {
        Ok(parts) => parts,
        Err(reason) => return Some(Step::Fault(reason)),
    };
    work.push(Build {
        shape: Shape::Record {
            meaning: *index,
            constructor: 0,
        },
        parts,
        built: Vec::new(),
    });
    None
}

#[allow(
    clippy::too_many_lines,
    reason = "one state machine step with an arm per default state"
)]
pub(super) fn default_step(
    work: &mut Vec<Build>,
    ctx: &Ctx<'_>,
    returned: Option<Value>,
) -> Step {
    if let Some(value) = returned {
        if let Err(reason) = ctx.work.edges(1) {
            crate::value::resource::Values::drain(value);
            return Step::Fault(reason);
        }
        work.last_mut()
            .expect("a build awaits the value")
            .built
            .push(value);
    }
    loop {
        if let Err(reason) = ctx.work.allocation(0, 0, 1) {
            return Step::Fault(reason);
        }
        let Some(build) = work.last_mut() else {
            unreachable!("the top build finishes the walk")
        };
        if build.built.len() == build.parts.len() {
            if work.len() > 1 {
                if let Err(reason) = ctx.work.edges(1) {
                    return Step::Fault(reason);
                }
            }
            let finished = work.pop().expect("the build");
            let top = matches!(finished.shape, Shape::Top);
            let value = match assemble(finished, ctx) {
                Ok(value) => value,
                Err(reason) => return Step::Fault(reason),
            };
            match work.last_mut() {
                Some(parent) if !top => parent.built.push(value),
                _ => return Step::Done(value),
            }
            continue;
        }
        let ordinary = ctx.work.independent();
        let paid = if ctx.work.charges_resources(ctx.tables) {
            ctx.work
        } else {
            &ordinary
        };
        let copied = match super::resource::materialize(
            &build.parts[build.built.len()],
            &[],
            &[],
            ctx.tables,
            paid,
            &mut Ok,
        ) {
            Ok(copied) => copied,
            Err(reason) => return Step::Fault(reason),
        };
        let ty = &copied.0[0];
        match ty {
            ir::Type::Tuple(parts) => {
                if let Err(reason) = ctx.work.allocation(2, 1, 1) {
                    return Step::Fault(reason);
                }
                work.push(Build {
                    shape: Shape::Tuple,
                    parts: match copy_parts(parts.iter(), &[], &[], ctx) {
                        Ok(parts) => parts,
                        Err(reason) => return Step::Fault(reason),
                    },
                    built: Vec::new(),
                });
            }
            ir::Type::Array { element, length } => {
                let Some(length) = array_length(length) else {
                    return Step::Fault(Reason::Message(String::from(
                        "an array length is a number",
                    )));
                };
                if let Err(reason) = ctx.work.allocation(2, 1, 1) {
                    return Step::Fault(reason);
                }
                work.push(Build {
                    shape: Shape::Array(length),
                    parts: match copy_parts(
                        core::iter::once(element.as_ref()),
                        &[],
                        &[],
                        ctx,
                    ) {
                        Ok(parts) => parts,
                        Err(reason) => return Step::Fault(reason),
                    },
                    built: Vec::new(),
                });
            }
            ir::Type::Meaning { .. } => {
                if let Some(step) = meaning_default(work, ctx, ty) {
                    return step;
                }
            }
            _ => {
                if let Err(reason) = ctx.work.edges(1) {
                    return Step::Fault(reason);
                }
                match structural::default(ty, ctx.tables, ctx.prelude) {
                    Ok(value) => build.built.push(value),
                    Err(reason) => return Step::Fault(reason),
                }
            }
        }
    }
}

#[cfg(test)]
mod default_owner_tests {
    extern crate std;
    use super::*;
    use crate::{
        admission::{RunLimits, RunMeter},
        mir,
        value::resource::Values,
    };

    #[test]
    fn zero_array_and_refused_assembly_release_final_deep_elements() {
        std::thread::Builder::new().stack_size(64 * 1024).spawn(|| {
            for refuse in [false,true] {
                let leaf=Rc::new(alloc::vec![Value::Int(7)]);
                let weak=Rc::downgrade(&leaf);
                let mut value=Value::Seq(leaf);
                for _ in 0..20_000 {value=Value::Tuple(Rc::new(alloc::vec![value]));}
                let tables=ir::Tables::default();
                let program=mir::Program {host_contracts:None,tables:Rc::new(core::cell::RefCell::new(ir::Tables::default())),bodies:Vec::new(),receiver_adapters:Vec::new(),receiver_contexts:Vec::new(),constants:Vec::new(),definitions:Vec::new(),tests:Vec::new(),inits:Vec::new(),globals:Vec::new(),main:0,input:None};
                let meter=Rc::new(RunMeter::new(RunLimits {nodes:if refuse {0} else {32},..RunLimits::default()}));
                let work=super::super::resource::Work::bounded(Rc::clone(&meter));
                let prelude=crate::value::Prelude::new(&tables);
                let natives=super::super::natives::Natives::default();
                let ctx=Ctx {program:&program,tables:&tables,prelude:&prelude,natives:&natives,globals:&[],result:None,shape:None,checked:false,work:&work};
                // Mechanical owner stress only; no synthetic default is admitted or executed.
                let result=assemble(Build {shape:Shape::Array(0),parts:alloc::vec![ir::Type::Unit],built:alloc::vec![value]},&ctx);
                if refuse {
                    assert!(matches!(result,Err(Reason::Budget)));
                    assert_eq!(meter.exhausted(),Some(crate::admission::RunBound::Nodes));
                } else {
                    let value=result.unwrap();
                    assert!(matches!(&value,Value::Seq(parts) if parts.is_empty()));
                    Values::drain(value);
                }
                assert!(weak.upgrade().is_none());
            }
        }).unwrap().join().unwrap();
    }
}
