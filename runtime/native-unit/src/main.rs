//! `fipe-native build <file.fipe> -o <exe>`: a Fipe program compiled to
//! an x86-64 Linux executable.
//!
//! `--host DIR` checks it against the host declarations in `DIR`;
//! each `--module FILE` is a file module it may `use`, named by the
//! file's stem; `--object` stops at the ELF object; otherwise the object is linked
//! with `cc` against the runtime archive `--runtime LIB`, or the one
//! `FIPE_NATIVE_RUNTIME` names. The executable carries the cache entries of
//! its check, which startup reuses.

#![deny(clippy::wildcard_enum_match_arm)]

use fipe_base::error::{hst, nat, Entry};
use fipe_codegen_x64_elf::{elf, host_declarations, link, lower};
use fipe_native::codec::{NativeInput, Unit};
use fipe_native::display_argument;
use fipe_semantic::decl::visible;
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str = "usage: fipe-native build <file.fipe> -o <output> \
                     [--host DIR] [--module FILE]... [--runtime LIB] [--object]";

/// What `build` was asked.
struct Build {
    source: PathBuf,
    output: PathBuf,
    host: Option<PathBuf>,
    modules: Vec<PathBuf>,
    runtime: Option<PathBuf>,
    object: bool,
}

fn usage(entry: &Entry, reason: &str) -> String {
    format!("{}: {reason}\n{USAGE}", entry.label())
}

fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Build, String> {
    let command = args.next();
    if command.as_deref() != Some(OsStr::new("build")) {
        let detail = command.map_or_else(
            || String::from("expected build"),
            |arg| format!("expected build, got {}", display_argument(&arg)),
        );
        return Err(usage(&nat::COMMAND, &detail));
    }
    let (mut source, mut output, mut host, mut runtime) =
        (None, None, None, None);
    let mut object = false;
    let mut modules = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next().map(PathBuf::from).ok_or_else(|| {
                usage(
                    &nat::OPTION_VALUE,
                    &format!("{} takes a path", display_argument(&arg)),
                )
            })
        };
        match arg.to_str() {
            Some("-o") => output = Some(value()?),
            Some("--host") => host = Some(value()?),
            Some("--module") => modules.push(value()?),
            Some("--runtime") => runtime = Some(value()?),
            Some("--object") => object = true,
            _ if source.is_none()
                && !arg.as_encoded_bytes().starts_with(b"-") =>
            {
                source = Some(PathBuf::from(arg));
            }
            _ if arg.as_encoded_bytes().starts_with(b"-") => {
                return Err(usage(
                    &nat::OPTION,
                    &format!("unknown option {}", display_argument(&arg)),
                ));
            }
            _ => {
                return Err(usage(
                    &nat::EXTRA_SOURCE,
                    &format!("extra source {}", display_argument(&arg)),
                ));
            }
        }
    }
    let runtime = runtime
        .or_else(|| std::env::var_os("FIPE_NATIVE_RUNTIME").map(PathBuf::from));
    match (source, output) {
        (Some(source), Some(output)) => Ok(Build {
            source,
            output,
            host,
            modules,
            runtime,
            object,
        }),
        (None, _) => Err(usage(&nat::SOURCE, "missing main source")),
        (Some(_), None) => Err(usage(&nat::OUTPUT, "missing -o output")),
    }
}

fn build(build: &Build) -> Result<(), String> {
    let read = |path: &Path| {
        std::fs::read_to_string(path).map_err(|error| {
            format!(
                "{}: {}: cannot read: {}",
                display_argument(path.as_os_str()),
                hst::READ.label(),
                visible(&error.to_string())
            )
        })
    };
    let main = read(&build.source)?;
    let host = match &build.host {
        Some(dir) => host_declarations(dir).map_err(|error| {
            format!(
                "{}: {}: cannot read host declarations: {}",
                display_argument(dir.as_os_str()),
                nat::HOST_READ.label(),
                visible(&error.to_string())
            )
        })?,
        None => Vec::new(),
    };
    let mut modules = BTreeMap::new();
    let files = build
        .modules
        .iter()
        .map(|path| {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            if let Some(first) = modules.insert(stem.clone(), path) {
                return Err(format!(
                    "{}: module {} supplied by both {} and {}",
                    nat::MODULE_STEM.label(),
                    visible(&stem),
                    display_argument(first.as_os_str()),
                    display_argument(path.as_os_str())
                ));
            }
            Ok((stem.into_owned(), read(path)?))
        })
        .collect::<Result<_, String>>()?;
    let (carried, input) = Unit::build(&build.source, &main, host, files)?;
    let object = input
        .with_native_transport(|program| lower::object(program, &carried))?;
    let bytes =
        elf::write(&object).map_err(|error| error.diagnostic().to_string())?;
    let output_error = |entry: &Entry, error: std::io::Error| {
        format!(
            "{}: {}: {}",
            display_argument(build.output.as_os_str()),
            entry.label(),
            visible(&error.to_string())
        )
    };
    let write_error = |error| output_error(&nat::OBJECT_WRITE, error);
    if build.object {
        return std::fs::write(&build.output, &bytes).map_err(write_error);
    }
    let runtime = build.runtime.as_deref().ok_or_else(|| {
        format!(
            "{}: no runtime: pass --runtime or set FIPE_NATIVE_RUNTIME",
            nat::RUNTIME.label()
        )
    })?;
    let path = link::temporary(&build.output, "o")
        .map_err(|error| output_error(&nat::OBJECT_PATH, error))?;
    std::fs::write(path.as_ref(), &bytes).map_err(write_error)?;
    link::link(path.as_ref(), runtime, &build.output)
        .map_err(|error| error.diagnostic().to_string())
}

fn main() -> ExitCode {
    match parse(std::env::args_os().skip(1)).and_then(|asked| build(&asked)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("fipe-native: {error}");
            ExitCode::FAILURE
        }
    }
}
