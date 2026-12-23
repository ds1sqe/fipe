//! What `CheckedMachine::at_call` leaves out, and what the lookup it makes at
//! a call costs. `tests/admission_at_call.rs` holds its public behaviour.
use super::{
    test_host::{
        answered, checked, declarations, drive_checked, offers, request,
        session, Host, CB, NET,
    },
    CheckedMachine, RunError,
};
use crate::infer::catalog::CheckedDeclarations;
use crate::{
    admit::{
        offers::{Offer, Offers, Transport},
        AcquireError, Charges, Executable, Limits, OfferLimits, ProducerLimits,
        RunLimits,
    },
    embed::Reply,
    value::Value,
};
use alloc::{rc::Rc, vec};

type Owner = CheckedMachine<'static, Host, Reply>;

const NETS: &[(&str, &str)] = &[("net", NET)];

fn owners(modules: &[(&str, &str)], names: &[&str]) -> [Owner; 2] {
    let new = || CheckedMachine::new(offers(modules, names, None), None);
    [new(), new().at_call()]
}

fn script(modules: &[(&str, &str)], text: &str) -> Executable {
    Executable::check_script(
        text,
        "main",
        vec![],
        &declarations(modules),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap()
}

/// What `dispatch` charges for each of the two calls of one member.
fn charges(mut owner: Owner) -> [Charges; 2] {
    let code = script(NETS, "use net\n(net.tcp 1) + (net.tcp 2)");
    let mut host = Host::default();
    owner.begin(&code, RunLimits::default()).unwrap();
    [(); 2].map(|()| {
        request(&mut owner);
        owner.peak.set(Charges::default());
        let sent = owner.dispatch(&mut host, RunLimits::default()).unwrap();
        let charged = owner.peak.get();
        answered(&mut owner, sent);
        charged
    })
}

#[test]
fn a_second_call_of_a_member_costs_what_it_costs_with_a_proof() {
    let [proved, at_call] = owners(NETS, &["tcp"]).map(charges);
    assert_eq!(proved[0], proved[1]);
    assert_eq!(at_call[1], proved[1]);
    assert!(at_call[0].work > proved[0].work, "{at_call:?}");
}

/// Later proofs read the replies that hold a function; here none follows.
#[test]
fn a_reply_is_kept_for_a_later_proof_only() {
    let modules = &[("cb", CB)];
    let kept = owners(modules, &["give"]).map(|mut owner| {
        let mut source = session(modules);
        let mut host = Host::default();
        owner
            .begin(&checked(&mut source, "n => n + 1"), RunLimits::default())
            .unwrap();
        host.callback = Some(drive_checked(&mut owner, &mut host).0.unwrap());
        let text = "use cb\n(f, n) = cb.give ()\nf n";
        owner
            .begin(&checked(&mut source, text), RunLimits::default())
            .unwrap();
        assert_eq!(drive_checked(&mut owner, &mut host).0, Ok(Value::Int(6)));
        owner.installed.as_ref().unwrap().replies.len()
    });
    assert_eq!(kept, [1, 0]);
}

/// A program over a host's data type gets the lower resource price only when
/// every offer that it can reach is known to carry data.
#[test]
fn a_run_without_a_proof_pays_the_full_resource_price() {
    let modules = &[(
        "net",
        "pub type Op\npub type resource File\npub mk: Integer -> Op",
    )];
    let checked = CheckedDeclarations::check(
        &declarations(modules),
        &[],
        Limits::default(),
    )
    .unwrap();
    let row = Offer::new(
        checked.declaration(0).unwrap(),
        Transport::Data,
        |_: &mut Host, _| Reply::Value(Ok(Value::Unit)),
    );
    let offers =
        Offers::new(checked, vec![row], OfferLimits::default()).unwrap();
    let offers = Rc::new(offers);
    let new = || CheckedMachine::new(Rc::clone(&offers), None);
    let code = script(modules, "use net\nnet.mk 1");
    let lower = [new(), new().at_call()].map(|mut owner| {
        owner.begin(&code, RunLimits::default()).unwrap();
        owner.ordinary_resources()
    });
    assert_eq!(lower, [true, false]);
}

#[test]
fn an_external_engine_needs_a_proof() {
    let [_, mut owner] = owners(NETS, &["tcp"]);
    let code = script(NETS, "use net\nnet.tcp");
    let refused = owner.begin_external(&code, RunLimits::default(), |_| {
        Err("the input was read")
    });
    assert_eq!(refused, Err(AcquireError::Refused(RunError::InvalidCall)));
    assert!(owner.installed.is_none());
}
