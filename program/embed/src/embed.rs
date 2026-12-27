//! The embedding boundary. The crate calls nothing: every effect is a
//! [`Request`] returned to the driver, every answer a [`Reply`] passed
//! back. `Documentation/api/09-embed.md` owns the protocol.

#[doc(hidden)]
pub mod run;

use crate::value::Value;
use alloc::{string::String, vec::Vec};

/// An effect the crate needs from its driver.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// The source of the file module `stem`; the driver maps the stem to
    /// a path.
    File { stem: String },
    /// A call of the host declaration `declaration` (an index into the
    /// unit's `tables.declarations`) with its arguments in spot order,
    /// under the environment the enclosing `with` blocks opened: keys
    /// index `tables.keys`, outermost first.
    Call {
        declaration: usize,
        arguments: Vec<Value>,
        environment: Vec<(usize, Value)>,
    },
}
impl Request {
    /// Let the arguments and the environment of a call go without a deep
    /// stack, as [`Value::release`] does with one value.
    ///
    /// ```
    /// use fipe_embed::embed::Request;
    /// use fipe_value::value::Value;
    ///
    /// let nested = (0..1_000_000)
    ///     .fold(Value::seq(Vec::new()), |inner, _| Value::seq(vec![inner]));
    /// let request = Request::Call {
    ///     declaration: 0,
    ///     arguments: vec![nested.clone()],
    ///     environment: vec![(0, nested)],
    /// };
    /// request.release();
    /// ```
    pub fn release(self) {
        // Name every field: a new one with values must be let go here too.
        match self {
            Self::File { stem: _ } => (),
            Self::Call {
                declaration: _,
                arguments,
                environment,
            } => {
                arguments.into_iter().for_each(Value::release);
                for (_, value) in environment {
                    value.release();
                }
            }
        }
    }
}

/// The driver's answer to the pending [`Request`].
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// The requested file's text, or `None` when it does not exist.
    File(Option<String>),
    /// A host call's value, or the message of its failure, which Faults
    /// the run.
    Value(Result<Value, String>),
}
impl From<Result<Value, String>> for Reply {
    fn from(result: Result<Value, String>) -> Self {
        Self::Value(result)
    }
}

/// A step that either needs an effect or has finished.
#[must_use]
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome<T> {
    Request(Request),
    Done(T),
}
