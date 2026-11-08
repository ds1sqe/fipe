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
/// It has no `Drop`, so its public fields can be moved out; the machine's
/// frames own every frame and release its values and witnesses
/// iteratively.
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

/// The machine's frames, the innermost last. The final owner of every
/// frame: a body frame it clears or drops releases its locals, captures
/// and witnesses without recursive drops.
#[derive(Debug)]
pub(super) struct Frames(Vec<Frame>);

impl core::ops::Deref for Frames {
    type Target = Vec<Frame>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl core::ops::DerefMut for Frames {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<'a> IntoIterator for &'a Frames {
    type Item = &'a Frame;
    type IntoIter = core::slice::Iter<'a, Frame>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl Frames {
    pub(super) const fn new() -> Self {
        Self(Vec::new())
    }

    /// Shadows `Vec::clear`, so each body frame is released.
    pub(super) fn clear(&mut self) {
        for frame in self.0.drain(..) {
            if let Frame::Body(frame) = frame {
                frame.release();
            }
        }
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        self.clear();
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
    /// Drop the frame, its values and witnesses without recursive drops.
    pub(super) fn release(self) {
        drop(crate::value::resource::Forest(self.meanings));
        drop(crate::value::resource::Values(self.locals));
        drop(crate::value::resource::Values(self.captures));
    }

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

#[cfg(test)]
mod teardown_tests {
    extern crate std;
    use super::*;
    use alloc::{boxed::Box, rc::Rc};

    fn deep_frame() -> BodyFrame {
        let mut value = Value::Unit;
        let mut ty = ir::Type::Unit;
        for _ in 0..20_000 {
            value = Value::Tuple(Rc::new(alloc::vec![value]));
            ty = ir::Type::Not(Box::new(ty));
        }
        BodyFrame {
            body: 0,
            block: 0,
            statement: 0,
            locals: alloc::vec![value.clone()],
            captures: alloc::vec![value],
            meanings: alloc::vec![ty],
            back: Return::Continue,
            announced: None,
        }
    }

    #[test]
    fn frames_release_deep_body_frames_with_constant_stack() {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                deep_frame().release();
                let mut frames = Frames::new();
                frames.push(Frame::Body(deep_frame()));
                frames.clear();
                assert!(frames.is_empty());
                frames.push(Frame::Body(deep_frame()));
                frames.push(Frame::Body(deep_frame()));
                drop(frames);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
