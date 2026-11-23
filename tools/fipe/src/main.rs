//! `fipe`: Fipe scripts on this machine, through the std host
//! (`tools/host/README.md`).
//!
//! - `fipe run FILE [--budget N] [--allow-write DIR]... [-- ARG...]`
//!   proves a script's run against the std host's handler table, then
//!   runs it: the success output to stdout, the error output to stderr,
//!   stdin as host input when the last line takes it; exit 0 a value, 1
//!   an `Err` or a Fault, 2 when it could not run or was refused before
//!   any effect.
//! - `fipe check FILE...` checks each file; exit 0 when all check, 1
//!   when one does not, 2 when one cannot be read.
//! - `fipe repl [--strict] [--budget N] [--compile-budget N]
//!   [--allow-write DIR]...` is the REPL over the std host.
//! - `fipe doc FILE -o DIR` creates Markdown API pages in a fresh directory,
//!   without running code or documentation tests.
//! - `fipe help` (`--help`, `-h`) prints this usage.
//! - `fipe build FILE -o EXE [--runtime LIB] [--llvm]` builds a native
//!   executable that answers through the std host, its object from the
//!   x86-64 backend or, with `--llvm`, from LLVM IR compiled by clang;
//!   the runtime archive is `--runtime` or `FIPE_NATIVE_RT`. Building is
//!   supported only on x86-64 Linux; exit 1 on an unsupported host or a
//!   build failure, 2 for invalid arguments or a script check failure on
//!   a supported host.
#![forbid(unsafe_code)]

mod doc;
mod doctest;
mod format;

use fipe_host::{load, load_checked, Host, LoadError, Policy};
use fipe_native::{codec::Unit, elf, link, lower};
use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str = "\
usage: fipe run FILE [--budget N] [--allow-write DIR]... [-- ARG...]
       fipe host-declarations DIR
       fipe test FILE [--budget N] [--compile-budget N] [--host none|standard]
       fipe doc FILE -o DIR
       fipe check FILE...
       fipe fmt --generate-config
       fipe fmt [--check] [--declarations] [LAYOUT...] FILE...
       fipe repl [--strict] [--budget N] [--compile-budget N] \
[--allow-write DIR]...
       fipe build FILE -o EXE [--runtime LIB] [--llvm]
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
    /// The script's arguments, after `--`.
    args: Vec<String>,
}

/// The options among `allowed`, files as the rest.
fn parse(args: &[String], allowed: &[&str]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if !allowed.contains(&arg.as_str()) {
            if arg.starts_with('-') && arg != "-" {
                return Err(format!("unknown option {arg}\n{USAGE}"));
            }
            options.files.push(arg.clone());
            continue;
        }
        let mut value = || {
            args.next()
                .ok_or_else(|| format!("{arg} takes a value\n{USAGE}"))
        };
        let number = |value: &str| {
            value
                .parse()
                .map_err(|_| format!("{arg} takes a number\n{USAGE}"))
        };
        match arg.as_str() {
            "--budget" => options.budget = Some(number(value()?)?),
            "--compile-budget" => {
                options.compile_budget = Some(number(value()?)?);
            }
            "--allow-write" => options.allow.push(PathBuf::from(value()?)),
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
    let args: Vec<String> = raw
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let ran = match args.first().map(String::as_str) {
        Some("--version") if args.len() == 1 => {
            println!("fipe {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Some("run") => run(&args[1..]),
        Some("check") => check(&args[1..]),
        Some("repl") => repl(&args[1..]),
        Some("build") => build(&args[1..]),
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

fn run(args: &[String]) -> Ran {
    let options =
        parse(args, &["--budget", "--allow-write", "--"]).map_err(usage)?;
    if let [_, extra, ..] = options.files.as_slice() {
        return Err(usage(format!(
            "fipe: unexpected operand {extra}; the script's arguments \
             follow --\n"
        )));
    }
    let file = one_file(&options)?;
    let script = load_checked(Path::new(file))
        .map_err(|error| (2, error.to_string()))?;
    // The Standard CLI grants every time group; embedders grant their own.
    let mut host = Host::new(policy(&options.allow)?)
        .with_args(options.args)
        .with_time(STANDARD_TIME)
        .streaming(io::stdout(), io::stderr());
    // A refusal is written and exits 2 before any effect; it never
    // falls back to the trusted path.
    let (_, exit) = host.run(&script, &mut io::stdin().lock(), options.budget);
    Ok(exit)
}

fn check(args: &[String]) -> Ran {
    let options = parse(args, &[]).map_err(usage)?;
    if options.files.is_empty() {
        return Err(usage(String::from(USAGE)));
    }
    let mut code = 0;
    for file in &options.files {
        match load(Path::new(file)) {
            Ok(_) => {}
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

fn repl(args: &[String]) -> Ran {
    let options = parse(
        args,
        &["--strict", "--budget", "--compile-budget", "--allow-write"],
    )
    .map_err(usage)?;
    if !options.files.is_empty() {
        return Err(usage(String::from(USAGE)));
    }
    let host = Host::new(policy(&options.allow)?)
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
            host,
            profile: Host::profile,
            around: repl_flush,
        }),
    );
    Ok(0)
}

fn build(args: &[String]) -> Ran {
    let options = parse(args, &["-o", "--runtime", "--llvm"]).map_err(usage)?;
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
    let script =
        load(Path::new(file)).map_err(|error| (2, error.to_string()))?;
    let (main, files) = script
        .sources
        .split_first()
        .expect("a loaded script has its main source");
    let host = fipe_host::sources()
        .iter()
        .map(|(name, text)| (String::from(*name), String::from(*text)))
        .collect();
    let (unit, program) = Unit::new_checked(&main.1, host, files.to_vec())
        .map_err(|error| (2, format!("fipe: {error}")))?;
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
        let ir = fipe_llvm::module(&program, &unit.encode()).map_err(failed)?;
        fipe_llvm::compile(&ir, &path)
            .map_err(|error| failed(error.to_string()))?;
    } else {
        let object = lower::object(&program, &unit.encode()).map_err(failed)?;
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
        let (unit, program) =
            Unit::new_checked("42\n", host, Vec::new()).unwrap();
        let expected =
            elf::write(&lower::object(&program, &unit.encode()).unwrap())
                .unwrap();
        let error = build(&[
            source.display().to_string(),
            "-o".into(),
            output.display().to_string(),
            "--runtime".into(),
            dir.join("missing.a").display().to_string(),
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
            source.display().to_string(),
            "-o".into(),
            output.display().to_string(),
            "--runtime".into(),
            dir.join("missing.a").display().to_string(),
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
