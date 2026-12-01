//! Lowering a checked unit to its MIR program.
//!
//! The checker recorded every choice, so lowering cannot fail: it panics
//! only on a checker invariant, a crate defect. Every body reachable
//! from the unit's main is lowered once; a definition's body is shared
//! by every reference and every row that targets it.
mod adapters;
pub(crate) mod admission;
mod bodies;
mod builder;
mod calls;
mod cases;
mod columns;
mod constants;
pub(crate) mod dispatch;
mod meanings;
mod outcomes;
mod parts;
mod patterns;
pub(crate) mod resources;
mod thunks;

use crate::{ir, mir, mir::Terminator, value::Value};
use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};
use builder::Builder;
pub(crate) use constants::{host_reader, prelude_operation, runs_reader};
use core::cell::{Cell, Ref};
use patterns::build_function;

type Lowered<T> = Result<T, crate::admission::RunBound>;

/// Lower a checked unit to the program every backend consumes.
///
/// # Panics
/// Panics only if a checker invariant is broken, a crate defect.
#[must_use]
pub fn compile(unit: &ir::Unit) -> mir::Program {
    (|| -> Lowered<mir::Program> {
        let tables = unit.tables();
        let mut lowering =
            Lowering::new(&tables, stored(&tables, false, None)?, None)?;
        let main = lowering.main(&unit.main)?;
        lowering.deliver_written(
            unit.written_members.as_deref().map_or(&[], Vec::as_slice),
        )?;
        let inits = (0..tables.modules.len())
            .map(|module| {
                lowering
                    .lines(&tables.modules[module].lines)
                    .map(|body| (module, body))
            })
            .collect::<Result<Vec<_>, _>>()?;
        lowering.program(unit, inits, main, unit.input)
    })()
    .expect("ordinary compiler has no admission quota")
}

/// What one node of a unit reads that a program made of it alone does
/// not hold, so the compile phase cannot evaluate the node by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unavailable {
    /// A contextual evaluation requested a Host effect; it was not answered.
    Host(usize),
    /// A target needs an intervening conditional environment.
    Conditional(usize),
    /// A local slot or a parameter bound outside the node.
    Local(usize),
    /// A meaning parameter whose witness a caller supplies.
    Witness(usize),
    /// A value definition a destructuring line stores.
    Stored(usize),
}

/// Lower one node of a unit as the main of a program, for the compile
/// phase: no module runs its init, and a value definition a line binds
/// to a name is computed from its body on first read, as a global no
/// line stores is.
///
/// # Errors
/// What the node reads from outside itself, when it reads any.
///
/// # Panics
/// Panics only if a checker invariant is broken, a crate defect.
pub(crate) fn evaluation(
    unit: &ir::Unit,
    node: usize,
) -> Result<mir::Program, Unavailable> {
    ordinary_evaluation(unit, node, &[])
}
fn ordinary_evaluation(
    unit: &ir::Unit,
    node: usize,
    contexts: &[usize],
) -> Result<mir::Program, Unavailable> {
    match lower_evaluation(unit, node, contexts, None) {
        Ok(compiled) => Ok(compiled.program),
        Err(admission::EvaluationError::Unavailable(what)) => Err(what),
        Err(admission::EvaluationError::Limit(_)) => {
            unreachable!("ordinary lowering has no admission limit")
        }
    }
}
fn lower_evaluation(
    unit: &ir::Unit,
    node: usize,
    contexts: &[usize],
    meter: Option<Rc<crate::admission::RunMeter>>,
) -> Result<admission::Compiled, admission::EvaluationError> {
    let tables = unit.tables();
    let mut lowering = Lowering::new(
        &tables,
        stored(&tables, true, meter.as_deref())?,
        meter,
    )?;
    lowering.evaluating = true;
    let main = if contexts.is_empty() {
        lowering.lines(&[node])?
    } else {
        let result = crate::value::resource::Forest(alloc::vec![
            outcomes::context_type(&lowering, node, contexts)?
        ]);
        let result_copy = lowering.copied_type(&result.0[0])?;
        let mut builder = Builder::new(
            &mut lowering,
            node,
            result_copy,
            Vec::new(),
            Vec::new(),
        )?;
        let value = builder.contextual_target(node, contexts, &result.0[0])?;
        builder.place(value, Some(0), node)?;
        builder.terminate(Terminator::Return, node)?;
        builder.finish(None)?
    };
    let mut program = lowering.program(unit, Vec::new(), main, None)?;
    if let Some(what) = lowering.unavailable.get() {
        if lowering.admission_meter.is_some() {
            admission::drain_program(&mut program);
        }
        return Err(admission::EvaluationError::Unavailable(what));
    }
    admission::finish(program, &mut lowering)
        .map_err(admission::EvaluationError::Limit)
}

/// The runtime value of a prepared constant, through the original checked policy.
#[allow(
    clippy::too_many_lines,
    reason = "one worklist rebuild with an arm per constant variant"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
pub(crate) fn constant_value(
    root: &ir::Constant,
    meter: Option<&Rc<crate::admission::RunMeter>>,
) -> Lowered<Value> {
    use crate::{
        admission::RunBound,
        value::{
            resource::{DataCharge, Values},
            Packed, Record,
        },
    };
    enum Job<'a> {
        Read(&'a ir::Constant),
        Finish(&'a ir::Constant, usize),
    }
    let pay = |nodes, edges, work| -> Lowered<()> {
        if let Some(meter) = meter {
            meter.reserve(crate::admission::Charges {
                nodes,
                edges,
                work,
                members: 0,
            })?;
        }
        Ok(())
    };
    pay(0, 1, 1)?;
    let mut pending = alloc::vec![Job::Read(root)];
    let mut done = Values::default();
    while let Some(job) = pending.pop() {
        pay(0, 0, 1)?;
        match job {
            Job::Read(constant) => {
                pay(1, 1, 0)?;
                let value = match constant {
                    ir::Constant::Unit => Value::Unit,
                    ir::Constant::Integer {
                        negative,
                        magnitude,
                    } => {
                        let limbs = magnitude.bit_length().div_ceil(64);
                        pay(
                            0,
                            limbs,
                            u64::try_from(limbs).map_err(|_| RunBound::Work)?,
                        )?;
                        Value::integer(*negative, magnitude.clone())
                    }
                    ir::Constant::F32(bits) => {
                        Value::F32(f32::from_bits(*bits))
                    }
                    ir::Constant::F64(bits) => {
                        Value::F64(f64::from_bits(*bits))
                    }
                    ir::Constant::Text(text) => {
                        pay(
                            0,
                            text.len(),
                            u64::try_from(text.len())
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        Value::text(text)
                    }
                    ir::Constant::Sequence(parts)
                    | ir::Constant::Tuple(parts)
                    | ir::Constant::Record { fields: parts, .. } => {
                        pay(
                            0,
                            parts
                                .len()
                                .checked_add(1)
                                .ok_or(RunBound::Edges)?,
                            u64::try_from(parts.len())
                                .map_err(|_| RunBound::Work)?
                                .checked_add(1)
                                .ok_or(RunBound::Work)?,
                        )?;
                        pending.push(Job::Finish(constant, parts.len()));
                        pending.extend(parts.iter().rev().map(Job::Read));
                        continue;
                    }
                    ir::Constant::Packed { value, .. } => {
                        pay(0, 2, 2)?;
                        pending.push(Job::Finish(constant, 1));
                        pending.push(Job::Read(value));
                        continue;
                    }
                };
                done.0.push(value);
            }
            Job::Finish(constant, count) => {
                pay(
                    0,
                    count,
                    u64::try_from(count).map_err(|_| RunBound::Work)?,
                )?;
                let mut parts = Values(done.0.split_off(done.0.len() - count));
                let value = match constant {
                    ir::Constant::Sequence(_) => {
                        Value::seq(core::mem::take(&mut parts.0))
                    }
                    ir::Constant::Tuple(_) => {
                        Value::Tuple(Rc::new(core::mem::take(&mut parts.0)))
                    }
                    ir::Constant::Record {
                        meaning,
                        constructor,
                        ..
                    } => Value::Record(Rc::new(Record {
                        meaning: *meaning,
                        constructor: *constructor,
                        fields: core::mem::take(&mut parts.0),
                    })),
                    ir::Constant::Packed { source, target, .. } => {
                        let packed = Packed::data_roots_with(
                            Rc::clone(source),
                            Rc::clone(target),
                            &parts.0[0],
                            |value| match meter {
                                None => crate::value::resource::data_only(
                                    value,
                                    &mut |_| Ok(()),
                                ),
                                Some(_) => {
                                    crate::value::resource::bounded_data_only(
                                        value,
                                        &mut |kind, amount| {
                                            let count = usize::try_from(amount)
                                                .map_err(|_| RunBound::Work)?;
                                            match kind {
                                                DataCharge::Visit
                                                | DataCharge::Allocation => {
                                                    pay(count, 0, amount)
                                                }
                                                DataCharge::Edges
                                                | DataCharge::PackedEdge => {
                                                    pay(0, count, amount)
                                                }
                                                DataCharge::Search => {
                                                    pay(0, 0, amount)
                                                }
                                            }
                                        },
                                        false,
                                    )
                                }
                            },
                        )?
                        .expect("a prepared constant is resource-free");
                        Value::Packed(Rc::new(packed))
                    }
                    ir::Constant::Unit
                    | ir::Constant::Integer { .. }
                    | ir::Constant::F32(_)
                    | ir::Constant::F64(_)
                    | ir::Constant::Text(_) => {
                        unreachable!("constant leaf has no finish job")
                    }
                };
                done.0.push(value);
            }
        }
    }
    Ok(done.0.pop().expect("one prepared value"))
}

/// Which definitions a line stores, optionally only destructured bindings.
fn stored(
    tables: &ir::Tables,
    destructured: bool,
    meter: Option<&crate::admission::RunMeter>,
) -> Lowered<Vec<bool>> {
    if let Some(meter) = meter {
        meter.edges(tables.definitions.len())?;
        meter.work(
            u64::try_from(tables.nodes.len())
                .ok()
                .and_then(|n| {
                    n.checked_add(u64::try_from(tables.definitions.len()).ok()?)
                })
                .ok_or(crate::admission::RunBound::Work)?,
        )?;
    }
    let mut stored = alloc::vec![false; tables.definitions.len()];
    for node in &tables.nodes {
        if let ir::Kind::Bind { pattern, .. } | ir::Kind::Lift { pattern, .. } =
            &node.kind
        {
            if !destructured
                || !matches!(pattern.kind, ir::PatternKind::Slot(_))
            {
                mark_stored(tables, pattern, &mut stored, meter)?;
            }
        }
    }
    Ok(stored)
}
fn mark_stored(
    tables: &ir::Tables,
    pattern: &ir::Pattern,
    stored: &mut [bool],
    meter: Option<&crate::admission::RunMeter>,
) -> Lowered<()> {
    use ir::PatternKind as P;
    if let Some(meter) = meter {
        meter.edges(1)?;
    }
    let mut pending = alloc::vec![pattern];
    while let Some(pattern) = pending.pop() {
        if let Some(meter) = meter {
            meter.nodes(1)?;
            meter.work(1)?;
        }
        let count = match &pattern.kind {
            P::Slot(slot) => {
                if let Some(definition) = tables.slots[*slot].definition {
                    stored[definition] = true;
                }
                0
            }
            P::Any | P::Literal { .. } => 0,
            P::Constructor { parts, .. } | P::List(parts) | P::Tuple(parts) => {
                parts.len()
            }
            P::Record { fields, .. } => fields.len(),
            P::Side { payload, .. } => usize::from(payload.is_some()),
            P::Gate { .. } | P::Tag { .. } => 1,
        };
        if let Some(meter) = meter {
            meter.edges(count)?;
            meter.work(u64::try_from(count).unwrap_or(u64::MAX))?;
        }
        match &pattern.kind {
            P::Constructor { parts, .. } | P::List(parts) | P::Tuple(parts) => {
                pending.extend(parts.iter().rev());
            }
            P::Record { fields, .. } => {
                pending.extend(fields.iter().rev().map(|(_, part)| part));
            }
            P::Side {
                payload: Some(payload),
                ..
            }
            | P::Gate { payload, .. }
            | P::Tag { payload, .. } => pending.push(payload),
            _ => {}
        }
    }
    Ok(())
}

/// A body reserved but not yet lowered.
enum Pending {
    Definition(usize, usize),
    Test(usize, usize),
    Global(usize, usize),
}

/// The program under construction.
struct Lowering<'a> {
    tables: &'a Ref<'a, ir::Tables>,
    /// The prelude's namespace, whose declarations are native.
    prelude: Option<usize>,
    bodies: Vec<mir::Body>,
    host_bodies: Vec<Vec<crate::admission::BodyRecord>>,
    admission_shapes: Option<Vec<Option<admission::BodyShape>>>,
    admission_meter: Option<Rc<crate::admission::RunMeter>>,
    constants: Vec<Value>,
    receiver_adapters: Vec<mir::ReceiverAdapter>,
    receiver_contexts: Vec<Option<mir::ReceiverContext>>,
    definitions: Vec<Option<usize>>,
    tests: Vec<Option<usize>>,
    /// The body of each value definition no line stores.
    globals: Vec<Option<usize>>,
    /// Which value definitions a line stores.
    stored: Vec<bool>,
    /// Bodies whose index is reserved but not yet lowered.
    pending: Vec<Pending>,
    /// Each generic local lambda by its slot: its body and the slots it
    /// captures, for the uses that re-create its closure with their
    /// witnesses.
    local_functions: BTreeMap<usize, (usize, Vec<usize>)>,
    /// Lowering one node for the compile phase.
    evaluating: bool,
    /// The first thing the evaluated node reads from outside itself.
    unavailable: Cell<Option<Unavailable>>,
}

impl Drop for Lowering<'_> {
    fn drop(&mut self) {
        if self.admission_meter.is_some() {
            admission::drain_bodies(&mut self.bodies);
            drop(crate::value::resource::Values(core::mem::take(
                &mut self.constants,
            )));
            for records in &mut self.host_bodies {
                admission::drain_records(records);
            }
        }
    }
}

impl<'a> Lowering<'a> {
    fn new(
        tables: &'a Ref<'a, ir::Tables>,
        stored: Vec<bool>,
        meter: Option<Rc<crate::admission::RunMeter>>,
    ) -> Lowered<Self> {
        if let Some(meter) = &meter {
            let edges = tables
                .definitions
                .len()
                .checked_mul(2)
                .and_then(|n| n.checked_add(tables.tests.len()))
                .ok_or(crate::admission::RunBound::Edges)?;
            meter.reserve(crate::admission::Charges {
                nodes: 1,
                edges,
                work: u64::try_from(edges).unwrap_or(u64::MAX),
                members: 0,
            })?;
        }
        Ok(Self {
            prelude: tables.prelude_namespace,
            tables,
            bodies: Vec::new(),
            host_bodies: Vec::new(),
            admission_shapes: meter.as_ref().map(|_| Vec::new()),
            admission_meter: meter,
            constants: Vec::new(),
            receiver_adapters: Vec::new(),
            receiver_contexts: Vec::new(),
            local_functions: BTreeMap::new(),
            definitions: alloc::vec![None; tables.definitions.len()],
            tests: alloc::vec![None; tables.tests.len()],
            globals: alloc::vec![None; tables.definitions.len()],
            stored,
            pending: Vec::new(),
            evaluating: false,
            unavailable: Cell::new(None),
        })
    }

    /// Lower the pending bodies and assemble the program.
    fn program(
        &mut self,
        unit: &ir::Unit,
        inits: Vec<(usize, usize)>,
        main: usize,
        input: Option<usize>,
    ) -> Lowered<mir::Program> {
        Ok({
            if let Some(entry) = input {
                let tables = self.tables;
                self.reach_predicate(&tables.entries[entry].predicate)?;
            }
            loop {
                while let Some(pending) = self.pending.pop() {
                    match pending {
                        Pending::Definition(definition, body) => {
                            self.definition(definition, body)?;
                        }
                        Pending::Test(test, body) => self.test(test, body)?,
                        Pending::Global(definition, body) => {
                            self.global(definition, body)?;
                        }
                    }
                }
                self.complete_receiver_adapters()?;
                if self.pending.is_empty() {
                    break;
                }
            }
            mir::Program {
                host_contracts: Some(Rc::new(
                    crate::admission::Requirements::capture(
                        self.tables,
                        &self.host_bodies,
                        self.admission_meter.as_ref(),
                    )?,
                )),
                tables: Rc::clone(&unit.tables),
                bodies: core::mem::take(&mut self.bodies),
                receiver_adapters: core::mem::take(&mut self.receiver_adapters),
                receiver_contexts: core::mem::take(&mut self.receiver_contexts),
                constants: core::mem::take(&mut self.constants),
                definitions: core::mem::take(&mut self.definitions),
                tests: core::mem::take(&mut self.tests),
                globals: core::mem::take(&mut self.globals),
                inits,
                main,
                input,
            }
        })
    }

    /// Note what an evaluated node reads from outside itself; outside
    /// the compile phase it is a checker invariant broken.
    pub(super) fn unavailable(&self, what: Unavailable) {
        assert!(self.evaluating, "{what:?} is read where it is not bound");
        if self.unavailable.get().is_none() {
            self.unavailable.set(Some(what));
        }
    }

    /// Note a dispatch whose witness the evaluated node does not hold;
    /// a program's main may dispatch on a meaning it leaves free, which
    /// Faults only if it runs.
    pub(super) fn unbound_witness(&self, parameter: usize) {
        if self.evaluating {
            self.unavailable(Unavailable::Witness(parameter));
        }
    }
}

impl Lowering<'_> {
    /// The body lowered for a definition with spots, reserved on first
    /// use; `None` for a value definition, a global.
    fn function_body(&mut self, definition: usize) -> Lowered<Option<usize>> {
        Ok({
            if let Some(body) = self.definitions[definition] {
                return Ok(Some(body));
            }
            let node = self.unwrapped(self.tables.definitions[definition].body);
            if !matches!(
                self.tables.nodes[node].kind,
                ir::Kind::Function { .. }
            ) {
                return Ok(None);
            }
            let body = self.reserve(node);
            self.definitions[definition] = Some(body);
            self.pending.push(Pending::Definition(definition, body));
            Some(body)
        })
    }

    /// The body of a limit test, reserved on first use.
    fn test_body(&mut self, test: usize) -> Lowered<usize> {
        Ok({
            if let Some(body) = self.tests[test] {
                return Ok(body);
            }
            let body = self.reserve(self.tables.tests[test].body);
            self.tests[test] = Some(body);
            self.pending.push(Pending::Test(test, body));
            body
        })
    }

    /// Lower every test a predicate composes, so a backend finds them.
    pub(super) fn reach_predicate(
        &mut self,
        predicate: &ir::Predicate,
    ) -> Lowered<()> {
        let _: () = {
            match predicate {
                ir::Predicate::Nonzero { .. } => (),
                ir::Predicate::Function { parameter, result } => {
                    self.reach_predicate(parameter)?;
                    self.reach_predicate(result)?;
                }
                ir::Predicate::All(parts) | ir::Predicate::Any(parts) => {
                    for part in parts {
                        self.reach_predicate(part)?;
                    }
                }
                ir::Predicate::Not(inner) => self.reach_predicate(inner)?,
                ir::Predicate::Test { index, .. } => {
                    self.test_body(*index)?;
                }
            }
        };
        Ok(())
    }

    fn charge(&self, nodes: usize, edges: usize, work: u64) -> Lowered<()> {
        admission::charge(self.admission_meter.as_ref(), nodes, edges, work)
    }
    fn copied_type(&self, ty: &ir::Type) -> Lowered<ir::Type> {
        match &self.admission_meter {
            Some(meter) => Ok(crate::vm::admission::copy_type(ty, meter)?
                .0
                .pop()
                .expect("one copied type")),
            None => Ok(ty.clone()),
        }
    }
    fn projected_type(
        &self,
        ty: &ir::Type,
        parameters: &[usize],
        arguments: &[ir::Type],
    ) -> Lowered<ir::Type> {
        match &self.admission_meter {
            Some(meter) => Ok(crate::vm::admission::project_type(
                ty,
                parameters,
                arguments,
                &ir::Tables::default(),
                meter,
            )?
            .0
            .pop()
            .expect("one projected type")),
            None => Ok(ty.substituted(parameters, arguments)),
        }
    }
    fn bound_type(
        &self,
        ty: &ir::Type,
        bindings: &[(usize, ir::Type)],
    ) -> Lowered<ir::Type> {
        self.admission_meter.as_ref().map_or_else(
            || Ok(dispatch::substitute(ty, bindings)),
            |meter| crate::vm::admission::bound_type(ty, bindings, meter),
        )
    }
    fn field_type(
        &self,
        ty: &ir::Type,
        meaning: usize,
        constructor: usize,
        field: usize,
    ) -> Lowered<ir::Type> {
        let declared = &self.tables.meanings[meaning];
        let arguments = match ty {
            ir::Type::Meaning { index, arguments } if *index == meaning => {
                arguments.as_slice()
            }
            _ => &[],
        };
        self.projected_type(
            &declared.constructors[constructor].fields[field].ty,
            &declared.parameters,
            arguments,
        )
    }
    fn instantiate(
        &self,
        ty: &ir::Type,
        parameters: &[usize],
        outcome: &ir::Type,
    ) -> Lowered<ir::Type> {
        let ir::Type::Meaning { arguments, .. } = outcome else {
            unreachable!("an original outcome is nominal")
        };
        self.projected_type(ty, parameters, arguments)
    }

    fn predicates_equal(
        &self,
        a: &ir::Predicate,
        b: &ir::Predicate,
    ) -> Lowered<bool> {
        self.admission_meter.as_ref().map_or_else(
            || Ok(a == b),
            |meter| crate::vm::admission::predicates_equal(a, b, meter),
        )
    }

    fn copied_predicate(
        &self,
        predicate: &ir::Predicate,
    ) -> Lowered<ir::Predicate> {
        match &self.admission_meter {
            Some(meter) => {
                Ok(crate::vm::admission::copy_predicate(predicate, meter)?
                    .0
                    .pop()
                    .expect("one copied predicate"))
            }
            None => Ok(predicate.clone()),
        }
    }

    /// A type with every fixed session meaning substituted.
    pub(super) fn fixed(
        &self,
        ty: &ir::Type,
    ) -> Lowered<crate::value::resource::Forest> {
        self.admission_meter.as_ref().map_or_else(
            || {
                Ok(crate::value::resource::Forest(alloc::vec![
                    dispatch::fixed(self.tables, ty)
                ]))
            },
            |meter| {
                crate::vm::admission::project_type(
                    ty,
                    &[],
                    &[],
                    self.tables,
                    meter,
                )
            },
        )
    }
    fn copied_forest(
        &self,
        ty: &ir::Type,
    ) -> Lowered<crate::value::resource::Forest> {
        self.admission_meter.as_ref().map_or_else(
            || Ok(crate::value::resource::Forest(alloc::vec![ty.clone()])),
            |meter| crate::vm::admission::copy_type(ty, meter),
        )
    }

    /// Lower every written row of the members a native or derived
    /// operation may call while it walks a value (`show` of a record
    /// whose field has a written `show`), so the machine finds the
    /// bodies. The labels name the members by the words of the prelude.
    pub(super) fn reach_members(&mut self, labels: &[&str]) -> Lowered<()> {
        let _: () = {
            let rows: Vec<usize> = self
                .tables
                .dispatch
                .iter()
                .filter(|member| labels.contains(&member.label.as_str()))
                .flat_map(|member| member.rows.iter())
                .filter_map(|row| match row.target {
                    ir::Implementation::Definition { index, .. } => Some(index),
                    _ => None,
                })
                .collect();
            for definition in rows {
                if self.function_body(definition)?.is_none() {
                    // A value member, such as `zero`, is read as its global.
                    self.reach_global(definition);
                }
            }
        };
        Ok(())
    }

    /// Earlier stored callables can select these members after this line runs.
    fn deliver_written(&mut self, written: &[usize]) -> Lowered<()> {
        for &definition in written {
            if self.function_body(definition)?.is_none() {
                self.reach_global(definition);
            }
        }
        Ok(())
    }

    /// The members a prelude word walks by tag at run time, if any.
    pub(super) fn walked_members(label: &str) -> &'static [&'static str] {
        match label {
            "show" => &["show"],
            "len" => &["len"],
            "concat" => &["concat"],
            "read" => &["read"],
            "eq" | "count" => &["eq"],
            "cmp" | "sort" => &["cmp"],
            "default" => &["default"],
            "sum" => &["add", "zero"],
            _ => &[],
        }
    }

    /// A body index with a placeholder, filled when it is lowered, so a
    /// recursive reference finds it.
    fn reserve(&mut self, node: usize) -> usize {
        self.bodies.push(mir::Body {
            binding: None,
            node,
            arity: 0,
            captures: 0,
            hidden: Vec::new(),
            locals: Vec::new(),
            blocks: Vec::new(),
        });
        self.bodies.len() - 1
    }

    /// A definition's body is the function below its single-part blocks.
    fn unwrapped(&self, mut node: usize) -> usize {
        while let ir::Kind::Block(parts) = &self.tables.nodes[node].kind {
            let [part] = parts.as_slice() else { break };
            node = *part;
        }
        node
    }

    /// Whether a declaration is the prelude's, hence native.
    fn native(&self, declaration: usize) -> bool {
        Some(self.tables.declarations[declaration].namespace) == self.prelude
    }

    /// A constant's index, shared when an equal one exists; floats are
    /// equal by their bits, so `-0.0` keeps its sign.
    fn constant(&mut self, value: Value) -> Lowered<usize> {
        if let Err(bound) = self.charge(0, 1, 1) {
            drop(crate::value::resource::Values(alloc::vec![value]));
            return Err(bound);
        }
        let mut value = crate::value::resource::Values(alloc::vec![value]);
        for (index, known) in self.constants.iter().enumerate() {
            self.charge(0, 0, 1)?;
            if same(known, &value.0[0], self.admission_meter.as_deref())? {
                return Ok(index);
            }
        }
        self.charge(0, 1, 1)?;
        let index = self.constants.len();
        self.constants
            .push(value.0.pop().expect("one compiler constant"));
        Ok(index)
    }

    /// The number of spots a declaration's type takes.
    /// Original formal places followed by the residual result type.
    fn signature(
        &self,
        mut ty: &ir::Type,
        arity: usize,
    ) -> Lowered<(Vec<ir::Type>, ir::Type)> {
        Ok({
            self.charge(0, arity, u64::try_from(arity).unwrap_or(u64::MAX))?;
            let mut parameters = crate::value::resource::Forest::default();
            for _ in 0..arity {
                let ir::Type::Function { parameter, result } = ty else {
                    unreachable!("an original callable has every formal")
                };
                parameters.0.push(self.copied_type(parameter)?);
                ty = result;
            }
            let result = self.copied_type(ty)?;
            (core::mem::take(&mut parameters.0), result)
        })
    }

    fn arity(ty: &ir::Type) -> usize {
        let mut count = 0;
        let mut ty = ty;
        while let ir::Type::Function { result, .. } = ty {
            count += 1;
            ty = result;
        }
        count
    }
}

// All original constant emitters supply data: literals/form records or ir::Constant.
// Root float bits distinguish literals; nested values retain derived float equality.
fn same(
    a: &Value,
    b: &Value,
    meter: Option<&crate::admission::RunMeter>,
) -> Lowered<bool> {
    let pay = |edges, work| -> Lowered<()> {
        if let Some(meter) = meter {
            meter.edges(edges)?;
            meter.work(work)?;
        }
        Ok(())
    };
    pay(1, 1)?;
    match (a, b) {
        (Value::F32(a), Value::F32(b)) => return Ok(a.to_bits() == b.to_bits()),
        (Value::F64(a), Value::F64(b)) => return Ok(a.to_bits() == b.to_bits()),
        _ => (),
    }
    let mut pending = alloc::vec![(a, b)];
    while let Some((a, b)) = pending.pop() {
        pay(0, 1)?;
        if matches!(
            a,
            Value::Resource(_) | Value::Function(_) | Value::Meaning(_)
        ) || matches!(
            b,
            Value::Resource(_) | Value::Function(_) | Value::Meaning(_)
        ) {
            unreachable!(
                "original compiler constant emitters only supply data"
            );
        }
        let parts = match (a, b) {
            (Value::Unit, Value::Unit) => continue,
            // Nested floats use the derived `Value` equality, so `-0.0`
            // matches `0.0` here.
            (Value::Int(_), Value::Int(_))
            | (Value::F32(_), Value::F32(_))
            | (Value::F64(_), Value::F64(_))
                if a == b =>
            {
                continue
            }
            (Value::Big(a), Value::Big(b)) => {
                pay(
                    0,
                    u64::try_from(
                        a.magnitude
                            .bit_length()
                            .max(b.magnitude.bit_length())
                            .div_ceil(64),
                    )
                    .map_err(|_| crate::admission::RunBound::Work)?,
                )?;
                if a != b {
                    return Ok(false);
                }
                continue;
            }
            (Value::Text(a), Value::Text(b)) => {
                pay(
                    0,
                    u64::try_from(a.len().min(b.len()))
                        .map_err(|_| crate::admission::RunBound::Work)?,
                )?;
                if a != b {
                    return Ok(false);
                }
                continue;
            }
            (Value::Seq(a), Value::Seq(b))
            | (Value::Tuple(a), Value::Tuple(b)) => {
                (a.as_slice(), b.as_slice())
            }
            (Value::Record(a), Value::Record(b))
                if a.meaning == b.meaning && a.constructor == b.constructor =>
            {
                (a.fields.as_slice(), b.fields.as_slice())
            }
            _ => return Ok(false),
        };
        if parts.0.len() != parts.1.len() {
            return Ok(false);
        }
        pay(
            parts.0.len(),
            u64::try_from(parts.0.len())
                .map_err(|_| crate::admission::RunBound::Work)?,
        )?;
        pending.extend(parts.0.iter().zip(parts.1).rev());
    }
    Ok(true)
}

impl Lowering<'_> {
    /// The main body or a module's init body: its lines in order, `_0`
    /// the last value.
    pub(super) fn lines(&mut self, lines: &[usize]) -> Lowered<usize> {
        Ok({
            let node = lines.last().copied().unwrap_or(0);
            let result = lines
                .last()
                .map(|last| self.copied_type(&self.tables.nodes[*last].ty))
                .transpose()?
                .unwrap_or(ir::Type::Unit);
            let mut builder =
                Builder::new(self, node, result, Vec::new(), Vec::new())?;
            builder.sequence(node, lines, Some(0))?;
            builder.terminate(Terminator::Return, node)?;
            builder.finish(None)?
        })
    }

    /// The main body: its lines in order, each expression line's value
    /// kept for the host by a `Line` statement, `_0` the last value.
    /// A main lift's body holds the lines after it, kept alike.
    fn main(&mut self, lines: &[usize]) -> Lowered<usize> {
        Ok({
            let node = lines.last().copied().unwrap_or(0);
            let result = lines
                .last()
                .map(|last| self.copied_type(&self.tables.nodes[*last].ty))
                .transpose()?
                .unwrap_or(ir::Type::Unit);
            let mut builder =
                Builder::new(self, node, result, Vec::new(), Vec::new())?;
            builder.main_lines(node, lines, Some(0))?;
            builder.terminate(Terminator::Return, node)?;
            builder.finish(None)?
        })
    }

    /// A definition's reserved body, from its function node.
    pub(super) fn definition(
        &mut self,
        definition: usize,
        body: usize,
    ) -> Lowered<()> {
        let node = self.unwrapped(self.tables.definitions[definition].body);
        let ir::Kind::Function {
            hidden,
            captures,
            arms,
            ..
        } = &self.tables.nodes[node].kind
        else {
            unreachable!("a reserved body is a function")
        };
        build_function(self, node, hidden, captures, arms, Some(body), None)?;
        Ok(())
    }

    /// Whether a value definition takes witnesses: its scheme keeps
    /// member limits, so each use instantiates it (`03-types.md`
    /// §Generalization) and no one stored value serves every use.
    pub(super) fn generic(&self, definition: usize) -> bool {
        !self.tables.definitions[definition].hidden.is_empty()
    }

    /// The body computing a generic value definition from its use's
    /// witnesses, reserved on first use.
    pub(super) fn generic_body(&mut self, definition: usize) -> Lowered<usize> {
        Ok({
            if let Some(body) = self.globals[definition] {
                return Ok(body);
            }
            let body = self.reserve(self.tables.definitions[definition].body);
            self.globals[definition] = Some(body);
            self.pending.push(Pending::Global(definition, body));
            body
        })
    }

    /// A value definition read as a global: when no line stores it, a
    /// body computing it, reserved on first read.
    pub(super) fn reach_global(&mut self, definition: usize) {
        if self.stored[definition] && self.evaluating {
            self.unavailable(Unavailable::Stored(definition));
        }
        if self.stored[definition] || self.globals[definition].is_some() {
            return;
        }
        let body = self.reserve(self.tables.definitions[definition].body);
        self.globals[definition] = Some(body);
        self.pending.push(Pending::Global(definition, body));
    }

    /// A global's reserved body: the definition's value into `_0`, from
    /// the witnesses of a generic one.
    pub(super) fn global(
        &mut self,
        definition: usize,
        body: usize,
    ) -> Lowered<()> {
        let node = self.tables.definitions[definition].body;
        let result = self.copied_type(&self.tables.nodes[node].ty)?;
        let hidden = self.tables.definitions[definition].hidden.clone();
        let mut builder = Builder::new(self, node, result, hidden, Vec::new())?;
        builder.lower_to(node, Some(0))?;
        builder.terminate(Terminator::Return, node)?;
        builder.finish(Some(body))?;
        Ok(())
    }

    /// A limit test's reserved body: one spot, the self slot.
    pub(super) fn test(&mut self, test: usize, body: usize) -> Lowered<()> {
        let ir::Test {
            parameters,
            body: node,
            self_slot,
            ..
        } = &self.tables.tests[test];
        let (node, self_slot) = (*node, *self_slot);
        let hidden = parameters.clone();
        let result = self.copied_type(&self.tables.nodes[node].ty)?;
        let self_ty = self.copied_type(&self.tables.slots[self_slot].ty)?;
        let mut builder = Builder::new(self, node, result, hidden, Vec::new())?;
        builder.spot(Some(self_slot), self_ty)?;
        builder.lower_to(node, Some(0))?;
        builder.terminate(Terminator::Return, node)?;
        builder.finish(Some(body))?;
        Ok(())
    }
}

/// Actual marked scopes around an adapter, outermost first.
pub(crate) fn marked_contexts(
    tables: &ir::Tables,
    node: usize,
) -> Result<Vec<usize>, Unavailable> {
    let nearest = tables.nodes.iter().enumerate().find_map(|(index, n)| {
        let ir::Kind::Marked { left, stage, .. } = n.kind else {
            return None;
        };
        (node != left && outcomes::supplied_target(tables, stage, node, left))
            .then_some(index)
    });
    let Some(nearest) = nearest else {
        return Ok(Vec::new());
    };
    let mut contexts = alloc::vec![nearest];
    let mut inner = nearest;
    loop {
        let parents: Vec<_> = tables
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, n)| {
                if contexts.contains(&index) {
                    return None;
                }
                let ir::Kind::Marked { stage, .. } = n.kind else {
                    return None;
                };
                executable_contains(tables, stage, inner)
                    .map(|conditional| (index, conditional))
            })
            .collect();
        let parent = parents.iter().find(|(p, _)| {
            let ir::Kind::Marked { stage, .. } = tables.nodes[*p].kind else {
                unreachable!("marked parent")
            };
            !parents.iter().any(|(other, _)| {
                p != other
                    && executable_contains(tables, stage, *other).is_some()
            })
        });
        let Some(&(parent, conditional)) = parent else {
            break;
        };
        if conditional {
            return Err(Unavailable::Conditional(parent));
        }
        contexts.push(parent);
        inner = parent;
    }
    contexts.reverse();
    Ok(contexts)
}

fn executable_contains(
    tables: &ir::Tables,
    start: usize,
    target: usize,
) -> Option<bool> {
    let mut pending = alloc::vec![(start, false)];
    let mut seen = alloc::collections::BTreeSet::new();
    while let Some((node, conditional)) = pending.pop() {
        if node == target {
            return Some(conditional);
        }
        if !seen.insert((node, conditional)) {
            continue;
        }
        let mut edges = Vec::new();
        match &tables.nodes[node].kind {
            ir::Kind::Call {
                callee,
                supplies,
                defaults,
                ..
            } => {
                edges.push(*callee);
                edges.extend(supplies.iter().map(|s| s.value));
                edges.extend(defaults.iter().map(|(_, n)| *n));
            }
            ir::Kind::Cast {
                value, operation, ..
            } => {
                edges.push(*value);
                edges.extend(operation.iter().copied());
            }
            ir::Kind::Timing { value, .. }
            | ir::Kind::Ordering { value, .. }
            | ir::Kind::Field { value, .. }
            | ir::Kind::Repeat { value, .. }
            | ir::Kind::Bind { value, .. }
            | ir::Kind::Pack { value, .. }
            | ir::Kind::Enter { value, .. } => edges.push(*value),
            ir::Kind::Tuple(parts)
            | ir::Kind::Array(parts)
            | ir::Kind::Block(parts)
            | ir::Kind::Construct { fields: parts, .. } => edges.extend(parts),
            ir::Kind::If {
                condition,
                then_body,
                else_body,
            } => {
                edges.push(*condition);
                pending.extend([(*then_body, true), (*else_body, true)]);
            }
            ir::Kind::With { key, value, body } => {
                edges.extend([*key, *value, *body]);
            }
            ir::Kind::Lift { value, body, .. } => {
                edges.push(*value);
                pending.push((*body, true));
            }
            ir::Kind::Pipe { left, stage }
            | ir::Kind::Marked { left, stage, .. } => {
                edges.extend([*left, *stage]);
            }
            ir::Kind::Or { left, right, .. }
            | ir::Kind::And { left, right, .. } => {
                edges.push(*left);
                pending.push((*right, true));
            }
            // A separately called body is not an enclosing execution environment.
            ir::Kind::Function { .. }
            | ir::Kind::Definition { .. }
            | ir::Kind::Local { .. }
            | ir::Kind::Capture { .. }
            | ir::Kind::Declared(_)
            | ir::Kind::Derived { .. }
            | ir::Kind::Constructor { .. }
            | ir::Kind::Dispatch { .. }
            | ir::Kind::Literal { .. }
            | ir::Kind::Convert { .. } => (),
        }
        pending.extend(edges.into_iter().map(|n| (n, conditional)));
    }
    None
}

pub(crate) fn contextual_evaluation(
    unit: &ir::Unit,
    node: usize,
    contexts: &[usize],
) -> Result<mir::Program, Unavailable> {
    ordinary_evaluation(unit, node, contexts)
}
