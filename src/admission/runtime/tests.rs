//! Custom Host harness and checked entry tests.
use super::test_host::{declarations, drive, profile, Host, IO};
use crate::{
    admission::{
        producer::{CheckedSession, Executable},
        Limits, ProducerLimits,
    },
    embed::Outcome,
    value::Value,
    vm::{Machine, Stop},
};

fn session(modules: &[(&str, &str)]) -> CheckedSession {
    CheckedSession::new(
        declarations(modules),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}
fn checked(source: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.executable().unwrap().clone()
}

#[test]
fn custom_host_issues_genuine_resource_and_counts_effects() {
    let mut source = session(&[("io", IO)]);
    let code =
        checked(&mut source, "use io\n(io.write 7, io.read (), io.open ())");
    let profile = profile(&[("io", IO)], &["read", "write", "open"], None);
    let mut host = Host::default();
    let mut machine = Machine::new(None);
    machine.begin(&code.0.program);
    let request = loop {
        match machine.next_stop() {
            Stop::Request(request) => break request,
            Stop::Done(result) => panic!("the run asks the Host: {result:?}"),
            _ => (),
        }
    };
    assert_eq!(
        (host.writes, host.reads, host.file.len(), host.issued.len()),
        (0, 0, 0, 0),
        "profile construction and reaching a request run no handler"
    );
    let reply =
        super::test_host::dispatch(&profile, &mut host, &machine, &request);
    assert_eq!((host.writes, host.file.as_slice()), (1, &[7][..]));
    machine.answer(reply);
    let (result, _) = drive(&mut machine, &profile, &mut host);
    assert_eq!((host.writes, host.reads, host.issued.len()), (1, 1, 1));
    let Ok(Value::Tuple(parts)) = result else {
        panic!("custom Host run completes: {result:?}")
    };
    assert_eq!(parts[0], Value::Unit);
    assert_eq!(parts[1], Value::Int(1));
    assert_eq!(parts[2], host.issued[0], "the issued resource round-trips");
    let Value::Resource(issued) = &parts[2] else {
        panic!("a genuine resource")
    };
    let registered = crate::value::resource::ResourceType::registered(
        &code.0.program.tables.borrow(),
        "io",
        "File",
    )
    .unwrap();
    assert_eq!(
        issued.resource_type(),
        &registered,
        "issued from the original pending witness"
    );
}
