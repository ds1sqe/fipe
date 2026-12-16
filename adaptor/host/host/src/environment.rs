//! The std host's `environment` rows: the script's arguments, variables
//! and working context as the embedder supplies and grants them. The rows are bound
//! only by [`crate::Host::offers`]; [`crate::Host::answer`] has none.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::answer::constructor;
use fipe_base::error::{hst, Entry, Kind};
use fipe_hir::hir::Tables;
use fipe_value::value::{Prelude, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt,
    rc::Rc,
};

/// At most this many arguments.
pub const MAX_ARGS: usize = 4096;
/// At most this many bytes in one argument.
pub const MAX_ARG_BYTES: usize = 65_536;
/// At most this many bytes in all arguments together.
pub const MAX_ARGS_BYTES: usize = 1 << 20;
/// At most this many Unicode scalars in the working context, a portable
/// path's limit.
pub const MAX_CWD_SCALARS: usize = 4096;
/// Maximum number of variables in the environment map.
pub const MAX_VARS: usize = 4096;
/// At most this many bytes in one variable's name.
pub const MAX_NAME_BYTES: usize = 4096;
/// At most this many bytes in one variable's value.
pub const MAX_VALUE_BYTES: usize = 65_536;
/// At most this many bytes in the names and values `env.vars` answers.
pub const MAX_VARS_BYTES: usize = 1 << 20;

/// The variable names `env.get` may read or `env.vars` may list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum EnvScope {
    /// None: the member answers `Err Denied`.
    #[default]
    Nothing,
    Everything,
    Names(BTreeSet<String>),
}

impl EnvScope {
    fn admits(&self, name: &str) -> bool {
        match self {
            Self::Nothing => false,
            Self::Everything => true,
            Self::Names(names) => names.contains(name),
        }
    }
}

/// Which `environment` members answer; a supplied but ungranted member
/// answers `Err Denied`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvGrants {
    pub args: bool,
    pub cwd: bool,
    pub get: EnvScope,
    pub vars: EnvScope,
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

impl ArgsError {
    /// The entry for this argument check.
    ///
    /// ```
    /// use fipe_host::ArgsError;
    /// assert_eq!(ArgsError::Count.entry().id, "HST014");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Count => &hst::ARGUMENT_COUNT,
            Self::Length(_) => &hst::ARGUMENT_LENGTH,
            Self::Total => &hst::ARGUMENT_TOTAL,
            Self::Nul(_) => &hst::ARGUMENT_NUL,
        }
    }

    /// The kind of this argument error.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_host::ArgsError;
    /// assert_eq!(ArgsError::Total.kind(), Kind::Limit);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }

    /// The label and detail for a tool to print.
    ///
    /// ```
    /// use fipe_host::Environment;
    /// let error = Environment::new().with_args(vec!["a\0b".into()]).unwrap_err();
    /// assert_eq!(error.diagnostic().to_string(),
    ///     "error[HST017] host.argument-nul: argument 0 contains NUL");
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}: {self}", self.entry().label()))
    }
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
    /// The application's variables, read and validated at each call.
    variables: Option<Rc<RefCell<BTreeMap<String, String>>>>,
    pub grants: EnvGrants,
}

impl Environment {
    /// Nothing supplied, nothing granted.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            args: None,
            cwd: None,
            variables: None,
            grants: EnvGrants {
                args: false,
                cwd: false,
                get: EnvScope::Nothing,
                vars: EnvScope::Nothing,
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

    /// The same environment reading `env.get` and `env.vars` from
    /// `variables`. The embedder keeps a clone to change them between
    /// calls; one it drops leaves a snapshot.
    #[must_use]
    pub fn with_variables(
        mut self,
        variables: Rc<RefCell<BTreeMap<String, String>>>,
    ) -> Self {
        self.variables = Some(variables);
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

    /// `environment.get`.
    pub(crate) fn get(
        &self,
        tables: &Tables,
        arguments: &[Value],
    ) -> Result<Value, String> {
        let [Value::Text(name)] = arguments else {
            return Err(String::from("environment.get takes one name"));
        };
        reply(tables, self.lookup(name, &Prelude::new(tables)))
    }

    /// Check availability, scope and name before reading the map. Even a
    /// malformed name outside the scope gets `Denied` without a read.
    /// Release the borrow before building the reply.
    fn lookup(
        &self,
        name: &str,
        prelude: &Prelude,
    ) -> Result<Value, &'static str> {
        let variables = self.variables.as_ref().ok_or("Unavailable")?;
        if !self.grants.get.admits(name) {
            return Err("Denied");
        }
        valid_name(name)?;
        let variables =
            variables.try_borrow().map_err(|_| "ProviderFailure")?;
        count(&variables)?;
        match variables.get(name) {
            None => Ok(prelude.nothing()),
            Some(value) => {
                valid_value(value)?;
                Ok(prelude.just(Value::text(value)))
            }
        }
    }

    /// `environment.vars`.
    pub(crate) fn vars(&self, tables: &Tables) -> Result<Value, String> {
        reply(tables, self.list())
    }

    /// The readable variables by name, each checked as it is read; any
    /// failure discards the whole vector.
    fn list(&self) -> Result<Value, &'static str> {
        let variables = self.variables.as_ref().ok_or("Unavailable")?;
        if self.grants.vars == EnvScope::Nothing {
            return Err("Denied");
        }
        let variables =
            variables.try_borrow().map_err(|_| "ProviderFailure")?;
        count(&variables)?;
        let mut total = 0;
        let mut rows = Vec::new();
        for (name, value) in variables
            .iter()
            .filter(|(name, _)| self.grants.vars.admits(name))
        {
            total += name.len() + value.len();
            if total > MAX_VARS_BYTES {
                return Err("LimitExceeded");
            }
            valid_name(name)?;
            valid_value(value)?;
            rows.push(Value::Tuple(Rc::new(vec![
                Value::text(name),
                Value::text(value),
            ])));
        }
        Ok(Value::seq(rows))
    }
}

/// Check the number of variables before reading any of them.
fn count(variables: &BTreeMap<String, String>) -> Result<(), &'static str> {
    if variables.len() > MAX_VARS {
        Err("LimitExceeded")
    } else {
        Ok(())
    }
}

fn valid_name(name: &str) -> Result<(), &'static str> {
    if name.len() > MAX_NAME_BYTES {
        Err("LimitExceeded")
    } else if name.is_empty() || name.contains(['\0', '=']) {
        Err("InvalidName")
    } else {
        Ok(())
    }
}

fn valid_value(value: &str) -> Result<(), &'static str> {
    if value.len() > MAX_VALUE_BYTES {
        Err("LimitExceeded")
    } else if value.contains('\0') {
        Err("InvalidText")
    } else {
        Ok(())
    }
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
