//! `fipe-lsp [--host <dir>]`: the language server over stdio.
#![deny(clippy::wildcard_enum_match_arm)]

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fipe_base::error::{cli, Entry};
use fipe_host::display_path;
use fipe_semantic::decl::visible;

const USAGE: &str = concat!(
    "usage: fipe-lsp [--host <dir>]\n",
    "       fipe-lsp --version\n",
    "       fipe-lsp --help\n",
);

// Keep the shell status of a failed command print or argument conversion,
// including the former signal 6 status of Unix release builds.
const COMMAND_STATUS: u8 = if cfg!(all(unix, panic = "abort")) {
    134
} else {
    101
};

fn command_output(text: &str) -> ExitCode {
    match io::stdout().write_all(text.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "fipe-lsp: {}: cannot write standard output: {}",
                cli::STDOUT.label(),
                visible(&error.to_string())
            );
            ExitCode::from(COMMAND_STATUS)
        }
    }
}

fn error_status(result: io::Result<()>) -> ExitCode {
    result
        .map_or_else(|_| ExitCode::from(COMMAND_STATUS), |()| ExitCode::FAILURE)
}

fn usage(entry: &Entry, reason: std::fmt::Arguments<'_>) -> ExitCode {
    let mut stderr = io::stderr().lock();
    error_status(stderr.write_all(USAGE.as_bytes()).and_then(|()| {
        writeln!(stderr, "fipe-lsp: {}: {reason}", entry.label())
    }))
}

fn unexpected(arg: &std::ffi::OsStr) -> ExitCode {
    usage(
        &cli::LSP_ARGUMENT,
        format_args!("unexpected argument '{}'", display_path(Path::new(arg))),
    )
}

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().collect();
    if let Some((index, arg)) = arguments
        .iter()
        .enumerate()
        .find(|(_, arg)| arg.to_str().is_none())
    {
        let field = if index == 0 {
            "command name"
        } else {
            "argument"
        };
        let _ = writeln!(
            io::stderr(),
            "fipe-lsp: {}: {field} '{}' is not Unicode text",
            cli::LSP_ARGUMENT_TEXT.label(),
            display_path(Path::new(arg))
        );
        return ExitCode::from(COMMAND_STATUS);
    }
    let arguments = arguments.get(1..).unwrap_or_default();
    if let Some((first, rest)) = arguments.split_first() {
        let help = first == "--help" || first == "-h";
        if help || first == "--version" {
            if let Some(extra) = rest.first() {
                return unexpected(extra);
            }
            return command_output(if help {
                USAGE
            } else {
                concat!("fipe-lsp ", env!("CARGO_PKG_VERSION"), "\n")
            });
        }
    }
    let mut options = fipe_lsp::Options::default();
    let mut args = arguments.iter();
    while let Some(arg) = args.next() {
        if arg != "--host" {
            return unexpected(arg);
        }
        let Some(path) = args.next() else {
            return usage(
                &cli::MISSING_VALUE,
                format_args!("--host needs a directory"),
            );
        };
        options.host = Some(PathBuf::from(path));
    }
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = io::stdout().lock();
    match fipe_lsp::serve_with_entry(&mut input, &mut output, &options) {
        Ok(true) => ExitCode::SUCCESS,
        // `exit`, or the end of the input, without `shutdown` first.
        Ok(false) => ExitCode::FAILURE,
        Err((entry, error)) => error_status(writeln!(
            io::stderr(),
            "fipe-lsp: {}: {}",
            entry.label(),
            visible(&error.to_string())
        )),
    }
}
