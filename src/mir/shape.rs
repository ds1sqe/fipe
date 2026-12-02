//! Body shapes recorded at creation and cleanup of owned body data.
use crate::codec::codec_struct;
use crate::{hir, hir::owned::Forest, mir};
use alloc::vec::Vec;

/// Roles supplement a hidden witness's type; a length is not an arbitrary meaning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HiddenRole {
    pub(crate) length: bool,
    pub(crate) receiver: bool,
    pub(crate) callable: bool,
}

codec_struct!(HiddenRole {
    length,
    receiver,
    callable
});

pub struct CallShape {
    pub(crate) block: usize,
    pub(crate) parameters: Forest,
    pub(crate) instantiation: Option<hir::Instantiation>,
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
    pub(crate) owner: Option<hir::InstantiationTarget>,
    /// Checked evidence only; these never select stored versus generic evaluation.
    pub(crate) parameters: Vec<usize>,
    /// Leading suffix binders come from captured places, before own open binders.
    pub(crate) creator: usize,
    pub(crate) captures: Forest,
    pub(crate) callable: Forest,
    pub(crate) roles: Vec<HiddenRole>,
    pub(crate) calls: Vec<CallShape>,
    pub(crate) creations: Vec<((usize, usize), hir::Instantiation)>,
}

pub fn drain_program(program: &mut mir::Program) {
    drain_bodies(&mut program.bodies);
    drop(crate::value::resource::Values(core::mem::take(
        &mut program.constants,
    )));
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
pub fn drain_statement(statement: &mut mir::Statement) {
    if let mir::Statement::Assign(_, value) = statement {
        drain_rvalue(value);
    }
}
pub fn drain_rvalue(value: &mut mir::Rvalue) {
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
            crate::hir::owned::Predicates::drain(predicate);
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
pub fn drain_terminator(terminator: &mut mir::Terminator) {
    match terminator {
        mir::Terminator::Test { predicate, .. } => {
            crate::hir::owned::Predicates::drain(predicate);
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
pub fn drain_callee(callee: &mut mir::Callee) {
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
