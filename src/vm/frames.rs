//! Frames: a body with its locals, or a native in progress.
use super::{pending::Pending, Return};
use crate::{ir, mir, value::Value};
use alloc::vec::Vec;

/// A frame of the run: a body being stepped, or a native that is
/// waiting on a call it made.
#[derive(Debug)]
pub enum Frame {
    Body(BodyFrame),
    Native(NativeFrame),
}

/// A body in progress.
///
/// Witnesses are dropped iteratively. To transfer an owned field out of this
/// `Drop` type, use `core::mem::take(&mut frame.field)`.
#[derive(Debug)]
pub struct BodyFrame {
    pub body: usize,
    pub block: usize,
    /// The next statement; the terminator when past the last.
    pub statement: usize,
    pub locals: Vec<Value>,
    /// What a closure of the body captured, read by `Operand::Capture`.
    pub captures: Vec<Value>,
    /// The witnesses of the body's hidden parameters, in its order.
    pub meanings: Vec<ir::Type>,
    /// Where the body's result goes.
    pub(super) back: Return,
    /// The position a stepped run last stopped before, so a step that
    /// first runs a global's body does not stop there twice.
    pub(super) announced: Option<(usize, usize)>,
}

impl Drop for BodyFrame {
    fn drop(&mut self) {
        drop(crate::value::resource::Forest(core::mem::take(
            &mut self.meanings,
        )));
        drop(crate::value::resource::Values(core::mem::take(
            &mut self.locals,
        )));
        drop(crate::value::resource::Values(core::mem::take(
            &mut self.captures,
        )));
    }
}

/// A native waiting on a call it made; `node` is the call site, for a
/// Fault's span.
#[derive(Debug)]
pub struct NativeFrame {
    pub node: usize,
    pub(super) pending: Pending,
    pub(super) back: Return,
    /// The type of the call's destination, witnesses in place, which
    /// every move of the frame reads; `None` for a frame no call typed
    /// (a test, an application, a walk another native asked for).
    pub(super) result: Option<super::admission::InvocationShape>,
}

impl NativeFrame {
    pub(super) fn reserve(
        work: &super::resource::Work,
    ) -> Result<(), crate::value::Reason> {
        work.allocation(1, 1, 1)
    }
}

impl BodyFrame {
    pub(super) fn set_local(&mut self, index: usize, value: Value) {
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.locals[index],
            Value::Unit,
        ));
        self.locals[index] = value;
    }

    /// Reserve the frame vector slot and local initialization before caller mutation.
    pub(super) fn reserve(
        program: &mir::Program,
        body: usize,
        work: &super::resource::Work,
    ) -> Result<(), crate::value::Reason> {
        let shape = &program.bodies[body];
        work.nodes(1)?;
        work.edges(
            shape
                .locals
                .len()
                .checked_add(1)
                .ok_or(crate::value::Reason::Budget)?,
        )?;
        work.proof(
            u64::try_from(shape.locals.len())
                .map_err(|_| crate::value::Reason::Budget)?,
        )?;
        work.proof(
            u64::try_from(shape.arity)
                .map_err(|_| crate::value::Reason::Budget)?,
        )
    }

    /// A frame entering `body` with its spots filled by `args`.
    pub(super) fn new(
        program: &mir::Program,
        body: usize,
        args: Vec<Value>,
        captures: Vec<Value>,
        meanings: Vec<ir::Type>,
        back: Return,
    ) -> Self {
        let shape = &program.bodies[body];
        debug_assert_eq!(args.len(), shape.arity, "a body takes its spots");
        let mut locals = alloc::vec![Value::Unit; shape.locals.len()];
        for (spot, arg) in args.into_iter().enumerate() {
            locals[spot + 1] = arg;
        }
        Self {
            body,
            block: 0,
            statement: 0,
            locals,
            captures,
            meanings,
            back,
            announced: None,
        }
    }
}
