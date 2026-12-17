//! File and source selection shared by the doc and test commands.
use fipe_base::error::cli;
use fipe_host::{display_path, SourceProfile};
use fipe_native::display_argument;
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    slice::Iter,
};

pub fn value<'a>(
    args: &mut Iter<'a, OsString>,
    option: &OsStr,
) -> Result<&'a OsStr, String> {
    args.next().map(OsString::as_os_str).ok_or_else(|| {
        format!(
            "{}: {} takes a value",
            cli::MISSING_VALUE.label(),
            display_argument(option)
        )
    })
}

pub fn profile(
    args: &mut Iter<'_, OsString>,
    selected: &mut Option<SourceProfile>,
) -> Result<(), String> {
    if selected.is_some() {
        return Err(format!(
            "{}: --host-profile is accepted once",
            cli::REPEATED_OPTION.label()
        ));
    }
    let name = value(args, OsStr::new("--host-profile"))?;
    let Some(profile) = name.to_str().and_then(crate::profile_named) else {
        return Err(format!(
            "{}: --host-profile takes legacy, standard or none, got {}",
            cli::SOURCES.label(),
            display_argument(name)
        ));
    };
    *selected = Some(profile);
    Ok(())
}

pub fn source(
    arg: &OsStr,
    options: bool,
    input: &mut Option<PathBuf>,
) -> Result<(), String> {
    if options && arg.as_encoded_bytes().starts_with(b"-") {
        return Err(format!(
            "{}: unknown option {}",
            cli::OPTION.label(),
            display_argument(arg)
        ));
    }
    if input.is_some() {
        return Err(format!(
            "{}: extra source {}",
            cli::EXTRA_SOURCE.label(),
            display_path(Path::new(arg))
        ));
    }
    *input = Some(PathBuf::from(arg));
    Ok(())
}

pub fn missing_source() -> String {
    format!("{}: missing source file", cli::MISSING_SOURCE.label())
}
