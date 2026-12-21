//! The std host provides filesystem, environment and time operations under
//! its [`Policy`]. [`Host::offers`] binds them to checked declarations.
//! Drivers use [`Host::answer`] and [`Sink`] to handle requests and output.
//! The `fipe-host-runner` crate loads scripts and runs them on this host.
#![forbid(unsafe_code)]

pub mod format;

mod answer;
mod environment;
mod policy;
mod sink;
mod time;

pub use environment::{
    ArgsError, EnvGrants, EnvScope, Environment, MAX_ARGS, MAX_ARGS_BYTES,
    MAX_ARG_BYTES, MAX_CWD_SCALARS, MAX_NAME_BYTES, MAX_VALUE_BYTES, MAX_VARS,
    MAX_VARS_BYTES,
};
pub use fipe_host_runtime::time::TimeGroups;
pub use policy::Policy;
pub use sink::{display_path, located, located_refusal, Sink};

use fipe_base::meter::declarations::Limits;
use fipe_embed::embed::Reply;
use fipe_hir::hir;
use fipe_host_contract::{declarations, offers::Offers, CheckedDeclarations};
use fipe_semantic::decl::{self, Declarations};
use std::{
    cell::OnceCell,
    io::{self, Write},
    path::PathBuf,
    rc::Rc,
    sync::OnceLock,
};

const SOURCES: &[(&str, &str)] = &[
    ("commands", include_str!("../decl/commands.fipe")),
    ("fs", include_str!("../decl/fs.fipe")),
    ("sys", include_str!("../decl/sys.fipe")),
    ("cli", include_str!("../decl/cli.fipe")),
    ("text", include_str!("../decl/text.fipe")),
    // The canonical time text, `time_types` before `time_effects`.
    declarations::time::DECLARATIONS[0],
    declarations::time::DECLARATIONS[1],
];

/// The std host's declaration files by namespace, `commands` first.
#[must_use]
pub const fn sources() -> &'static [(&'static str, &'static str)] {
    SOURCES
}

/// Which host declarations and prepared library sources a script is
/// checked against, and so which handler table runs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SourceProfile {
    /// The std host's own declarations, [`sources`]; no library.
    #[default]
    Legacy,
    /// The portable library `std` (`std.path`, `std.codec.json`,
    /// `std.env`, `std.time`) over the time and environment declarations.
    Standard,
    /// The path-and-JSON library `fipe_library::library::SOURCES` over no host
    /// declarations.
    None,
}

const STANDARD_DECLARATIONS: &[(&str, &str)] = &[
    declarations::time::DECLARATIONS[0],
    declarations::time::DECLARATIONS[1],
    declarations::env::DECLARATIONS[0],
];

// Only the fixed compiled sources populate these templates, one per
// profile; callers own deep clones.
static DECLARATIONS: [OnceLock<Declarations>; 3] =
    [OnceLock::new(), OnceLock::new(), OnceLock::new()];

impl SourceProfile {
    /// The host declaration files by namespace, as [`sources`] gives
    /// Legacy's.
    #[must_use]
    pub const fn declaration_sources(
        self,
    ) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Legacy => SOURCES,
            Self::Standard => STANDARD_DECLARATIONS,
            Self::None => &[],
        }
    }

    /// The host declarations, loaded from [`Self::declaration_sources`].
    ///
    /// # Panics
    /// When a declaration file does not load, a defect the tests catch.
    #[must_use]
    pub fn declarations(self) -> Declarations {
        DECLARATIONS[self as usize]
            .get_or_init(|| parse_declarations(self.declaration_sources()))
            .clone()
    }
}

/// The std host's declarations, loaded from [`sources`].
///
/// # Panics
/// When a declaration file does not load, a defect the tests catch.
#[must_use]
pub fn declarations() -> Declarations {
    SourceProfile::Legacy.declarations()
}

fn parse_declarations(sources: &[(&str, &str)]) -> Declarations {
    let mut declarations = Declarations::new();
    for (name, text) in sources {
        let loaded = if *name == "commands" {
            declarations.commands(text)
        } else {
            declarations.module(name, text)
        };
        if let Err(errors) = loaded {
            panic!(
                "the std host's declarations: {}",
                decl::diagnostics(name, text, &errors)
            );
        }
    }
    declarations
}

/// The std host's checked declarations, ready for [`Host::offers`].
///
/// # Panics
/// Panics if the built-in declarations fail to check.
#[must_use]
pub fn checked_declarations() -> CheckedDeclarations {
    CheckedDeclarations::check(&declarations(), &[], Limits::default())
        .unwrap_or_else(|error| {
            panic!("the Legacy declarations: {}", error.diagnostic())
        })
}

/// The std host over runs: its policy, the script's arguments, the
/// resources `sys.lookup` numbered and the current run's output.
pub struct Host {
    #[doc(hidden)]
    pub policy: Policy,
    args: Vec<String>,
    resources: Vec<PathBuf>,
    /// The output of the run in progress, or the last one; empty so
    /// far as [`Host::flush`] has moved it to the streams.
    pub sink: Sink,
    /// Where [`Host::flush`] writes the success and error output.
    streams: Option<(Box<dyn Write>, Box<dyn Write>)>,
    /// The first stream failure. The supported API clears it only when
    /// replacing the writers. This hidden field is outside the supported
    /// API and open only for `fipe-host-runner`.
    #[doc(hidden)]
    pub output_error: Option<Box<(io::ErrorKind, String)>>,
    /// The first checked run for each [`SourceProfile`] builds the
    /// host's offers from the checked declarations with [`Host::offers`].
    /// The declarations are compiled in, so later runs can reuse the
    /// offers. This hidden field is outside the supported API and open
    /// only for `fipe-host-runner`.
    #[doc(hidden)]
    pub offers_by_source: [OnceCell<Rc<Offers<'static, Self, Reply>>>; 3],
    /// The time grants and the clock `time_effects` reads.
    #[doc(hidden)]
    pub time: time::Time,
    /// What the `environment` rows answer; see [`Host::with_environment`].
    environment: Environment,
    /// Where the host caches checked declarations. See
    /// `fipe_host_runner::HostRun::with_cache`.
    #[doc(hidden)]
    pub cache: Option<PathBuf>,
}

impl Host {
    /// A host under a policy, with no arguments.
    #[must_use]
    pub const fn new(policy: Policy) -> Self {
        Self {
            policy,
            args: Vec::new(),
            resources: Vec::new(),
            sink: Sink::new(),
            streams: None,
            output_error: None,
            offers_by_source: [
                OnceCell::new(),
                OnceCell::new(),
                OnceCell::new(),
            ],
            time: time::Time::new(),
            environment: Environment::new(),
            cache: None,
        }
    }

    /// The same host writing its output to `out` and `err` as a run
    /// makes it: before request effects, after each host call and at
    /// the run's end. The observation's output is then empty. In the
    /// supported API, replacing the writers here clears a failed pair's
    /// error. The hidden error field is outside the supported API and
    /// open only for `fipe-host-runner`.
    #[must_use]
    pub fn streaming(
        mut self,
        out: impl Write + 'static,
        err: impl Write + 'static,
    ) -> Self {
        self.streams = Some((Box::new(out), Box::new(err)));
        self.output_error = None;
        self
    }

    /// Move the sink's output to the streams, when there are any.
    ///
    /// Streaming buffers are consumed before writing. An error discards unwritten
    /// bytes and poisons both writers; later flushes return the first error without
    /// writing. Replace the writers with [`Host::streaming`] to recover.
    ///
    /// # Errors
    /// The first writer error; no delivery or recovery of its unwritten tail is promised.
    pub fn flush(&mut self) -> io::Result<()> {
        let Some((out, err)) = &mut self.streams else {
            return Ok(());
        };
        let success = std::mem::take(&mut self.sink.success);
        let error = std::mem::take(&mut self.sink.error);
        if let Some((kind, message)) = self.output_error.as_deref() {
            return Err(io::Error::new(*kind, message.clone()));
        }
        let written: io::Result<()> = (|| {
            if !success.is_empty() {
                out.write_all(&success)?;
                out.flush()?;
            }
            if !error.is_empty() {
                err.write_all(&error)?;
                err.flush()?;
            }
            Ok(())
        })();
        if let Err(error) = &written {
            self.output_error =
                Some(Box::new((error.kind(), error.to_string())));
        }
        written
    }

    /// The same host, `cli.args` answering these arguments.
    #[must_use]
    pub fn with_args(mut self, args: Vec<String>) -> Self {
        self.args = args;
        self
    }

    /// The same host, `time_effects` calls granted by group. A new host
    /// grants none: each call answers `Err Denied` and samples nothing.
    #[must_use]
    pub const fn with_time(mut self, grants: TimeGroups) -> Self {
        self.time.grants = grants;
        self
    }

    /// The same host, the `environment` rows of [`Host::offers`]
    /// answering from `environment`. A new host supplies nothing: each
    /// row answers `Err Unavailable`. [`Host::answer`] has no
    /// `environment` row.
    #[must_use]
    pub fn with_environment(mut self, environment: Environment) -> Self {
        self.environment = environment;
        self
    }
    /// The environment the next `environment` call reads, to supply or
    /// revoke between calls.
    pub const fn environment_mut(&mut self) -> &mut Environment {
        &mut self.environment
    }

    /// Drive the engine: the parked call's reply once its job has
    /// published and been joined, built over the run's `tables`; `None`
    /// while it is not ready or nothing is parked.
    pub fn poll(&mut self, tables: &hir::Tables) -> Option<Reply> {
        self.time.poll(tables)
    }

    /// How long a driver with its own events may wait before polling
    /// again: until the parked due, or 1 ms while the due has passed
    /// and its job has not yet published or its finished job is not yet
    /// joined; `None` when nothing is parked.
    #[must_use]
    pub fn park_timeout(&self) -> Option<std::time::Duration> {
        self.time.park_timeout()
    }

    /// Block until the parked call may be ready, for a driver with no
    /// other events; returns at once when nothing is parked.
    pub fn wait(&self) {
        self.time.wait();
    }

    /// Stop the parked operation, whose call will not be answered: its
    /// job is told to stop and is joined by a later poll or
    /// [`Host::drain`] (D29). A stopped worker keeps its slot until it
    /// exits; [`Host::drain`] releases it at once.
    pub fn abandon(&mut self) {
        self.time.abandon();
    }

    /// Abandon any parked operation and join every engine job, then
    /// drop the `Instant` binding: Instants issued before are `Domain`
    /// to later readings, which bind the same clock source afresh. For
    /// reset, terminate and exit.
    pub fn drain(&mut self) {
        self.time.drain();
    }

    /// The engine's live physical jobs, for drain checks and tests.
    #[must_use]
    pub fn physical(&self) -> usize {
        self.time.physical()
    }
}

#[cfg(test)]
#[path = "lib_declaration_tests.rs"]
mod declaration_tests;
