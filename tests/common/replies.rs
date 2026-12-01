use fipe::{
    admission::{CheckedMachine, Executable, RunError, RunLimits},
    embed::{Outcome, Reply, Request},
    value::Value,
    vm::Machine,
};

/// From `tests/admission_failed_binding.rs`.
pub fn legacy(
    machine: &mut Machine,
    program: &fipe::mir::Program,
    calls: &mut Vec<String>,
) -> Outcome<Result<Value, fipe::vm::Fault>> {
    let mut outcome = machine.run(program);
    while let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    {
        let name = program.tables.borrow().declarations[declaration]
            .label
            .clone();
        assert_eq!(name, "good");
        calls.push(name);
        outcome =
            machine.reply(program, Reply::Value(Ok(arguments[0].clone())));
    }
    outcome
}

/// From `tests/admission_failed_binding.rs`.
pub fn checked(
    machine: &mut CheckedMachine<'_, Vec<String>, Reply>,
    code: &Executable,
    calls: &mut Vec<String>,
) -> Result<Outcome<Result<Value, fipe::vm::Fault>>, RunError> {
    let limits = RunLimits::default();
    let mut outcome = machine.run(code, limits)?;
    while let Outcome::Request(_) = outcome {
        let (call, reply) = machine.dispatch(calls, limits)?.into_parts();
        outcome = machine.reply(&call, reply, limits)?;
    }
    Ok(outcome)
}
