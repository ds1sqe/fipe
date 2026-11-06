//! The bodies of every program a machine ran, in one program.
//!
//! Each session line is its own program, and a function value names its
//! body by index, so a value one line stored must find its body when a
//! later line calls it. The machine keeps one program of its own: each
//! run's bodies join it, renumbered, and a body an earlier run already
//! brought, a definition's, a test's or a global's, is not brought
//! again. A body's index there never changes while the tables are the
//! same.
use crate::admission::{Locator, RunBound, RunError, RunMeter};
use crate::mir::{
    Body, Callee, Operand, Program, Rvalue, Statement, Terminator,
};
use alloc::{rc::Rc, vec, vec::Vec};

struct BodyCopy(Option<Body>);
impl Drop for BodyCopy {
    fn drop(&mut self) {
        if let Some(body) = &mut self.0 {
            crate::compile::admission::drain_bodies(core::slice::from_mut(
                body,
            ));
        }
    }
}

impl crate::admission::producer::Copier {
    fn mir_scalars<T: Copy>(
        &self,
        values: &[T],
    ) -> Result<Vec<T>, crate::admission::RunBound> {
        self.meter.edges(values.len())?;
        Ok(values.to_vec())
    }
    fn mir_body(
        &self,
        body: &Body,
    ) -> Result<BodyCopy, crate::admission::RunBound> {
        self.meter.nodes(1)?;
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
        copied.hidden = self.mir_scalars(&body.hidden)?;
        if let Some(binding) = &body.binding {
            self.meter.nodes(1)?;
            copied.binding = Some(crate::mir::OpenBinding {
                callee_capture: binding.callee_capture,
                open: self.mir_scalars(&binding.open)?,
            });
        }
        self.meter.edges(body.locals.len())?;
        for local in &body.locals {
            self.meter.nodes(1)?;
            copied.locals.push(crate::mir::Local {
                ty: self.ty(&local.ty)?,
                slot: local.slot,
            });
        }
        self.meter.edges(body.blocks.len())?;
        for block in &body.blocks {
            self.meter.nodes(1)?;
            copied.blocks.push(crate::mir::Block {
                statements: Vec::new(),
                terminator: Terminator::Unreachable,
                nodes: self.mir_scalars(&block.nodes)?,
            });
            let copied = copied.blocks.last_mut().expect("owned block copy");
            self.meter.edges(block.statements.len())?;
            for statement in &block.statements {
                self.meter.nodes(1)?;
                copied.statements.push(match statement {
                    Statement::Assign(local, value) => {
                        Statement::Assign(*local, self.mir_rvalue(value)?)
                    }
                    Statement::Charge(nodes) => {
                        Statement::Charge(self.mir_scalars(nodes)?)
                    }
                    Statement::Store { definition, value } => {
                        Statement::Store {
                            definition: *definition,
                            value: *value,
                        }
                    }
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
            copied.terminator = self.mir_terminator(&block.terminator)?;
        }
        Ok(owned)
    }
    fn mir_rvalue(
        &self,
        value: &Rvalue,
    ) -> Result<Rvalue, crate::admission::RunBound> {
        self.meter.nodes(1)?;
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
                fields: self.mir_scalars(fields)?,
            },
            Rvalue::Tuple(values) => Rvalue::Tuple(self.mir_scalars(values)?),
            Rvalue::Array(values) => Rvalue::Array(self.mir_scalars(values)?),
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
                let captures = self.mir_scalars(captures)?;
                Rvalue::Closure {
                    body: *body,
                    captures,
                    meanings: self.types(meanings)?,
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
                let mut types = crate::vm::admission::copy_type(
                    from,
                    Rc::clone(&self.meter),
                )?;
                self.meter.edges(1)?;
                types.0.push(self.ty(to)?);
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
                let mut predicate = crate::vm::admission::copy_predicate(
                    predicate,
                    Rc::clone(&self.meter),
                )?;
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
                tag: self.ty(tag)?,
                value: *value,
            },
            Rvalue::Native { op, args } => Rvalue::Native {
                op: *op,
                args: self.mir_scalars(args)?,
            },
        })
    }
    fn mir_terminator(
        &self,
        terminator: &Terminator,
    ) -> Result<Terminator, crate::admission::RunBound> {
        self.meter.nodes(1)?;
        Ok(match terminator {
            Terminator::Goto(block) => Terminator::Goto(*block),
            Terminator::Switch {
                value,
                cases,
                otherwise,
            } => Terminator::Switch {
                value: *value,
                cases: self.mir_scalars(cases)?,
                otherwise: *otherwise,
            },
            Terminator::Test {
                predicate,
                value,
                pass,
                fail,
            } => {
                let mut predicate = crate::vm::admission::copy_predicate(
                    predicate,
                    Rc::clone(&self.meter),
                )?;
                Terminator::Test {
                    predicate: predicate
                        .0
                        .pop()
                        .expect("copied test predicate"),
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
                let args = self.mir_scalars(args)?;
                let mut meanings =
                    crate::value::resource::Forest(self.types(meanings)?);
                let callee = match callee {
                    Callee::Body(body) => Callee::Body(*body),
                    Callee::Native(op) => Callee::Native(*op),
                    Callee::Host(declaration) => Callee::Host(*declaration),
                    Callee::Value(value) => Callee::Value(*value),
                    Callee::Derived { kind, ty } => Callee::Derived {
                        kind: *kind,
                        ty: self.ty(ty)?,
                    },
                    Callee::Dispatch { member, witness } => Callee::Dispatch {
                        member: *member,
                        witness: match witness {
                            crate::mir::Witness::Value(value) => {
                                crate::mir::Witness::Value(*value)
                            }
                            crate::mir::Witness::Meaning(ty) => {
                                crate::mir::Witness::Meaning(self.ty(ty)?)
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
}

/// Unpublished original join destination. The caller proves lineage/generations
/// and chooses fresh versus reuse before this bounded preparation.
pub(super) struct Prepared {
    program: Option<Program>,
    pub(super) mapping: Vec<Option<usize>>,
    pub(super) fresh: bool,
}
impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some(program) = &mut self.program {
            crate::compile::admission::drain_program(program);
        }
    }
}
impl Prepared {
    pub(super) const fn program(&self) -> &Program {
        self.program.as_ref().expect("unpublished prepared program")
    }
    pub(super) fn into_parts(
        mut self,
    ) -> (Rc<Program>, Vec<Option<usize>>, bool) {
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
    tables: Rc<core::cell::RefCell<crate::ir::Tables>>,
    host_contracts: Option<Rc<crate::admission::Requirements>>,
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
    }
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the parameters are shared with callers in src/vm/admission.rs, which this change does not edit"
)]
pub(super) fn prepare(
    kept: Option<&Program>,
    incoming: &Program,
    fresh: bool,
    meter: Rc<crate::admission::RunMeter>,
) -> Result<Prepared, crate::admission::RunError> {
    if !fresh && kept.is_none() {
        return Err(crate::admission::RunError::InvalidReference {
            at: crate::admission::Locator::default(),
        });
    }
    meter.nodes(2)?;
    meter.edges(2)?;
    let contracts = if fresh {
        Some(crate::admission::Requirements::empty())
    } else {
        kept.and_then(|program| program.host_contracts.as_ref().map(Rc::clone))
    };
    let mut prepared = Prepared {
        program: Some(skeleton(Rc::clone(&incoming.tables), contracts)),
        mapping: Vec::new(),
        fresh,
    };
    let copier = crate::admission::producer::Copier {
        meter: Rc::clone(&meter),
    };
    if !fresh {
        let kept = kept.expect("validated reuse has a kept program");
        let destination =
            prepared.program.as_mut().expect("scratch destination");
        meter.edges(kept.bodies.len())?;
        for body in &kept.bodies {
            let mut body = copier.mir_body(body)?;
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
        destination.definitions = copier.mir_scalars(&kept.definitions)?;
        destination.tests = copier.mir_scalars(&kept.tests)?;
        destination.globals = copier.mir_scalars(&kept.globals)?;
        destination.inits = copier.mir_scalars(&kept.inits)?;
        destination.main = kept.main;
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
        Some(Rc::clone(&meter)),
    )?
    .join()?;
    meter.nodes(1)?;
    Ok(prepared)
}
fn copy_receiver_context(
    context: Option<&crate::mir::ReceiverContext>,
    copier: &crate::admission::producer::Copier,
) -> Result<Option<crate::mir::ReceiverContext>, crate::admission::RunBound> {
    let Some(context) = context else {
        return Ok(None);
    };
    copier.meter.nodes(1)?;
    Ok(Some(crate::mir::ReceiverContext {
        input_contract: context.input_contract,
        input_parameters: copier.mir_scalars(&context.input_parameters)?,
        receiver_meaning: context.receiver_meaning,
        comparison: context.comparison,
        protocol_result: context.protocol_result.clone(),
    }))
}

pub(super) fn merge_with_map(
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
            Some(crate::admission::Requirements::empty()),
        )));
    }
    let kept = Rc::make_mut(merged.as_mut().expect("a program"));
    let mapping = Joining::new(kept, program, None)
        .and_then(Joining::join)
        .expect("ordinary joining has no proof limit");
    (fresh, mapping)
}

/// Forget the definitions and tests from `definitions` and `tests` on:
/// a withdrawn line's, whose indices the next line may take again.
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
                crate::ir::Implementation::Definition { index, .. },
            ) => old == index && tables.definitions.get(*index).is_some(),
            (
                crate::mir::ReceiverTarget::Declared(old),
                crate::ir::Implementation::Declared(index),
            ) => old == index && tables.declarations.get(*index).is_some(),
            (
                crate::mir::ReceiverTarget::Derived(old),
                crate::ir::Implementation::Derived { kind, .. },
            ) => old == kind,
            _ => false,
        }
    });
    if let Some(contracts) = &mut program.host_contracts {
        Rc::make_mut(contracts).retain_rows(&tables);
    }
    drop(tables);
    program.definitions.truncate(definitions);
    program.globals.truncate(definitions);
    program.tests.truncate(tests);
}

struct Joining<'a> {
    kept: &'a mut Program,
    program: &'a Program,
    /// Each body of `program` by its index in `kept`, once known.
    bodies: Vec<Option<usize>>,
    /// Each constant of `program` by its index in `kept`, once used.
    constants: Vec<Option<usize>>,
    meter: Option<Rc<RunMeter>>,
}

impl<'a> Joining<'a> {
    fn new(
        kept: &'a mut Program,
        program: &'a Program,
        meter: Option<Rc<RunMeter>>,
    ) -> Result<Self, RunError> {
        if let Some(meter) = &meter {
            meter.nodes(1)?;
            let added = program
                .definitions
                .len()
                .saturating_sub(kept.definitions.len())
                .checked_add(
                    program
                        .definitions
                        .len()
                        .saturating_sub(kept.globals.len()),
                )
                .and_then(|count| {
                    count.checked_add(
                        program.tests.len().saturating_sub(kept.tests.len()),
                    )
                })
                .and_then(|count| count.checked_add(program.bodies.len()))
                .and_then(|count| count.checked_add(program.constants.len()))
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            meter.edges(added)?;
        }
        let size = program.definitions.len();
        if kept.definitions.len() < size {
            kept.definitions.resize(size, None);
            kept.globals.resize(size, None);
        }
        if kept.tests.len() < program.tests.len() {
            kept.tests.resize(program.tests.len(), None);
        }
        Ok(Self {
            kept,
            program,
            bodies: vec![None; program.bodies.len()],
            constants: vec![None; program.constants.len()],
            meter,
        })
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one metered join whose phases share the body order"
    )]
    fn join(mut self) -> Result<Vec<Option<usize>>, RunError> {
        let program = self.program;
        // A body the kept program holds already is the same body: the
        // tables are shared and a definition never changes.
        let known = |kept: &[Option<usize>],
                     own: &[Option<usize>]|
         -> Result<Vec<_>, RunError> {
            if let Some(meter) = &self.meter {
                meter.work(
                    u64::try_from(own.len().min(kept.len()))
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                meter.edges(own.len().min(kept.len()))?;
            }
            Ok(own
                .iter()
                .zip(kept)
                .filter_map(|(own, kept)| Some(((*own)?, (*kept)?)))
                .collect())
        };
        for (own, kept) in known(&self.kept.definitions, &program.definitions)?
            .into_iter()
            .chain(known(&self.kept.tests, &program.tests)?)
            .chain(known(&self.kept.globals, &program.globals)?)
        {
            if self.meter.is_some()
                && (own >= self.bodies.len() || kept >= self.kept.bodies.len())
            {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            self.bodies[own] = Some(kept);
        }
        let mut order = Vec::new();
        if let Some(meter) = &self.meter {
            let roots = program
                .definitions
                .len()
                .checked_add(program.tests.len())
                .and_then(|count| count.checked_add(program.globals.len()))
                .and_then(|count| count.checked_add(program.inits.len()))
                .and_then(|count| {
                    count.checked_add(program.receiver_adapters.len())
                })
                .and_then(|count| count.checked_add(1))
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            meter.edges(roots)?;
        }
        let roots = program
            .definitions
            .iter()
            .chain(&program.tests)
            .chain(&program.globals)
            .filter_map(|body| *body)
            .chain(program.inits.iter().map(|(_, body)| *body))
            .chain(program.receiver_adapters.iter().map(|adapter| adapter.body))
            .chain([program.main]);
        let mut pending: Vec<usize> = roots.collect();
        while !pending.is_empty() {
            if let Some(meter) = &self.meter {
                meter.work(1)?;
            }
            let body = pending.pop().expect("pending reachable body");
            if self.meter.is_some() && body >= self.bodies.len() {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            if self.bodies[body].is_some() {
                continue;
            }
            if let Some(meter) = &self.meter {
                meter.edges(2)?;
            }
            self.bodies[body] = Some(
                self.kept.bodies.len().checked_add(order.len()).ok_or_else(
                    || RunError::InvalidReference {
                        at: Locator::default(),
                    },
                )?,
            );
            order.push(body);
            each_body(&program.bodies[body], self.meter.as_ref(), |next| {
                if let Some(meter) = &self.meter {
                    meter.edges(1)?;
                }
                pending.push(next);
                Ok(())
            })?;
        }
        if let Some(meter) = &self.meter {
            meter.edges(order.len())?;
        }
        for body in order {
            let renumbered = self.renumbered(&program.bodies[body])?;
            self.kept.bodies.push(renumbered);
        }
        let at = |body: usize, bodies: &[Option<usize>]| {
            bodies[body].expect("every root is joined")
        };
        if let Some(meter) = &self.meter {
            for own in [&program.definitions, &program.tests, &program.globals]
            {
                meter.work(
                    u64::try_from(own.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
            }
        }
        for (map, own) in [
            (&mut self.kept.definitions, &program.definitions),
            (&mut self.kept.tests, &program.tests),
            (&mut self.kept.globals, &program.globals),
        ] {
            for (kept, own) in map.iter_mut().zip(own) {
                if kept.is_none() {
                    *kept = own.map(|body| at(body, &self.bodies));
                }
            }
        }
        if let Some(meter) = &self.meter {
            if self.kept.receiver_contexts.len() > self.kept.bodies.len()
                || program.receiver_contexts.len() > self.bodies.len()
            {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            meter.edges(
                self.kept.bodies.len() - self.kept.receiver_contexts.len(),
            )?;
            meter.work(
                u64::try_from(program.receiver_contexts.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        self.kept
            .receiver_contexts
            .resize(self.kept.bodies.len(), None);
        for (own, context) in program.receiver_contexts.iter().enumerate() {
            if let Some(kept) = self.bodies[own] {
                if let Some(context) = context {
                    self.kept.receiver_contexts[kept] = match &self.meter {
                        Some(meter) => {
                            if let Some(old) =
                                &self.kept.receiver_contexts[kept]
                            {
                                meter.work(
                                    u64::try_from(old.input_parameters.len())
                                        .map_err(|_| {
                                        meter.refuse(RunBound::Work)
                                    })?,
                                )?;
                            }
                            copy_receiver_context(
                                Some(context),
                                &crate::admission::producer::Copier {
                                    meter: Rc::clone(meter),
                                },
                            )?
                        }
                        None => Some(context.clone()),
                    };
                }
            }
        }
        if let Some(meter) = &self.meter {
            meter.work(
                u64::try_from(program.receiver_adapters.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        for adapter in &program.receiver_adapters {
            if let Some(meter) = &self.meter {
                meter.work(
                    u64::try_from(self.kept.receiver_adapters.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
            }
            let mut adapter = adapter.clone();
            adapter.body = at(adapter.body, &self.bodies);
            if !self.kept.receiver_adapters.iter().any(|kept| {
                kept.member == adapter.member
                    && kept.row == adapter.row
                    && kept.target == adapter.target
                    && kept.receiver_spot == adapter.receiver_spot
            }) {
                if let Some(meter) = &self.meter {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                }
                self.kept.receiver_adapters.push(adapter);
            }
        }
        self.kept.host_contracts = match &self.meter {
            Some(meter) => crate::admission::Requirements::joined_bounded(
                self.kept.host_contracts.as_deref(),
                program.host_contracts.as_deref(),
                &self.bodies,
                self.kept.bodies.len(),
                &self.kept.tables.borrow(),
                Rc::clone(meter),
            )?,
            None => crate::admission::Requirements::joined(
                self.kept.host_contracts.as_deref(),
                program.host_contracts.as_deref(),
                &self.bodies,
                self.kept.bodies.len(),
                &self.kept.tables.borrow(),
            ),
        };
        if let Some(meter) = &self.meter {
            meter.work(
                u64::try_from(self.kept.inits.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            meter.edges(program.inits.len())?;
        }
        self.kept.inits = program
            .inits
            .iter()
            .map(|(module, body)| (*module, at(*body, &self.bodies)))
            .collect();
        self.kept.main = at(program.main, &self.bodies);
        Ok(self.bodies)
    }

    /// A body of `program` with its body and constant indices in `kept`.
    fn renumbered(&mut self, body: &Body) -> Result<Body, RunError> {
        let mut owned = match &self.meter {
            Some(meter) => crate::admission::producer::Copier {
                meter: Rc::clone(meter),
            }
            .mir_body(body)?,
            None => BodyCopy(Some(body.clone())),
        };
        let body = owned.0.as_mut().expect("owned renumbered body");
        if let Some(meter) = &self.meter {
            meter.work(
                u64::try_from(body.blocks.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        for block in &mut body.blocks {
            if let Some(meter) = &self.meter {
                meter.work(
                    u64::try_from(block.statements.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                meter.work(1)?;
            }
            for statement in &mut block.statements {
                match statement {
                    Statement::Assign(_, rvalue) => self.rvalue(rvalue)?,
                    Statement::Store { value, .. }
                    | Statement::Enter { value, .. }
                    | Statement::Push { value, .. }
                    | Statement::Line(value) => self.operand(value)?,
                    Statement::Charge(_) | Statement::Pop => {}
                }
            }
            match &mut block.terminator {
                Terminator::Switch { value, .. }
                | Terminator::Test { value, .. } => self.operand(value)?,
                Terminator::Call { callee, args, .. } => {
                    match callee {
                        Callee::Body(index) => *index = self.body(*index)?,
                        Callee::Value(value)
                        | Callee::Dispatch {
                            witness: crate::mir::Witness::Value(value),
                            ..
                        } => self.operand(value)?,
                        Callee::Native(_)
                        | Callee::Host(_)
                        | Callee::Derived { .. }
                        | Callee::Dispatch { .. } => {}
                    }
                    if let Some(meter) = &self.meter {
                        meter.work(
                            u64::try_from(args.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                    }
                    for arg in args.iter_mut() {
                        self.operand(arg)?;
                    }
                }
                Terminator::Goto(_)
                | Terminator::Return
                | Terminator::Unreachable => {}
            }
        }
        Ok(owned.0.take().expect("completed renumbered body"))
    }

    fn rvalue(&mut self, rvalue: &mut Rvalue) -> Result<(), RunError> {
        match rvalue {
            Rvalue::Admit { values, .. } => {
                for value in values {
                    self.operand(value)?;
                }
            }
            Rvalue::Use(value)
            | Rvalue::Repeat { value, .. }
            | Rvalue::Field(value, _)
            | Rvalue::Length(value)
            | Rvalue::Wrap { value, .. }
            | Rvalue::Cast { value, .. }
            | Rvalue::Convert { value, .. }
            | Rvalue::Pack { value, .. } => self.operand(value)?,
            Rvalue::Construct { fields: values, .. }
            | Rvalue::Tuple(values)
            | Rvalue::Array(values)
            | Rvalue::Native { args: values, .. } => {
                if let Some(meter) = &self.meter {
                    meter.work(
                        u64::try_from(values.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                }
                for value in values.iter_mut() {
                    self.operand(value)?;
                }
            }
            Rvalue::Closure { body, captures, .. } => {
                *body = self.body(*body)?;
                if let Some(meter) = &self.meter {
                    meter.work(
                        u64::try_from(captures.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                }
                for value in captures.iter_mut() {
                    self.operand(value)?;
                }
            }
        }
        Ok(())
    }

    fn operand(&mut self, operand: &mut Operand) -> Result<(), RunError> {
        if let Operand::Const(index) = operand {
            let own = *index;
            if self.meter.is_some()
                && (own >= self.constants.len()
                    || own >= self.program.constants.len())
            {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            *index = if let Some(kept) = self.constants[own] {
                kept
            } else {
                if let Some(meter) = &self.meter {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                }
                self.kept
                    .constants
                    .push(self.program.constants[own].clone());
                let kept = self.kept.constants.len() - 1;
                self.constants[own] = Some(kept);
                kept
            };
        }
        Ok(())
    }

    fn body(&self, index: usize) -> Result<usize, RunError> {
        if self.meter.is_some() {
            return self.bodies.get(index).copied().flatten().ok_or_else(
                || RunError::InvalidReference {
                    at: Locator::default(),
                },
            );
        }
        Ok(self.bodies[index].expect("a reachable body is joined"))
    }
}

/// Every body a body names: a closure's and a direct call's.
fn each_body(
    body: &Body,
    meter: Option<&Rc<RunMeter>>,
    mut found: impl FnMut(usize) -> Result<(), RunError>,
) -> Result<(), RunError> {
    if let Some(meter) = meter {
        meter.work(
            u64::try_from(body.blocks.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
    }
    for block in &body.blocks {
        if let Some(meter) = meter {
            meter.work(
                u64::try_from(block.statements.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            meter.work(1)?;
        }
        for statement in &block.statements {
            if let Statement::Assign(_, Rvalue::Closure { body, .. }) =
                statement
            {
                found(*body)?;
            }
        }
        if let Terminator::Call {
            callee: Callee::Body(body),
            ..
        } = &block.terminator
        {
            found(*body)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admission::{Limits, ProducerLimits, RunLimits};

    #[test]
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn prepared_join_reuses_original_mapping_without_mutating_kept_program() {
        let mut source = crate::admission::producer::CheckedSession::new(
            crate::decl::Declarations::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let crate::embed::Outcome::Done(Ok(first)) = source
            .line("type Box<T> { value: T }\nfirst = x => Box x\nfirst 7")
        else {
            panic!("original first source");
        };
        assert!(first.diagnostics().is_empty(), "{:?}", first.diagnostics());
        let first = first.into_executable().unwrap();
        let kept = prepare(
            None,
            &first.0.program,
            true,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let crate::embed::Outcome::Done(Ok(second)) =
            source.line("second = x => first x\n(second \"s\", first 8)")
        else {
            panic!("original later source");
        };
        assert!(
            second.diagnostics().is_empty(),
            "{:?}",
            second.diagnostics()
        );
        let second = second.into_executable().unwrap();
        assert!(Rc::ptr_eq(&first.0.owner, &second.0.owner));
        assert!(!Rc::ptr_eq(&first.0.catalog, &second.0.catalog));
        let body_storage = kept.program().bodies.as_ptr();
        let constants_storage = kept.program().constants.as_ptr();
        let tables = Rc::as_ptr(&kept.program().tables);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let joined = prepare(
            Some(kept.program()),
            &second.0.program,
            false,
            Rc::clone(&meter),
        )
        .unwrap();
        assert!(!joined.fresh);
        let mut ordinary = kept.program().clone();
        ordinary.tables = Rc::clone(&second.0.program.tables);
        let mut ordinary = Some(Rc::new(ordinary));
        let (fresh, mapping) = merge_with_map(&mut ordinary, &second.0.program);
        assert!(!fresh);
        assert_eq!(joined.mapping, mapping);
        let ordinary_program = ordinary.as_ref().unwrap();
        assert_eq!(joined.program().bodies, ordinary_program.bodies);
        assert_eq!(joined.program().constants, ordinary_program.constants);
        assert_eq!(joined.program().definitions, ordinary_program.definitions);
        assert_eq!(joined.program().tests, ordinary_program.tests);
        assert_eq!(joined.program().globals, ordinary_program.globals);
        assert_eq!(joined.program().inits, ordinary_program.inits);
        assert_eq!(joined.program().main, ordinary_program.main);
        assert_eq!(
            joined.program().receiver_adapters,
            ordinary_program.receiver_adapters
        );
        assert_eq!(
            joined.program().receiver_contexts,
            ordinary_program.receiver_contexts
        );
        assert!(joined.mapping.iter().enumerate().any(|(own, target)| target.is_some_and(|target| target != own)),
            "actual nonidentity physical body mapping");
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        prepare(
            Some(kept.program()),
            &second.0.program,
            false,
            Rc::new(RunMeter::new(exact)),
        )
        .unwrap();
        for (bound, amount) in [
            (RunBound::Nodes, used.nodes as u64),
            (RunBound::Edges, used.edges as u64),
            (RunBound::Work, used.work),
        ] {
            assert!(amount > 0);
            for remaining in [0, amount - 1] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = usize::try_from(remaining).unwrap();
                    }
                    RunBound::Edges => {
                        limits.edges = usize::try_from(remaining).unwrap();
                    }
                    RunBound::Work => limits.work = remaining,
                    RunBound::Members => unreachable!(),
                }
                assert!(
                    matches!(prepare(Some(kept.program()), &second.0.program, false,
                    Rc::new(RunMeter::new(limits))),
                    Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
                );
                assert_eq!(kept.program().bodies.as_ptr(), body_storage);
                assert_eq!(
                    kept.program().constants.as_ptr(),
                    constants_storage
                );
                assert_eq!(Rc::as_ptr(&kept.program().tables), tables);
            }
        }
        let expected_main = joined.program().main;
        let expected_bodies = joined.program().bodies.len();
        let (committed, committed_mapping, fresh) = joined.into_parts();
        assert!(!fresh);
        assert_eq!(committed.main, expected_main);
        assert_eq!(committed.bodies.len(), expected_bodies);
        assert_eq!(committed_mapping, mapping);
        let mut committed = Some(committed);
        super::super::release_program(&mut committed);
        super::super::release_program(&mut ordinary);
    }
}
