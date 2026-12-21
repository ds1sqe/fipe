//! `fipe interface`: write the `.fipei` file of a profile's library,
//! check one against it, or show one. The command holds no encoder and
//! no comparer; it calls `Prepared::write_interface` and
//! `library::prepare_paired`, and the view in `interface_show`.
#![deny(clippy::wildcard_enum_match_arm)]

use crate::{
    doc::arguments, interface_show, output::stderr, temporary, usage,
    with_usage, Ran, USAGE,
};
use fipe_admit::admit::Limits;
use fipe_base::{
    artifact::{ArtifactLimits, InterfaceArtifact},
    error::{cli, Entry},
};
use fipe_host::{display_path, SourceProfile};
use fipe_host_runner::PrepareProfile;
use fipe_library::library::{self, Pair, Source};
use fipe_semantic::decl::visible;
use std::{
    ffi::{OsStr, OsString},
    fmt::Display,
    fs, io,
    io::{Read, Write},
    path::Path,
};

/// What the command line asks for, every value still in its raw form.
#[derive(Default)]
struct Raw<'a> {
    check: Option<&'a OsStr>,
    show: Option<&'a OsStr>,
    package: Option<&'a OsStr>,
    exports: Vec<&'a OsStr>,
    previous: Option<&'a OsStr>,
    output: Option<&'a OsStr>,
    revision: Option<&'a OsStr>,
    force: bool,
    profile: Option<SourceProfile>,
}

enum Mode<'a> {
    Write {
        exports: Vec<&'a str>,
        previous: Option<&'a Path>,
        force: bool,
        output: &'a Path,
    },
    Check {
        file: &'a Path,
        revision: u64,
    },
}

struct Command<'a> {
    package: &'a str,
    profile: SourceProfile,
    mode: Mode<'a>,
}

/// The default profile is `standard`: the only profile with the whole
/// `std` facade, and the library `fipe run --host-profile standard` uses.
const DEFAULT: SourceProfile = SourceProfile::Standard;

pub fn run(arguments: &[OsString]) -> Ran {
    let command = match parse(arguments)? {
        Parsed::Show(file) => return interface_show::show(file),
        Parsed::Run(command) => command,
    };
    let Some(prepared) = command.profile.prepared() else {
        return Err(legacy());
    };
    match command.mode {
        Mode::Write {
            exports,
            previous,
            force,
            output,
        } => write(
            &prepared,
            command.package,
            &exports,
            (previous, force),
            output,
        ),
        Mode::Check { file, revision } => {
            check(&prepared, command.profile, command.package, file, revision)
        }
    }
}

/// `--show` reads the file alone; the other modes need a profile.
enum Parsed<'a> {
    Show(&'a Path),
    Run(Command<'a>),
}

fn parse(arguments: &[OsString]) -> Result<Parsed<'_>, (u8, String)> {
    let mut raw = Raw::default();
    let mut args = arguments.iter();
    while let Some(arg) = args.next() {
        let Some(option) = arg.to_str().filter(|arg| arg.starts_with('-'))
        else {
            return Err(if arg.as_encoded_bytes().starts_with(b"-") {
                refused(&cli::OPTION, "unknown option", arg)
            } else {
                refused(&cli::INTERFACE_OPERAND, "unexpected operand", arg)
            });
        };
        let mut value = || {
            arguments::value(&mut args, arg).map_err(|message| plain(&message))
        };
        let once = |taken: bool| {
            if taken {
                let detail = format!("{option} is accepted once");
                return Err(usage(with_usage(&cli::REPEATED_OPTION, detail)));
            }
            Ok(())
        };
        match option {
            "--check" => {
                once(raw.check.is_some())?;
                raw.check = Some(filled(value()?, option, None)?);
            }
            "--show" => {
                once(raw.show.is_some())?;
                raw.show = Some(filled(value()?, option, None)?);
            }
            "--package" => {
                once(raw.package.is_some())?;
                let entry = Some(&cli::INTERFACE_PACKAGE);
                raw.package = Some(filled(value()?, option, entry)?);
            }
            "--export" => raw.exports.push(value()?),
            "--previous" => {
                once(raw.previous.is_some())?;
                raw.previous = Some(filled(value()?, option, None)?);
            }
            "-o" => {
                once(raw.output.is_some())?;
                let entry = Some(&cli::INTERFACE_OUTPUT);
                raw.output = Some(filled(value()?, option, entry)?);
            }
            "--revision" => {
                once(raw.revision.is_some())?;
                raw.revision = Some(value()?);
            }
            "--force" => {
                once(raw.force)?;
                raw.force = true;
            }
            "--host-profile" => {
                arguments::profile(&mut args, &mut raw.profile)
                    .map_err(|message| plain(&message))?;
            }
            _ => return Err(refused(&cli::OPTION, "unknown option", arg)),
        }
    }
    command(&raw)
}

/// An option value that is not empty. An empty one is the missing-value
/// entry, or `entry` when the option has its own.
fn filled<'a>(
    value: &'a OsStr,
    option: &str,
    entry: Option<&Entry>,
) -> Result<&'a OsStr, (u8, String)> {
    if !value.is_empty() {
        return Ok(value);
    }
    let detail = format!("{option} takes a value, and the one given is empty");
    Err(usage(with_usage(
        entry.unwrap_or(&cli::MISSING_VALUE),
        detail,
    )))
}

/// A message from the shared argument helpers, with the usage.
fn plain(message: &str) -> (u8, String) {
    usage(format!("{message}\n{USAGE}"))
}

fn refused(entry: &Entry, what: &str, arg: &OsStr) -> (u8, String) {
    usage(with_usage(
        entry,
        format_args!("{what} {}", display_path(Path::new(arg))),
    ))
}

fn legacy() -> (u8, String) {
    missing(&cli::INTERFACE_LEGACY, "the legacy profile has no library")
}

fn missing(entry: &Entry, what: &str) -> (u8, String) {
    usage(with_usage(entry, what))
}

fn text(value: &OsStr) -> Result<&str, (u8, String)> {
    value.to_str().ok_or_else(|| {
        usage(with_usage(
            &cli::INTERFACE_TEXT,
            format_args!("{} is not UTF-8", display_path(Path::new(value))),
        ))
    })
}

fn command<'a>(raw: &Raw<'a>) -> Result<Parsed<'a>, (u8, String)> {
    if let Some(file) = raw.show {
        if raw.check.is_some()
            || raw.package.is_some()
            || raw.profile.is_some()
            || raw.revision.is_some()
            || raw.output.is_some()
            || raw.previous.is_some()
            || raw.force
            || !raw.exports.is_empty()
        {
            return Err(missing(
                &cli::INTERFACE_MODE,
                "--show takes no other option",
            ));
        }
        return Ok(Parsed::Show(Path::new(file)));
    }
    let profile = raw.profile.unwrap_or(DEFAULT);
    let package = || {
        raw.package.map_or_else(
            || Err(missing(&cli::INTERFACE_PACKAGE, "missing --package NAME")),
            text,
        )
    };
    let (package, mode) = if let Some(file) = raw.check {
        if raw.output.is_some()
            || raw.previous.is_some()
            || raw.force
            || !raw.exports.is_empty()
        {
            return Err(missing(
                &cli::INTERFACE_MODE,
                "--check takes no -o, --export, --previous or --force",
            ));
        }
        // Decimal digits only: `str::parse` also takes a leading `+`.
        let revision = raw
            .revision
            .and_then(OsStr::to_str)
            .filter(|text| text.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|revision| revision.parse().ok());
        let Some(revision) = revision else {
            return Err(missing(
                &cli::INTERFACE_REVISION,
                "--check needs --revision N, a whole number",
            ));
        };
        let file = Path::new(file);
        (package()?, Mode::Check { file, revision })
    } else {
        if raw.revision.is_some() {
            return Err(missing(
                &cli::INTERFACE_MODE,
                "--revision belongs to --check",
            ));
        }
        let Some(output) = raw.output else {
            return Err(missing(&cli::INTERFACE_OUTPUT, "missing -o FILE"));
        };
        let package = package()?;
        if raw.exports.is_empty() {
            return Err(missing(
                &cli::INTERFACE_EXPORT,
                "missing --export PATH",
            ));
        }
        let exports = raw.exports.iter().map(|path| text(path));
        let mode = Mode::Write {
            exports: exports.collect::<Result<_, _>>()?,
            previous: raw.previous.map(Path::new),
            force: raw.force,
            output: Path::new(output),
        };
        (package, mode)
    };
    if matches!(profile, SourceProfile::Legacy) {
        return Err(legacy());
    }
    Ok(Parsed::Run(Command {
        package,
        profile,
        mode,
    }))
}

/// A file read at most one byte past the size limit, so that a longer one
/// reaches the reader and is refused there as too large.
pub fn read(
    path: &Path,
    limits: ArtifactLimits,
) -> Result<Vec<u8>, (u8, String)> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| {
            file.take(limits.bytes as u64 + 1).read_to_end(&mut bytes)
        })
        .map_err(|error| io_failure(&cli::INTERFACE_READ, path, &error))?;
    Ok(bytes)
}

fn io_failure(entry: &Entry, path: &Path, error: &dyn Display) -> (u8, String) {
    usage(format!(
        "fipe interface: {}: {}: {}",
        display_path(path),
        entry.label(),
        visible(&error.to_string())
    ))
}

/// A refusal of the producer or the pairing: its entry's line, exit 1.
pub fn refusal(path: &Path, diagnostic: impl Display) -> u8 {
    stderr(format_args!("{}: {diagnostic}\n", display_path(path)));
    1
}

fn write(
    prepared: &library::Prepared,
    package: &str,
    exports: &[&str],
    (previous, force): (Option<&Path>, bool),
    output: &Path,
) -> Ran {
    // An existing output is replaced only when `--previous` names it.
    let same = previous.is_some_and(|previous| {
        matches!(
            (fs::canonicalize(previous), fs::canonicalize(output)),
            (Ok(a), Ok(b)) if a == b
        )
    });
    let replacing = force || same;
    if let Ok(found) = fs::symlink_metadata(output) {
        // No option replaces a directory; rename would refuse it too.
        if found.is_dir() {
            return Err(io_failure(
                &cli::INTERFACE_WRITE,
                output,
                &"the path is a directory",
            ));
        }
        if !replacing {
            return Err(exists(output));
        }
    }
    let limits = ArtifactLimits::default();
    let earlier = previous.map(|path| read(path, limits)).transpose()?;
    let earlier = match earlier
        .as_deref()
        .map(|bytes| InterfaceArtifact::parse(bytes, limits))
        .transpose()
    {
        Ok(earlier) => earlier,
        Err(error) => {
            return Ok(refusal(previous.unwrap_or(output), error.diagnostic()))
        }
    };
    let bytes = match prepared.write_interface(
        package,
        exports,
        earlier.as_ref(),
        limits,
        Limits::default(),
    ) {
        Ok(bytes) => bytes,
        Err(error) => return Ok(refusal(output, error.diagnostic())),
    };
    replace(output, &bytes, replacing)?;
    Ok(0)
}

fn exists(output: &Path) -> (u8, String) {
    usage(format!(
        "fipe interface: {}: {}: the file exists; give --previous {} or \
         --force to replace it",
        display_path(output),
        cli::INTERFACE_EXISTS.label(),
        display_path(output)
    ))
}

/// Write `bytes` to a temporary file beside `output`, then put it in
/// place with [`place`], so that the output is whole or untouched and no
/// temporary file stays.
fn replace(
    output: &Path,
    bytes: &[u8],
    replacing: bool,
) -> Result<(), (u8, String)> {
    let fail =
        |error: &dyn Display| io_failure(&cli::INTERFACE_WRITE, output, error);
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (temporary, mut file) = temporary::create(parent, "interface", 0)
        .map_err(|failure| match failure {
            temporary::Failure::Create(error) => fail(&error),
            temporary::Failure::Names => {
                fail(&"all temporary names in the directory are in use")
            }
        })?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    match written {
        Ok(()) => place(&temporary, output, replacing),
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            Err(fail(&error))
        }
    }
}

/// Put the finished `temporary` file at `output` and leave no temporary
/// file, whatever happens. When `replacing`, the rename replaces an
/// existing output. Otherwise the output is linked to the file, which
/// fails if the output exists: another writer's file made after the early
/// check stays whole, and this one gets the exists entry. A file system
/// that refuses links gives the write entry; there is no fallback to a
/// rename.
fn place(
    temporary: &Path,
    output: &Path,
    replacing: bool,
) -> Result<(), (u8, String)> {
    let placed = if replacing {
        fs::rename(temporary, output)
    } else {
        fs::hard_link(temporary, output)
    };
    // After a rename the temporary name is gone and this fails harmlessly.
    let _ = fs::remove_file(temporary);
    placed.map_err(|error| {
        if !replacing && error.kind() == io::ErrorKind::AlreadyExists {
            exists(output)
        } else {
            io_failure(&cli::INTERFACE_WRITE, output, &error)
        }
    })
}

fn check(
    prepared: &library::Prepared,
    profile: SourceProfile,
    package: &str,
    file: &Path,
    revision: u64,
) -> Ran {
    let limits = ArtifactLimits::default();
    let bytes = read(file, limits)?;
    // The rows the profile's library was prepared from, handed back to
    // the library as `prepare_paired` takes them.
    let rows: Vec<_> = prepared
        .sources()
        .map(|(name, text)| {
            let dependencies = prepared.dependencies(name);
            (name, text, dependencies.into_iter().flatten().collect())
        })
        .collect();
    let sources: Vec<Source<'_>> = rows
        .iter()
        .map(|(name, text, dependencies): &(_, _, Vec<&str>)| Source {
            name,
            text,
            dependencies,
        })
        .collect();
    let bindings: Vec<_> = prepared.bindings().collect();
    let modules = library::Limits {
        modules: sources.len(),
        source_bytes: usize::MAX,
    };
    let pair = Pair {
        artifact: &bytes,
        package,
        revision,
        limits,
        interface: Limits::default(),
    };
    match library::prepare_paired(
        &sources,
        &["std"],
        &profile.declarations(),
        modules,
        &bindings,
        pair,
    ) {
        Ok(_) => Ok(0),
        Err(error) => Ok(refusal(file, error.diagnostic(&sources, &[]))),
    }
}

#[cfg(test)]
#[path = "interface_tests.rs"]
mod tests;
