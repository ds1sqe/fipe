//! `fipe`: Fipe scripts on this machine, through the std host
//! (`adaptor/host/host/README.md`).
//!
//! - `fipe run FILE [--budget N] [--allow-write DIR]... [-- ARG...]`
//!   proves a script's run against the std host's handler table, then
//!   runs it: the success output to stdout, the error output to stderr,
//!   stdin as host input when the last line takes it; exit 0 a value, 1
//!   an `Err` or a Fault, 2 when it could not run or was refused before
//!   any effect. On Unix a run reuses its check from the compilation
//!   cache (`FIPE_CACHE_DIR`, else `$XDG_CACHE_HOME/fipe` or
//!   `~/.cache/fipe`; an empty `FIPE_CACHE_DIR` disables it) and may
//!   not write into it; an unusable cache runs cold, with equal output.
//! - `--host-profile legacy|standard|none` (once) selects the source
//!   profile; legacy is the default and unchanged. `standard` checks
//!   against the portable `std` and grants `env.args` (the arguments
//!   after `--`, or unavailable with `--no-args`) and every clock, with
//!   no write root and no `get`, `vars` or `cwd`; `none` grants nothing
//!   and takes no script arguments. Both refuse `--allow-write`, a
//!   repeated `--budget`, FILE `-` and text that is not UTF-8 with
//!   exit 2 before loading.
//! - `fipe check [--host-profile ...] FILE...` checks each file; exit 0
//!   when all check, 1 when one does not, 2 when one cannot be read.
//! - `fipe repl [--strict] [--budget N] [--compile-budget N]
//!   [--allow-write DIR]...` is the REPL over the std host, granting
//!   every clock as `fipe run` does; a sleep parks its line, and Ctrl-C
//!   is read only after its due. With `--host-profile standard|none` it
//!   starts over that profile's library with no write root; standard
//!   grants `env.args`, known empty (`Ok []`), or unavailable with
//!   `--no-args`, every clock, and no `get`, `vars` or `cwd`; none
//!   grants nothing. `:host` replaces the library.
//! - `fipe doc FILE -o DIR` creates Markdown API pages in a fresh directory,
//!   without running code or documentation tests.
//! - `fipe doc` and `fipe test` take `--host-profile` (once) to read and
//!   check the source graph under that profile's library; it does not
//!   change who answers a documentation test's Host calls (`--host`).
//! - `fipe interface --package NAME --export PATH... -o FILE` writes the
//!   `.fipei` file of a library profile (`standard`, the default, or
//!   `none`) through a temporary file and a rename, and `fipe interface
//!   --check FILE --package NAME --revision N` checks that a file belongs
//!   to that library; exit 0 and no output, 1 with the catalogue entry of
//!   the cause, 2 for wrong use. It covers the libraries a profile holds,
//!   not the files of a program. `fipe interface --show FILE` prints a
//!   plain text view of a `.fipei` file (package, revision, sources, each
//!   export with its kind, documentation and declaration text), reading
//!   nothing but the file; the layout is this release's, not a promised
//!   format.
//! - `fipe help` (`--help`, `-h`) prints this usage.
//! - `fipe help error [ID|CODE]` lists families or explains one diagnostic.
//! - `fipe build FILE -o EXE [--runtime LIB] [--llvm]` builds a native
//!   executable that answers through the std host, its object from the
//!   x86-64 backend or, with `--llvm`, from LLVM IR compiled by clang;
//!   the runtime archive is `--runtime` or `FIPE_NATIVE_RUNTIME`. Building is
//!   supported only on x86-64 Linux; exit 1 on an unsupported host or a
//!   build failure, 2 for invalid arguments or a script check failure on
//!   a supported host. `--host-profile standard|none` carries the
//!   profile's library in the executable, which checks it again at
//!   startup; legacy, the default, is unchanged. Either way the
//!   executable carries the cache entries of its check, which startup
//!   reuses.
#![forbid(unsafe_code)]

mod doc;
mod doctest;
mod format;
mod help;
mod interface;
mod interface_show;
mod output;
mod temporary;

use fipe_admit::admit::Executable;
use fipe_base::error::{cli, hst, nat, Entry};
use fipe_codegen_x64_elf::{elf, link, lower};
use fipe_host::{EnvGrants, Environment, Host, Policy, SourceProfile};
use fipe_host_runner::{
    cache::Cache, load, load_checked_cached, load_checked_in, HostRun,
    LoadError, PrepareProfile,
};
#[cfg(test)]
use fipe_native::codec::{self, Recorded};
use fipe_native::codec::{Envelope, NativeInput, Unit};
use fipe_native::display_argument;
use fipe_semantic::decl::visible;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str = "\
usage: fipe run FILE [--budget N] [--allow-write DIR]... [-- ARG...]
       fipe run FILE --host-profile standard [--budget N] [-- [ARG...]]
       fipe run FILE --host-profile standard [--budget N] --no-args [--]
       fipe run FILE --host-profile none [--budget N] [--]
       fipe host-declarations DIR
       fipe test FILE [--budget N] [--compile-budget N] [--host none|standard] \
[--host-profile legacy|standard|none]
       fipe doc FILE -o DIR [--host-profile legacy|standard|none]
       fipe check [--host-profile legacy|standard|none] FILE...
       fipe interface --package NAME --export PATH... [--previous FILE] \
[--force] [--host-profile standard|none] -o FILE
       fipe interface --check FILE --package NAME --revision N \
[--host-profile standard|none]
           (this command defaults to standard, unlike run, check and doc,
           which default to legacy: legacy has no library to describe)
       fipe interface --show FILE
           (a plain text view; its layout is this release's, not a
           promised format)
       fipe fmt --generate-config
       fipe fmt [--check] [--declarations] [LAYOUT...] FILE...
       fipe repl [--strict] [--budget N] [--compile-budget N] \
[--allow-write DIR]...
       fipe repl --host-profile standard [--no-args] [--strict] \
[--budget N] [--compile-budget N]
       fipe repl --host-profile none [--strict] [--budget N] [--compile-budget N]
       fipe build FILE -o EXE [--runtime LIB] [--llvm] \
[--host-profile legacy|standard|none]
       fipe help
       fipe help error [ID|CODE]
       fipe --version
";

/// The options a command line carries.
#[derive(Default)]
struct Options<'a> {
    files: Vec<&'a OsStr>,
    budget: Option<u64>,
    compile_budget: Option<u64>,
    allow: Vec<PathBuf>,
    strict: bool,
    output: Option<PathBuf>,
    runtime: Option<PathBuf>,
    llvm: bool,
    /// `--host-profile`, when given.
    profile: Option<SourceProfile>,
    /// `--no-args`: the script's arguments are unavailable.
    no_args: bool,
    /// How many `--budget` options there were; the last one wins.
    budgets: usize,
    /// The script's arguments, after `--`, as the OS gave them.
    args: Vec<OsString>,
}

fn with_usage(entry: &Entry, detail: impl std::fmt::Display) -> String {
    format!("{}: {detail}\n{USAGE}", entry.label())
}

/// Keep paths as supplied by the OS. A guarded profile checks the
/// original arguments with [`utf8`] before loading.
#[deny(clippy::wildcard_enum_match_arm)]
fn parse<'a>(
    args: &'a [OsString],
    allowed: &[&str],
) -> Result<Options<'a>, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(argument) = args.next() {
        let Some(arg) = argument.to_str().filter(|arg| allowed.contains(arg))
        else {
            if argument.as_encoded_bytes().starts_with(b"-") && argument != "-"
            {
                return Err(with_usage(
                    &cli::OPTION,
                    format_args!(
                        "unknown option {}",
                        display_argument(argument)
                    ),
                ));
            }
            options.files.push(argument);
            continue;
        };
        let mut raw = || {
            args.next().ok_or_else(|| {
                with_usage(
                    &cli::MISSING_VALUE,
                    format_args!("{arg} takes a value"),
                )
            })
        };
        let number = |value: &OsStr| {
            value.to_str().and_then(|v| v.parse().ok()).ok_or_else(|| {
                with_usage(
                    &cli::BUDGET,
                    format_args!(
                        "{arg} takes a number, got {}",
                        display_argument(value)
                    ),
                )
            })
        };
        let once = || {
            with_usage(
                &cli::REPEATED_OPTION,
                format_args!("{arg} is accepted once"),
            )
        };
        match arg {
            "--budget" => {
                options.budget = Some(number(raw()?)?);
                options.budgets += 1;
            }
            "--compile-budget" => {
                options.compile_budget = Some(number(raw()?)?);
            }
            "--allow-write" => options.allow.push(PathBuf::from(raw()?)),
            "--host-profile" => {
                if options.profile.is_some() {
                    return Err(once());
                }
                let name = raw()?;
                let Some(profile) = name.to_str().and_then(profile_named)
                else {
                    return Err(with_usage(
                        &cli::SOURCES,
                        format_args!(
                            "--host-profile takes legacy, standard or none, got {}",
                            display_argument(name)
                        ),
                    ));
                };
                options.profile = Some(profile);
            }
            "--no-args" => {
                if options.no_args {
                    return Err(once());
                }
                options.no_args = true;
            }
            "--strict" => options.strict = true,
            "--llvm" => options.llvm = true,
            "-o" => options.output = Some(PathBuf::from(raw()?)),
            "--runtime" => options.runtime = Some(PathBuf::from(raw()?)),
            "--" => {
                options.args = args.cloned().collect();
                break;
            }
            _ => unreachable!("an allowed option"),
        }
    }
    Ok(options)
}

#[deny(clippy::wildcard_enum_match_arm)]
fn main() -> ExitCode {
    let raw: Vec<_> = std::env::args_os().skip(1).collect();
    let ran = match raw.first().and_then(|command| command.to_str()) {
        Some("host-declarations") => host_declarations(&raw[1..]),
        Some("doc") => Ok(doc::run(&raw[1..])),
        Some("test") => Ok(doctest::run(&raw[1..])),
        Some("fmt") => Ok(format::run(&raw[1..])),
        Some("interface") => interface::run(&raw[1..]),
        Some("--version") if raw.len() == 1 => {
            output::stdout(format_args!(
                "fipe {}\n",
                env!("CARGO_PKG_VERSION")
            ));
            Ok(0)
        }
        Some("--version") => Err(usage(with_usage(
            &cli::VERSION_OPERAND,
            format_args!(
                "unexpected argument after --version: {}",
                display_argument(&raw[1])
            ),
        ))),
        Some("run") => run(&raw[1..]),
        Some("check") => check(&raw[1..]),
        Some("repl") => repl(&raw[1..]),
        Some("build") => build(&raw[1..]),
        Some("help") => help::run(&raw[1..]),
        Some("--help" | "-h") => {
            output::stdout(format_args!("{USAGE}"));
            Ok(0)
        }
        _ => Err(usage(raw.first().map_or_else(
            || with_usage(&cli::MISSING_COMMAND, "expected a command"),
            |command| {
                with_usage(
                    &cli::COMMAND,
                    format_args!(
                        "unknown command {}",
                        display_argument(command)
                    ),
                )
            },
        ))),
    };
    match ran {
        Ok(code) => ExitCode::from(code),
        Err((code, message)) => {
            output::stderr(format_args!("{message}"));
            if !message.ends_with('\n') {
                output::stderr(format_args!("\n"));
            }
            ExitCode::from(code)
        }
    }
}

/// A command's exit code, or the code and message of its refusal.
type Ran = Result<u8, (u8, String)>;

const fn usage(error: String) -> (u8, String) {
    (2, error)
}

/// Export fixed Standard metadata, without running a program or merging hosts.
fn host_declarations(arguments: &[OsString]) -> Ran {
    const EXPORT_USAGE: &str = "usage: fipe host-declarations DIR";
    let [directory] = arguments else {
        return Err(usage(format!(
            "{}: expected one directory, got {}\n{EXPORT_USAGE}",
            cli::DECLARATIONS_DIRECTORY.label(),
            arguments.len()
        )));
    };
    if directory.as_encoded_bytes().starts_with(b"-") {
        return Err(usage(format!(
            "{}: unexpected option {}\n{EXPORT_USAGE}",
            cli::DECLARATIONS_OPTION.label(),
            display_argument(directory)
        )));
    }
    let directory = Path::new(directory);
    fs::create_dir(directory).map_err(|error| {
        usage(format!(
            "fipe host-declarations: {}: {}: {}",
            display_argument(directory.as_os_str()),
            cli::DECLARATIONS_CREATE.label(),
            visible(&error.to_string())
        ))
    })?;
    for (namespace, source) in fipe_host::sources() {
        let path = directory.join(format!("{namespace}.fipe"));
        let write = || -> io::Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            file.write_all(source.as_bytes())
        };
        write().map_err(|error| {
            usage(format!(
                "fipe host-declarations: {}: {}: {}; incomplete destination \
                 {} left in place",
                display_argument(path.as_os_str()),
                cli::DECLARATIONS_WRITE.label(),
                visible(&error.to_string()),
                display_argument(directory.as_os_str())
            ))
        })?;
    }
    Ok(0)
}

/// The entry file. The run command reports misplaced script arguments
/// before reaching this check.
fn one_file<'a>(options: &Options<'a>) -> Result<&'a OsStr, (u8, String)> {
    match options.files.as_slice() {
        [file] => Ok(file),
        [] => Err(usage(with_usage(
            &cli::MISSING_SOURCE,
            "missing source file",
        ))),
        [_, extra, ..] => Err(usage(with_usage(
            &cli::EXTRA_SOURCE,
            format_args!("extra source {}", display_argument(extra)),
        ))),
    }
}

fn policy(allow: &[PathBuf]) -> Result<Policy, (u8, String)> {
    Policy::new(Path::new("."), allow).map_err(|error| {
        usage(format!(
            "fipe: the write roots: {}: {}",
            cli::WRITE_ROOTS.label(),
            visible(&error.to_string())
        ))
    })
}

/// The time groups `fipe run` grants: all three.
const STANDARD_TIME: fipe_host::TimeGroups = fipe_host::TimeGroups {
    monotonic: true,
    wall: true,
    timer: true,
};

/// The profile `--host-profile` names `name`.
fn profile_named(name: &str) -> Option<SourceProfile> {
    match name {
        "legacy" => Some(SourceProfile::Legacy),
        "standard" => Some(SourceProfile::Standard),
        "none" => Some(SourceProfile::None),
        _ => None,
    }
}

/// The name `--host-profile` takes for `profile`.
#[deny(clippy::wildcard_enum_match_arm)]
const fn profile_name(profile: SourceProfile) -> &'static str {
    match profile {
        SourceProfile::Legacy => "legacy",
        SourceProfile::Standard => "standard",
        SourceProfile::None => "none",
    }
}

/// A guarded profile's refusal of a command line that is not UTF-8,
/// before loading or supplying the script's arguments.
fn utf8(args: &[OsString]) -> Result<(), (u8, String)> {
    args.iter()
        .find(|arg| arg.to_str().is_none())
        .map_or(Ok(()), |arg| {
            let shown = arg.as_encoded_bytes().escape_ascii();
            Err(usage(format!(
                "fipe: {}: argument {shown} is not UTF-8",
                hst::ARGUMENT_UTF8.label()
            )))
        })
}

/// What a guarded run (`standard` or `none`) supplies to its script,
/// or to the REPL when there is no `file`, or its exit 2 before
/// loading. Standard supplies and grants the arguments only: `get`,
/// `vars` and `cwd` stay unavailable.
#[deny(clippy::wildcard_enum_match_arm)]
fn guarded(
    args: &[OsString],
    options: &Options,
    file: Option<&OsStr>,
    profile: SourceProfile,
) -> Result<Environment, (u8, String)> {
    let refuse = |entry: &Entry, what: &str| {
        usage(format!(
            "fipe: {}: {what} with --host-profile {}",
            entry.label(),
            profile_name(profile)
        ))
    };
    utf8(args)?;
    if !options.allow.is_empty() {
        return Err(refuse(&cli::ALLOW_WRITE, "--allow-write is not accepted"));
    }
    if options.budgets > 1 {
        return Err(refuse(&cli::REPEATED_BUDGET, "--budget is accepted once"));
    }
    if file == Some(OsStr::new("-")) {
        return Err(refuse(&cli::RUN_DASH, "FILE - is not accepted"));
    }
    if profile == SourceProfile::None {
        if options.no_args {
            return Err(refuse(
                &cli::NO_SCRIPT_ARGUMENTS,
                "--no-args is not accepted",
            ));
        }
        if !options.args.is_empty() {
            return Err(refuse(
                &cli::NO_SCRIPT_ARGUMENTS,
                "script arguments are not accepted",
            ));
        }
        return Ok(Environment::new());
    }
    if options.no_args {
        if !options.args.is_empty() {
            return Err(usage(format!(
                "fipe: {}: --no-args conflicts with script arguments",
                cli::SCRIPT_ARGUMENTS.label()
            )));
        }
        // Granted but not supplied: `env.args` answers `Unavailable`.
        let mut environment = Environment::new();
        environment.grants.args = true;
        return Ok(environment);
    }
    // Every argument is UTF-8 here, so nothing is lost.
    let script_args = options
        .args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let mut environment =
        Environment::new().with_args(script_args).map_err(|error| {
            usage(format!(
                "fipe: the script's arguments: {}",
                error.diagnostic()
            ))
        })?;
    environment.grants = EnvGrants {
        args: true,
        ..EnvGrants::default()
    };
    Ok(environment)
}

#[deny(clippy::wildcard_enum_match_arm)]
fn run(args: &[OsString]) -> Ran {
    let options = parse(
        args,
        &[
            "--budget",
            "--allow-write",
            "--host-profile",
            "--no-args",
            "--",
        ],
    )
    .map_err(usage)?;
    if let [_, extra, ..] = options.files.as_slice() {
        return Err(usage(format!(
            "fipe: {}: unexpected operand {}; the script's arguments \
             follow --\n",
            cli::SCRIPT_OPERAND.label(),
            display_argument(extra)
        )));
    }
    let file = one_file(&options)?;
    let profile = options.profile.unwrap_or_default();
    let environment = match profile {
        SourceProfile::Legacy if options.no_args => {
            return Err(usage(format!(
                "fipe: {}: --no-args needs --host-profile standard",
                cli::NO_ARGS_SOURCES.label()
            )));
        }
        SourceProfile::Legacy => None,
        SourceProfile::Standard | SourceProfile::None => {
            Some(guarded(args, &options, Some(file), profile)?)
        }
    };
    // A disabled, missing or unsafe cache runs cold, silently.
    let cache = Cache::user().ok().flatten();
    let path = Path::new(file);
    let script = cache
        .as_ref()
        .map_or_else(
            || load_checked_in(path, profile),
            |cache| load_checked_cached(path, profile, cache),
        )
        .map_err(|error| (2, error.to_string()))?;
    // Standard grants every time group; embedders grant their own.
    let host = match environment {
        None => Host::new(policy(&options.allow)?)
            .with_args(
                options
                    .args
                    .iter()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect(),
            )
            .with_time(STANDARD_TIME),
        Some(environment) if profile == SourceProfile::Standard => {
            Host::new(Policy::none())
                .with_environment(environment)
                .with_time(STANDARD_TIME)
        }
        Some(environment) => {
            Host::new(Policy::none()).with_environment(environment)
        }
    };
    let host = match cache {
        Some(cache) => host.with_cache(cache),
        None => host,
    };
    let mut host = host.streaming(io::stdout(), io::stderr());
    // A refusal is written and exits 2 before any effect; it never
    // falls back to the trusted path.
    let ran = host.run(&script, &mut io::stdin().lock(), options.budget);
    // The process ends here and the run flushed its output; freeing the
    // checked graphs would only add tens of milliseconds to every run.
    std::mem::forget((script, host, ran.0));
    Ok(ran.1)
}

#[deny(clippy::wildcard_enum_match_arm)]
fn check(args: &[OsString]) -> Ran {
    let options = parse(args, &["--host-profile"]).map_err(usage)?;
    if options.files.is_empty() {
        return Err(usage(with_usage(
            &cli::MISSING_SOURCE,
            "missing source file",
        )));
    }
    let profile = options.profile.unwrap_or_default();
    if profile != SourceProfile::Legacy {
        utf8(args)?;
    }
    let mut code = 0;
    for file in &options.files {
        let path = Path::new(file);
        // Legacy keeps its unguarded check; a guarded profile checks and
        // admits as `run` would, and runs nothing.
        let loaded = match profile {
            SourceProfile::Legacy => load(path).map(drop),
            SourceProfile::Standard | SourceProfile::None => {
                load_checked_in(path, profile).map(drop)
            }
        };
        match loaded {
            Ok(()) => {}
            Err(error @ LoadError::Check(_)) => {
                output::stderr(format_args!("{error}\n"));
                code = code.max(1);
            }
            Err(
                error @ (LoadError::Read { .. }
                | LoadError::MissingOwner { .. }
                | LoadError::Prepare(_)),
            ) => {
                output::stderr(format_args!("{error}\n"));
                code = 2;
            }
        }
    }
    Ok(code)
}

/// The REPL's output around each host call: what the host wrote moves
/// to the streams before the call, so a failed stream stops the call
/// before its effect, and after it, so a failure there ends the REPL.
fn repl_flush(host: &mut Host) -> Result<(), String> {
    host.flush()
        .map_err(|error| format!("cannot write output: {error}"))
}

#[deny(clippy::wildcard_enum_match_arm)]
fn repl(args: &[OsString]) -> Ran {
    let options = parse(
        args,
        &[
            "--strict",
            "--budget",
            "--compile-budget",
            "--allow-write",
            "--host-profile",
            "--no-args",
        ],
    )
    .map_err(usage)?;
    if let Some(file) = options.files.first() {
        return Err(usage(with_usage(
            &cli::REPL_OPERAND,
            format_args!("unexpected operand {}", display_argument(file)),
        )));
    }
    let profile = options.profile.unwrap_or_default();
    let host = match profile {
        SourceProfile::Legacy if options.no_args => {
            return Err(usage(format!(
                "fipe: {}: --no-args needs --host-profile standard",
                cli::NO_ARGS_SOURCES.label()
            )));
        }
        // Time is granted by profile, as `fipe run` grants it.
        SourceProfile::Legacy => {
            Host::new(policy(&options.allow)?).with_time(STANDARD_TIME)
        }
        SourceProfile::Standard => Host::new(Policy::none())
            .with_environment(guarded(args, &options, None, profile)?)
            .with_time(STANDARD_TIME),
        SourceProfile::None => Host::new(Policy::none())
            .with_environment(guarded(args, &options, None, profile)?),
    }
    .streaming(io::stdout(), io::stderr());
    let defaults = fipe_repl::Options::default();
    fipe_repl::run(
        &fipe_repl::Options {
            host: None,
            strict: options.strict,
            budget: options.budget.unwrap_or(defaults.budget),
            compile_budget: options
                .compile_budget
                .unwrap_or(defaults.compile_budget),
        },
        Some(fipe_repl::Host {
            name: "adaptor/host/host/decl",
            sources: fipe_host::sources(),
            prepared: profile
                .prepared()
                .map(|library| (profile.declarations(), library)),
            host,
            offers: Host::offers,
            around: repl_flush,
            parking: Some(fipe_repl::Parking {
                dispatch: Host::dispatch,
                poll: Host::poll,
                wait: Host::wait,
                abandon: Host::abandon,
                drain: Host::drain,
            }),
        }),
    );
    Ok(0)
}

#[deny(clippy::wildcard_enum_match_arm)]
fn build(args: &[OsString]) -> Ran {
    let options = parse(args, &["-o", "--runtime", "--llvm", "--host-profile"])
        .map_err(usage)?;
    let profile = options.profile.unwrap_or_default();
    if profile != SourceProfile::Legacy {
        utf8(args)?;
    }
    let file = one_file(&options)?;
    let output = options.output.as_deref().ok_or_else(|| {
        usage(with_usage(&cli::BUILD_OUTPUT, "missing -o output"))
    })?;
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err((
            1,
            format!(
                "fipe: {}: native builds are supported only on x86-64 Linux",
                nat::PLATFORM.label()
            ),
        ));
    }
    let (bytes, input) =
        carried(Path::new(file), profile).map_err(|error| (2, error))?;
    let failed = |error: String| (1, format!("fipe: {error}"));
    let runtime = options
        .runtime
        .or_else(|| std::env::var_os("FIPE_NATIVE_RUNTIME").map(PathBuf::from))
        .ok_or_else(|| {
            failed(format!(
                "{}: no runtime: pass --runtime or set FIPE_NATIVE_RUNTIME",
                nat::RUNTIME.label()
            ))
        })?;
    let output_error = |entry: &Entry, error: io::Error| {
        failed(format!(
            "{}: {}: {}",
            display_argument(output.as_os_str()),
            entry.label(),
            visible(&error.to_string())
        ))
    };
    let path_error = |error| output_error(&nat::OBJECT_PATH, error);
    let path = if options.llvm {
        let ir = input
            .with_native_transport(|program| {
                fipe_codegen_llvm::module(program, &bytes)
            })
            .map_err(failed)?;
        let path = link::temporary(output, "o").map_err(path_error)?;
        fipe_codegen_llvm::compile(&ir, path.as_ref())
            .map_err(|error| failed(error.diagnostic().to_string()))?;
        path
    } else {
        let object = input
            .with_native_transport(|program| lower::object(program, &bytes))
            .map_err(failed)?;
        let bytes = elf::write(&object)
            .map_err(|error| failed(error.diagnostic().to_string()))?;
        let path = link::temporary(output, "o").map_err(path_error)?;
        fs::write(path.as_ref(), &bytes)
            .map_err(|error| output_error(&nat::OBJECT_WRITE, error))?;
        path
    };
    link::link(path.as_ref(), &runtime, output)
        .map_err(|error| failed(error.diagnostic().to_string()))?;
    Ok(0)
}

/// The bytes a native executable carries for the script at `path` and
/// its program: a [`Unit`] under Legacy, else an [`Envelope`] of the
/// profile's library, which the guarded loader checks first so a
/// diagnostic is located as `fipe check` locates it; either with the
/// cache entries its check recorded, which startup reuses.
fn carried(
    path: &Path,
    profile: SourceProfile,
) -> Result<(Vec<u8>, Executable), String> {
    if profile == SourceProfile::Legacy {
        let script = load(path).map_err(|error| error.to_string())?;
        let (main, files) = script
            .sources
            .split_first()
            .expect("a loaded script has its main source");
        let host = fipe_host::sources()
            .iter()
            .map(|(name, text)| (String::from(*name), String::from(*text)))
            .collect();
        return Unit::build(path, &main.1, host, files.to_vec())
            .map_err(|error| format!("fipe: {error}"));
    }
    let script =
        load_checked_in(path, profile).map_err(|error| error.to_string())?;
    let library = profile.prepared().expect("a library profile");
    let library: Vec<_> = library.sources().map(|(name, _)| name).collect();
    // The checked sources are main, its files, then the library's; a
    // file never takes a library source's name.
    let mut sources = script.sources.into_iter();
    let (_, main) = sources.next().expect("a loaded script has its main");
    let files = sources
        .filter(|(name, _)| !library.contains(&name.as_str()))
        .collect();
    Envelope::build(path, profile, &main, files)
        .map_err(|error| format!("fipe: {error}"))
}

#[cfg(test)]
#[path = "object_output_tests.rs"]
mod object_output_tests;

#[cfg(test)]
#[path = "repl_output_tests.rs"]
mod repl_output_tests;

#[cfg(test)]
#[path = "repl_profile_tests.rs"]
mod repl_profile_tests;
