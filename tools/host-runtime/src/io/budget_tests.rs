use super::*;
use crate::buffer::Accounting;
use crate::work::Context;

const IO: [Dimension; 2] = [Dimension::NativeWrittenBytes, Dimension::Requests];

fn tight(ceiling: u64) -> Limits {
    IO.iter()
        .fold(Limits::default(), |limits, &d| limits.with(d, ceiling))
}
fn spend(budget: &Budget, host: &Host, ceiling: u64) {
    for dimension in IO {
        let mut charge = budget
            .reserve(host, &budget.caller, &[(dimension, ceiling)])
            .unwrap();
        charge.commit(dimension, ceiling);
    }
}
fn spent(budget: &Budget, host: &Host) {
    for dimension in IO {
        assert_eq!(
            budget
                .reserve(host, &budget.caller, &[(dimension, 1)])
                .err(),
            Some(Refusal::Budget(dimension))
        );
    }
}
fn local(budget: &Budget) -> Accounting {
    Ledger::accounting(&budget.caller.local)
}

#[test]
fn standalone_budget_needs_a_configured_pair() {
    assert_eq!(Host::default().budget().err(), Some(Kind::Unavailable));
    let global_only = Host::with_limits(Limits::default()).unwrap();
    assert_eq!(global_only.budget().err(), Some(Kind::Unavailable));
    let host = Host::with_io_limits(Limits::default(), tight(2)).unwrap();
    let budget = host.budget().unwrap();
    assert!(!budget.global.ptr_eq(&budget.caller.local));
}

#[test]
fn standalone_reacquisition_and_reset_share_the_books() {
    let mut host = Host::with_io_limits(Limits::default(), tight(2)).unwrap();
    let first = host.budget().unwrap();
    let second = host.budget().unwrap();
    assert!(first.global.ptr_eq(&second.global));
    assert!(Rc::ptr_eq(&first.caller, &second.caller));
    spend(&first, &host, 2);
    spent(&second, &host);
    for dimension in IO {
        assert_eq!(host.accounting().unwrap().committed(dimension), 2);
        assert_eq!(local(&second).committed(dimension), 2);
    }

    Context::default().reset(&mut host).unwrap();
    assert_eq!(
        first
            .reserve(&host, &first.caller, &[(Dimension::Requests, 0)])
            .err(),
        Some(Refusal::Session)
    );
    let after = host.budget().unwrap();
    assert!(Rc::ptr_eq(&after.caller, &first.caller));
    spent(&after, &host);
    for dimension in IO {
        assert_eq!(local(&after).committed(dimension), 2);
    }
}

#[test]
fn scope_budget_is_closed_with_its_scope_and_global_use_stays_spent() {
    let mut host = Host::with_limits(tight(3)).unwrap();
    let mut scope = host.scope(Limits::default()).unwrap();
    let budget = scope.budget().unwrap();
    assert!(budget.caller.local.ptr_eq(&scope.caller.local));
    spend(&budget, &host, 3);
    spent(&scope.budget().unwrap(), &host);
    for dimension in IO {
        assert_eq!(scope.accounting().committed(dimension), 3);
    }

    scope.close(&mut host).unwrap();
    assert_eq!(scope.budget().err(), Some(Kind::Closed));
    assert_eq!(
        budget
            .reserve(&host, &scope.caller, &[(Dimension::Requests, 0)])
            .err(),
        Some(Refusal::Closed)
    );
    // A fresh scope has a fresh Book but the same spent global Book.
    let next = host.scope(Limits::default()).unwrap();
    let fresh = next.budget().unwrap();
    assert_eq!(local(&fresh), Accounting::default());
    spent(&fresh, &host);

    Context::default().reset(&mut host).unwrap();
    assert_eq!(next.budget().err(), Some(Kind::Closed));
    assert_eq!(
        fresh
            .reserve(&host, &next.caller, &[(Dimension::Requests, 0)])
            .err(),
        Some(Refusal::Session)
    );
    let after = host.scope(Limits::default()).unwrap();
    spent(&after.budget().unwrap(), &host);
    drop(next);
    assert_eq!(
        after
            .budget()
            .unwrap()
            .reserve(&host, &after.caller, &[(Dimension::Requests, 0)])
            .map(drop),
        Ok(())
    );
}

#[test]
fn foreign_callers_and_hosts_are_refused_before_accounting() {
    let mut host =
        Host::with_io_limits(Limits::default(), Limits::default()).unwrap();
    let mut other_host = Host::with_limits(Limits::default()).unwrap();
    let a = host.scope(Limits::default()).unwrap();
    let b = host.scope(Limits::default()).unwrap();
    let other = other_host.scope(Limits::default()).unwrap();
    let standalone = host.budget().unwrap();
    let budget = a.budget().unwrap();
    let amounts = [(Dimension::Requests, 1)];
    for (h, active, refusal) in [
        (&host, &b.caller, Refusal::Association),
        (&host, &standalone.caller, Refusal::Association),
        (&host, &other.caller, Refusal::Association),
        (&other_host, &a.caller, Refusal::Issuer),
    ] {
        assert_eq!(budget.reserve(h, active, &amounts).err(), Some(refusal));
    }
    assert_eq!(
        standalone.reserve(&host, &a.caller, &amounts).err(),
        Some(Refusal::Association)
    );
    assert_eq!(host.accounting().unwrap(), Accounting::default());
    assert_eq!(other_host.accounting().unwrap(), Accounting::default());
    for scope in [&a, &b, &other] {
        assert_eq!(scope.accounting(), Accounting::default());
    }
    assert_eq!(local(&standalone), Accounting::default());
    let _ = budget.reserve(&host, &a.caller, &amounts).unwrap();
    assert_eq!(host.accounting().unwrap(), Accounting::default());
}
