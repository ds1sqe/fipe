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
                selector,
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
