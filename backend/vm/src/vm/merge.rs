//! The bodies of every program a machine ran, in one program.
//!
//! Each session line is its own program, and a function value names its
//! body by index, so a value one line stored must find its body when a
//! later line calls it. The machine keeps one program of its own: each
//! run's bodies join it, renumbered, and a body an earlier run already
//! brought, a definition's, a test's or a global's, is not brought
//! again. A body's index there never changes while the tables are the
//! same.
mod join;

use crate::mir::{Body, Callee, Program, Rvalue, Statement, Terminator};
use crate::value::copy::Copier;
use crate::value::typework;
use alloc::{rc::Rc, vec::Vec};
use join::Joining;

struct BodyCopy(Option<Body>);
impl Drop for BodyCopy {
    fn drop(&mut self) {
        if let Some(body) = &mut self.0 {
            crate::mir::shape::drain_bodies(core::slice::from_mut(body));
        }
    }
}

fn mir_scalars<T: Copy>(
    copier: &Copier,
    values: &[T],
) -> Result<Vec<T>, crate::meter::RunBound> {
    copier.meter.edges(values.len())?;
    Ok(values.to_vec())
}
fn mir_body(
    body_copier: &Copier,
    body: &Body,
) -> Result<BodyCopy, crate::meter::RunBound> {
    body_copier.meter.nodes(1)?;
    let mut owned = BodyCopy(Some(Body {
        node: body.node,
        arity: body.arity,
        captures: body.captures,
        binding: None,
        hidden: Vec::new(),
        locals: Vec::new(),
        blocks: Vec::new(),
    }));
    let copied = owned.0.as_mut().expect("owned body copy");
    copied.hidden = mir_scalars(body_copier, &body.hidden)?;
    if let Some(binding) = &body.binding {
        body_copier.meter.nodes(1)?;
        copied.binding = Some(crate::mir::OpenBinding {
            callee_capture: binding.callee_capture,
            open: mir_scalars(body_copier, &binding.open)?,
        });
    }
    body_copier.meter.edges(body.locals.len())?;
    for local in &body.locals {
        body_copier.meter.nodes(1)?;
        copied.locals.push(crate::mir::Local {
            ty: body_copier.ty(&local.ty)?,
            slot: local.slot,
        });
    }
    body_copier.meter.edges(body.blocks.len())?;
    for block in &body.blocks {
        body_copier.meter.nodes(1)?;
        copied.blocks.push(crate::mir::Block {
            statements: Vec::new(),
            terminator: Terminator::Unreachable,
            nodes: mir_scalars(body_copier, &block.nodes)?,
        });
        let copied = copied.blocks.last_mut().expect("owned block copy");
        body_copier.meter.edges(block.statements.len())?;
        for statement in &block.statements {
            body_copier.meter.nodes(1)?;
            copied.statements.push(match statement {
                Statement::Assign(local, value) => {
                    Statement::Assign(*local, mir_rvalue(body_copier, value)?)
                }
                Statement::Charge(nodes) => {
                    Statement::Charge(mir_scalars(body_copier, nodes)?)
                }
                Statement::Store { definition, value } => Statement::Store {
                    definition: *definition,
                    value: *value,
                },
                Statement::Enter { entry, value } => Statement::Enter {
                    entry: *entry,
                    value: *value,
                },
                Statement::Push { key, value } => Statement::Push {
                    key: *key,
                    value: *value,
                },
                Statement::Pop => Statement::Pop,
                Statement::Line(value) => Statement::Line(*value),
            });
        }
        copied.terminator = mir_terminator(body_copier, &block.terminator)?;
    }
    Ok(owned)
}
fn mir_rvalue(
    copier: &Copier,
    value: &Rvalue,
) -> Result<Rvalue, crate::meter::RunBound> {
    copier.meter.nodes(1)?;
    Ok(match value {
        Rvalue::Use(value) => Rvalue::Use(*value),
        Rvalue::Admit { values, spot } => Rvalue::Admit {
            values: *values,
            spot: *spot,
        },
        Rvalue::Construct {
            meaning,
            constructor,
            fields,
        } => Rvalue::Construct {
            meaning: *meaning,
            constructor: *constructor,
            fields: mir_scalars(copier, fields)?,
        },
        Rvalue::Tuple(values) => Rvalue::Tuple(mir_scalars(copier, values)?),
        Rvalue::Array(values) => Rvalue::Array(mir_scalars(copier, values)?),
        Rvalue::Repeat { value, length } => Rvalue::Repeat {
            value: *value,
            length: *length,
        },
        Rvalue::Field(value, index) => Rvalue::Field(*value, *index),
        Rvalue::Length(value) => Rvalue::Length(*value),
        Rvalue::Closure {
            body,
            captures,
            meanings,
        } => {
            let captures = mir_scalars(copier, captures)?;
            Rvalue::Closure {
                body: *body,
                captures,
                meanings: copier.types(meanings)?,
            }
        }
        Rvalue::Wrap {
            meaning,
            constructor,
            value,
        } => Rvalue::Wrap {
            meaning: *meaning,
            constructor: *constructor,
            value: *value,
        },
        Rvalue::Cast {
            row,
            from,
            to,
            value,
        } => {
            let mut types = typework::copy_type(from, &copier.meter)?;
            copier.meter.edges(1)?;
            types.0.push(copier.ty(to)?);
            let to = types.0.pop().expect("copied cast target");
            Rvalue::Cast {
                row: *row,
                from: types.0.pop().expect("copied cast source"),
                to,
                value: *value,
            }
        }
        Rvalue::Convert {
            mode,
            predicate,
            value,
        } => {
            let mut predicate =
                typework::copy_predicate(predicate, &copier.meter)?;
            Rvalue::Convert {
                mode: *mode,
                predicate: predicate
                    .0
                    .pop()
                    .expect("copied conversion predicate"),
                value: *value,
            }
        }
        Rvalue::Pack { tag, value } => Rvalue::Pack {
            tag: copier.ty(tag)?,
            value: *value,
        },
        Rvalue::Native { op, args } => Rvalue::Native {
            op: *op,
            args: mir_scalars(copier, args)?,
        },
    })
}
fn mir_terminator(
    copier: &Copier,
    terminator: &Terminator,
) -> Result<Terminator, crate::meter::RunBound> {
    copier.meter.nodes(1)?;
    Ok(match terminator {
        Terminator::Goto(block) => Terminator::Goto(*block),
        Terminator::Switch {
            value,
            cases,
            otherwise,
        } => Terminator::Switch {
            value: *value,
            cases: mir_scalars(copier, cases)?,
            otherwise: *otherwise,
        },
        Terminator::Test {
            predicate,
            value,
            pass,
            fail,
        } => {
            let mut predicate =
                typework::copy_predicate(predicate, &copier.meter)?;
            Terminator::Test {
                predicate: predicate.0.pop().expect("copied test predicate"),
                value: *value,
                pass: *pass,
                fail: *fail,
            }
        }
        Terminator::Call {
            callee,
            args,
            meanings,
            dest,
            target,
        } => {
            let args = mir_scalars(copier, args)?;
            let mut meanings =
                crate::hir::owned::Forest(copier.types(meanings)?);
            let callee = match callee {
                Callee::Body(body) => Callee::Body(*body),
                Callee::Native(op) => Callee::Native(*op),
                Callee::Host(declaration) => Callee::Host(*declaration),
                Callee::Value(value) => Callee::Value(*value),
                Callee::Derived { kind, ty } => Callee::Derived {
                    kind: *kind,
                    ty: copier.ty(ty)?,
                },
                Callee::Dispatch { member, witness } => Callee::Dispatch {
                    member: *member,
                    witness: match witness {
                        crate::mir::Witness::Value(value) => {
                            crate::mir::Witness::Value(*value)
                        }
                        crate::mir::Witness::Meaning(ty) => {
                            crate::mir::Witness::Meaning(copier.ty(ty)?)
                        }
                    },
                },
            };
            Terminator::Call {
                callee,
                args,
                meanings: core::mem::take(&mut meanings.0),
                dest: *dest,
                target: *target,
            }
        }
        Terminator::Return => Terminator::Return,
        Terminator::Unreachable => Terminator::Unreachable,
    })
}

/// Unpublished original join destination. The caller proves lineage/generations
/// and chooses fresh versus reuse before this bounded preparation.
pub struct Prepared {
    program: Option<Program>,
    pub mapping: Vec<Option<usize>>,
    pub fresh: bool,
}
impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some(program) = &mut self.program {
            crate::mir::shape::drain_program(program);
        }
    }
}
impl Prepared {
    #[must_use]
    pub const fn program(&self) -> &Program {
        self.program.as_ref().expect("unpublished prepared program")
    }
    #[must_use]
    pub fn into_parts(mut self) -> (Rc<Program>, Vec<Option<usize>>, bool) {
        (
            Rc::new(
                self.program
                    .take()
                    .expect("prepared program committed once"),
            ),
            core::mem::take(&mut self.mapping),
            self.fresh,
        )
    }
}
const fn skeleton(
    tables: Rc<core::cell::RefCell<crate::hir::Tables>>,
    host_contracts: Option<Rc<dyn crate::hir::HostContracts>>,
) -> Program {
    Program {
        tables,
        host_contracts,
        bodies: Vec::new(),
        receiver_adapters: Vec::new(),
        receiver_contexts: Vec::new(),
        constants: Vec::new(),
        definitions: Vec::new(),
        tests: Vec::new(),
        inits: Vec::new(),
        globals: Vec::new(),
        main: 0,
        input: None,
    }
}

pub fn prepare(
    kept: Option<&Program>,
    incoming: &Program,
    fresh: bool,
    meter: &Rc<crate::meter::RunMeter>,
) -> Result<Prepared, crate::meter::RunError> {
    if !fresh && kept.is_none() {
        return Err(crate::meter::RunError::InvalidReference {
            at: crate::meter::Locator::default(),
        });
    }
    meter.nodes(2)?;
    meter.edges(2)?;
    let contracts = if fresh {
        incoming
            .host_contracts
            .as_ref()
            .map(|contracts| contracts.empty())
    } else {
        kept.and_then(|program| program.host_contracts.as_ref().map(Rc::clone))
    };
    let mut prepared = Prepared {
        program: Some(skeleton(Rc::clone(&incoming.tables), contracts)),
        mapping: Vec::new(),
        fresh,
    };
    let copier = crate::value::copy::Copier {
        meter: Rc::clone(meter),
    };
    if !fresh {
        let kept = kept.expect("validated reuse has a kept program");
        let destination =
            prepared.program.as_mut().expect("scratch destination");
        meter.edges(kept.bodies.len())?;
        for body in &kept.bodies {
            let mut body = mir_body(&copier, body)?;
            destination
                .bodies
                .push(body.0.take().expect("completed kept body copy"));
        }
        meter.nodes(kept.constants.len())?;
        meter.edges(kept.constants.len())?;
        for value in &kept.constants {
            // Every current Value is scalar or a shared owner; no nested Clone.
            destination.constants.push(match value {
                crate::value::Value::Unit
                | crate::value::Value::Resource(_)
                | crate::value::Value::Int(_)
                | crate::value::Value::Big(_)
                | crate::value::Value::F32(_)
                | crate::value::Value::F64(_)
                | crate::value::Value::Text(_)
                | crate::value::Value::Seq(_)
                | crate::value::Value::Tuple(_)
                | crate::value::Value::Record(_)
                | crate::value::Value::Function(_)
                | crate::value::Value::Meaning(_)
                | crate::value::Value::Packed(_) => value.clone(),
            });
        }
        destination.definitions = mir_scalars(&copier, &kept.definitions)?;
        destination.tests = mir_scalars(&copier, &kept.tests)?;
        destination.globals = mir_scalars(&copier, &kept.globals)?;
        destination.inits = mir_scalars(&copier, &kept.inits)?;
        destination.main = kept.main;
        destination.input = kept.input;
        meter.nodes(kept.receiver_adapters.len())?;
        meter.edges(kept.receiver_adapters.len())?;
        destination
            .receiver_adapters
            .extend(kept.receiver_adapters.iter().cloned());
        meter.edges(kept.receiver_contexts.len())?;
        for context in &kept.receiver_contexts {
            destination
                .receiver_contexts
                .push(copy_receiver_context(context.as_ref(), &copier)?);
        }
    }
    prepared.mapping = Joining::new(
        prepared.program.as_mut().expect("scratch destination"),
        incoming,
        Some(Rc::clone(meter)),
    )?
    .join()?;
    meter.nodes(1)?;
    Ok(prepared)
}
fn copy_receiver_context(
    context: Option<&crate::mir::ReceiverContext>,
    copier: &crate::value::copy::Copier,
) -> Result<Option<crate::mir::ReceiverContext>, crate::meter::RunBound> {
    let Some(context) = context else {
        return Ok(None);
    };
    copier.meter.nodes(1)?;
    Ok(Some(crate::mir::ReceiverContext {
        input_contract: context.input_contract,
        input_parameters: mir_scalars(copier, &context.input_parameters)?,
        receiver_meaning: context.receiver_meaning,
        comparison: context.comparison,
        protocol_result: context.protocol_result.clone(),
    }))
}

pub fn merge_with_map(
    merged: &mut Option<Rc<Program>>,
    program: &Program,
) -> (bool, Vec<Option<usize>>) {
    let fresh = merged
        .as_ref()
        .is_none_or(|kept| !Rc::ptr_eq(&kept.tables, &program.tables));
    if fresh {
        super::release_program(merged);
        *merged = Some(Rc::new(skeleton(
            Rc::clone(&program.tables),
            program
                .host_contracts
                .as_ref()
                .map(|contracts| contracts.empty()),
        )));
    }
    let kept = Rc::make_mut(merged.as_mut().expect("a program"));
    let mapping = Joining::new(kept, program, None)
        .and_then(Joining::join)
        .expect("ordinary joining has no proof limit");
    (fresh, mapping)
}

/// Forget the definitions and tests from `definitions` and `tests` on, and
/// the inits of modules that are gone: a withdrawn line's, whose indices the
/// next line may take again.
pub(super) fn forget(program: &mut Program, definitions: usize, tests: usize) {
    // Session rollback truncates rows before Machine::withdraw. Retained
    // callable bodies can still perform new bound reads of the live prefix.
    let tables = program.tables.borrow();
    program.receiver_adapters.retain(|adapter| {
        let Some(row) = tables
            .dispatch
            .get(adapter.member)
            .and_then(|dispatch| dispatch.rows.get(adapter.row))
        else {
            return false;
        };
        if row.receiver_spot != Some(adapter.receiver_spot) {
            return false;
        }
        match (&adapter.target, &row.target) {
            (
                crate::mir::ReceiverTarget::Definition(old),
                crate::hir::Implementation::Definition { index, .. },
            ) => old == index && tables.definitions.get(*index).is_some(),
            (
                crate::mir::ReceiverTarget::Declared(old),
                crate::hir::Implementation::Declared(index),
            ) => old == index && tables.declarations.get(*index).is_some(),
            (
                crate::mir::ReceiverTarget::Derived(old),
                crate::hir::Implementation::Derived { kind, .. },
            ) => old == kind,
            _ => false,
        }
    });
    if let Some(contracts) = program.host_contracts.take() {
        program.host_contracts = Some(contracts.retain_rows(&tables));
    }
    program
        .inits
        .retain(|&(module, _)| tables.modules.get(module).is_some());
    drop(tables);
    program.definitions.truncate(definitions);
    program.globals.truncate(definitions);
    program.tests.truncate(tests);
}
