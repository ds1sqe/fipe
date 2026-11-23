//! The std host's `environment` rows: the script's arguments and working
//! context as the embedder supplies and grants them. The rows are bound
//! only by [`crate::Host::profile`]; [`crate::Host::answer`] has none.
use crate::answer::constructor;
use fipe::{
    ir::Tables,
    value::{Prelude, Value},
};
use std::{fmt, rc::Rc};

/// At most this many arguments.
pub const MAX_ARGS: usize = 4096;
/// At most this many bytes in one argument.
pub const MAX_ARG_BYTES: usize = 65_536;
/// At most this many bytes in all arguments together.
pub const MAX_ARGS_BYTES: usize = 1 << 20;
/// At most this many Unicode scalars in the working context, a portable
/// path's limit.
pub const MAX_CWD_SCALARS: usize = 4096;

/// Which `environment` members answer; a supplied but ungranted member
/// answers `Err Denied`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EnvGrants {
    pub args: bool,
    pub cwd: bool,
}

/// Why [`Environment::with_args`] refused the arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgsError {
    /// More than [`MAX_ARGS`] arguments.
    Count,
    /// The argument at this index has more than [`MAX_ARG_BYTES`] bytes.
    Length(usize),
    /// More than [`MAX_ARGS_BYTES`] bytes in all.
    Total,
    /// The argument at this index contains NUL.
    Nul(usize),
}

impl fmt::Display for ArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Count => write!(f, "more than {MAX_ARGS} arguments"),
            Self::Length(at) => {
                write!(f, "argument {at} exceeds {MAX_ARG_BYTES} bytes")
            }
            Self::Total => {
                write!(f, "the arguments exceed {MAX_ARGS_BYTES} bytes")
            }
            Self::Nul(at) => write!(f, "argument {at} contains NUL"),
        }
    }
}

impl std::error::Error for ArgsError {}

/// The supplied environment and its grants. Nothing is read from the
/// process: an unsupplied member answers `Err Unavailable`.
#[derive(Clone, Debug, Default)]
pub struct Environment {
    /// The validated `Vec<String>`, built once; each reply shares it.
    args: Option<Value>,
    cwd: Option<Rc<String>>,
    pub grants: EnvGrants,
}

impl Environment {
    /// Nothing supplied, nothing granted.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            args: None,
            cwd: None,
            grants: EnvGrants {
                args: false,
                cwd: false,
            },
        }
    }

    /// The same environment supplying these arguments to `env.args`.
    ///
    /// # Errors
    /// The first bound the arguments exceed, the count checked before
    /// anything is read.
    pub fn with_args(mut self, args: Vec<String>) -> Result<Self, ArgsError> {
        if args.len() > MAX_ARGS {
            return Err(ArgsError::Count);
        }
        let mut total = 0;
        for (at, arg) in args.iter().enumerate() {
            if arg.len() > MAX_ARG_BYTES {
                return Err(ArgsError::Length(at));
            }
            if arg.contains('\0') {
                return Err(ArgsError::Nul(at));
            }
            total += arg.len();
        }
        if total > MAX_ARGS_BYTES {
            return Err(ArgsError::Total);
        }
        self.args = Some(Value::seq(
            args.into_iter()
                .map(|arg| Value::Text(Rc::new(arg)))
                .collect(),
        ));
        Ok(self)
    }

    /// The same environment supplying this working context to `env.cwd`,
    /// as written; its bounds are checked at each call.
    #[must_use]
    pub fn with_cwd(mut self, cwd: String) -> Self {
        self.cwd = Some(Rc::new(cwd));
        self
    }

    /// `environment.args`.
    pub(crate) fn args(&self, tables: &Tables) -> Result<Value, String> {
        let outcome = match &self.args {
            None => Err("Unavailable"),
            Some(_) if !self.grants.args => Err("Denied"),
            Some(args) => Ok(args.clone()),
        };
        reply(tables, outcome)
    }

    /// `environment.cwd`: availability, grant, size, then content.
    pub(crate) fn cwd(&self, tables: &Tables) -> Result<Value, String> {
        let outcome = match &self.cwd {
            None => Err("Unavailable"),
            Some(_) if !self.grants.cwd => Err("Denied"),
            Some(cwd) if cwd.chars().nth(MAX_CWD_SCALARS).is_some() => {
                Err("LimitExceeded")
            }
            Some(cwd) if cwd.contains('\0') => Err("InvalidPath"),
            Some(cwd) => Ok(Value::Text(Rc::clone(cwd))),
        };
        reply(tables, outcome)
    }
}

/// `environment.get` and `environment.vars`: no variables are supplied
/// yet.
pub fn unavailable(tables: &Tables) -> Result<Value, String> {
    reply(tables, Err("Unavailable"))
}

/// The declared `Result<_, environment.Error>` of an outcome, the error
/// by its constructor's label.
fn reply(
    tables: &Tables,
    outcome: Result<Value, &str>,
) -> Result<Value, String> {
    let prelude = Prelude::new(tables);
    match outcome {
        Ok(value) => Ok(prelude.ok(value)),
        Err(label) => constructor(tables, "environment", "Error", label)
            .map(|error| prelude.err(error))
            .ok_or_else(|| String::from("the unit names no environment.Error")),
    }
}
