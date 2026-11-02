//! Private creation-site metadata, produced alongside the original compiler MIR.
use super::{builder::Builder, Lowering};
use crate::admission::{RunBound, RunMeter};
use crate::{ir, mir, value::resource::Forest};
use alloc::{boxed::Box, rc::Rc, vec::Vec};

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
    pub(crate) shapes: Vec<BodyShape>,
}

/// Called only inside the source-owning admission producer, before Unit escapes.
pub(crate) fn compile(
    unit: &ir::Unit,
    meter: Rc<RunMeter>,
) -> Result<Compiled, RunBound> {
    let tables = unit.tables();
    let mut lowering = Lowering::new(&tables, super::stored(&tables));
    lowering.admission_shapes = Some(Vec::new());
    lowering.admission_meter = Some(meter);
    let main = lowering.main(&unit.main);
    let inits = (0..tables.modules.len())
        .map(|module| (module, lowering.lines(&tables.modules[module].lines)))
        .collect();
    let program = lowering.program(unit, inits, main);
    if let Some(bound) = lowering.admission_error {
        return Err(bound);
    }
    let mut shapes: Vec<_> = lowering
        .admission_shapes
        .take()
        .expect("checked lowering records shapes")
        .into_iter()
        .map(|shape| shape.expect("every reserved body completed"))
        .collect();
    for (index, shape) in shapes.iter_mut().enumerate() {
        shape.complete(
            &program.bodies[index],
            program.receiver_contexts[index].as_ref(),
        );
    }
    Ok(Compiled { program, shapes })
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
