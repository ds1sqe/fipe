//! Private creation-site metadata, produced alongside the original compiler MIR.
use super::{builder::Builder, Lowering};
use crate::admission::{RunBound, RunMeter};
use crate::{ir, mir, value::resource::Forest};
use alloc::{boxed::Box, rc::Rc, vec::Vec};

#[derive(Clone, Copy)]
pub(super) enum CaptureSource {
    Slot(usize),
    Node(usize),
}

/// Roles supplement a hidden witness's type; a length is not an arbitrary meaning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HiddenRole {
    pub(crate) length: bool,
    pub(crate) receiver: bool,
    pub(crate) callable: bool,
}

/// Types use the original hidden parameters, before any particular invocation.
/// Keeping syntax in Forest also makes failed preparation destroy it iteratively.
#[derive(Debug)]
pub(crate) struct BodyShape {
    pub(crate) source_node: usize,
    pub(crate) captures: Forest,
    pub(crate) callable: Forest,
    pub(crate) roles: Vec<HiddenRole>,
    pub(crate) calls: Vec<(usize, Forest)>,
}

impl BodyShape {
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
                    Rc::clone(meter),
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
                let mut copied =
                    crate::vm::admission::copy_type(ty, Rc::clone(meter))?;
                captures.0.append(&mut copied.0);
            }
        }
        assert_eq!(builder.captures, captures.0.len());
        let mut callable = crate::vm::admission::copy_type(
            &builder.locals[0].ty,
            Rc::clone(meter),
        )?;
        for parameter in builder.locals[1..=builder.arity].iter().rev() {
            meter.nodes(1)?;
            meter.edges(2)?;
            let mut copied = crate::vm::admission::copy_type(
                &parameter.ty,
                Rc::clone(meter),
            )?;
            let result = callable.0.pop().expect("one callable result");
            callable.0.push(ir::Type::Function {
                parameter: Box::new(
                    copied.0.pop().expect("one callable parameter"),
                ),
                result: Box::new(result),
            });
        }
        Ok(Self {
            source_node: builder.node,
            calls: Vec::new(),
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

pub(crate) struct Compiled {
    pub(crate) program: mir::Program,
    pub(crate) shapes: Vec<Rc<BodyShape>>,
}

/// Called only inside the source-owning admission producer, before Unit escapes.
pub(crate) fn compile(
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
    let inits = (0..tables.modules.len())
        .map(|module| {
            lowering
                .lines(&tables.modules[module].lines)
                .map(|body| (module, body))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let program = lowering.program(unit, inits, main)?;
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
            drain_bodies(&mut program.bodies);
            Err(bound)
        }
    }
}

pub(crate) enum EvaluationError {
    Unavailable(super::Unavailable),
    Limit(RunBound),
}
impl From<RunBound> for EvaluationError {
    fn from(bound: RunBound) -> Self {
        Self::Limit(bound)
    }
}
pub(crate) fn evaluation(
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
        if !matches!(callee, mir::Callee::Native(_) | mir::Callee::Host(_)) {
            return Ok(());
        }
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
            .any(|(block, _)| *block == self.current)
        {
            return Ok(());
        }
        let parameters = {
            meter.nodes(1)?;
            meter.edges(args.len().checked_add(1).ok_or(RunBound::Edges)?)?;
            let mut parameters = Forest::default();
            let mut prototype =
                source.map(|node| &self.tables().nodes[node].ty);
            for operand in args {
                let ty = if let Some(ty) = prototype {
                    let ir::Type::Function { parameter, result } = ty else {
                        unreachable!("source callable has every emitted formal")
                    };
                    prototype = Some(result);
                    parameter.as_ref()
                } else {
                    match operand {
                        mir::Operand::Local(local) => &self.locals[*local].ty,
                        mir::Operand::Capture(index) => {
                            if self.capture_sources.is_empty() { &self.tables().slots[self.captured[*index]].ty } else {
                                match self.capture_sources[*index] {
                                    CaptureSource::Slot(slot) => &self.tables().slots[slot].ty,
                                    CaptureSource::Node(node) => &self.tables().nodes[node].ty,
                                }
                            }
                        }
                        mir::Operand::Global(_) | mir::Operand::Const(_) | mir::Operand::Hidden(_) => unreachable!("an untyped synthetic operand needs its original callable"),
                    }
                };
                let mut copied =
                    crate::vm::admission::copy_type(ty, Rc::clone(&meter))?;
                parameters.0.append(&mut copied.0);
            }
            parameters
        };
        self.call_parameters.push((self.current, parameters));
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
            for (block, parameters) in &shape.calls {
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
            source.push_str(&alloc::format!("{n} => {n}, "));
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
        let mut sources = alloc::vec![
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
        for (index, source) in sources.drain(..).enumerate() {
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

pub(crate) fn drain_bodies(bodies: &mut [mir::Body]) {
    for body in bodies {
        for local in &mut body.locals {
            drain_type(&mut local.ty);
        }
        for block in &mut body.blocks {
            for statement in &mut block.statements {
                drain_statement(statement);
            }
            drain_terminator(&mut block.terminator);
        }
    }
}
pub(super) fn drain_type(ty: &mut ir::Type) {
    drop(Forest(alloc::vec![core::mem::replace(ty, ir::Type::Unit)]));
}
fn drain_predicate(predicate: &mut ir::Predicate) {
    drop(crate::value::resource::Predicates(alloc::vec![
        core::mem::replace(predicate, ir::Predicate::All(Vec::new()))
    ]));
}
pub(super) fn drain_statement(statement: &mut mir::Statement) {
    if let mir::Statement::Assign(_, value) = statement {
        drain_rvalue(value);
    }
}
pub(super) fn drain_rvalue(value: &mut mir::Rvalue) {
    match value {
        mir::Rvalue::Closure { meanings, .. } => {
            drop(Forest(core::mem::take(meanings)))
        }
        mir::Rvalue::Cast { from, to, .. } => {
            drain_type(from);
            drain_type(to);
        }
        mir::Rvalue::Pack { tag, .. } => drain_type(tag),
        mir::Rvalue::Convert { predicate, .. } => drain_predicate(predicate),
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
        mir::Terminator::Test { predicate, .. } => drain_predicate(predicate),
        mir::Terminator::Call {
            callee, meanings, ..
        } => {
            match callee {
                mir::Callee::Derived { ty, .. }
                | mir::Callee::Dispatch {
                    witness: mir::Witness::Meaning(ty),
                    ..
                } => drain_type(ty),
                mir::Callee::Body(_)
                | mir::Callee::Native(_)
                | mir::Callee::Host(_)
                | mir::Callee::Value(_)
                | mir::Callee::Dispatch { .. } => {}
            }
            drop(Forest(core::mem::take(meanings)));
        }
        mir::Terminator::Goto(_)
        | mir::Terminator::Switch { .. }
        | mir::Terminator::Return
        | mir::Terminator::Unreachable => {}
    }
}
pub(super) fn drain_records(records: &mut [crate::admission::BodyRecord]) {
    for record in records {
        if let crate::admission::Operation::SelectedRow {
            receiver,
            bindings,
            ..
        } = &mut record.operation
        {
            drain_type(receiver);
            for (_, mut ty) in bindings.drain(..) {
                drain_type(&mut ty);
            }
        }
    }
}
