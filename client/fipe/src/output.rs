#![deny(clippy::wildcard_enum_match_arm)]
//! Command output. The running script and the REPL own their streams.

use fipe_base::error::cli;
use fipe_semantic::decl::visible;
use std::{
    fmt,
    io::{self, Write as _},
    process,
};

// Keep the shell status of a failed print, including 128 + SIGABRT
// for Unix builds that used to end on signal 6.
const PRINT_STATUS: i32 = if cfg!(all(unix, panic = "abort")) {
    134
} else {
    101
};

pub fn stdout(args: fmt::Arguments<'_>) {
    // Unix abort builds used to stop before Rust flushed stdout at
    // exit. A local line writer preserves the original write boundaries
    // and leaves its pending bytes behind on process::exit.
    #[cfg(all(unix, panic = "abort"))]
    let mut out = {
        use std::os::fd::AsFd;
        let stdout = io::stdout().lock();
        let file = if cfg!(any(target_os = "linux", target_os = "macos")) {
            stdout.as_fd().try_clone_to_owned().ok().map(Into::into)
        } else {
            None
        };
        io::LineWriter::new(CommandOutput { stdout, file })
    };
    #[cfg(not(all(unix, panic = "abort")))]
    let mut out = io::stdout();
    check_stdout(out.write_fmt(args));
}

fn check_stdout(result: io::Result<()>) {
    if let Err(error) = result {
        let _ = writeln!(io::stderr(), "{}", write_error(&error));
        process::exit(PRINT_STATUS);
    }
}

#[cfg(all(unix, panic = "abort"))]
struct CommandOutput {
    stdout: io::StdoutLock<'static>,
    file: Option<std::fs::File>,
}

#[cfg(all(unix, panic = "abort"))]
impl io::Write for CommandOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(file) = &mut self.file {
            // Rust stdout counts a write to a read-only descriptor as
            // successful. Linux and macOS both use 9 for EBADF.
            const EBADF: i32 = 9;
            return match file.write(bytes) {
                Err(error) if error.raw_os_error() == Some(EBADF) => {
                    Ok(bytes.len())
                }
                result => result,
            };
        }
        // Even without a spare descriptor we can write. A plain write
        // can leave the rest of a short line buffered until exit.
        check_stdout(self.stdout.write_all(bytes));
        check_stdout(self.stdout.flush());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.file {
            Some(file) => file.flush(),
            None => self.stdout.flush(),
        }
    }
}

pub fn stderr(args: fmt::Arguments<'_>) {
    if io::stderr().write_fmt(args).is_err() {
        process::exit(PRINT_STATUS);
    }
}

fn write_error(error: &io::Error) -> String {
    format!(
        "fipe: {}: cannot write standard output: {}",
        cli::STDOUT.label(),
        visible(&error.to_string())
    )
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;
