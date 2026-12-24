//! Finding the offer of a call costs the same for each member and for each
//! number of offers.
use super::{
    test_host::{
        answered, checked, declarations, offers, request, session, Host, IO,
    },
    CheckedMachine, ExternalCall, RunError,
};
use crate::infer::catalog::CheckedDeclarations;
use crate::{
    admit::{
        offers::{Offer, Offers, Transport},
        producer::Executable,
        Limits, OfferLimits, RunBound, RunLimits,
    },
    embed::Reply,
    meter::{Locator, RunMeter},
    mir::{Callee, Terminator},
    value::Value,
};
use alloc::{format, rc::Rc, vec::Vec};

type Rows = Rc<Offers<'static, Host, Reply>>;

const fn limited(work: u64) -> RunLimits {
    RunLimits {
        work,
        nodes: 1_000_000,
        edges: 4_000_000,
        members: 65_536,
    }
}

/// The least limit on work that `attempt` accepts. A refusal must leave
/// everything as it was.
fn least<T>(mut attempt: impl FnMut(RunLimits) -> Result<T, RunError>) -> u64 {
    (0..=10_000)
        .find(|work| match attempt(limited(*work)) {
            Ok(_) => true,
            Err(RunError::LimitExceeded {
                bound: RunBound::Work,
                ..
            }) => false,
            Err(other) => panic!("{other:?}"),
        })
        .unwrap()
}

/// An offer for each host member of `module`, all of one transport.
fn all(module: &(&str, &str), transport: Transport) -> Rows {
    let checked = CheckedDeclarations::check(
        &declarations(&[*module]),
        &[],
        Limits::default(),
    )
    .unwrap();
    let rows = (0..checked.members().len())
        .filter_map(|selector| checked.declaration(selector))
        .map(|member| {
            Offer::new(member, transport, |_: &mut Host, _| {
                Reply::Value(Ok(Value::Int(1)))
            })
        })
        .collect();
    Rc::new(Offers::new(checked, rows, OfferLimits::default()).unwrap())
}

/// The least limits of `dispatch` for the first call with a proof and for
/// the second call without one, and of `dispatch_external`.
fn lookups(offers: &Rows, code: &Executable) -> [u64; 3] {
    let mut host = Host::default();
    let new = || CheckedMachine::new(Rc::clone(offers), None);
    let mut proved = new();
    proved.begin(code, RunLimits::default()).unwrap();
    request(&mut proved);

    let mut at_call = new().at_call();
    at_call.begin(code, RunLimits::default()).unwrap();
    request(&mut at_call);
    let first = at_call.dispatch(&mut host, RunLimits::default()).unwrap();
    answered(&mut at_call, first);
    request(&mut at_call);

    let mut external = new();
    external
        .begin_external(code, RunLimits::default(), |_| Err(()))
        .unwrap();
    let program = external.external_program().unwrap();
    let main = &program.bodies[program.main];
    let (declaration, node, dest) = main
        .blocks
        .iter()
        .find_map(|block| match &block.terminator {
            Terminator::Call {
                callee: Callee::Host(declaration),
                dest,
                ..
            } => Some((*declaration, *block.nodes.last().unwrap(), *dest)),
            _ => None,
        })
        .unwrap();
    let (arguments, result) = ([Value::Int(1)], &main.locals[dest].ty);
    let call =
        ExternalCall::new(declaration, node, &arguments, &[], &[], result, &[]);
    [
        least(|limits| proved.dispatch(&mut host, limits)),
        least(|limits| at_call.dispatch(&mut host, limits)),
        least(|limits| external.dispatch_external(&mut host, call, limits)),
    ]
}

#[test]
fn a_lookup_costs_the_same_for_each_member_and_number_of_offers() {
    let mut expected = None;
    for count in [10, 1000] {
        let text = (0..count)
            .map(|n| format!("pub m{n}: Integer -> Integer\n"))
            .collect::<Vec<_>>()
            .concat();
        let module = ("host", text.as_str());
        let mut source = session(&[module]);
        let codes = [0, count / 2, count - 1].map(|n| {
            let text = format!("use host\n(host.m{n} 1) + (host.m{n} 2)");
            (n, checked(&mut source, &text))
        });
        for transport in [Transport::Value, Transport::Scalar, Transport::Data]
        {
            let offers = all(&module, transport);
            for (n, code) in &codes {
                let found = lookups(&offers, code);
                assert_eq!(
                    found,
                    *expected.get_or_insert(found),
                    "{transport:?}, member {n} of {count}"
                );
            }
        }
    }
}

/// `offer` gives the offer of the selector, whatever the order of the
/// offers, for one unit of work, and for none when nothing is offered.
#[test]
fn a_selector_finds_its_own_offer() {
    for (registered, work) in
        [(&["write", "read"][..], 1), (&["read"], 1), (&[], 0)]
    {
        let offers = offers(&[("io", IO)], registered, None);
        let members = offers.checked_declarations().members();
        for selector in 0..=members.len() {
            let meter = RunMeter::new(RunLimits::default());
            let found = offers.offer(selector, &meter).unwrap();
            let offered = members.get(selector).is_some_and(|source| {
                source.member.provider
                    && registered.contains(&source.member.name.as_str())
            });
            assert_eq!(
                found.map(Offer::selector),
                offered.then_some(selector),
                "{registered:?}"
            );
            assert_eq!(meter.charges().work, work, "{registered:?}");
        }
    }
}

/// Each offer is compared with the declarations and pays one unit for each
/// offer before it, up to the one for the same member.
#[test]
fn a_second_offer_is_refused_for_the_work_of_the_offers_before_it() {
    let checked = CheckedDeclarations::check(
        &declarations(&[("io", IO)]),
        &[],
        Limits::default(),
    )
    .unwrap();
    let members: Vec<_> = (0..checked.members().len())
        .filter_map(|selector| checked.declaration(selector))
        .collect();
    let build = |rows: &[usize], work| {
        let rows = rows
            .iter()
            .map(|row| {
                Offer::new(
                    members[*row].clone(),
                    Transport::Value,
                    |_: &mut Host, _| Reply::Value(Ok(Value::Unit)),
                )
            })
            .collect();
        Offers::new(checked.clone(), rows, limited(work)).map(drop)
    };
    let limit = Err(RunError::LimitExceeded {
        bound: RunBound::Work,
        at: Locator::default(),
    });
    let refused = |row: usize| {
        Err(RunError::DuplicateOffer {
            selector: members[row].selector(),
        })
    };
    let alone = [0, 1, 2].map(|row| {
        let (mut low, mut high) = (0, 1_000_000);
        while low < high {
            let work = low + (high - low) / 2;
            if build(&[row], work).is_ok() {
                high = work;
            } else {
                low = work + 1;
            }
        }
        high
    });
    for (rows, before, result) in [
        (&[0, 1][..], 1, Ok(())),
        (&[0, 1, 2], 1 + 2, Ok(())),
        (&[0, 0], 1, refused(0)),
        (&[0, 1, 0], 1 + 1, refused(0)),
        (&[0, 1, 1], 1 + 2, refused(1)),
        (&[0, 1, 2, 1], 1 + 2 + 2, refused(1)),
    ] {
        let work = rows.iter().map(|row| alone[*row]).sum::<u64>() + before;
        assert_eq!(build(rows, work), result, "{rows:?}");
        assert_eq!(build(rows, work - 1), limit, "{rows:?}");
    }
}
