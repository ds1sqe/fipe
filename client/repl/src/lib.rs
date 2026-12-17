//! The Fipe REPL: one pump over `fipe-repl-core`, with I/O from the
//! platform chosen by feature. [`program`] is the `fipe-repl` command;
//! [`run`] is the pump under given [`Options`], dispatching host calls
//! to a [`Host`] when one is given.
//!
//! `fipe-repl [--cwd <dir>] [--host <dir>] [--strict] [--budget <n>]
//! [--compile-budget <n>]`: the
//! working directory changes first, so a relative host directory is found
//! from it; with `--host` the session starts as after `:host <dir>`.
//! `--strict` rejects open implicit checks; explicit gates remain allowed.
//! `--budget` sets the VM's charge units each line runs under, the REPL's
//! own default otherwise; `--compile-budget` the checker's steps each
//! compile-time evaluation may spend, the default from `fipe-check` otherwise.

#![cfg_attr(feature = "linux", no_std)]
#![deny(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

#[cfg(all(feature = "std", feature = "linux"))]
compile_error!("enable exactly one platform feature: `std` or `linux`");
#[cfg(not(any(feature = "std", feature = "linux")))]
compile_error!("enable one platform feature: `std` or `linux`");

extern crate alloc;

#[cfg(feature = "std")]
#[path = "platform/std.rs"]
mod platform;

#[cfg(feature = "linux")]
#[path = "platform/linux.rs"]
mod platform;

use alloc::{collections::VecDeque, format, string::String, vec::Vec};
use core::fmt::Write as _;
use fipe_library::library::Prepared;
pub use fipe_repl_core::Parking;
use fipe_repl_core::{
    edit::{Editor, Event, Keys, View},
    highlight::Class,
    rep, OffersOf, Out, Repl, BUDGET, COMPILE_BUDGET,
};
use fipe_semantic::decl::{visible, Declarations};

const USAGE: &str = "usage: fipe-repl [--cwd <dir>] [--host <dir>] \
    [--strict] [--budget <n>] [--compile-budget <n>]\n";

/// What the command line asks for.
pub struct Options {
    /// A directory of host declarations to start under, as `:host`.
    pub host: Option<String>,
    pub strict: bool,
    pub budget: u64,
    pub compile_budget: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            host: None,
            strict: false,
            budget: BUDGET,
            compile_budget: COMPILE_BUDGET,
        }
    }
}

/// A host answering the session's calls.
///
/// Supply declarations by namespace, with `commands` first. Faults in
/// these declarations use `name` as their location, just as `:host` uses
/// a directory. A prepared library supplies its own declarations through
/// [`Repl::with_prepared_host`]. Provide the host and its offer builder
/// for [`Repl::with_host`], along with the actions around each call.
///
/// This adapter acknowledges boundaries immediately; its only owner
/// cleanup is [`Parking::drain`] before each reset. Resource-owning hosts
/// must use a lifecycle-aware `fipe-repl-core` driver.
pub struct Host<'a, H> {
    pub name: &'a str,
    pub sources: &'a [(&'a str, &'a str)],
    /// A prepared library and the declarations it was prepared over:
    /// when given, the session starts over them and `sources` are not
    /// loaded.
    pub prepared: Option<(Declarations, Prepared)>,
    pub host: H,
    /// A handler's `Reply::Value(Err(_))` is a recoverable script fault.
    pub offers: OffersOf<H>,
    /// Before and after each call, such as writing the host's output.
    /// `Err` is a fatal driver failure: dispose, restore cooked mode and
    /// exit code 2; one before the call keeps it from being answered.
    pub around: Around<H>,
    /// How the host parks a call ([`Repl::with_parking`]): the driver
    /// waits out each park, so input, Ctrl-C included, is read only
    /// once the call is answered.
    pub parking: Option<Parking<H>>,
}

/// What runs around each host call: [`Host::around`].
pub type Around<H> = fn(&mut H) -> Result<(), String>;

/// The `fipe-repl` command: the options from the command line, then
/// [`run`] with no host.
pub fn program() {
    let options = match arguments() {
        Ok(options) => options,
        Err(message) => {
            let _ = platform::write(message.as_bytes());
            platform::exit(2);
        }
    };
    run::<()>(&options, None);
}

/// Read, feed, act on every output; stop at `Out::Exit` or end of input.
///
/// At a terminal, input goes through the line editor in raw mode.
/// File paths are relative to the working directory. With a host the
/// session starts over its declarations and each call is answered by
/// it; otherwise over `options.host`'s directory, when there is one.
///
/// # Panics
/// If internal request ordering or initial-session state is inconsistent.
pub fn run<H>(options: &Options, host: Option<Host<'_, H>>) {
    let output = &mut Output::new(platform::write);
    let failed = match host {
        Some(host) => {
            let prepared = host.prepared.is_some();
            let repl = match host.prepared {
                Some((declarations, library)) => Repl::with_prepared_host(
                    host.host,
                    host.offers,
                    declarations,
                    library,
                ),
                None => Repl::with_host(host.host, host.offers),
            };
            let mut repl = match host.parking {
                Some(parking) => repl.with_parking(parking),
                None => repl,
            };
            configure(&mut repl, options);
            let outs = if prepared {
                repl.feed(&[])
            } else {
                repl.host_sources(host.name, host.sources)
                    .expect("a new REPL has no pending request")
            };
            run_driver(repl, outs, Some(host.around), host.parking, output)
        }
        None => run_unhosted(options, output),
    };
    if failed.is_err() {
        platform::exit(2);
    }
}

fn configure<H>(repl: &mut Repl<H>, options: &Options) {
    repl.strict(options.strict);
    repl.budget(options.budget);
    repl.compile_budget(options.compile_budget);
}

fn run_unhosted(options: &Options, output: &mut Output) -> Result<(), ()> {
    let mut repl = Repl::new();
    configure(&mut repl, options);
    let outs = match &options.host {
        Some(dir) => repl
            .host_directory(dir)
            .expect("a new REPL has no pending request"),
        None => repl.feed(&[]),
    };
    run_driver(repl, outs, None, None, output)
}

struct Output {
    writer: fn(&[u8]) -> Result<(), ()>,
    failed: bool,
}
impl Output {
    const fn new(writer: fn(&[u8]) -> Result<(), ()>) -> Self {
        Self {
            writer,
            failed: false,
        }
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), ()> {
        if self.failed {
            return Err(());
        }
        let result = (self.writer)(bytes);
        self.failed = result.is_err();
        result
    }
}

fn run_driver<H>(
    mut repl: Repl<H>,
    outs: Vec<Out>,
    around: Option<Around<H>>,
    parking: Option<Parking<H>>,
    output: &mut Output,
) -> Result<(), ()> {
    let mut outs = VecDeque::from(outs);
    let hooks = Hooks { around, parking };
    let result = if platform::terminal() && platform::raw() {
        output
            .write(b"Fipe REPL: :help lists the commands, :q quits.\n")
            .and_then(|()| edited(&mut repl, &mut outs, &hooks, output))
    } else {
        piped(&mut repl, &mut outs, &hooks, output)
    };
    if result.is_err() {
        dispose(&mut repl, &mut outs, parking);
    }
    platform::cooked();
    result
}

/// What runs around the host's calls, and how it parks one.
struct Hooks<H> {
    around: Option<Around<H>>,
    parking: Option<Parking<H>>,
}

impl<H> Hooks<H> {
    #[cfg(all(test, feature = "std"))]
    const NONE: Self = Self {
        around: None,
        parking: None,
    };
}

/// Drain the host's stopped work before a reset is acknowledged.
fn drain<H>(repl: &mut Repl<H>, parking: Option<Parking<H>>) {
    if let Some(parking) = parking {
        (parking.drain)(repl.host_mut());
    }
}

/// Close before any new Start; retain already computed End/Reset boundaries.
fn dispose<H>(
    repl: &mut Repl<H>,
    outs: &mut VecDeque<Out>,
    parking: Option<Parking<H>>,
) {
    loop {
        if outs.iter().any(|out| matches!(out, Out::Exit)) {
            return;
        }
        match repl.close() {
            Ok(closed) => {
                *outs = VecDeque::from(closed);
                if outs.is_empty() {
                    return;
                }
            }
            Err(fipe_repl_core::DriveError::Busy) => {}
            Err(error) => panic!("cannot close REPL: {}", error.diagnostic()),
        }
        let boundary = outs
            .iter()
            .position(|out| matches!(out, Out::End { .. } | Out::Reset { .. }));
        if let Some(at) = boundary {
            let out = outs.remove(at).expect("located boundary");
            #[cfg(all(test, feature = "std"))]
            output_tests::record(&out);
            if matches!(out, Out::Reset { .. }) {
                drain(repl, parking);
            }
            let (Out::End { resume, .. } | Out::Reset { resume, .. }) = out
            else {
                unreachable!()
            };
            *outs = VecDeque::from(
                repl.resume(&resume).expect("current terminal boundary"),
            );
        } else if outs.iter().any(|out| matches!(out, Out::Exit)) {
            return;
        } else {
            panic!("missing current disposal boundary");
        }
    }
}

/// Act on every output in order; false at `Out::Exit`. With `last`,
/// the last byte written before a prompt, a prompt starts its own line,
/// since the editor's redraw returns to the line's start.
fn act<H>(
    repl: &mut Repl<H>,
    outs: &mut VecDeque<Out>,
    mut last: Option<&mut u8>,
    hooks: &Hooks<H>,
    output: &mut Output,
) -> Result<bool, ()> {
    while let Some(out) = outs.pop_front() {
        match out {
            Out::Write(bytes) => match last.as_deref_mut() {
                Some(last) => {
                    write_edited(output, &bytes, repl.prompt(), last)?;
                }
                None => output.write(&bytes)?,
            },
            Out::File { id, path } => {
                let text = platform::read_file(&path);
                if text.is_none() {
                    let message = format!(
                        "{}: {}: cannot read file as UTF-8 text\n",
                        visible(&path),
                        rep::FILE_READ.label()
                    );
                    match last.as_deref_mut() {
                        Some(last) => {
                            write_edited(output, message.as_bytes(), "", last)?;
                        }
                        None => output.write(message.as_bytes())?,
                    }
                }
                outs.extend(
                    repl.file(&id, &path, text.as_deref())
                        .expect("the emitted file request is current"),
                );
            }
            Out::Call { id } => {
                let Some(around) = hooks.around else {
                    unreachable!("a session not hosted asks for no call")
                };
                // ponytail: the host's own output bypasses `last`, so a
                // prompt after a `put out` without LF shares its line.
                around(repl.host_mut()).map_err(|_| ())?;
                outs.extend(
                    repl.answer(&id).expect("the emitted host call is current"),
                );
                around(repl.host_mut()).map_err(|_| ())?;
            }
            Out::Parked { id } => {
                let Some(parking) = hooks.parking else {
                    unreachable!("only a parking host parks a call")
                };
                // ponytail: no input is read while parked, so Ctrl-C
                // applies after the call's due; a stdin reader thread
                // (std) or poll(2) (linux) would serve it sooner.
                (parking.wait)(repl.host_mut());
                outs.extend(
                    repl.answer(&id).expect("the parked call is current"),
                );
            }
            Out::Start { resume, .. } | Out::End { resume, .. } => {
                outs.extend(
                    repl.resume(&resume)
                        .expect("the emitted boundary is current"),
                );
            }
            Out::Reset { resume, .. } => {
                drain(repl, hooks.parking);
                outs.extend(
                    repl.resume(&resume)
                        .expect("the emitted boundary is current"),
                );
            }
            Out::Exit => return Ok(false),
        }
    }
    Ok(true)
}

/// Write `bytes`, with an LF before a trailing `prompt` when the output
/// before it, in these bytes or earlier, does not end one.
fn write_edited(
    output: &mut Output,
    bytes: &[u8],
    prompt: &str,
    last: &mut u8,
) -> Result<(), ()> {
    let prompt = prompt.as_bytes();
    let Some(body) = bytes.strip_suffix(prompt).filter(|_| !prompt.is_empty())
    else {
        output.write(bytes)?;
        *last = bytes.last().copied().unwrap_or(*last);
        return Ok(());
    };
    output.write(body)?;
    if body.last().copied().unwrap_or(*last) != b'\n' {
        output.write(b"\n")?;
    }
    output.write(prompt)?;
    // The line typed after the prompt ends with the LF Enter writes.
    *last = b'\n';
    Ok(())
}

/// Input as it comes, from a pipe, a file or a terminal left cooked.
fn piped<H>(
    repl: &mut Repl<H>,
    outs: &mut VecDeque<Out>,
    host: &Hooks<H>,
    output: &mut Output,
) -> Result<(), ()> {
    let mut buffer = [0; 4096];
    // Feed one line at a time, writing its output before the next line.
    let mut unfed: Vec<u8> = Vec::new();
    loop {
        if !act(repl, outs, None, host, output)? {
            return Ok(());
        }
        if !unfed.is_empty() {
            let line = unfed
                .iter()
                .position(|&byte| byte == b'\n')
                .map_or(unfed.len(), |at| at + 1);
            let line: Vec<u8> = unfed.drain(..line).collect();
            outs.extend(repl.feed(&line));
            continue;
        }
        match read(output, &mut buffer) {
            Ok(0) => {
                finish_input(repl, outs, None, host, true, output)?;
                return Ok(());
            }
            Ok(read) => unfed.extend_from_slice(&buffer[..read]),
            Err(()) => {
                finish_input(repl, outs, None, host, false, output)?;
                return Err(());
            }
        }
    }
}

/// Drain final input on EOF, or discard it after a read error; then close explicitly.
fn finish_input<H>(
    repl: &mut Repl<H>,
    outs: &mut VecDeque<Out>,
    mut last: Option<&mut u8>,
    host: &Hooks<H>,
    flush: bool,
    output: &mut Output,
) -> Result<(), ()> {
    if flush {
        outs.extend(repl.flush());
        if !act(repl, outs, last.as_deref_mut(), host, output)? {
            return Ok(());
        }
    }
    outs.extend(
        repl.close()
            .expect("all emitted boundaries have been drained"),
    );
    act(repl, outs, last, host, output)?;
    Ok(())
}

/// Keys from a terminal in raw mode, through the line editor; each
/// line entered is fed with its LF. The line is coloured by token class
/// unless `NO_COLOR` is set.
fn edited<H>(
    repl: &mut Repl<H>,
    outs: &mut VecDeque<Out>,
    host: &Hooks<H>,
    output: &mut Output,
) -> Result<(), ()> {
    let color = !platform::no_color();

    let mut editor = Editor::new();
    let mut keys = Keys::new();
    let mut buffer = [0; 256];
    // The banner ends its line.
    let mut ended = b'\n';
    loop {
        if !act(repl, outs, Some(&mut ended), host, output)? {
            return Ok(());
        }
        editor.prompt(repl.prompt());
        let read = match read(output, &mut buffer) {
            Ok(0) => {
                finish_input(repl, outs, Some(&mut ended), host, true, output)?;
                return Ok(());
            }
            Ok(read) => read,
            Err(()) => {
                finish_input(
                    repl,
                    outs,
                    Some(&mut ended),
                    host,
                    false,
                    output,
                )?;
                return Err(());
            }
        };
        for key in keys.push(&buffer[..read]) {
            let mut event = editor.key(key);
            if let Event::Complete(before) = event {
                event = editor.complete(repl.complete(&before));
            }
            match event {
                Event::None | Event::Complete(_) => continue,
                Event::Draw => {
                    draw(output, &editor.view(), color)?;
                    continue;
                }
                Event::List(candidates) => {
                    let list = candidates.join("  ");
                    output.write(format!("\n{list}\n").as_bytes())?;
                    draw(output, &editor.view(), color)?;
                    continue;
                }
                Event::Line(mut line) => {
                    let prompt = repl.prompt();
                    let cursor = prompt.len() + line.chars().count();
                    draw(
                        output,
                        &View::new(prompt, line.clone(), cursor),
                        color,
                    )?;
                    output.write(b"\n")?;
                    line.push('\n');
                    outs.extend(repl.feed(line.as_bytes()));
                }
                Event::Interrupt => {
                    output.write(b"^C\n")?;
                    outs.extend(repl.interrupt());
                }
                Event::End => {
                    finish_input(
                        repl,
                        outs,
                        Some(&mut ended),
                        host,
                        true,
                        output,
                    )?;
                    return Ok(());
                }
            }
            if !act(repl, outs, Some(&mut ended), host, output)? {
                return Ok(());
            }
            editor.prompt(repl.prompt());
        }
    }
}

/// Redraw the line in place: to its start, the prompt and text, clear
/// the rest, then the cursor to its column, which counts text only.
fn draw(output: &mut Output, view: &View, color: bool) -> Result<(), ()> {
    // ponytail: a line wider than the terminal wraps and the redraw
    // misses the rows above; track rows when long lines matter.
    let mut bytes = format!("\r{}", view.prompt);
    if color {
        let chars: Vec<char> = view.text.chars().collect();
        let mut at = 0;
        for (range, class) in &view.classes {
            bytes.extend(&chars[at..range.start]);
            let _ = write!(bytes, "\x1b[{}m", sgr(*class));
            bytes.extend(&chars[range.clone()]);
            bytes.push_str("\x1b[0m");
            at = range.end;
        }
        bytes.extend(&chars[at..]);
    } else {
        bytes.push_str(&view.text);
    }
    bytes.push_str("\x1b[K\r");
    if view.cursor > 0 {
        let _ = write!(bytes, "\x1b[{}C", view.cursor);
    }
    output.write(bytes.as_bytes())
}

/// The SGR foreground of a token class.
const fn sgr(class: Class) -> u8 {
    match class {
        Class::Keyword => 35,
        Class::String => 32,
        Class::Number => 33,
        Class::Comment => 90,
        Class::Constructor => 36,
        Class::Operator => 34,
    }
}

/// Bytes from stdin; 0 at end of input. A read error ends the REPL.
fn read(output: &mut Output, buffer: &mut [u8]) -> Result<usize, ()> {
    platform::read(buffer).inspect_err(|()| {
        let message = format!(
            "{}: cannot read standard input\n",
            rep::INPUT_READ.label()
        );
        let _ = output.write(message.as_bytes());
    })
}

/// The options, after acting on `--cwd`.
fn arguments() -> Result<Options, String> {
    let mut args = platform::args().into_iter();
    let mut host = None;
    let mut strict = false;
    let mut budget = BUDGET;
    let mut compile_budget = COMPILE_BUDGET;
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next().ok_or_else(|| {
                format!(
                    "{}: missing value for {arg}\n{USAGE}",
                    rep::MISSING_VALUE.label()
                )
            })
        };
        match arg.as_str() {
            "--strict" => strict = true,
            "--host" => host = Some(value()?),
            "--budget" | "--compile-budget" => {
                let units = value()?;
                let number = units.parse().map_err(|error| {
                    format!(
                        "{}: {arg} needs an unsigned 64-bit integer, got `{}` ({error})\n{USAGE}",
                        rep::BUDGET.label(), visible(&units)
                    )
                })?;
                if arg == "--budget" {
                    budget = number;
                } else {
                    compile_budget = number;
                }
            }
            "--cwd" => {
                let dir = value()?;
                if !platform::chdir(&dir) {
                    let path = if dir.is_empty() { "\"\"" } else { &dir };
                    return Err(format!(
                        "{}: {}: cannot change working directory for --cwd\n",
                        visible(path),
                        rep::DIRECTORY.label()
                    ));
                }
            }
            _ => {
                return Err(format!(
                    "{}: unrecognized argument `{}`\n{USAGE}",
                    rep::OPTION.label(),
                    visible(&arg)
                ))
            }
        }
    }
    Ok(Options {
        host,
        strict,
        budget,
        compile_budget,
    })
}

/// Advance a syscall write without spinning on zero progress.
#[cfg(any(feature = "linux", test))]
fn advance_write(bytes: &mut &[u8], written: isize) -> Result<(), ()> {
    if written == -4 {
        return Ok(());
    }
    let count = usize::try_from(written).map_err(|_| ())?;
    if count == 0 || count > bytes.len() {
        return Err(());
    }
    *bytes = &bytes[count..];
    Ok(())
}

#[cfg(all(test, feature = "linux"))]
fn output_worker() {
    fn fail(_: &[u8]) -> Result<(), ()> {
        assert!(platform::saved());
        platform::write(b"RAW-READY").unwrap();
        let mut byte = [0u8; 1];
        assert_eq!(platform::read(&mut byte), Ok(1));
        Err(())
    }
    assert!(platform::terminal());
    assert!(run_unhosted(&Options::default(), &mut Output::new(fail)).is_err());
    assert!(!platform::saved());
    platform::exit(2);
}
#[cfg(all(test, feature = "std"))]
#[path = "lib_tests.rs"]
mod output_tests;
