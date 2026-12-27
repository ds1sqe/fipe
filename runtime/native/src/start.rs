//! Startup checks the unit or envelope using `fipe-admit` and the
//! executable's cache entries. Rebuilding checks the stored fingerprint.
//! After admission the runtime compares the admitted and rebuilt program
//! fingerprints. The program runs on a thread of its own, whose stack
//! (`FIPE_STACK` bytes, 256 MiB by default) holds its
//! recursion. The budget is `FIPE_BUDGET` units, unbounded when unset.
//! Without a host pipe the std host answers in the process (`host`), as
//! in `fipe run`. Admission checks the whole run against the host's offers
//! before any handler, input read or generated code runs. Standard input
//! supplies the last line when it takes input. Output and exit codes follow
//! the std host's sink policy.
use crate::{
    host::Host,
    ops::{self, State},
};
use fipe_admit::admit::{self, AcquireError, RunLimits};
use fipe_base::error::nat;
use fipe_hir::hir;
use fipe_host_runner::{exit_code, read_for_run, refusal, Refusal};
use fipe_mir::mir::Program;
use fipe_native::codec::{self, Frame};
use fipe_value::value::Value;
use fipe_vm::vm;
use std::{cell::RefCell, thread};

const STACK: usize = 256 << 20;

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// The state of the run on this thread.
///
/// # Panics
///
/// Outside a run, a defect of the generated code.
pub fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(|state| f(state.as_mut().expect("a run")))
}

/// Install private test state without holding a borrow through runtime operations.
#[cfg(test)]
pub fn test_with_state<R>(state: State, run: impl FnOnce() -> R) -> (R, State) {
    struct Reset(Option<State>);
    impl Drop for Reset {
        fn drop(&mut self) {
            drop(STATE.replace(self.0.take()));
        }
    }
    let reset = Reset(STATE.replace(Some(state)));
    let result = run();
    let state = STATE.take().expect("the test run's state");
    drop(reset);
    (result, state)
}

/// Run the program: `run` calls the generated main with the slot of
/// its result and returns its status. The exit code: 0 when the run
/// ended with a value, 1 when it Faulted, 2 when it could not start.
/// An empty unit is an object with no Fipe source: `run` alone.
pub fn main(unit: &'static [u8], run: fn(&mut Value) -> u32) -> i32 {
    if unit.is_empty() {
        return i32::from(run(&mut Value::Unit) != 0);
    }
    let stack = std::env::var("FIPE_STACK")
        .ok()
        .and_then(|bytes| bytes.parse().ok())
        .unwrap_or(STACK);
    let thread = thread::Builder::new()
        .stack_size(stack)
        .spawn(move || started(unit, run));
    match thread.map(thread::JoinHandle::join) {
        Ok(Ok(code)) => code,
        _ => 2,
    }
}

fn started(unit: &[u8], run: fn(&mut Value) -> u32) -> i32 {
    started_on(unit, run, Host::open)
}

/// Start the run on the host `open` gives for the program's profile.
fn started_on(
    unit: &[u8],
    run: fn(&mut Value) -> u32,
    open: fn(
        fipe_host::SourceProfile,
        Option<&dyn admit::Store>,
    ) -> Result<Host, String>,
) -> i32 {
    let codec::Rebuilt {
        code,
        program,
        profile,
        sources,
        entries,
    } = match codec::rebuild(unit) {
        Ok(rebuilt) => rebuilt,
        Err(error) => {
            eprintln!("fipe: {error}");
            return 2;
        }
    };
    let budget = std::env::var("FIPE_BUDGET")
        .ok()
        .and_then(|units| units.parse().ok());
    let store = entries.as_ref().map(|entries| entries as &dyn admit::Store);
    let mut host = match open(profile, store) {
        Ok(host) => host,
        Err(error) => {
            eprintln!("fipe: {error}");
            return 2;
        }
    };
    let (program, input, ordinary) = match &mut host {
        // The pipe runs the same program unadmitted, and its peer may
        // not price resources as a carried program does.
        Host::Pipe { .. } => {
            if program.tables.borrow().has_resources {
                match codec::carried_bytes(unit) {
                    Ok(false) => {}
                    Ok(true) => {
                        eprintln!(
                            "fipe: {}: a resource-priced program cannot run over the host pipe",
                            nat::PIPE_RESOURCES.label()
                        );
                        return 2;
                    }
                    Err(error) => {
                        eprintln!("fipe: {error}");
                        return 2;
                    }
                }
            }
            (program, None, true)
        }
        // The whole run is admitted, and its input read inside the gate,
        // before any handler or generated code, so a refusal leaves no
        // effect.
        Host::Std(_, machine) => {
            match admitted(machine, &code, &program, &sources) {
                Ok(admitted) => admitted,
                Err(code) => return code,
            }
        }
    };
    let line = program.bodies[program.main].node;
    let spot = vm::input_spot(&program).ok();
    let mut state = State::new(program, budget, host);
    state.ordinary_resources = ordinary;
    STATE.set(Some(state));
    let result = ran(run, input, spot.as_ref(), line);
    let mut state = STATE.take().expect("the run's state");
    match &mut state.host {
        Host::Pipe {
            failed: Some(error),
            ..
        } => {
            // /dev/fd/4 opens a duplicate. Only process exit closes every copy;
            // writing Done first could deadlock against a blocked reply writer.
            eprintln!("fipe: {}", error.diagnostic());
            2
        }
        Host::Pipe { .. } => {
            let code = i32::from(result.is_err());
            let done = Frame::Done {
                result,
                lines: std::mem::take(&mut state.lines),
                charged: state.charged,
            };
            if let Err(error) = state.host.send(&done) {
                eprintln!("fipe: {}", error.diagnostic());
                return 2;
            }
            code
        }
        Host::Std(host, _) => {
            let tables = state.program.tables.borrow();
            host.sink.lines(&state.lines, &tables);
            match &result {
                Err(fault) => host.sink.fault(fault, &tables, &sources),
                Ok(value) => host.sink.ending(value, &state.lines, &tables),
            }
            let written = host.flush();
            let code = i32::from(exit_code(&result, &tables));
            if let Ok(value) = result {
                value.release();
            }
            if written.is_err() {
                1
            } else {
                code
            }
        }
    }
}

/// Start `unit` on the std host, never the pipe: cargo can hand a test
/// process the pipe's descriptors.
#[cfg(test)]
pub fn test_started(unit: &[u8], run: fn(&mut Value) -> u32) -> i32 {
    started_on(unit, run, Host::std)
}

/// Admit the run on the std host's machine, reading its input inside
/// the gate: the admitted program, the input and the pricing; or the
/// exit code of a refusal, written before any effect.
#[deny(clippy::wildcard_enum_match_arm)]
fn admitted(
    machine: &mut crate::host::Machine,
    code: &admit::Executable,
    program: &Program,
    sources: &[(String, String)],
) -> Result<(Program, Option<Value>, bool), i32> {
    let read =
        machine.begin_external(code, RunLimits::default(), |descriptor| {
            read_for_run(descriptor, &mut std::io::stdin().lock())
        });
    let input = match read {
        Ok(input) => input,
        Err(AcquireError::Reader(reason)) => {
            return Err(refused(program, sources, &reason));
        }
        Err(AcquireError::Refused(error)) => {
            // `fipe run` names its entry path; the executable is the entry.
            let entry = std::env::args_os().next().unwrap_or_default();
            eprintln!(
                "the run is not admitted for {}: {}",
                nat::visible(&entry.to_string_lossy()),
                error.diagnostic()
            );
            return Err(2);
        }
    };
    let admitted = machine
        .external_program()
        .expect("an admitted external run");
    if codec::fingerprint(admitted) != codec::fingerprint(program) {
        eprintln!(
            "fipe: {}: the admitted and rebuilt program fingerprints differ",
            nat::FINGERPRINT.label()
        );
        return Err(2);
    }
    Ok((admitted.clone(), input, machine.ordinary_resources()))
}

/// A run refused before any effect: a located `Host` Fault at the
/// program's last line on the error output, and exit 2.
fn refused(
    program: &Program,
    sources: &[(String, String)],
    reason: &Refusal,
) -> i32 {
    let fault = refusal(program, &reason.to_string());
    let tables = program.tables.borrow();
    eprintln!(
        "{}",
        fipe_host::located_refusal(&fault, &tables, sources, reason.entry())
    );
    2
}

/// The run on this thread's state: the generated main, then its value
/// applied to the host input when there is one. Input without the
/// shape of its spot Faults `Host` at the last line before the run,
/// as on the VM.
fn ran(
    run: fn(&mut Value) -> u32,
    input: Option<Value>,
    spot: Option<&hir::Type>,
    line: usize,
) -> Result<Value, vm::Fault> {
    let misfit = input
        .as_ref()
        .zip(spot)
        .map(|(value, spot)| ops::misfit(value, spot))
        .transpose()
        .map_err(|reason| {
            STATE.with_borrow(|state| {
                let state = state.as_ref().expect("the run's state");
                ops::fault(&state.program, line, reason)
            })
        })?
        .flatten();
    if let Some(named) = misfit {
        return Err(STATE.with_borrow(|state| {
            let program = &state.as_ref().expect("the run's state").program;
            refusal(program, &format!("the input is not {named}"))
        }));
    }
    let mut out = Value::Unit;
    if run(&mut out) != 0 {
        return Err(STATE.with_borrow_mut(|state| {
            let state = state.as_mut().expect("the run's state");
            state.fault.take().expect("a Fault for status 1")
        }));
    }
    match input {
        Some(input) => applied(&out, input, line),
        None => Ok(out),
    }
}

/// The main's function value applied to the host input: its result
/// takes the function's place as the last line's value, as on the VM.
fn applied(
    function: &Value,
    input: Value,
    line: usize,
) -> Result<Value, vm::Fault> {
    STATE.with_borrow_mut(|state| {
        let state = state.as_mut().expect("the run's state");
        if state.lines.last().is_some_and(|(node, _)| *node == line) {
            state.lines.pop();
        }
    });
    let result = ops::apply(function, input, line);
    STATE.with_borrow_mut(|state| {
        let state = state.as_mut().expect("the run's state");
        match result {
            Ok(value) => {
                state.lines.push((line, value.clone()));
                Ok(value)
            }
            Err(ops::Faulted) => {
                Err(state.fault.take().expect("a Fault for status 1"))
            }
        }
    })
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "start_input_work_tests.rs"]
mod input_work_tests;

#[cfg(test)]
#[path = "start_envelope_tests.rs"]
mod envelope_tests;

#[cfg(test)]
#[path = "start_admission_tests.rs"]
mod admission_tests;

#[cfg(test)]
#[path = "start_embedded_tests.rs"]
mod embedded_tests;
