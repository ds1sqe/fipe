//! Private creation-site metadata, produced alongside the original compiler MIR.
use super::{builder::Builder, Lowering};
use crate::admission::{RunBound, RunMeter};
use crate::{ir, mir, value::resource::Forest};
use alloc::{boxed::Box, rc::Rc, vec::Vec};

pub(super) fn charge(
    meter: Option<&Rc<RunMeter>>,
    nodes: usize,
    edges: usize,
    work: u64,
) -> Result<(), RunBound> {
    if let Some(meter) = meter {
        meter.reserve(crate::admission::Charges {
            nodes,
            edges,
            work,
            members: 0,
        })?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum CaptureSource {
    Slot(usize),
    Node(usize),
}

/// Roles supplement a hidden witness's type; a length is not an arbitrary meaning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HiddenRole {
    pub(crate) length: bool,
    pub(crate) receiver: bool,
    pub(crate) callable: bool,
}

pub struct CallShape {
    pub(crate) block: usize,
    pub(crate) parameters: Forest,
    pub(crate) instantiation: Option<ir::Instantiation>,
}
impl core::fmt::Debug for CallShape {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CallShape")
            .field("block", &self.block)
            .field("parameters", &self.parameters)
            .field("instantiation", &self.instantiation)
            .finish()
    }
}

/// Types use the original hidden parameters, before any particular invocation.
/// Keeping syntax in Forest also makes failed preparation destroy it iteratively.
#[derive(Debug)]
pub struct BodyShape {
    pub(crate) source_node: usize,
    pub(crate) owner: Option<ir::InstantiationTarget>,
    /// Checked evidence only; these never select stored versus generic evaluation.
    pub(crate) parameters: Vec<usize>,
    /// Leading suffix binders come from captured places, before own open binders.
    pub(crate) creator: usize,
    pub(crate) captures: Forest,
    pub(crate) callable: Forest,
    pub(crate) roles: Vec<HiddenRole>,
    pub(crate) calls: Vec<CallShape>,
    pub(crate) creations: Vec<((usize, usize), ir::Instantiation)>,
}

fn source_owner(
    tables: &ir::Tables,
    node: usize,
    meter: &RunMeter,
) -> Result<Option<ir::InstantiationTarget>, RunBound> {
    let root = |mut node: usize| -> Result<usize, RunBound> {
        loop {
            meter.work(1)?;
            match &tables.nodes[node].kind {
                ir::Kind::Block(parts) if parts.len() == 1 => node = parts[0],
                _ => return Ok(node),
            }
        }
    };
    // An empty main (a line of declarations only) names node 0, which an
    // empty first line does not have; it has no source owner.
    let Some(source) = tables.nodes.get(node) else {
        return Ok(None);
    };
    match &source.kind {
        ir::Kind::Definition { index, .. } => {
            return Ok(Some(ir::InstantiationTarget::Definition(*index)))
        }
        ir::Kind::Local { slot, .. } | ir::Kind::Capture { slot, .. } => {
            return Ok(Some(ir::InstantiationTarget::Slot(*slot)))
        }
        _ => (),
    }
    for (index, definition) in tables.definitions.iter().enumerate() {
        meter.work(1)?;
        if root(definition.body)? == node {
            return Ok(Some(ir::InstantiationTarget::Definition(index)));
        }
    }
    for binding in &tables.nodes {
        meter.work(1)?;
        if let ir::Kind::Bind { pattern, value } = &binding.kind {
            if let ir::PatternKind::Slot(slot) = pattern.kind {
                if root(*value)? == node {
                    return Ok(Some(ir::InstantiationTarget::Slot(slot)));
                }
            }
        }
    }
    Ok(None)
}

impl BodyShape {
    #[allow(
        clippy::too_many_lines,
        reason = "one metered capture of a body's ordered parts"
    )]
    pub(super) fn capture(
        builder: &Builder<'_, '_>,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunBound> {
        meter.nodes(1)?;
        meter.edges(builder.captures)?;
        meter.edges(builder.hidden.len())?;
        let mut captures = Forest::default();
        if builder.capture_sources.is_empty() {
            for slot in &builder.captured {
                let mut copied = crate::vm::admission::copy_type(
                    &builder.tables().slots[*slot].ty,
                    meter,
                )?;
                captures.0.append(&mut copied.0);
            }
        } else {
            for source in &builder.capture_sources {
                let ty = match source {
                    CaptureSource::Slot(slot) => {
                        &builder.tables().slots[*slot].ty
                    }
                    CaptureSource::Node(node) => {
                        &builder.tables().nodes[*node].ty
                    }
                };
                let mut copied = crate::vm::admission::copy_type(ty, meter)?;
                captures.0.append(&mut copied.0);
            }
        }
        assert_eq!(builder.captures, captures.0.len());
        let mut callable =
            crate::vm::admission::copy_type(&builder.locals[0].ty, meter)?;
        for parameter in builder.locals[1..=builder.arity].iter().rev() {
            meter.nodes(1)?;
            meter.edges(2)?;
            let mut copied =
                crate::vm::admission::copy_type(&parameter.ty, meter)?;
            let result = callable.0.pop().expect("one callable result");
            callable.0.push(ir::Type::Function {
                parameter: Box::new(
                    copied.0.pop().expect("one callable parameter"),
                ),
                result: Box::new(result),
            });
        }
        let tables = builder.tables();
        let owner = source_owner(tables, builder.node, meter)?;
        let own = match owner {
            Some(ir::InstantiationTarget::Definition(index)) => {
                tables.definitions[index].parameters.as_slice()
            }
            Some(ir::InstantiationTarget::Slot(slot)) => {
                tables.slots[slot].parameters.as_slice()
            }
            None => match tables.nodes.get(builder.node).map(|n| &n.kind) {
                Some(ir::Kind::Function { parameters, .. }) => {
                    parameters.as_slice()
                }
                _ => &[],
            },
        };
        let mut parameters = Vec::new();
        for ty in captures
            .0
            .iter()
            .chain(&callable.0)
            .chain(builder.locals.iter().map(|local| &local.ty))
        {
            for parameter in super::thunks::type_parameters(ty, Some(meter))? {
                meter.work(
                    u64::try_from(builder.hidden.len()).unwrap_or(u64::MAX),
                )?;
                meter.work(
                    u64::try_from(parameters.len()).unwrap_or(u64::MAX),
                )?;
                if !builder.hidden.contains(&parameter)
                    && !parameters.contains(&parameter)
                {
                    meter.edges(1)?;
                    parameters.push(parameter);
                }
            }
        }
        let mut creator = 0;
        for index in 0..parameters.len() {
            meter.work(u64::try_from(own.len()).unwrap_or(u64::MAX))?;
            if !own.contains(&parameters[index]) {
                meter.work(
                    u64::try_from(index - creator + 1).unwrap_or(u64::MAX),
                )?;
                parameters[creator..=index].rotate_right(1);
                creator += 1;
            }
        }
        Ok(Self {
            source_node: builder.node,
            owner,
            parameters,
            creator,
            calls: Vec::new(),
            creations: builder.creation_instantiations(meter)?,
            captures,
            callable,
            roles: alloc::vec![HiddenRole::default(); builder.hidden.len()],
        })
    }

    fn complete(
        &mut self,
        body: &mir::Body,
        context: Option<&mir::ReceiverContext>,
    ) {
        for block in &body.blocks {
            for statement in &block.statements {
                if let mir::Statement::Assign(
                    _,
                    mir::Rvalue::Repeat {
                        length: mir::Length::Hidden(position),
                        ..
                    },
                ) = statement
                {
                    self.roles[*position].length = true;
                }
            }
        }
        if let Some(context) = context {
            self.roles[context.receiver_meaning].receiver = true;
            if let Some(result) = &context.protocol_result {
                self.roles[result.meaning].callable = true;
            }
        }
    }
}

pub struct Compiled {
    pub(crate) program: mir::Program,
    pub(crate) shapes: Vec<Rc<BodyShape>>,
}
pub fn drain_program(program: &mut mir::Program) {
    drain_bodies(&mut program.bodies);
    drop(crate::value::resource::Values(core::mem::take(
        &mut program.constants,
    )));
}

/// Called only inside the source-owning admission producer, before Unit escapes.
pub fn compile(
    unit: &ir::Unit,
    meter: Rc<RunMeter>,
) -> Result<Compiled, RunBound> {
    let tables = unit.tables();
    let mut lowering = Lowering::new(
        &tables,
        super::stored(&tables, false, Some(&meter))?,
        Some(meter),
    )?;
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
    let program = lowering.program(unit, inits, main, unit.input)?;
    finish(program, &mut lowering)
}

pub(super) fn finish(
    mut program: mir::Program,
    lowering: &mut Lowering<'_>,
) -> Result<Compiled, RunBound> {
    let shapes = (|| -> Result<_, RunBound> {
        let mut shapes = Vec::new();
        if let Some(recorded) = lowering.admission_shapes.take() {
            let meter = lowering
                .admission_meter
                .as_ref()
                .expect("checked collector meter");
            meter.edges(recorded.len())?;
            for (index, shape) in recorded.into_iter().enumerate() {
                meter.nodes(1)?;
                let body = &program.bodies[index];
                meter.work(
                    u64::try_from(body.blocks.len()).unwrap_or(u64::MAX),
                )?;
                for block in &body.blocks {
                    meter.work(
                        u64::try_from(block.statements.len())
                            .unwrap_or(u64::MAX),
                    )?;
                }
                let mut shape = shape.expect("every reserved body completed");
                shape.complete(body, program.receiver_contexts[index].as_ref());
                shapes.push(Rc::new(shape));
            }
        }
        Ok(shapes)
    })();
    match shapes {
        Ok(shapes) => Ok(Compiled { program, shapes }),
        Err(bound) => {
            drain_program(&mut program);
            Err(bound)
        }
    }
}

pub enum EvaluationError {
    Unavailable(super::Unavailable),
    Limit(RunBound),
}
impl From<RunBound> for EvaluationError {
    fn from(bound: RunBound) -> Self {
        Self::Limit(bound)
    }
}
pub fn evaluation(
    unit: &ir::Unit,
    node: usize,
    contexts: &[usize],
    meter: Rc<RunMeter>,
) -> Result<Compiled, EvaluationError> {
    super::lower_evaluation(unit, node, contexts, Some(meter))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admission::ProducerLimits;

    #[test]
    fn original_function_and_value_thunk_capture_shapes() {
        for source in [
            "make = x => { y => (x, y) }\nf = make 1\nf 2",
            "add = x y => x + y\nf = add 1\nf 2",
            "type Point { x: Integer, y: Integer }\np = Point { x: 1, y: 2 }\np.x",
        ] {
            let declarations = crate::decl::Declarations::new();
            let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
            let unit = crate::check::check(&module, &declarations, &[], crate::check::Options::default()).unwrap();
            let compiled = compile(&unit, Rc::new(RunMeter::new(ProducerLimits::default()))).unwrap();
            assert_eq!(compiled.shapes.len(), compiled.program.bodies.len());
            for (body, shape) in compiled.program.bodies.iter().zip(&compiled.shapes) {
                assert_eq!(shape.captures.0.len(), body.captures);
                assert_eq!(shape.roles.len(), body.hidden.len());
                assert_eq!(shape.source_node, body.node);
                let mut ty = &shape.callable.0[0];
                for parameter in &body.locals[1..=body.arity] {
                    let ir::Type::Function { parameter: expected, result } = ty else { panic!("body parameter missing") };
                    assert_eq!(expected.as_ref(), &parameter.ty);
                    ty = result;
                }
                assert_eq!(ty, &body.locals[0].ty);
            }
        }
    }
}

impl super::builder::Builder<'_, '_> {
    /// Retain the source-typed formal places before MIR operands erase them.
    pub(super) fn record_actual_call(
        &mut self,
        callee: &mir::Callee,
        args: &[mir::Operand],
        source: Option<usize>,
    ) -> super::Lowered<()> {
        let Some(meter) = self.lowering.admission_meter.as_ref().map(Rc::clone)
        else {
            return Ok(());
        };
        meter.work(
            u64::try_from(self.call_parameters.len()).unwrap_or(u64::MAX),
        )?;
        if self
            .call_parameters
            .iter()
            .any(|call| call.block == self.current)
        {
            return Ok(());
        }
        // A derived walk has no source callable; each spot it takes is a
        // value of its walked type. A constant spot (a unit pattern's `()`)
        // takes that type, a local spot its own.
        let parameters = if let mir::Callee::Derived { ty, .. } = callee {
            meter.nodes(1)?;
            meter.edges(args.len())?;
            let mut parameters = Forest::default();
            for operand in args {
                let mut copied = match operand {
                    mir::Operand::Local(_) | mir::Operand::Capture(_) => self
                        .copy_call_parameters(
                        core::slice::from_ref(operand),
                        None,
                        &meter,
                    )?,
                    mir::Operand::Global(_)
                    | mir::Operand::Const(_)
                    | mir::Operand::Hidden(_) => {
                        crate::vm::admission::copy_type(ty, &meter)?
                    }
                };
                parameters.0.append(&mut copied.0);
            }
            parameters
        } else {
            let prototype = source.map(|node| &self.tables().nodes[node].ty);
            self.copy_call_parameters(args, prototype, &meter)?
        };
        self.record_call_parameters(parameters, source, &meter)
    }

    pub(super) fn copy_call_parameters(
        &self,
        args: &[mir::Operand],
        mut prototype: Option<&ir::Type>,
        meter: &Rc<RunMeter>,
    ) -> super::Lowered<Forest> {
        Ok({
            meter.nodes(1)?;
            meter.edges(args.len().checked_add(1).ok_or(RunBound::Edges)?)?;
            let mut parameters = Forest::default();
            for operand in args {
                let ty = prototype.map_or_else(|| match operand {
                        mir::Operand::Local(local) => &self.locals[*local].ty,
                        mir::Operand::Capture(index) => {
                            if self.capture_sources.is_empty() { &self.tables().slots[self.captured[*index]].ty } else {
                                match self.capture_sources[*index] {
                                    CaptureSource::Slot(slot) => &self.tables().slots[slot].ty,
                                    CaptureSource::Node(node) => &self.tables().nodes[node].ty,
                                }
                            }
                        }
                        // Only a derived walk (typed by its callee) and calls whose
                        // operands are locals have no source callable.
                        mir::Operand::Global(_) | mir::Operand::Const(_) | mir::Operand::Hidden(_) => unreachable!("an untyped synthetic operand needs its original callable"),
                    }, |ty| {
                    let ir::Type::Function { parameter, result } = ty else {
                        unreachable!("source callable has every emitted formal")
                    };
                    prototype = Some(result);
                    parameter.as_ref()
                });
                let mut copied = crate::vm::admission::copy_type(ty, meter)?;
                parameters.0.append(&mut copied.0);
            }
            parameters
        })
    }

    pub(super) fn record_call_parameters(
        &mut self,
        parameters: Forest,
        source: Option<usize>,
        meter: &Rc<RunMeter>,
    ) -> super::Lowered<()> {
        let instantiation = if let Some(source) = source {
            meter.work(
                u64::try_from(self.tables().instantiations.len())
                    .unwrap_or(u64::MAX)
                    .saturating_add(1),
            )?;
            self.tables()
                .instantiations
                .iter()
                .find(|record| record.node == source)
                .cloned()
        } else {
            None
        };
        self.call_parameters.push(CallShape {
            block: self.current,
            parameters,
            instantiation,
        });
        Ok(())
    }
}

#[cfg(test)]
mod invocation_tests {
    use super::*;
    #[test]
    fn original_generic_calls_retain_each_actual_formal_type() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub type Phantom<T> { value: Bool }\npub echo: a -> a\npub accept: Phantom<a> -> Integer").unwrap();
        let source = "use host\nx: Integer = host.echo 1\ny: String = host.echo \"x\"\np: host.Phantom<Integer> = host.Phantom\nq: host.Phantom<String> = host.Phantom\nhost.accept p\nhost.accept q\n(x, y)";
        let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = compile(
            &unit,
            Rc::new(RunMeter::new(crate::admission::ProducerLimits::default())),
        )
        .unwrap();
        let tables = compiled.program.tables.borrow();
        let mut echoed = Vec::new();
        let mut accepted = Vec::new();
        for (body, shape) in
            compiled.program.bodies.iter().zip(&compiled.shapes)
        {
            for call in &shape.calls {
                let (block, parameters) = (&call.block, &call.parameters);
                let mir::Terminator::Call {
                    callee: mir::Callee::Host(declaration),
                    args,
                    ..
                } = &body.blocks[*block].terminator
                else {
                    continue;
                };
                assert_eq!(args.len(), parameters.0.len());
                match tables.declarations[*declaration].label.as_str() {
                    "echo" => echoed.push(&parameters.0[0]),
                    "accept" => accepted.push(&parameters.0[0]),
                    _ => {}
                }
            }
        }
        let named = |ty: &ir::Type| match ty {
            ir::Type::Meaning { index, .. } => {
                tables.meanings[*index].label.as_str()
            }
            _ => panic!("concrete source formal: {ty:?}"),
        };
        assert_eq!(
            echoed.iter().map(|ty| named(ty)).collect::<Vec<_>>(),
            ["Integer", "String"]
        );
        let arguments: Vec<_> = accepted
            .iter()
            .map(|ty| match ty {
                ir::Type::Meaning { arguments, .. } => named(&arguments[0]),
                _ => panic!("source phantom formal"),
            })
            .collect();
        assert_eq!(arguments, ["Integer", "String"]);
    }
}

#[cfg(test)]
mod lowering_quota_tests {
    use super::*;
    use crate::{admission::RunLimits, embed::Outcome, vm::Machine};
    use core::fmt::Write as _;
    #[test]
    fn guarded_fallbacks_and_overlapping_bindings_keep_original_order() {
        for (source, expected) in [
            ("f: Integer -> Integer = { x if x == 1 => x + 10, x if x == 2 => x + 20, x => x + 30 }\n(f 1, f 2, f 3)", "(11, 22, 33)"),
            ("((a, b), (c, d)) = ((1, 2), (3, 4))\n(a, b, c, d)", "(1, 2, 3, 4)"),
            ("f: (Maybe<Integer> * Maybe<Integer>) -> Integer = { (Just x, Just y) if x == y => x, (Just x, _) => x + 10, (_, Just y) => y + 20, _ => 0 }\n(f (Just 2, Just 2), f (Just 3, Nothing), f (Nothing, Just 4), f (Nothing, Nothing))", "(2, 13, 24, 0)"),
        ] {
            let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
            let unit = crate::check::check(&module, &crate::decl::Declarations::new(), &[], crate::check::Options::default()).unwrap();
            let ordinary = crate::compile::compile(&unit);
            let checked = compile(&unit, Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let mut fuel = None;
            for program in [&ordinary, &checked.program] {
                let mut machine = Machine::new(None);
                let Outcome::Done(Ok(value)) = machine.run(program) else { panic!("original guarded/fallback source") };
                assert_eq!(crate::value::structural::show(&value, &program.tables.borrow()), expected);
                if let Some(fuel) = fuel { assert_eq!(machine.charged(), fuel); }
                fuel = Some(machine.charged());
            }
        }
    }
    #[test]
    fn long_original_arm_list_uses_bounded_decision_work_instead_of_rust_recursion(
    ) {
        let mut source =
            alloc::string::String::from("f: Integer -> Integer = { ");
        for n in 0..512 {
            let _ = write!(source, "{n} => {n}, ");
        }
        source.push_str("_ => 999 }\nf 511");
        let module = crate::parse::parse(crate::lex::lex(&source)).unwrap();
        let unit = crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled =
            compile(&unit, Rc::new(RunMeter::new(RunLimits::default())))
                .unwrap();
        let mut machine = Machine::new(None);
        let Outcome::Done(Ok(crate::value::Value::Int(511))) =
            machine.run(&compiled.program)
        else {
            panic!("last original arm must execute")
        };
        let limited = Rc::new(RunMeter::new(RunLimits {
            work: 50_000,
            ..RunLimits::default()
        }));
        assert!(matches!(
            compile(&unit, Rc::clone(&limited)),
            Err(RunBound::Work)
        ));
        assert_eq!(limited.exhausted(), Some(RunBound::Work));
    }

    #[test]
    fn deep_mir_cleanup_drains_one_subtree_without_recursive_drop() {
        let module = crate::parse::parse(crate::lex::lex("1")).unwrap();
        let unit = crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let mut compiled =
            compile(&unit, Rc::new(RunMeter::new(RunLimits::default())))
                .unwrap();
        // Cleanup stress only; this modified MIR is never published or run.
        let mut ty = ir::Type::Unit;
        for _ in 0..20_000 {
            ty = ir::Type::Not(Box::new(ty));
        }
        compiled.program.bodies[0].locals[0].ty = ty;
        drain_bodies(&mut compiled.program.bodies);
        assert!(compiled
            .program
            .bodies
            .iter()
            .flat_map(|body| &body.locals)
            .all(|local| matches!(local.ty, ir::Type::Unit)));
    }

    #[test]
    fn original_patterns_outcomes_and_literals_keep_output_fuel_and_exact_quotas(
    ) {
        let sources = alloc::vec![
            alloc::string::String::from("f: (Integer * String) -> Integer = { (n, _) => n }\nf (7, \"x\")"),
            alloc::string::String::from("type Point { x: Integer, y: Integer }\nf: Point -> Integer = { Point { x, .. } => x }\nf (Point 1 2)"),
            alloc::string::String::from("f: Vec<Integer> -> Integer = { [x, y] => x + y, [] => 0, _ => 1 }\n(f [1, 2], f [], f [1, 2, 3])"),
            alloc::string::String::from("type Even: Integer where self % 2 == 0\nf: Integer -> Integer = { Even n => n, _ => 0 }\n(f 4, f 3)"),
            alloc::string::String::from("r: Result<Integer,String> = Ok 7\nr |: (n => n + 1) |: (n => n * 2)"),
            alloc::format!("\"{}\"", "text".repeat(512)),
            alloc::format!("b\"{}\"", "bytes".repeat(256)),
            "9".repeat(512),
            alloc::string::String::from("123456789.123456789e-7"),
        ];
        let declarations = crate::decl::Declarations::new();
        let known = ["7", "1", "(3, 0, 1)", "(4, 0)", "Ok 16"];
        for (index, source) in sources.into_iter().enumerate() {
            let module = crate::parse::parse(crate::lex::lex(&source)).unwrap();
            let unit = crate::check::check(
                &module,
                &declarations,
                &[],
                crate::check::Options::default(),
            )
            .unwrap();
            let legacy = crate::compile::compile(&unit);
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let compiled = compile(&unit, Rc::clone(&meter)).unwrap();
            let mut ordinary = Machine::new(None);
            let Outcome::Done(Ok(expected)) = ordinary.run(&legacy) else {
                panic!("original pure source must finish")
            };
            let mut checked = Machine::new(None);
            let Outcome::Done(Ok(actual)) = checked.run(&compiled.program)
            else {
                panic!("same compiled pure source must finish")
            };
            let actual = crate::value::structural::show(
                &actual,
                &compiled.program.tables.borrow(),
            );
            assert_eq!(
                actual,
                crate::value::structural::show(
                    &expected,
                    &legacy.tables.borrow()
                )
            );
            if let Some(expected) = known.get(index) {
                assert_eq!(actual, *expected);
            }
            assert_eq!(ordinary.charged(), checked.charged());
            let exact = meter.charges();
            let limits = RunLimits {
                nodes: exact.nodes,
                edges: exact.edges,
                members: exact.members,
                work: exact.work,
            };
            assert!(compile(&unit, Rc::new(RunMeter::new(limits))).is_ok());
            for (limits, bound) in [
                (
                    RunLimits {
                        nodes: 0,
                        ..RunLimits::default()
                    },
                    RunBound::Nodes,
                ),
                (
                    RunLimits {
                        nodes: exact.nodes - 1,
                        ..RunLimits::default()
                    },
                    RunBound::Nodes,
                ),
                (
                    RunLimits {
                        edges: exact.edges - 1,
                        ..RunLimits::default()
                    },
                    RunBound::Edges,
                ),
                (
                    RunLimits {
                        work: exact.work - 1,
                        ..RunLimits::default()
                    },
                    RunBound::Work,
                ),
            ] {
                assert!(
                    matches!(compile(&unit, Rc::new(RunMeter::new(limits))), Err(actual) if actual == bound)
                );
            }
        }
    }
}

pub fn drain_bodies(bodies: &mut [mir::Body]) {
    for body in bodies {
        for local in &mut body.locals {
            Forest::drain(&mut local.ty);
        }
        for block in &mut body.blocks {
            for statement in &mut block.statements {
                drain_statement(statement);
            }
            drain_terminator(&mut block.terminator);
        }
    }
}
pub(super) fn drain_statement(statement: &mut mir::Statement) {
    if let mir::Statement::Assign(_, value) = statement {
        drain_rvalue(value);
    }
}
pub(super) fn drain_rvalue(value: &mut mir::Rvalue) {
    match value {
        mir::Rvalue::Closure { meanings, .. } => {
            drop(Forest(core::mem::take(meanings)));
        }
        mir::Rvalue::Cast { from, to, .. } => {
            Forest::drain(from);
            Forest::drain(to);
        }
        mir::Rvalue::Pack { tag, .. } => Forest::drain(tag),
        mir::Rvalue::Convert { predicate, .. } => {
            crate::value::resource::Predicates::drain(predicate);
        }
        mir::Rvalue::Use(_)
        | mir::Rvalue::Admit { .. }
        | mir::Rvalue::Construct { .. }
        | mir::Rvalue::Tuple(_)
        | mir::Rvalue::Array(_)
        | mir::Rvalue::Repeat { .. }
        | mir::Rvalue::Field(_, _)
        | mir::Rvalue::Length(_)
        | mir::Rvalue::Wrap { .. }
        | mir::Rvalue::Native { .. } => {}
    }
}
pub(super) fn drain_terminator(terminator: &mut mir::Terminator) {
    match terminator {
        mir::Terminator::Test { predicate, .. } => {
            crate::value::resource::Predicates::drain(predicate);
        }
        mir::Terminator::Call {
            callee, meanings, ..
        } => {
            drain_callee(callee);
            drop(Forest(core::mem::take(meanings)));
        }
        mir::Terminator::Goto(_)
        | mir::Terminator::Switch { .. }
        | mir::Terminator::Return
        | mir::Terminator::Unreachable => {}
    }
}
pub(super) fn drain_callee(callee: &mut mir::Callee) {
    match callee {
        mir::Callee::Derived { ty, .. }
        | mir::Callee::Dispatch {
            witness: mir::Witness::Meaning(ty),
            ..
        } => Forest::drain(ty),
        mir::Callee::Body(_)
        | mir::Callee::Native(_)
        | mir::Callee::Host(_)
        | mir::Callee::Value(_)
        | mir::Callee::Dispatch { .. } => (),
    }
}
pub(super) fn drain_records(records: &mut [crate::admission::BodyRecord]) {
    for record in records {
        crate::admission::producer::drain_operation(&mut record.operation);
    }
}

#[cfg(test)]
mod prepared_constant_tests {
    use super::*;
    use crate::{
        admission::RunLimits,
        value::{Packed, Value},
    };
    use alloc::vec;

    #[test]
    fn genuine_prepared_nested_and_packed_constants_keep_quota_boundaries() {
        for (source, packed) in [
            ("xs: Vec<Vec<Integer>> = [[1, 2], []]\nCompile ((7, \"é\"), xs)", false),
            ("type Key where self.inspect: Integer\ntype A: Key { n: Integer }\nimpl A: Key { inspect = self => self.n }\nf: Key -> Key = x => x\nCompile (f (A 7))", true),
        ] {
            let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
            let unit = crate::check::check(&module, &crate::decl::Declarations::new(), &[], crate::check::Options::default()).unwrap();
            let tables = unit.tables();
            let constant = tables.prepared.values().find(|constant| if packed { matches!(constant, ir::Constant::Packed { .. }) } else { matches!(constant, ir::Constant::Tuple(parts) if matches!(parts.first(), Some(ir::Constant::Tuple(_)))) }).expect("genuine compile-prepared container");
            let expected = super::super::constant_value(constant, None).unwrap();
            assert_eq!(matches!(expected, Value::Packed(_)), packed);
            if packed {
                let Value::Packed(value) = &expected else { unreachable!() };
                let Value::Record(payload) = value.value() else { panic!("original A payload") };
                assert_eq!(tables.meanings[payload.meaning].label, "A");
                assert_eq!(payload.fields, vec![Value::Int(7)]);
                assert!(value.association().is_none());
                let ir::Constant::Packed { source, target, .. } = constant else { unreachable!() };
                assert_eq!(value.source_type(), source.as_type());
                assert_eq!(value.target_type(), target.as_type());
                let ir::Type::Meaning { index, .. } = value.source_type() else { panic!("original source meaning") };
                assert_eq!(tables.meanings[*index].label, "A");
            } else {
                let expected_tuple = Value::Tuple(Rc::new(vec![Value::Tuple(Rc::new(vec![Value::Int(7), Value::text("é")])), Value::seq(vec![Value::seq(vec![Value::Int(1), Value::Int(2)]), Value::seq(Vec::new())])]));
                assert_eq!(expected, expected_tuple);
            }
            let count = tables.prepared.len();
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let actual = super::super::constant_value(constant, Some(&meter)).unwrap();
            assert_eq!(actual, expected);
            if let (Value::Packed(actual), ir::Constant::Packed { source, target, .. }) = (&actual, constant) {
                let (actual_source, actual_target) = actual.roots();
                assert!(Rc::ptr_eq(&actual_source, source) && Rc::ptr_eq(&actual_target, target));
                assert!(actual.association().is_none());
            }
            let charges = meter.charges();
            let exact = RunLimits { nodes: charges.nodes, edges: charges.edges, members: charges.members, work: charges.work };
            assert_eq!(super::super::constant_value(constant, Some(&Rc::new(RunMeter::new(exact)))).unwrap(), expected);
            for (limits, bound) in [
                (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
                (RunLimits { nodes: exact.nodes - 1, ..exact }, RunBound::Nodes),
                (RunLimits { edges: 0, ..exact }, RunBound::Edges),
                (RunLimits { edges: exact.edges - 1, ..exact }, RunBound::Edges),
                (RunLimits { work: 0, ..exact }, RunBound::Work),
                (RunLimits { work: exact.work - 1, ..exact }, RunBound::Work),
            ] {
                assert!(matches!(super::super::constant_value(constant, Some(&Rc::new(RunMeter::new(limits)))), Err(actual) if actual == bound));
                assert_eq!(tables.prepared.len(), count);
            }
            assert_eq!(super::super::constant_value(constant, Some(&Rc::new(RunMeter::new(RunLimits::default())))).unwrap(), expected);
        }
    }

    #[test]
    fn wide_constant_enqueue_refuses_work_before_extending_children() {
        let constant =
            crate::admission::producer::Constants(vec![ir::Constant::Tuple(
                vec![ir::Constant::Unit; 20_000],
            )]);
        let meter = Rc::new(RunMeter::new(RunLimits {
            work: 2,
            ..RunLimits::default()
        }));
        assert!(matches!(
            super::super::constant_value(&constant.0[0], Some(&meter)),
            Err(RunBound::Work)
        ));
        assert_eq!(
            meter.charges().edges,
            2,
            "only root scratch/read admitted before wide enqueue"
        );
    }

    #[test]
    fn dedup_retains_root_float_bits_nested_equality_first_match_and_packed_policy(
    ) {
        let module = crate::parse::parse(crate::lex::lex("()")).unwrap();
        let unit = crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let tables = unit.tables();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let stored =
            super::super::stored(&tables, false, Some(&meter)).unwrap();
        let mut lowering = Lowering::new(&tables, stored, Some(meter)).unwrap();
        let positive = lowering.constant(Value::F64(0.0)).unwrap();
        let negative = lowering.constant(Value::F64(-0.0)).unwrap();
        assert_ne!(positive, negative);
        assert_eq!(lowering.constant(Value::F64(0.0)).unwrap(), positive);
        let tuple = |n| Value::Tuple(Rc::new(vec![Value::F64(n)]));
        let first = lowering.constant(tuple(0.0)).unwrap();
        assert_eq!(lowering.constant(tuple(-0.0)).unwrap(), first);
        assert_eq!(lowering.constant(tuple(0.0)).unwrap(), first);
        let packed = || {
            Value::Packed(Rc::new(
                Packed::from_data(
                    ir::Type::Unit,
                    ir::Type::Unit,
                    &Value::Int(7),
                )
                .unwrap(),
            ))
        };
        let first = lowering.constant(packed()).unwrap();
        assert_ne!(lowering.constant(packed()).unwrap(), first);
        let first = lowering
            .constant(Value::Tuple(Rc::new(vec![packed()])))
            .unwrap();
        assert_ne!(
            lowering
                .constant(Value::Tuple(Rc::new(vec![packed()])))
                .unwrap(),
            first
        );
    }

    #[test]
    fn shared_packed_constructor_rejects_a_genuine_issued_resource() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("host", "pub type resource Handle\npub value: Handle")
            .unwrap();
        let module =
            crate::parse::parse(crate::lex::lex("host.value")).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let resource = crate::value::resource::ResourceType::registered(
            &unit.tables(),
            "host",
            "Handle",
        )
        .unwrap();
        let value = crate::value::resource::ResourceDomain::new()
            .issue(&resource, Rc::from(&b"issued"[..]));
        let source = Rc::new(crate::value::Meaning::new(ir::Type::Unit));
        let target = Rc::new(crate::value::Meaning::new(ir::Type::Unit));
        assert!(Packed::data_roots(
            Rc::clone(&source),
            Rc::clone(&target),
            &value
        )
        .is_none());
        let meter = RunMeter::new(RunLimits::default());
        let result = Packed::data_roots_with(source, target, &value, |value| {
            crate::value::resource::bounded_data_only(
                value,
                &mut |_, amount| meter.work(amount),
                false,
            )
        });
        assert!(result.unwrap().is_none());
        assert!(meter.charges().work > 0);
    }
}

#[cfg(test)]
mod selector_quota_tests {
    extern crate std;
    use super::*;
    use crate::admission::RunLimits;
    use alloc::vec;

    #[test]
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn genuine_generic_rows_keep_forward_bindings_and_quota_boundaries() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub type resource R<A, B>\npub left: R<Integer, String>\npub other: R<Integer, Integer>\nimpl R<a, b>: Eq { eq: Self -> (self: Self) -> Bool }").unwrap();
        let module = crate::parse::parse(crate::lex::lex("use host\nsame = x y => x == y\n(same host.left host.left, same host.other host.other)")).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let tables = unit.tables();
        let member = tables
            .dispatch
            .iter()
            .position(|member| member.label == "eq")
            .unwrap();
        let receiver = &tables
            .declarations
            .iter()
            .find(|entry| entry.label == "left")
            .unwrap()
            .ty;
        let other = &tables
            .declarations
            .iter()
            .find(|entry| entry.label == "other")
            .unwrap()
            .ty;
        let expected = super::super::dispatch::select(
            &tables,
            member,
            receiver,
            Some(receiver),
        )
        .unwrap();
        let row = &tables.dispatch[member].rows[expected.row];
        let ir::Type::Meaning {
            arguments: pattern, ..
        } = &row.receiver
        else {
            panic!("original R receiver")
        };
        let ir::Type::Meaning {
            arguments: actual, ..
        } = receiver
        else {
            panic!("actual R receiver")
        };
        assert_eq!(expected.bindings.len(), 2);
        for (index, (parameter, ty)) in expected.bindings.iter().enumerate() {
            assert!(
                matches!(pattern[index], ir::Type::Parameter(id) if id == *parameter)
            );
            assert_eq!(ty, &actual[index]);
        }
        let before = (
            tables.resource_cache.len(),
            tables.host_rows.len(),
            tables.dispatch[member].rows.len(),
        );
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let selected = super::super::dispatch::select_with_meter(
            &tables,
            member,
            receiver,
            Some(receiver),
            Some(&meter),
        )
        .unwrap()
        .unwrap();
        assert_eq!(selected, expected);
        let charges = meter.charges();
        let exact = RunLimits {
            nodes: charges.nodes,
            edges: charges.edges,
            members: charges.members,
            work: charges.work,
        };
        assert_eq!(
            super::super::dispatch::select_with_meter(
                &tables,
                member,
                receiver,
                Some(receiver),
                Some(&Rc::new(RunMeter::new(exact)))
            )
            .unwrap()
            .unwrap(),
            expected
        );
        for (limits, bound) in [
            (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
            (
                RunLimits {
                    nodes: exact.nodes - 1,
                    ..exact
                },
                RunBound::Nodes,
            ),
            (RunLimits { edges: 0, ..exact }, RunBound::Edges),
            (
                RunLimits {
                    edges: exact.edges - 1,
                    ..exact
                },
                RunBound::Edges,
            ),
            (RunLimits { work: 0, ..exact }, RunBound::Work),
            (
                RunLimits {
                    work: exact.work - 1,
                    ..exact
                },
                RunBound::Work,
            ),
        ] {
            assert!(
                matches!(super::super::dispatch::select_with_meter(&tables, member, receiver, Some(receiver), Some(&Rc::new(RunMeter::new(limits)))), Err(actual) if actual == bound)
            );
            assert_eq!(
                (
                    tables.resource_cache.len(),
                    tables.host_rows.len(),
                    tables.dispatch[member].rows.len()
                ),
                before
            );
        }
        assert!(super::super::dispatch::select_with_meter(
            &tables,
            member,
            receiver,
            Some(other),
            Some(&Rc::new(RunMeter::new(RunLimits::default())))
        )
        .unwrap()
        .is_none());
        assert_eq!(
            super::super::dispatch::select_with_meter(
                &tables,
                member,
                receiver,
                Some(receiver),
                Some(&Rc::new(RunMeter::new(RunLimits::default())))
            )
            .unwrap()
            .unwrap(),
            expected
        );
    }

    #[test]
    fn signature_result_refusal_keeps_already_copied_parameter_owned() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("host", "pub f: (Integer * String) -> (Integer * String)")
            .unwrap();
        let module = crate::parse::parse(crate::lex::lex("host.f")).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let tables = unit.tables();
        let signature = &tables
            .declarations
            .iter()
            .find(|entry| entry.label == "f")
            .unwrap()
            .ty;
        let ir::Type::Function { parameter, .. } = signature else {
            panic!("actual callable")
        };
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let stored =
            super::super::stored(&tables, false, Some(&meter)).unwrap();
        let lowering =
            Lowering::new(&tables, stored, Some(Rc::clone(&meter))).unwrap();
        drop(Forest(vec![lowering.copied_type(parameter).unwrap()]));
        let prefix = meter.charges().nodes;
        let meter = Rc::new(RunMeter::new(RunLimits {
            nodes: prefix,
            ..RunLimits::default()
        }));
        let stored =
            super::super::stored(&tables, false, Some(&meter)).unwrap();
        let lowering =
            Lowering::new(&tables, stored, Some(Rc::clone(&meter))).unwrap();
        assert!(matches!(
            lowering.signature(signature, 1),
            Err(RunBound::Nodes)
        ));
        assert_eq!(
            meter.charges().nodes,
            prefix,
            "entire original parameter copied before result refusal"
        );
    }

    #[test]
    fn failed_partial_rows_and_replaced_candidates_drop_deep_bindings_iteratively(
    ) {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                // Selector cleanup stress only; these synthetic rows are never published/run.
                let mut ty = ir::Type::Unit;
                for _ in 0..20_000 {
                    ty = ir::Type::Not(Box::new(ty));
                }
                let ty = Forest(vec![ty]);
                let mut tables = ir::Tables::default();
                let row = |parameter, argument, target| ir::DispatchRow {
                    input_contract: None,
                    ty: ir::Type::Unit,
                    declared_arity: Some(2),
                    receiver: ir::Type::Parameter(parameter),
                    receiver_spot: Some(1),
                    argument: Some(argument),
                    target,
                };
                tables.dispatch.push(ir::Dispatch {
                    label: "cleanup-only".into(),
                    rows: vec![
                        row(0, ir::Type::Unit, ir::Implementation::Declared(0)),
                        row(
                            1,
                            ir::Type::Number(0_u64.into()),
                            ir::Implementation::Declared(1),
                        ),
                        row(
                            2,
                            ir::Type::Number(0_u64.into()),
                            ir::Implementation::Field(0),
                        ),
                    ],
                });
                let selected = super::super::dispatch::select_with_meter(
                    &tables,
                    0,
                    &ty.0[0],
                    Some(&ir::Type::Number(0_u64.into())),
                    Some(&Rc::new(RunMeter::new(RunLimits::default()))),
                )
                .unwrap()
                .unwrap();
                assert_eq!(selected.row, 2, "original field precedence");
                assert_eq!(selected.bindings[0].0, 2);
                drop(selected);
                assert!(matches!(
                    super::super::dispatch::select_with_meter(
                        &tables,
                        0,
                        &ty.0[0],
                        Some(&ir::Type::Number(0_u64.into())),
                        Some(&Rc::new(RunMeter::new(RunLimits {
                            nodes: 30_000,
                            ..RunLimits::default()
                        })))
                    ),
                    Err(RunBound::Nodes)
                ));
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
