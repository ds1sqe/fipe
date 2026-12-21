//! In-place syntax formatting. Paths remain OS strings throughout.
#![deny(clippy::wildcard_enum_match_arm)]

use crate::output::stderr;
use fipe_base::{
    error::{cli, Entry},
    token::Source,
};
use fipe_format::format::{format_with_diagnostics, Options};
use fipe_host::{display_path, format::options_with_entry};
use fipe_native::display_argument;
use fipe_semantic::decl::visible;
use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub fn run(arguments: &[OsString]) -> u8 {
    if arguments
        .first()
        .is_some_and(|argument| argument == "--generate-config")
    {
        return if arguments.len() == 1 {
            generate()
        } else {
            generate_alone()
        };
    }

    let mut check = false;
    let mut declarations = false;
    let mut options = true;
    let mut paths = Vec::new();
    let mut overrides = Vec::new();
    let mut validation = Options::default();
    for argument in arguments {
        if options && argument == "--" {
            options = false;
            continue;
        }
        if options && argument == "--check" && !check {
            check = true;
            continue;
        }
        if options && argument == "--declarations" && !declarations {
            declarations = true;
            continue;
        }
        if options {
            if let Some((key, value)) = argument
                .to_str()
                .and_then(|argument| argument.strip_prefix("--"))
                .and_then(|option| option.split_once('='))
            {
                if let Err(error) = setting(&mut validation, key, value) {
                    stderr(format_args!("fipe fmt: {error}\n"));
                    return 2;
                }
                overrides.push((key, value));
                continue;
            }
        }
        if argument == "-"
            || (options && argument.as_encoded_bytes().starts_with(b"-"))
        {
            return unsupported(argument);
        }
        paths.push(PathBuf::from(argument));
    }
    if paths.is_empty() {
        stderr(format_args!(
            "fipe fmt: {}: missing source file\n\
             usage: fipe fmt --generate-config\n       fipe fmt [--check] [--declarations] [--docs=STYLE] [--signature=STYLE] [--fields=STYLE] [--body=STYLE] [--pipes=STYLE] [--width=N] FILE...\n",
            cli::MISSING_SOURCE.label()
        ));
        return 2;
    }
    let configured = paths
        .iter()
        .map(|path| settings(path, &overrides))
        .collect::<Result<Vec<_>, _>>();
    let configured = match configured {
        Ok(configured) => configured,
        Err(error) => {
            stderr(format_args!("fipe fmt: {error}\n"));
            return 2;
        }
    };
    let mut status = 0;
    for (index, (path, formatting)) in paths.iter().zip(configured).enumerate()
    {
        match one(path, check, index, formatting, declarations) {
            Ok(code) => status = status.max(code),
            Err((entry, error)) => {
                stderr(format_args!(
                    "{}: {}: {}\n",
                    place(path),
                    entry.label(),
                    visible(&error)
                ));
                status = 2;
            }
        }
    }
    status
}

fn generate_alone() -> u8 {
    stderr(format_args!(
        "fipe fmt: {}: --generate-config must be used alone\n",
        cli::FORMAT_GENERATE_ARGS.label()
    ));
    2
}

fn unsupported(argument: &OsStr) -> u8 {
    if argument == "--generate-config" {
        return generate_alone();
    }
    if argument == "-" {
        stderr(format_args!(
            "fipe fmt: {}: expected a file path, got -\n",
            cli::FORMAT_STDIN.label()
        ));
    } else if argument == "--check" || argument == "--declarations" {
        stderr(format_args!(
            "fipe fmt: {}: {} is accepted once\n",
            cli::REPEATED_OPTION.label(),
            display_argument(argument)
        ));
    } else {
        let shown = display_path(Path::new(argument)).replace('"', "\\\"");
        stderr(format_args!(
            "fipe fmt: {}: unsupported option \"{shown}\"\n",
            cli::OPTION.label()
        ));
    }
    2
}

fn setting(
    options: &mut Options,
    key: &str,
    value: &str,
) -> Result<(), String> {
    options
        .set_with_entry(key, value)
        .map_err(|(entry, reason)| {
            format!(
                "{}: {}={}: {reason}",
                entry.label(),
                display_argument(key.as_ref()),
                display_argument(value.as_ref())
            )
        })
}

/// The path as printed before a refusal; an empty path shows as `""`.
fn place(path: &Path) -> Cow<'_, str> {
    if path.as_os_str().is_empty() {
        Cow::Borrowed("\"\"")
    } else {
        display_path(path)
    }
}

fn settings(
    path: &Path,
    overrides: &[(&str, &str)],
) -> Result<Options, String> {
    let mut formatting =
        options_with_entry(path).map_err(|(entry, name, reason)| {
            format!(
                "{}: {}: {}",
                place(name.as_deref().unwrap_or(path)),
                entry.label(),
                visible(&reason)
            )
        })?;
    for &(key, value) in overrides {
        setting(&mut formatting, key, value)?;
    }
    Ok(formatting)
}

fn generate() -> u8 {
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open("fipefmt.yaml")
    {
        Ok(mut file) => {
            match file.write_all(fipe_host::format::TEMPLATE.as_bytes()) {
                Ok(()) => 0,
                Err(error) => {
                    stderr(format_args!(
                        "fipe fmt: fipefmt.yaml: {}: incomplete file left in place ({})\n",
                        cli::FORMAT_WRITE_CONFIG.label(),
                        visible(&error.to_string())
                    ));
                    2
                }
            }
        }
        Err(error) => {
            stderr(format_args!(
                "fipe fmt: fipefmt.yaml: {}: {}\n",
                cli::FORMAT_CREATE_CONFIG.label(),
                visible(&error.to_string())
            ));
            2
        }
    }
}

fn one(
    path: &Path,
    check: bool,
    index: usize,
    formatting: Options,
    declarations: bool,
) -> Result<u8, (&'static Entry, String)> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| (&cli::FORMAT_METADATA, error.to_string()))?;
    if !metadata.file_type().is_file() {
        return Err((
            &cli::FORMAT_FILE,
            "expected a regular file, not a symlink or directory".into(),
        ));
    }
    let original = fs::read_to_string(path)
        .map_err(|error| (&cli::FORMAT_READ, error.to_string()))?;
    let formatted =
        match format_with_diagnostics(&original, formatting, declarations) {
            Ok(formatted) => formatted,
            Err(errors) => {
                let path = place(path);
                let source = Source::new(&original);
                for (entry, span, reason) in errors {
                    let site = span.map_or_else(String::new, |span| {
                        let (line, column) = source.line_col(span.start);
                        format!(":{line}:{column}")
                    });
                    stderr(format_args!(
                        "{path}{site}: {}: {}\n",
                        entry.label(),
                        visible(&reason)
                    ));
                }
                return Ok(1);
            }
        };
    if formatted == original {
        return Ok(0);
    }
    if check {
        stderr(format_args!(
            "{}: {}: formatting differs\n",
            place(path),
            cli::FORMAT_DIFF.label()
        ));
        return Ok(1);
    }
    if metadata.permissions().readonly() {
        return Err((&cli::FORMAT_READONLY, "file is read-only".into()));
    }
    replace(path, &original, &formatted, metadata.permissions(), index)?;
    Ok(0)
}

fn replace(
    path: &Path,
    original: &str,
    formatted: &str,
    permissions: fs::Permissions,
    index: usize,
) -> Result<(), (&'static Entry, String)> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut selected = None;
    for attempt in 0..32 {
        let temporary = parent.join(format!(
            ".fipe-fmt-{}-{index}-{attempt}.tmp",
            std::process::id()
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => {
                selected = Some((temporary, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            }
            Err(error) => {
                return Err((&cli::FORMAT_CREATE_TEMP, error.to_string()))
            }
        }
    }
    let (temporary, mut file) = selected.ok_or_else(|| {
        (
            &cli::FORMAT_TEMP_NAMES,
            "cannot create a unique formatting temporary".to_owned(),
        )
    })?;
    let result = (|| {
        file.write_all(formatted.as_bytes())
            .map_err(|error| (&cli::FORMAT_WRITE_TEMP, error.to_string()))?;
        file.set_permissions(permissions)
            .map_err(|error| (&cli::FORMAT_MODE, error.to_string()))?;
        drop(file);
        let current = fs::read(path)
            .map_err(|error| (&cli::FORMAT_REREAD, error.to_string()))?;
        if current.as_slice() != original.as_bytes() {
            return Err((
                &cli::FORMAT_CHANGED,
                "file changed while formatting".into(),
            ));
        }
        fs::rename(&temporary, path)
            .map_err(|error| (&cli::FORMAT_REPLACE, error.to_string()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
