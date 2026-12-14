//! Calls: the callee kinds, eval/apply of a function value, the casts.
mod rows;
mod values;

use super::{
    dispatch,
    drive::Start,
    frames::{self, BodyFrame, Frame},
    natives::{Ctx, Step},
    pending::{self, Pending},
    resource, shape, step,
    walk::Walk,
    Fault, Flow, Machine, Return,
};
use crate::hir::Derived;
use crate::{
    hir, mir,
    mir::Callee,
    value::{typework, Reason, Value},
};
use alloc::vec::Vec;
pub use rows::adapter_prefix;
pub(super) use rows::definition_invoke;
pub use values::{peel_protocol_result, receiver_row};

/// What a native or a dispatch asks the machine to run.
#[derive(Debug)]
pub enum Invoke {
    /// A function value applied to arguments, by eval/apply.
    Function(Value, Vec<Value>, Option<super::shape::InvocationShape>),
    /// A body entered with its spots and witnesses.
    Body {
        body: usize,
        args: Vec<Value>,
        meanings: Vec<hir::Type>,
        shape: Option<super::shape::InvocationShape>,
    },
    /// An unset monomorphic value member, computed into its global slot.
    Global {
        definition: usize,
        shape: Option<super::shape::InvocationShape>,
    },
    /// A supplied Host row with the exact result known by its native caller.
    Declared {
        declaration: usize,
        args: Vec<Value>,
        shape: super::shape::InvocationShape,
    },
    /// A value already in hand.
    Value(Value),
    /// A native in its own frame, answering to the one that asked.
    Native(alloc::boxed::Box<super::pending::Pending>),
}

impl Invoke {
    pub(super) fn with_shape(
        mut self,
        shape: Option<super::shape::InvocationShape>,
    ) -> Self {
        match &mut self {
            Self::Function(_, _, current)
            | Self::Body { shape: current, .. }
            | Self::Global { shape: current, .. } => *current = shape,
            Self::Value(_) | Self::Declared { .. } | Self::Native(_) => (),
        }
        self
    }
}

impl Machine {
    /// A call terminator's callee with its arguments in hand.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn call(
        &mut self,
        program: &mir::Program,
        callee: &Callee,
        receiver_spot: Option<usize>,
        args: Vec<Value>,
        meanings: Vec<hir::Type>,
        result: hir::Type,
        shape: Option<super::shape::InvocationShape>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut result = crate::hir::owned::Forest(alloc::vec![result]);
        let mut meanings = crate::hir::owned::Forest(meanings);
        let fault = |reason| Self::fault(program, node, reason);
        match callee {
            Callee::Body(body) => {
                self.checked_meanings(
                    program,
                    *body,
                    &mut meanings,
                    shape.as_ref(),
                    0,
                    None,
                )
                .map_err(fault)?;
                BodyFrame::reserve(
                    program,
                    *body,
                    &self.resource_work().independent(),
                )
                .map_err(fault)?;
                let frame = BodyFrame::new(
                    program,
                    *body,
                    args,
                    Vec::new(),
                    core::mem::take(&mut meanings.0),
                    back,
                );
                self.frames.push(Frame::Body(frame));
                Ok(Flow::Continue)
            }
            Callee::Native(op) => self.native_shaped(
                program,
                *op,
                args,
                shape.or_else(|| {
                    Some(super::shape::InvocationShape::result_only(
                        result.0.pop().expect("result"),
                    ))
                }),
                back,
                node,
            ),
            Callee::Host(declaration) => self.host_shaped(
                program,
                *declaration,
                args,
                shape.unwrap_or_else(|| {
                    super::shape::InvocationShape::result_only(
                        result.0.pop().expect("result"),
                    )
                }),
                back,
                node,
            ),
            Callee::Derived { kind, ty } => {
                let ty = { self.substitute(program, ty).map_err(&fault)? };
                self.derived(
                    program,
                    *kind,
                    ty,
                    args,
                    &mut result,
                    (back, node),
                )
            }
            Callee::Dispatch { member, witness } => self.dispatched(
                program,
                (*member, witness, receiver_spot),
                args,
                meanings,
                &mut result,
                (back, node),
            ),
            Callee::Value(operand) => {
                let function =
                    self.operand(program, *operand).map_err(&fault)?;
                self.call_value_shaped(
                    program,
                    &function,
                    args,
                    shape.as_ref(),
                    back,
                    node,
                )
            }
        }
    }

    fn derived(
        &mut self,
        program: &mir::Program,
        kind: Derived,
        ty: hir::Type,
        args: Vec<Value>,
        result: &mut crate::hir::owned::Forest,
        (back, node): (Return, usize),
    ) -> Result<Flow, Fault> {
        let checked = self.has_checked_context();
        let mut owned = crate::hir::owned::Forest(alloc::vec![ty]);
        let projected = if checked && !matches!(kind, Derived::Default) {
            let work = self.resource_work().independent();
            Some(
                typework::materialize(
                    &owned.0[0],
                    &[],
                    &[],
                    &program.tables.borrow(),
                    &work,
                    &mut Ok,
                )
                .map_err(|reason| Self::fault(program, node, reason))?,
            )
        } else {
            None
        };
        let walk =
            Walk::derived(kind, args, owned.0.pop().expect("derived type"))
                .with_type(projected);
        let start =
            Start::new(back, node, Some(result.0.pop().expect("result")));
        self.start(program, Pending::Walk(walk), start)
    }

    /// A native: its value at once, or its frame started.
    pub(super) fn native(
        &mut self,
        program: &mir::Program,
        op: usize,
        args: Vec<Value>,
        result: Option<hir::Type>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        self.native_shaped(
            program,
            op,
            args,
            result.map(super::shape::InvocationShape::result_only),
            back,
            node,
        )
    }
    pub(super) fn native_shaped(
        &mut self,
        program: &mir::Program,
        op: usize,
        args: Vec<Value>,
        shape: Option<super::shape::InvocationShape>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut args = crate::value::resource::Values(args);
        let natives = self.natives();
        // A declared row of a host's namespace is a host call.
        let Some(native) = natives
            .routed(op, &program.tables.borrow())
            .map_err(|reason| Self::fault(program, node, reason))?
        else {
            let shape = shape.expect("a host call has an actual result");
            return self.host_shaped(
                program,
                op,
                core::mem::take(&mut args.0),
                shape,
                back,
                node,
            );
        };
        self.pay_native(native, &args.0)
            .map_err(|reason| Self::fault(program, node, reason))?;
        let work = self.resource_work();
        let step = {
            let prelude = self.prelude();
            let tables = program.tables.borrow();
            let ctx = Ctx {
                program,
                tables: &tables,
                prelude: &prelude,
                natives: &natives,
                globals: &self.globals,
                result: shape
                    .as_ref()
                    .map(super::shape::InvocationShape::result),
                shape: if self.has_checked_context() {
                    shape.as_ref()
                } else {
                    None
                },
                checked: self.has_checked_context(),
                work: &work,
            };
            natives.call(op, core::mem::take(&mut args.0), &ctx)
        };
        self.pay(work.spent())
            .map_err(|reason| Self::fault(program, node, reason))?;
        match step {
            Ok(Step::Done(value)) => self.deliver(program, value, back),
            Ok(Step::Start(pending)) => {
                self.start(program, pending, Start::shaped(back, node, shape))
            }
            Ok(Step::Call(_)) => unreachable!("a native starts as a frame"),
            Ok(Step::AdmitArgument { .. }) => unreachable!(
                "argument guards start only in their private queue"
            ),
            Ok(Step::Fault(reason)) | Err(reason) => {
                Err(Self::fault(program, node, reason))
            }
        }
    }

    fn bound_types(
        &mut self,
        program: &mir::Program,
        types: &[hir::Type],
        bindings: &[(usize, hir::Type)],
    ) -> Result<Vec<hir::Type>, Reason> {
        let work = self.resource_work();
        let mut copied = crate::hir::owned::Forest::default();
        let result = (|| {
            let tables = program.tables.borrow();
            for ty in types {
                let ty = typework::substitute_bindings(
                    ty, bindings, &tables, &work,
                )?;
                copied.0.push(ty);
            }
            Ok::<_, Reason>(())
        })();
        self.pay(work.spent())?;
        result?;
        Ok(core::mem::take(&mut copied.0))
    }
}
