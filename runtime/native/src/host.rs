//! The host of a run: the pipe, or the std host in the process.
//!
//! With a pipe the program writes frames on fd 3 and reads replies on
//! fd 4, each a length of eight bytes little-endian, then the payload
//! `codec` defines. A host call writes a `Call` frame and blocks on
//! its reply; the run's end writes a `Done` frame. Without fd 3 the
//! std host (`fipe-host`) answers in the process, built as `fipe run`
//! builds it for the program's profile, and each call goes through the
//! machine that admitted the run. Under Legacy the working directory
//! and `FIPE_ALLOW_WRITE`'s directories are the write roots and the
//! arguments after the program's name are `cli.args`; under Standard
//! they are granted to `env.args`. The output goes to the standard
//! streams.
#![deny(clippy::wildcard_enum_match_arm)]

use fipe_admit::admit::{CheckedMachine, ExternalCall, RunLimits, Store};
use fipe_base::error::{hst, nat, Entry};
use fipe_embed::embed::{Reply, Request};
use fipe_hir::hir::{self, Tables};
use fipe_host::{EnvGrants, Environment, Policy, SourceProfile, TimeGroups};
use fipe_host_runner::PrepareProfile;
use fipe_native::codec::{self, Frame};
use fipe_value::value::Value;
use std::{
    fmt,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
};

/// The machine that admits a run for the std host and dispatches its
/// calls.
pub type Machine = CheckedMachine<'static, fipe_host::Host, Reply>;

/// Every time group, which `fipe run` grants under Legacy and Standard.
const TIME: TimeGroups = TimeGroups {
    monotonic: true,
    wall: true,
    timer: true,
};

/// Why a host call got no reply.
#[derive(Debug)]
pub enum Error {
    /// No host pipe is connected.
    Absent,
    Io(io::Error),
    Codec(codec::Error),
}

impl Error {
    const fn entry(&self) -> &'static Entry {
        match self {
            // A call or final send needs the active pipe. A prior error
            // is reported before startup can attempt a final send.
            Self::Absent => &nat::DEFECT,
            Self::Io(_) => &nat::PIPE_IO,
            Self::Codec(error) => error.entry(),
        }
    }

    #[cfg(test)]
    const fn kind(&self) -> fipe_base::error::Kind {
        self.entry().kind
    }

    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}: {self}", self.entry().label()))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absent => f.write_str("no host is connected"),
            Self::Io(error) => write!(
                f,
                "the host pipe failed: {}",
                nat::visible(&error.to_string())
            ),
            Self::Codec(error) => write!(f, "{error}"),
        }
    }
}

/// Who answers the run's calls.
pub enum Host {
    /// The two ends of the pipe.
    Pipe {
        requests: File,
        replies: File,
        /// Retain the first cause until startup reports it instead of Done.
        failed: Option<Rc<Error>>,
    },
    /// The std host, its output streamed to stdout and stderr, and the
    /// machine that uses the host's offers.
    Std(Box<fipe_host::Host>, Box<Machine>),
}

impl Host {
    /// Open the pipe on fds 3 and 4 through `/dev/fd`. If fd 3 is closed,
    /// use the std host for `profile` and an idle machine over its handler
    /// table. Reuse checked declarations from `store` when available.
    ///
    /// # Errors
    /// When a write root cannot be resolved, a Standard argument is not
    /// UTF-8 or exceeds the environment's limits, or the host cannot
    /// build its offers.
    pub fn open(
        profile: SourceProfile,
        store: Option<&dyn Store>,
    ) -> Result<Self, String> {
        let requests = OpenOptions::new().write(true).open("/dev/fd/3");
        let replies = File::open("/dev/fd/4");
        if let Some((requests, replies)) = requests.ok().zip(replies.ok()) {
            return Ok(Self::Pipe {
                requests,
                replies,
                failed: None,
            });
        }
        Self::std(profile, store)
    }

    /// The std host for `profile` and an idle machine over its handler
    /// table, whatever fds are open.
    ///
    /// # Errors
    /// As [`Self::open`], but for the pipe.
    pub fn std(
        profile: SourceProfile,
        store: Option<&dyn Store>,
    ) -> Result<Self, String> {
        let host = match profile {
            SourceProfile::Legacy => legacy()?,
            SourceProfile::Standard => fipe_host::Host::new(Policy::none())
                .with_environment(standard()?)
                .with_time(TIME),
            SourceProfile::None => fipe_host::Host::new(Policy::none())
                .with_environment(Environment::new()),
        };
        let host = host.streaming(io::stdout(), io::stderr());
        let table =
            fipe_host::Host::offers(profile.checked_declarations(store))
                .map_err(|error| {
                    format!(
                        "the host's offers were refused: {}",
                        error.diagnostic()
                    )
                })?;
        let machine = CheckedMachine::new(Rc::new(table), None);
        Ok(Self::Std(Box::new(host), Box::new(machine)))
    }

    /// Ask the host a call, with the main lines kept so far; its reply.
    /// `node` is the call terminator's node, `result` the call's result
    /// type and `meanings` the calling frame's witnesses, which the std
    /// host's machine checks the call against before any handler runs.
    pub fn call(
        &mut self,
        request: &Request,
        (node, result, meanings): (usize, &hir::Type, &[hir::Type]),
        lines: &[(usize, Value)],
        tables: &Tables,
    ) -> Result<Result<Value, String>, Rc<Error>> {
        match self {
            Self::Std(host, machine) => {
                host.sink.lines(lines, tables);
                if let Err(error) = host.flush() {
                    return Ok(Err(format!("cannot write output: {error}")));
                }
                let Request::Call {
                    declaration,
                    arguments,
                    environment,
                } = request
                else {
                    unreachable!("a run asks only for host calls")
                };
                let call = ExternalCall::new(
                    *declaration,
                    node,
                    arguments,
                    environment,
                    &[],
                    result,
                    meanings,
                );
                // Admission bound every call the program makes, so only a
                // call it did not admit is refused here, with no effect.
                let reply = match machine.dispatch_external(
                    host,
                    call,
                    RunLimits::default(),
                ) {
                    Ok(reply) => reply,
                    Err(error) => {
                        return Ok(Err(format!(
                            "the run cannot continue: {}",
                            error.diagnostic()
                        )))
                    }
                };
                let flushed = host.flush();
                match (reply, flushed) {
                    (Reply::Value(Err(reason)), _) => Ok(Err(reason)),
                    (_, Err(error)) => {
                        Ok(Err(format!("cannot write output: {error}")))
                    }
                    (Reply::Value(value), Ok(())) => Ok(value),
                    (Reply::File(_), Ok(())) => {
                        unreachable!("a run asks only for host calls")
                    }
                }
            }
            Self::Pipe {
                failed: Some(_), ..
            } => Err(Rc::new(Error::Absent)),
            Self::Pipe { .. } => {
                let frame = Frame::Call {
                    request: request.clone(),
                    lines: lines.to_vec(),
                };
                let result = self.send(&frame).and_then(|()| {
                    let Self::Pipe { replies, .. } = self else {
                        unreachable!("the pipe the frame went down")
                    };
                    read_reply(replies)
                });
                result.map_err(|error| {
                    let Self::Pipe { failed, .. } = self else {
                        unreachable!()
                    };
                    let error = Rc::new(error);
                    *failed = Some(Rc::clone(&error));
                    error
                })
            }
        }
    }

    /// Write one frame on the pipe.
    pub fn send(&mut self, frame: &Frame) -> Result<(), Error> {
        let Self::Pipe {
            requests,
            failed: None,
            ..
        } = self
        else {
            return Err(Error::Absent);
        };
        let payload = frame.encode().map_err(Error::Codec)?;
        let mut out = (payload.len() as u64).to_le_bytes().to_vec();
        out.extend(payload);
        requests.write_all(&out).map_err(Error::Io)
    }
}

/// The Legacy std host: the working directory and `FIPE_ALLOW_WRITE`'s
/// directories are the write roots, the arguments are `cli.args`.
fn legacy() -> Result<fipe_host::Host, String> {
    let allow: Vec<PathBuf> = std::env::var_os("FIPE_ALLOW_WRITE")
        .map(|dirs| std::env::split_paths(&dirs).collect())
        .unwrap_or_default();
    let policy = Policy::new(Path::new("."), &allow).map_err(|error| {
        format!(
            "the write roots: {}: {}",
            nat::WRITE_ROOTS.label(),
            nat::visible(&error.to_string())
        )
    })?;
    let args = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    Ok(fipe_host::Host::new(policy).with_args(args).with_time(TIME))
}

/// The Standard environment: the arguments supplied and granted, as
/// `fipe run --host-profile standard` supplies them; `get`, `vars` and
/// `cwd` stay unavailable.
fn standard() -> Result<Environment, String> {
    let args = std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string().map_err(|arg| {
                let shown = arg.as_encoded_bytes().escape_ascii();
                format!(
                    "{}: argument {shown} is not UTF-8",
                    hst::ARGUMENT_UTF8.label()
                )
            })
        })
        .collect::<Result<_, _>>()?;
    let mut environment =
        Environment::new().with_args(args).map_err(|error| {
            format!("the program's arguments: {}", error.diagnostic())
        })?;
    environment.grants = EnvGrants {
        args: true,
        ..EnvGrants::default()
    };
    Ok(environment)
}

#[cfg(test)]
impl Host {
    /// Tests without calls use a pipe over `/dev/null`. No host offers
    /// are needed.
    pub fn unreached() -> Self {
        let null =
            || OpenOptions::new().read(true).write(true).open("/dev/null");
        Self::Pipe {
            requests: null().unwrap(),
            replies: null().unwrap(),
            failed: None,
        }
    }
}

fn read_reply(replies: &mut impl Read) -> Result<Result<Value, String>, Error> {
    let mut length = [0; 8];
    replies.read_exact(&mut length).map_err(Error::Io)?;
    let announced = u64::from_le_bytes(length);
    if announced > codec::MAX_REPLY_BYTES {
        return Err(Error::Codec(codec::Error::TooLong(announced)));
    }
    let length = usize::try_from(announced)
        .map_err(|_| Error::Codec(codec::Error::Malformed))?;
    let mut payload = vec![0; length];
    replies.read_exact(&mut payload).map_err(Error::Io)?;
    codec::decode_reply(&payload).map_err(Error::Codec)
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod reply_tests;
