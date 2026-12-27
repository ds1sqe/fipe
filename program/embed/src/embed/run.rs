mod catalogue;

use super::{Reply, Request};
use crate::{
    hir, mir,
    token::Span,
    value::{Reason, Value},
};
use alloc::vec::Vec;
use core::fmt;

/// A run that ended: the reason, at the node whose span this is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    /// The node's span, in the source `namespace` names.
    pub span: Span,
    /// The source the span is in, by `tables.namespaces`: `main` or
    /// `line N` for a session's lines, a file module's stem, a host
    /// module's name, `commands`, or `prelude`.
    pub namespace: usize,
    pub reason: Reason,
}

/// What a run observably did.
///
/// Every backend must reproduce it from the same unit and host replies
/// on a run no budget stops (`09-host.md` §Backend equivalence); where
/// a budget stops a run, and what it charged, are not part of it. A
/// host driver assembles it: the success and error output are the
/// bytes its sink policy wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub result: Result<Value, Fault>,
    pub trace: Vec<(Request, Reply)>,
    pub success: Vec<u8>,
    pub error: Vec<u8>,
}

/// Where a stepped run stopped (`Machine::begin`).
///
/// Stops are not observations: a stepped run makes the same host
/// requests, in the same order, and charges the same units as `run`.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    /// The top body frame is about to run the statement or terminator
    /// of IR node `node`; a block's charge is not a stop.
    Before(usize),
    /// The statement or call of IR node `node` wrote this value into
    /// its frame: an assignment, or a call's result landing in its
    /// destination. A marked pipe's or `||`'s result is one, whichever
    /// side it took.
    After(usize, Value),
    /// The run waits on a host request; `Machine::answer` replies.
    Request(Request),
    /// The run ended with its value or Fault.
    Done(Result<Value, Fault>),
}

impl Stop {
    /// Let go of the stop without a deep stack, as [`Value::release`] does:
    /// for a host that gave up the run, and may be the last to hold them.
    pub fn release(self) {
        match self {
            Self::After(_, value) | Self::Done(Ok(value)) => value.release(),
            Self::Request(request) => request.release(),
            Self::Before(_) | Self::Done(Err(_)) => (),
        }
    }
}

/// Why a run cannot take host input: its last top-level line is not a
/// function of one open spot.
///
/// `spots` is how many open spots the line
/// has: `0` for a value that is not a function, a binding, or no line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputError {
    pub spots: usize,
}

/// The type of the spot host input enters: the program's last
/// top-level line must be a function of one open spot
/// (`09-host.md` §Input, output and observation).
///
/// # Errors
/// [`InputError`] with the line's open spots when it has another
/// number of them.
pub fn input_spot(program: &mir::Program) -> Result<hir::Type, InputError> {
    let tables = program.tables.borrow();
    borrowed_input_spot(program, &tables).cloned()
}

pub fn borrowed_input_spot<'a>(
    program: &'a mir::Program,
    tables: &'a hir::Tables,
) -> Result<&'a hir::Type, InputError> {
    let mut ty = &program.bodies[program.main].locals[0].ty;
    let mut spots = 0;
    let mut spot = None;
    loop {
        match ty {
            hir::Type::Session(index) => {
                match tables.session_meanings.get(*index) {
                    Some(Some(fixed)) => ty = fixed,
                    _ => break,
                }
            }
            hir::Type::Function { parameter, result } => {
                spots += 1;
                spot.get_or_insert(parameter);
                ty = result;
            }
            _ => break,
        }
    }
    match spot {
        Some(spot) if spots == 1 => Ok(spot.as_ref()),
        _ => Err(InputError { spots }),
    }
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "host input enters a last line that is a function of one open \
             spot; ",
        )?;
        match self.spots {
            0 => f.write_str("this one is not a function"),
            spots => write!(f, "this one has {spots}"),
        }
    }
}
