//! The guarded runtime through public paths only, as an embedder sees it.

use fipe::admission::{
    CallId, CheckedMachine, CheckedSession, Dispatched, Entry, Executable,
    Interface, Invocation, Limits, ProducerLimits, Profile, ProfileLimits,
    RunError, RunLimits, Transport,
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
    let interface =
        Interface::check(&header(), &[], Limits::default()).unwrap();
    let entries = names
        .iter()
        .map(|name| {
            let selector = interface
                .members()
                .iter()
                .position(|source| source.member.name == *name)
                .unwrap();
            Entry::new(
                interface.provider(selector).unwrap(),
                Transport::Scalar,
                |host: &mut Counter, call: Invocation<'_>| {
                    assert!(call.arguments().len() <= 1);
                    host.reads += 1;
                    Reply::Value(Ok(Value::Int(host.reads)))
                },
            )
        })
        .collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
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
    use fipe::admission::{AcquireError, InputDescriptor};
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
