//! `fipe`: Fipe scripts on this machine, through the std host
//! (`tools/host/README.md`).
//!
//! - `fipe run FILE [--budget N] [--allow-write DIR]... [-- ARG...]`
//!   proves a script's run against the std host's handler table, then
//!   runs it: the success output to stdout, the error output to stderr,
//!   stdin as host input when the last line takes it; exit 0 a value, 1
//!   an `Err` or a Fault, 2 when it could not run or was refused before
//!   any effect. A legacy run reuses its check from the compilation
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
//! - `fipe help` (`--help`, `-h`) prints this usage.
//! - `fipe build FILE -o EXE [--runtime LIB] [--llvm]` builds a native
//!   executable that answers through the std host, its object from the
//!   x86-64 backend or, with `--llvm`, from LLVM IR compiled by clang;
//!   the runtime archive is `--runtime` or `FIPE_NATIVE_RT`. Building is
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

use fipe::admission::Executable;
use fipe_host::{
    cache::Cache, load, load_checked_cached, load_checked_in, EnvGrants,
    Environment, Host, LoadError, Policy, SourceProfile,
};
use fipe_native::{
    codec::{self, Envelope, Recorded, Unit},
    elf, link, lower,
};
use std::{
    ffi::OsString,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str = "\
usage: fipe run FILE [--budget N] [--allow-write DIR]... [-- ARG...]
       fipe run FILE --host-profile standard|none [--budget N] [--no-args] \
[-- ARG...]
       fipe host-declarations DIR
       fipe test FILE [--budget N] [--compile-budget N] [--host none|standard] \
[--host-profile legacy|standard|none]
       fipe doc FILE -o DIR [--host-profile legacy|standard|none]
       fipe check [--host-profile legacy|standard|none] FILE...
       fipe fmt --generate-config
       fipe fmt [--check] [--declarations] [LAYOUT...] FILE...
       fipe repl [--strict] [--budget N] [--compile-budget N] \
[--allow-write DIR]...
       fipe repl --host-profile standard|none [--no-args] [--strict] \
[--budget N] [--compile-budget N]
       fipe build FILE -o EXE [--runtime LIB] [--llvm] \
[--host-profile legacy|standard|none]
       fipe help
       fipe --version
";

/// The options a command line carries.
#[derive(Default)]
struct Options {
    files: Vec<String>,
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

/// The options among `allowed`, files as the rest. Everything before
/// `--` is read lossily, as it always was; a guarded profile refuses
/// text that is not UTF-8 itself ([`utf8`]).
fn parse(args: &[OsString], allowed: &[&str]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let arg = arg.to_string_lossy();
        if !allowed.contains(&&*arg) {
            if arg.starts_with('-') && arg != "-" {
                return Err(format!("unknown option {arg}\n{USAGE}"));
            }
            options.files.push(arg.into_owned());
            continue;
        }
        let mut value = || {
            args.next()
                .map(|value| value.to_string_lossy().into_owned())
                .ok_or_else(|| format!("{arg} takes a value\n{USAGE}"))
        };
        let number = |value: String| {
            value
                .parse()
                .map_err(|_| format!("{arg} takes a number\n{USAGE}"))
        };
        let once = || format!("{arg} is accepted once\n{USAGE}");
        match &*arg {
            "--budget" => {
                options.budget = Some(number(value()?)?);
                options.budgets += 1;
            }
            "--compile-budget" => {
                options.compile_budget = Some(number(value()?)?);
            }
            "--allow-write" => options.allow.push(PathBuf::from(value()?)),
            "--host-profile" => {
                if options.profile.is_some() {
                    return Err(once());
                }
                let name = value()?;
                options.profile =
                    Some(profile_named(&name).ok_or_else(|| {
                        format!(
                            "--host-profile takes legacy, standard or none, \
                             not {name}\n{USAGE}"
                        )
                    })?);
            }
            "--no-args" => {
                if options.no_args {
                    return Err(once());
                }
                options.no_args = true;
            }
            "--strict" => options.strict = true,
            "--llvm" => options.llvm = true,
            "-o" => options.output = Some(PathBuf::from(value()?)),
            "--runtime" => options.runtime = Some(PathBuf::from(value()?)),
            "--" => {
                options.args = args.cloned().collect();
                break;
            }
            _ => unreachable!("an allowed option"),
        }
    }
    Ok(options)
}

fn main() -> ExitCode {
    let raw: Vec<_> = std::env::args_os().skip(1).collect();
    if raw
        .first()
        .is_some_and(|command| command == "host-declarations")
    {
        return match host_declarations(&raw[1..]) {
            Ok(code) => ExitCode::from(code),
            Err((code, message)) => {
                eprintln!("{message}");
                ExitCode::from(code)
            }
        };
    }
    if raw.first().is_some_and(|command| command == "doc") {
        return ExitCode::from(doc::run(&raw[1..]));
    }
    if raw.first().is_some_and(|command| command == "test") {
        return ExitCode::from(doctest::run(&raw[1..]));
    }
    if raw.first().is_some_and(|command| command == "fmt") {
        return ExitCode::from(format::run(&raw[1..]));
    }
    let ran = match raw.first().and_then(|command| command.to_str()) {
        Some("--version") if raw.len() == 1 => {
            println!("fipe {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Some("run") => run(&raw[1..]),
        Some("check") => check(&raw[1..]),
        Some("repl") => repl(&raw[1..]),
        Some("build") => build(&raw[1..]),
        Some("help" | "--help" | "-h") => {
            print!("{USAGE}");
            Ok(0)
        }
        _ => Err((2, String::from(USAGE))),
    };
    match ran {
        Ok(code) => ExitCode::from(code),
        Err((code, message)) => {
            eprint!("{message}");
            if !message.ends_with('\n') {
                eprintln!();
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
fn host_declarations(arguments: &[std::ffi::OsString]) -> Ran {
    let [directory] = arguments else {
        return Err(usage("usage: fipe host-declarations DIR".into()));
    };
    if directory.as_encoded_bytes().starts_with(b"-") {
        return Err(usage("usage: fipe host-declarations DIR".into()));
    }
    let directory = Path::new(directory);
    fs::create_dir(directory).map_err(|error| {
        (
            2,
            format!("fipe host-declarations: {}: {error}", directory.display()),
        )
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
            (2, format!("fipe host-declarations: {}: {error}; incomplete destination {} left in place",
                path.display(), directory.display()))
        })?;
    }
    Ok(0)
}

/// The one file a command takes.
fn one_file(options: &Options) -> Result<&str, (u8, String)> {
    match options.files.as_slice() {
        [file] => Ok(file),
        _ => Err(usage(String::from(USAGE))),
    }
}

fn policy(allow: &[PathBuf]) -> Result<Policy, (u8, String)> {
    Policy::new(Path::new("."), allow)
        .map_err(|error| (2, format!("fipe: the write roots: {error}")))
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
const fn profile_name(profile: SourceProfile) -> &'static str {
    match profile {
        SourceProfile::Legacy => "legacy",
        SourceProfile::Standard => "standard",
        SourceProfile::None => "none",
    }
}

/// A guarded profile's refusal of a command line that is not UTF-8,
/// before anything is read lossily into a script or a path.
fn utf8(args: &[OsString]) -> Result<(), (u8, String)> {
    args.iter()
        .find(|arg| arg.to_str().is_none())
        .map_or(Ok(()), |arg| {
            let shown = arg.as_encoded_bytes().escape_ascii();
            Err(usage(format!("fipe: argument {shown} is not UTF-8")))
        })
}

/// What a guarded run (`standard` or `none`) supplies to its script,
/// or to the REPL when there is no `file`, or its exit 2 before
/// loading. Standard supplies and grants the arguments only: `get`,
/// `vars` and `cwd` stay unavailable.
fn guarded(
    args: &[OsString],
    options: &Options,
    file: Option<&str>,
    profile: SourceProfile,
) -> Result<Environment, (u8, String)> {
    let refuse = |what: &str| {
        usage(format!(
            "fipe: {what} with --host-profile {}",
            profile_name(profile)
        ))
    };
    utf8(args)?;
    if !options.allow.is_empty() {
        return Err(refuse("--allow-write is not accepted"));
    }
    if options.budgets > 1 {
        return Err(refuse("--budget is accepted once"));
    }
    if file == Some("-") {
        return Err(refuse("FILE - is not accepted"));
    }
    if profile == SourceProfile::None {
        if options.no_args || !options.args.is_empty() {
            return Err(refuse("script arguments are not accepted"));
        }
        return Ok(Environment::new());
    }
    if options.no_args {
        if !options.args.is_empty() {
            return Err(usage(
                "fipe: --no-args conflicts with script arguments".into(),
            ));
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
            usage(format!("fipe: the script's arguments: {error}"))
        })?;
    environment.grants = EnvGrants {
        args: true,
        ..EnvGrants::default()
    };
    Ok(environment)
}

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
            "fipe: unexpected operand {extra}; the script's arguments \
             follow --\n"
        )));
    }
    let file = one_file(&options)?;
    let profile = options.profile.unwrap_or_default();
    let environment = match profile {
        SourceProfile::Legacy if options.no_args => {
            return Err(usage(
                "fipe: --no-args needs --host-profile standard".into(),
            ));
        }
        SourceProfile::Legacy => None,
        _ => Some(guarded(args, &options, Some(file), profile)?),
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

fn check(args: &[OsString]) -> Ran {
    let options = parse(args, &["--host-profile"]).map_err(usage)?;
    if options.files.is_empty() {
        return Err(usage(String::from(USAGE)));
    }
    let profile = options.profile.unwrap_or_default();
    if profile != SourceProfile::Legacy {
        utf8(args)?;
    }
    let mut code = 0;
    for file in &options.files {
        // Legacy keeps its unguarded check; a guarded profile checks and
        // admits as `run` would, and runs nothing.
        let loaded = match profile {
            SourceProfile::Legacy => load(Path::new(file)).map(drop),
            _ => load_checked_in(Path::new(file), profile).map(drop),
        };
        match loaded {
            Ok(()) => {}
            Err(error @ LoadError::Check(_)) => {
                eprintln!("{error}");
                code = code.max(1);
            }
            Err(error) => {
                eprintln!("{error}");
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
    if !options.files.is_empty() {
        return Err(usage(String::from(USAGE)));
    }
    let profile = options.profile.unwrap_or_default();
    let host = match profile {
        SourceProfile::Legacy if options.no_args => {
            return Err(usage(
                "fipe: --no-args needs --host-profile standard".into(),
            ));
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
            name: "tools/host/decl",
            sources: fipe_host::sources(),
            prepared: profile
                .prepared()
                .map(|library| (profile.declarations(), library)),
            host,
            profile: Host::profile,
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

fn build(args: &[OsString]) -> Ran {
    let options = parse(args, &["-o", "--runtime", "--llvm", "--host-profile"])
        .map_err(usage)?;
    let profile = options.profile.unwrap_or_default();
    if profile != SourceProfile::Legacy {
        utf8(args)?;
    }
    let file = one_file(&options)?;
    let output = options
        .output
        .as_deref()
        .ok_or_else(|| usage(String::from(USAGE)))?;
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err((
            1,
            "fipe: native builds are supported only on x86-64 Linux".into(),
        ));
    }
    let (bytes, program) =
        carried(Path::new(file), profile).map_err(|error| (2, error))?;
    let failed = |error: String| (1, format!("fipe: {error}"));
    let runtime = options
        .runtime
        .or_else(|| std::env::var_os("FIPE_NATIVE_RT").map(PathBuf::from))
        .ok_or_else(|| {
            failed(String::from(
                "no runtime: pass --runtime or set FIPE_NATIVE_RT",
            ))
        })?;
    let path = output.with_extension("o");
    if options.llvm {
        let ir = fipe_llvm::module(&program, &bytes).map_err(failed)?;
        fipe_llvm::compile(&ir, &path)
            .map_err(|error| failed(error.to_string()))?;
    } else {
        let object = lower::object(&program, &bytes).map_err(failed)?;
        let bytes =
            elf::write(&object).map_err(|error| failed(error.to_string()))?;
        std::fs::write(&path, &bytes)
            .map_err(|error| failed(format!("{}: {error}", path.display())))?;
    }
    let linked = link::link(&path, &runtime, output);
    let _ = std::fs::remove_file(&path);
    linked.map_err(|error| failed(error.to_string()))?;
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
        let recorded = Recorded::default();
        let (unit, program) =
            Unit::new_cached(&main.1, host, files.to_vec(), &recorded)
                .map_err(|error| format!("fipe: {error}"))?;
        let bytes = codec::embedded(&unit.encode(), profile, recorded);
        return Ok((bytes, program));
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
    let recorded = Recorded::default();
    let (envelope, program) =
        Envelope::new_cached(profile, &main, files, &recorded)
            .map_err(|error| format!("fipe: {error}"))?;
    Ok((
        codec::embedded(&envelope.encode(), profile, recorded),
        program,
    ))
}

#[cfg(test)]
mod object_output_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("cli-object-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn native_build_writes_exact_prelink_bytes_without_removing_the_target() {
        use std::os::unix::fs::symlink;
        let dir = scratch("bytes");
        let source = dir.join("main.fipe");
        fs::write(&source, "42\n").unwrap();
        let output = dir.join("main");
        let captured = dir.join("captured");
        fs::write(&captured, vec![255; 100_000]).unwrap();
        symlink(&captured, output.with_extension("o")).unwrap();
        let host = fipe_host::sources()
            .iter()
            .map(|(name, text)| (String::from(*name), String::from(*text)))
            .collect();
        let recorded = Recorded::default();
        let (unit, program) =
            Unit::new_cached("42\n", host, Vec::new(), &recorded).unwrap();
        let legacy = SourceProfile::Legacy;
        let carried = codec::embedded(&unit.encode(), legacy, recorded);
        let expected =
            elf::write(&lower::object(&program, &carried).unwrap()).unwrap();
        let error = build(&[
            source.into(),
            "-o".into(),
            output.clone().into(),
            "--runtime".into(),
            dir.join("missing.a").into(),
        ])
        .unwrap_err();
        assert_eq!(error.0, 1);
        assert_eq!(fs::read(&captured).unwrap(), expected);
        assert!(!output.with_extension("o").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn object_error_has_original_path_context_and_preserves_destination() {
        let dir = scratch("error");
        let source = dir.join("main.fipe");
        fs::write(&source, "42\n").unwrap();
        let output = dir.join("main");
        let object = output.with_extension("o");
        fs::create_dir(&object).unwrap();
        fs::write(object.join("sentinel"), b"untouched").unwrap();
        let expected = fs::write(&object, b"object").unwrap_err();
        let error = build(&[
            source.into(),
            "-o".into(),
            output.into(),
            "--runtime".into(),
            dir.join("missing.a").into(),
        ])
        .unwrap_err();
        assert_eq!(
            error,
            (1, format!("fipe: {}: {expected}", object.display()))
        );
        assert_eq!(fs::read(object.join("sentinel")).unwrap(), b"untouched");
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod repl_output_tests {
    use super::*;
    use std::io::Write;
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    /// The REPL writes the host's output around each call; a failed
    /// stream fails it, which the driver takes as fatal before the call
    /// and after it alike.
    #[test]
    fn output_repl_flush_fails_on_a_failed_stream() {
        let policy = || Policy::new(&std::env::temp_dir(), &[]).unwrap();
        let mut host = Host::new(policy()).streaming(Broken, io::sink());
        // Nothing to write yet: the stream is not touched.
        assert!(repl_flush(&mut host).is_ok());
        host.sink.success.extend_from_slice(b"before");
        assert!(repl_flush(&mut host)
            .unwrap_err()
            .contains("cannot write output"));
        // A failed pair stays failed.
        assert!(repl_flush(&mut host).is_err());
        let mut healthy = Host::new(policy()).streaming(io::sink(), io::sink());
        healthy.sink.success.extend_from_slice(b"payload");
        assert!(repl_flush(&mut healthy).is_ok());
    }
}

#[cfg(test)]
mod repl_profile_tests {
    use super::*;

    fn refused(args: &[&str]) -> (u8, String) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        repl(&args).unwrap_err()
    }

    /// Each refusal comes before the REPL reads anything.
    #[test]
    fn repl_profile_options_are_refused_as_run_refuses_them() {
        assert_eq!(
            refused(&["--no-args"]),
            (2, "fipe: --no-args needs --host-profile standard".into())
        );
        assert_eq!(
            refused(&["--host-profile", "none", "--no-args"]),
            (
                2,
                "fipe: script arguments are not accepted with \
                 --host-profile none"
                    .into()
            )
        );
        assert_eq!(
            refused(&["--host-profile", "standard", "--allow-write", "."]),
            (
                2,
                "fipe: --allow-write is not accepted with \
                 --host-profile standard"
                    .into()
            )
        );
        let (code, message) = refused(&["--host-profile", "other"]);
        assert_eq!(code, 2);
        assert!(message.starts_with("--host-profile takes"), "{message}");
    }
}
