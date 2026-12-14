//! The guarded runtime through public paths only, as an embedder sees it.

use fipe::admit::{
    CallId, CheckedDeclarations, CheckedMachine, CheckedSession, Dispatched,
    Entry, Executable, Invocation, Limits, ProducerLimits, Profile,
    ProfileLimits, RunError, RunLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
    vm::Stop,
};
use std::rc::Rc;

struct Counter {
    reads: i64,
}

fn header() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module("io", "pub read: () -> Integer\npub write: Integer -> ()")
        .unwrap();
    declarations
}

fn profile(names: &[&str]) -> Rc<Profile<'static, Counter, Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let entries = names
        .iter()
        .map(|name| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|source| source.member.name == *name)
                .unwrap();
            Entry::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Scalar,
                |host: &mut Counter, call: Invocation<'_>| {
                    assert!(call.arguments().len() <= 1);
                    host.reads += 1;
                    Reply::Value(Ok(Value::Int(host.reads)))
                },
            )
        })
        .collect();
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    )
}

fn compile(session: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(report) = session.line(text) else {
        panic!("no file modules are used")
    };
    report.unwrap().into_executable().expect("the line checks")
}

#[test]
fn guarded_run_through_public_paths() {
    let mut session = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let reads = compile(&mut session, "use io\n(io.read ()) + 1");
    let writes = compile(&mut session, "use io\nio.write 3");
    let limits = RunLimits::default();
    let mut host = Counter { reads: 0 };
    let mut machine = CheckedMachine::new(profile(&["read"]), None);

    machine.begin(&reads, limits).unwrap();
    let Stop::Request(request) = (loop {
        match machine.next_stop(limits).unwrap() {
            Stop::Before(_) | Stop::After(..) => {}
            stop => break stop,
        }
    }) else {
        panic!("the run asks for io.read")
    };
    let dispatched: Dispatched<Reply> =
        machine.dispatch(&mut host, limits).unwrap();
    let (call, reply): (CallId, Reply) = dispatched.into_parts();
    assert_eq!(host.reads, 1);

    // Refused before any effect while the call is owed: nothing implements
    // `write`. The owed call and its request survive untouched.
    assert!(matches!(
        machine.begin(&writes, limits),
        Err(RunError::MissingMember { .. })
    ));
    assert!(matches!(
        machine.next_stop(limits),
        Ok(Stop::Request(again)) if again == request
    ));
    assert_eq!(
        machine.dispatch(&mut host, limits).err(),
        Some(RunError::AlreadyDispatched)
    );
    // A reply that does not fit the owed Integer is refused and can be retried.
    assert_eq!(
        machine
            .reply(&call, Reply::Value(Ok(Value::Unit)), limits)
            .err(),
        Some(RunError::InvalidReply)
    );

    let outcome = machine.reply(&call, reply, limits).unwrap();
    assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(2)))));
    assert_eq!(host.reads, 1);
    assert_eq!(
        machine
            .reply(&call, Reply::Value(Ok(Value::Int(1))), limits)
            .err(),
        Some(RunError::InvalidCall)
    );
}

/// A two-file `home` script whose last line takes stdin: the reader runs
/// once, after the gate, and the real counting host serves the run.
#[test]
fn home_script_with_stdin_through_run_with_input_from() {
    use fipe::admit::{AcquireError, InputDescriptor};
    use std::io::Read;

    let report = Executable::check_script(
        "use io\nuse self.util\ngo: String -> Integer = s => util.twice (io.read ())\ngo",
        "app",
        vec![(
            "app.util".into(),
            "pub twice: Integer -> Integer = n => n + n".into(),
        )],
        &header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.into_executable().unwrap();
    let limits = RunLimits::default();
    let mut host = Counter { reads: 0 };
    let mut machine = CheckedMachine::new(profile(&["read"]), None);
    let mut stdin = std::io::Cursor::new(b"standard input".to_vec());
    let mut reads = 0;
    let outcome = machine
        .run_with_input_from(&code, limits, |descriptor| {
            reads += 1;
            if descriptor != InputDescriptor::Text {
                return Err(String::from("the spot takes no text"));
            }
            let mut text = String::new();
            stdin
                .read_to_string(&mut text)
                .map_err(|error| error.to_string())?;
            Ok(Value::text(&text))
        })
        .unwrap();
    assert_eq!((reads, stdin.position()), (1, 14), "read once, all of it");
    let Outcome::Request(_) = outcome else {
        panic!("the run asks for io.read")
    };
    let (call, reply) =
        machine.dispatch(&mut host, limits).unwrap().into_parts();
    let outcome = machine.reply(&call, reply, limits).unwrap();
    assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(2)))));
    assert_eq!(host.reads, 1);

    // Nothing implements `write`: refused before the reader runs.
    let report = Executable::check_script(
        "use io\ngo: String -> () = s => io.write 1\ngo",
        "app",
        Vec::new(),
        &header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let code = report.into_executable().unwrap();
    let refused =
        machine.run_with_input_from(&code, limits, |_| -> Result<Value, ()> {
            panic!("the gate refuses before any read")
        });
    assert!(matches!(
        refused,
        Err(AcquireError::Refused(RunError::MissingMember { .. }))
    ));
    assert_eq!(host.reads, 1);
}

/// An external engine (here a plain `vm::Machine`) runs the program
/// `begin_external` admitted, which is the one `Executable::for_native`
/// emits, and hands each Host call to `dispatch_external`.
#[test]
fn external_engine_through_public_paths() {
    use fipe::admit::ExternalCall;
    use fipe::{embed::Request, mir::Terminator, vm::Frame, vm::Machine};

    let report = Executable::check_script(
        "use io\ndouble: Integer -> Integer = n => n + n\ngo: String -> Integer = s => double (io.read ())\ngo",
        "",
        Vec::new(),
        &header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let code = report.into_executable().unwrap();
    let limits = RunLimits::default();
    let debug = |program: &fipe::mir::Program| format!("{:?}", program.bodies);
    let emitted = code.for_native(&[], debug).unwrap();
    let mut host = Counter { reads: 0 };
    let mut owner = CheckedMachine::new(profile(&["read"]), None);
    let input = owner
        .begin_external(&code, limits, |_| Ok::<_, ()>(Value::text("in")))
        .unwrap()
        .expect("the last line takes input");
    let program = owner.external_program().unwrap();
    assert_eq!(debug(program), emitted, "body for body");
    let mut machine = Machine::new(None);
    let mut outcome = machine.run_with_input(program, input).unwrap();
    while let Outcome::Request(Request::Call {
        declaration,
        arguments,
        environment,
    }) = outcome
    {
        let Some(Frame::Body(frame)) = machine.frames().last() else {
            panic!("a Host call waits in a body frame")
        };
        let body = &program.bodies[frame.body];
        let block = &body.blocks[frame.block];
        let Terminator::Call { dest, .. } = &block.terminator else {
            panic!("the frame waits at a call")
        };
        let node = *block.nodes.last().unwrap();
        let result = body.locals[*dest].ty.clone();
        let call = |node| {
            ExternalCall::new(
                declaration,
                node,
                &arguments,
                &environment,
                &[],
                &result,
                &[],
            )
        };
        assert_eq!(
            owner
                .dispatch_external(&mut host, call(node + 1), limits)
                .err(),
            Some(RunError::InvalidCall),
            "not that declaration's call node"
        );
        assert_eq!(host.reads, 0);
        let reply = owner.dispatch_external(&mut host, call(node), limits);
        outcome = machine.reply(program, reply.unwrap());
    }
    assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(2)))));
    assert_eq!(host.reads, 1);
}
