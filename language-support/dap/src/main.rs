//! The adapter over stdio: a reader thread hands each request to the
//! session on the main thread, which writes the responses and events.
//! A running program advances in slices, so a `pause` that arrives
//! meanwhile is seen between them; while its host call is parked (a
//! sleep), the loop waits for a request until the call may be ready.
#![deny(clippy::wildcard_enum_match_arm)]
use fipe_base::error::{cli, Entry};
use fipe_dap::{
    protocol::{self, Incoming},
    session::{Control, Session},
};
use fipe_host::display_path;
use fipe_semantic::decl::visible;
use std::{
    io::{self, BufReader, Write},
    path::Path,
    process::ExitCode,
    sync::mpsc::{self, RecvTimeoutError, TryRecvError},
    thread,
};

/// Stops a running program takes before the loop looks for requests.
const SLICE: usize = 10_000;

const USAGE:&str="usage: fipe-dap\n       fipe-dap --version\n       fipe-dap --help\nDebug Adapter Protocol over stdio; configure launches through protocol requests.\n";

// Keep the shell status of a failed command print, including the
// former signal 6 status of Unix release builds.
const PRINT_STATUS: u8 = if cfg!(all(unix, panic = "abort")) {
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
                "fipe-dap: {}: cannot write standard output: {}",
                cli::STDOUT.label(),
                visible(&error.to_string())
            );
            ExitCode::from(PRINT_STATUS)
        }
    }
}

fn error_status(result: io::Result<()>) -> ExitCode {
    result.map_or_else(|_| ExitCode::from(PRINT_STATUS), |()| ExitCode::FAILURE)
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--version" {
        return command_output(concat!(
            "fipe-dap ",
            env!("CARGO_PKG_VERSION"),
            "\n"
        ));
    }
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        return command_output(USAGE);
    }
    if let Some(first) = args.first() {
        let argument =
            if first == "--version" || first == "--help" || first == "-h" {
                &args[1]
            } else {
                first
            };
        let mut stderr = io::stderr().lock();
        return error_status(stderr.write_all(USAGE.as_bytes()).and_then(
            |()| {
                writeln!(
                    stderr,
                    "fipe-dap: {}: unexpected argument '{}'",
                    cli::DAP_ARGUMENT.label(),
                    display_path(Path::new(argument))
                )
            },
        ));
    }
    match serve() {
        Ok(()) => ExitCode::SUCCESS,
        Err((entry, error)) => error_status(writeln!(
            io::stderr(),
            "fipe-dap: {}: {}",
            entry.label(),
            visible(&error.to_string())
        )),
    }
}

fn serve() -> Result<(), (&'static Entry, io::Error)> {
    let (requests, received) = mpsc::channel();
    thread::spawn(move || {
        let mut input = BufReader::new(io::stdin());
        // A malformed frame is handed on too, so the session answers it
        // and the input goes on; only the end of the input or a failed
        // read ends the reader.
        loop {
            let incoming = match protocol::read_with_entry(&mut input) {
                Ok(Some(incoming)) => Ok(incoming),
                Ok(None) => break,
                Err(error) => {
                    let _ = requests.send(Err(error));
                    break;
                }
            };
            if requests.send(incoming).is_err() {
                break;
            }
        }
    });
    let mut session = Session::default();
    let mut output = io::stdout().lock();
    loop {
        let request = if let Some(timeout) = session.park_timeout() {
            match received.recv_timeout(timeout) {
                Ok(request) => Some(request?),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        } else if session.running() {
            match received.try_recv() {
                Ok(request) => Some(request?),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        } else {
            match received.recv() {
                Ok(request) => Some(request?),
                Err(_) => return Ok(()),
            }
        };
        let control = match &request {
            Some(Incoming::Message(request)) => session.handle(request),
            Some(Incoming::Malformed(why)) => {
                session.malformed(why);
                Control::Continue
            }
            None => Control::Continue,
        };
        if session.running() {
            session.advance(SLICE);
        }
        for message in session.out.take() {
            protocol::write(&mut output, &message)
                .map_err(|error| (&cli::DAP_WRITE, error))?;
        }
        if control == Control::Exit {
            return Ok(());
        }
    }
}
