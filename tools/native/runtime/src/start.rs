//! Startup: the unit or envelope the executable carries is checked
//! again with `fipe`, reusing the cache entries it carries beside them,
//! the fingerprint of the program it joins compared with the one
//! recorded, and the program runs on a thread of its own,
//! whose stack (`FIPE_STACK` bytes, 256 MiB by default) holds its
//! recursion. The budget is `FIPE_BUDGET` units, unbounded when unset.
//! Without a host pipe the std host answers in the process (`host`), as
//! `fipe run` does: the whole run is admitted against its profile
//! before any handler, input read or generated code, the standard input
//! is host input when the last line takes it, and the output follows
//! the std host's sink policy and exit codes.
use crate::{
    codec::{self, Frame},
    host::Host,
    ops::{self, State},
};
use fipe::{
    admission::{AcquireError, RunError, RunLimits},
    mir::Program,
    value::Value,
};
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
        Option<&dyn fipe::admission::Store>,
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
    let store = entries
        .as_ref()
        .map(|entries| entries as &dyn fipe::admission::Store);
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
                        eprintln!("fipe: a resource-priced program cannot run over the host pipe");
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
    let spot = fipe::vm::input_spot(&program).ok();
    let mut state = State::new(program, budget, host);
    state.ordinary_resources = ordinary;
    STATE.set(Some(state));
    let result = ran(run, input, spot.as_ref(), line);
    let mut state = STATE.take().expect("the run's state");
    match &mut state.host {
        Host::Pipe { failed: true, .. } => {
            // /dev/fd/4 opens a duplicate. Only process exit closes every copy;
            // writing Done first could deadlock against a blocked reply writer.
            eprintln!("fipe: the host pipe failed; transport closed");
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
                eprintln!("fipe: {error}");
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
            if host.flush().is_err() {
                return 1;
            }
            i32::from(fipe_host::exit_code(&result, &tables))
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
fn admitted(
    machine: &mut crate::host::Machine,
    code: &fipe::admission::Executable,
    program: &Program,
    sources: &[(String, String)],
) -> Result<(Program, Option<Value>, bool), i32> {
    let read =
        machine.begin_external(code, RunLimits::default(), |descriptor| {
            fipe_host::read_input(descriptor, &mut std::io::stdin().lock())
        });
    let input = match read {
        Ok(input) => input,
        Err(AcquireError::Reader(reason)) => {
            return Err(refused(program, sources, &reason));
        }
        Err(AcquireError::Refused(RunError::InputArity { spots })) => {
            let reason = fipe::vm::InputError { spots }.to_string();
            return Err(refused(program, sources, &reason));
        }
        Err(AcquireError::Refused(error)) => {
            // `fipe run` names its entry path; the executable is the entry.
            let entry = std::env::args_os().next().unwrap_or_default();
            eprintln!(
                "the run is not admitted for {}: {}",
                std::path::Path::new(&entry).display(),
                fipe_host::admission_words(&error)
            );
            return Err(2);
        }
    };
    let admitted = machine
        .external_program()
        .expect("an admitted external run");
    // The generated code was lowered from `program`.
    if codec::fingerprint(admitted) != codec::fingerprint(program) {
        eprintln!("fipe: the admitted program is not the one this executable was built from");
        return Err(2);
    }
    Ok((admitted.clone(), input, machine.ordinary_resources()))
}

/// A run refused before any effect: a located `Host` Fault at the
/// program's last line on the error output, and exit 2.
fn refused(
    program: &Program,
    sources: &[(String, String)],
    reason: &str,
) -> i32 {
    let fault = fipe_host::refusal(program, reason);
    let tables = program.tables.borrow();
    eprintln!("{}", fipe_host::located(&fault, &tables, sources));
    2
}

/// The run on this thread's state: the generated main, then its value
/// applied to the host input when there is one. Input without the
/// shape of its spot Faults `Host` at the last line before the run,
/// as on the VM.
fn ran(
    run: fn(&mut Value) -> u32,
    input: Option<Value>,
    spot: Option<&fipe::ir::Type>,
    line: usize,
) -> Result<Value, fipe::vm::Fault> {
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
            fipe_host::refusal(program, &format!("the input is not {named}"))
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
) -> Result<Value, fipe::vm::Fault> {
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
mod tests {
    use super::*;
    use crate::codec::{NativeInput, Unit};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CALLS: AtomicUsize = AtomicUsize::new(0);

    fn generated(out: &mut Value) -> u32 {
        CALLS.fetch_add(1, Ordering::SeqCst);
        *out = Value::Int(1);
        0
    }

    fn raw_unit(source: &str, header: &str) -> Unit {
        let mut declarations = fipe::decl::Declarations::new();
        declarations.module("private", header).unwrap();
        let main = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
        let checked = fipe::check::check(
            &main,
            &declarations,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap();
        let program = fipe::compile::compile(&checked);
        Unit {
            sources: vec![
                ("main".into(), source.into()),
                ("private".into(), header.into()),
            ],
            files: vec![],
            fingerprint: codec::fingerprint(&program),
        }
    }

    #[test]
    fn resource_reconstruction_refuses_a_matching_fingerprint_before_generated_code(
    ) {
        CALLS.store(0, Ordering::SeqCst);
        let source = "use private\nprivate.get ()";
        let header = "pub type resource Table\npub get: () -> Table";
        let marked = raw_unit(source, header);
        let decoded = Unit::decode(&marked.encode()).unwrap();
        assert_eq!(decoded, marked);
        assert_eq!(decoded.fingerprint, raw_unit(source, header).fingerprint);
        // A carried program checks; the recorded fingerprint is the raw
        // program's, not the join's, so startup refuses it.
        assert!(decoded.compile_checked().is_ok());
        assert_eq!(started(&decoded.encode(), generated), 2);
        assert_eq!(CALLS.load(Ordering::SeqCst), 0);
        let ordinary = raw_unit("1", "type resource Table");
        assert_eq!(
            ordinary
                .compile_checked()
                .unwrap()
                .with_native_transport(codec::fingerprint),
            Ok(ordinary.fingerprint)
        );
        assert_eq!(started(&ordinary.encode(), generated), 0);
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    }
}

#[cfg(test)]
mod input_work_tests {
    use super::*;
    use crate::codec::Unit;
    use std::{
        rc::Rc,
        sync::atomic::{AtomicBool, Ordering},
    };
    static ENTERED: AtomicBool = AtomicBool::new(false);
    fn body_must_not_start(_out: &mut Value) -> u32 {
        ENTERED.store(true, Ordering::SeqCst);
        0
    }

    #[test]
    fn data_scan_budget_fails_before_main_entry_or_line_effects() {
        let (_, program) = Unit::new(
            "use plain\nf: plain.Opaque -> Integer = _ => 7\nf",
            vec![("plain".into(), "pub type Opaque".into())],
            vec![],
        )
        .unwrap();
        let line = program.bodies[program.main].node;
        let spot = fipe::vm::input_spot(&program).unwrap();
        let input = Value::Tuple(Rc::new(vec![Value::Int(7), Value::Int(8)]));
        // The carrier scan's 5 units, then the fit's lookup of the pair
        // and `host_built`'s visit of it.
        for allowance in [0, 4, 6] {
            ENTERED.store(false, Ordering::SeqCst);
            STATE.set(Some(State::new(
                program.clone(),
                Some(allowance),
                Host::open(fipe_host::SourceProfile::Legacy, None).unwrap(),
            )));
            let result = ran(
                body_must_not_start,
                Some(input.clone()),
                Some(&spot),
                line,
            );
            let state = STATE.take().unwrap();
            assert!(matches!(
                result,
                Err(fipe::vm::Fault {
                    reason: fipe::value::Reason::Budget,
                    ..
                })
            ));
            assert!(!ENTERED.load(Ordering::SeqCst));
            assert_eq!(state.charged, allowance);
            assert!(state.lines.is_empty());
        }
        STATE.set(Some(State::new(
            program,
            Some(7),
            Host::open(fipe_host::SourceProfile::Legacy, None).unwrap(),
        )));
        let admitted = ops::misfit(&input, &spot);
        let state = STATE.take().unwrap();
        assert_eq!(admitted, Ok(None));
        assert_eq!(state.charged, 7);
    }
}

#[cfg(test)]
mod envelope_tests {
    use super::*;
    use crate::codec::Envelope;
    use fipe_host::SourceProfile;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CALLS: AtomicUsize = AtomicUsize::new(0);

    fn generated(out: &mut Value) -> u32 {
        CALLS.fetch_add(1, Ordering::SeqCst);
        *out = Value::Int(1);
        0
    }

    #[test]
    fn every_envelope_tamper_is_refused_before_generated_code() {
        let main = "use std.path\nuse helper\n\
            path.parse helper.text | { Ok p => path.components p, Err _ => [] }";
        let files = vec![("helper".into(), "pub text = \"a/b\"".into())];
        let (envelope, _) =
            Envelope::new_checked(SourceProfile::None, main, files).unwrap();
        let bytes = envelope.encode();
        assert_eq!(Envelope::decode(&bytes).as_ref(), Ok(&envelope));
        // One byte of a doc comment: the program is the same, the seal is not.
        let mut comment = envelope.clone();
        let (_, text, _) = comment
            .prepared
            .iter_mut()
            .find(|(name, _, _)| name == "std.path")
            .unwrap();
        let at = text.find("## ").unwrap() + 3;
        text.replace_range(at..=at, "Q");
        let mut version = bytes.clone();
        version[8] = 2;
        let trailing = [&bytes[..], &[0]].concat();
        let mut redirected = envelope.clone();
        redirected.bindings.push((
            "std.path".into(),
            "helper".into(),
            "helper".into(),
        ));
        let mut fingerprint = envelope.clone();
        fingerprint.fingerprint ^= 1;
        let mut file = envelope;
        file.files[0].1 = "pub text = \"a/c\"".into();
        CALLS.store(0, Ordering::SeqCst);
        for tampered in [
            comment.encode(),
            version,
            trailing,
            redirected.encode(),
            fingerprint.encode(),
            file.encode(),
        ] {
            assert_eq!(started(&tampered, generated), 2);
        }
        assert_eq!(CALLS.load(Ordering::SeqCst), 0);
        assert_eq!(started(&bytes, generated), 0);
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    use crate::codec::Unit;
    use fipe::{
        embed::Request,
        mir::{Callee, Terminator},
    };
    use fipe_host::SourceProfile;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CALLS: AtomicUsize = AtomicUsize::new(0);

    fn generated(out: &mut Value) -> u32 {
        CALLS.fetch_add(1, Ordering::SeqCst);
        *out = Value::Int(1);
        0
    }

    fn std_sources() -> Vec<(String, String)> {
        fipe_host::sources()
            .iter()
            .map(|(name, text)| (String::from(*name), String::from(*text)))
            .collect()
    }

    #[test]
    fn a_refused_run_or_program_starts_no_generated_code() {
        CALLS.store(0, Ordering::SeqCst);
        // A member the std host does not implement: the gate refuses it.
        let mut host = std_sources();
        host.push(("private".into(), "pub get: () -> Integer".into()));
        let (unit, _) =
            Unit::new_checked("use private\nprivate.get ()", host, vec![])
                .unwrap();
        let bytes = unit.encode();
        let rebuilt = codec::rebuild(&bytes).unwrap();
        let Host::Std(_, mut machine) =
            Host::std(SourceProfile::Legacy, None).unwrap()
        else {
            panic!("the std host");
        };
        let refused =
            machine.begin_external(&rebuilt.code, RunLimits::default(), |_| {
                Err::<Value, ()>(())
            });
        assert!(matches!(
            refused,
            Err(AcquireError::Refused(RunError::MissingMember { .. }))
        ));
        assert_eq!(started_on(&unit.encode(), generated, Host::std), 2);
        // The fingerprint of another program.
        let (mut unit, _) = Unit::new_checked(
            "f: Integer -> Integer = n => n + 1\nf 2",
            std_sources(),
            vec![],
        )
        .unwrap();
        let intact = unit.encode();
        unit.fingerprint ^= 1;
        assert_eq!(started_on(&unit.encode(), generated, Host::std), 2);
        assert_eq!(CALLS.load(Ordering::SeqCst), 0);
        assert_eq!(started_on(&intact, generated, Host::std), 0);
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_forged_call_reaches_no_handler() {
        let (unit, _) = Unit::new_checked(
            "use time_effects\ntime_effects.wall_now ()",
            std_sources(),
            vec![],
        )
        .unwrap();
        let bytes = unit.encode();
        let rebuilt = codec::rebuild(&bytes).unwrap();
        let mut host = Host::std(SourceProfile::Legacy, None).unwrap();
        let Host::Std(_, machine) = &mut host else {
            panic!("the std host");
        };
        machine
            .begin_external(&rebuilt.code, RunLimits::default(), |_| {
                Err::<Value, ()>(())
            })
            .unwrap();
        let program = machine.external_program().unwrap().clone();
        // The call terminator the generated code reaches, as `ops::call`
        // names it.
        let (declaration, node, result) = program
            .bodies
            .iter()
            .flat_map(|body| body.blocks.iter().map(move |block| (body, block)))
            .find_map(|(body, block)| match &block.terminator {
                Terminator::Call {
                    callee: Callee::Host(declaration),
                    dest,
                    ..
                } => Some((
                    *declaration,
                    block.nodes[block.statements.len()],
                    body.locals[*dest].ty.clone(),
                )),
                _ => None,
            })
            .unwrap();
        let tables = program.tables.borrow();
        let call = |declaration| Request::Call {
            declaration,
            arguments: vec![Value::Unit],
            environment: Vec::new(),
        };
        let forged = [
            (declaration, node + 1),
            (declaration, usize::MAX),
            (declaration + 1, node),
            (usize::MAX, node),
        ];
        let refused = |reply: &Result<Result<Value, String>, _>| {
            matches!(reply, Ok(Err(reason))
                if reason == "the run cannot continue: InvalidCall")
        };
        for (declaration, node) in forged {
            let reply = host.call(
                &call(declaration),
                (node, &result, &[]),
                &[],
                &tables,
            );
            assert!(refused(&reply), "{declaration} at {node}");
        }
        // The real pair with a result type other than the site's: the
        // handler would issue, and a projection price, what the engine
        // chose.
        let forged_results = [
            fipe::ir::Type::Unit,
            fipe::ir::Type::Tuple(vec![result.clone(), result.clone()]),
        ];
        for forged in &forged_results {
            let reply = host.call(
                &call(declaration),
                (node, forged, &[]),
                &[],
                &tables,
            );
            assert!(refused(&reply), "{forged:?}");
        }
        let reply =
            host.call(&call(declaration), (node, &result, &[]), &[], &tables);
        assert!(matches!(reply, Ok(Ok(_))));
    }
}

#[cfg(test)]
mod embedded_tests {
    use super::*;
    use crate::codec::Unit;
    use fipe_host::SourceProfile;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CALLS: AtomicUsize = AtomicUsize::new(0);

    fn generated(out: &mut Value) -> u32 {
        CALLS.fetch_add(1, Ordering::SeqCst);
        *out = Value::Int(1);
        0
    }

    /// The std host binds its interface from the entries too, and an
    /// entry that misses starts cold, with the same result.
    #[test]
    fn an_embedded_start_runs_as_a_cold_one() {
        let recorded = codec::Recorded::default();
        let (unit, _) = Unit::new_cached(
            "use time_effects\ntime_effects.wall_now ()",
            fipe_host::sources()
                .iter()
                .map(|(name, text)| (String::from(*name), String::from(*text)))
                .collect(),
            vec![],
            &recorded,
        )
        .unwrap();
        let bytes =
            codec::embedded(&unit.encode(), SourceProfile::Legacy, recorded);
        let mut flipped = bytes.clone();
        let last = flipped.len() - 1;
        // The last byte is inside the last entry's payload.
        flipped[last] ^= 0x40;
        CALLS.store(0, Ordering::SeqCst);
        for start in [&bytes, &flipped, &unit.encode()] {
            assert_eq!(started_on(start, generated, Host::std), 0);
        }
        assert_eq!(CALLS.load(Ordering::SeqCst), 3);
    }
}
