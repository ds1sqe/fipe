use super::*;
use crate::{
    embed::{Outcome, Reply},
    vm::Stop,
};

#[test]
fn answering_a_host_fault_ends_the_fact_lifetime_before_the_terminal_stop() {
    use super::test_host::{declarations, offers, Host, IO};
    let modules = &[("io", IO)];
    let code = Executable::check_script(
        "use io\nio.read ()",
        "program",
        Vec::new(),
        &declarations(modules),
        crate::check::Options::default(),
        super::super::Limits::default(),
        super::super::ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap();
    let mut owner = CheckedMachine::new(offers(modules, &["read"], None), None);
    let limits = super::super::RunLimits::default();
    assert!(matches!(
        owner.run(&code, limits).unwrap(),
        Outcome::Request(_)
    ));
    let mut host = Host::default();
    let (call, _) = owner.dispatch(&mut host, limits).unwrap().into_parts();
    assert!(owner.installed.as_ref().unwrap().facts.is_some());
    owner
        .answer(&call, Reply::Value(Err("host fault".into())), limits)
        .unwrap();
    assert!(crate::admit::machine::idle(&owner.machine));
    assert!(owner.installed.as_ref().unwrap().facts.is_none());
    // Only a terminal result is queued; there is no remaining Host graph.
    owner
        .replace_offers(offers(modules, &[], None), limits)
        .unwrap();
    assert!(matches!(
        owner.next_stop(limits).unwrap(),
        Stop::Done(Err(_))
    ));
    assert_eq!(host.reads, 1);
}

#[test]
fn terminal_stops_and_abandon_drop_the_runs_facts() {
    let code = Executable::check_script(
        "1 + 1",
        "program",
        Vec::new(),
        &crate::decl::Declarations::new(),
        crate::check::Options::default(),
        super::super::Limits::default(),
        super::super::ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap();
    let limits = super::super::RunLimits::default();
    for fuel in [None, Some(0)] {
        let mut owner =
            CheckedMachine::new(super::test_host::offers(&[], &[], None), fuel);
        owner.begin(&code, limits).unwrap();
        assert!(owner.installed.as_ref().unwrap().facts.is_some());
        let result = loop {
            if let Stop::Done(result) = owner.next_stop(limits).unwrap() {
                break result;
            }
            assert!(owner.installed.as_ref().unwrap().facts.is_some());
        };
        assert_eq!(result.is_err(), fuel == Some(0));
        assert!(owner.installed.as_ref().unwrap().facts.is_none());
        owner.begin(&code, limits).unwrap();
        assert!(owner.installed.as_ref().unwrap().facts.is_some());
        assert!(owner.abandon());
        assert!(owner.installed.as_ref().unwrap().facts.is_none());
    }
}
