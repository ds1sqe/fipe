//! `Profile::new` refuses an entry table it cannot prove, and keeps nothing.

use fipe::admission::{
    Entry, Interface, Invocation, Limits, Profile, ProfileLimits, RunError,
    Transport,
};
use fipe::{decl::Declarations, embed::Reply};
use std::{cell::Cell, rc::Rc};

/// `good` is a host provider; `twice` is written code, not a provider.
const HOST: &str =
    "pub good: Integer -> Integer\npub twice: Integer -> Integer = x => x + x";

fn interface() -> Interface {
    let mut declarations = Declarations::new();
    declarations.module("methods", HOST).unwrap();
    Interface::check(&declarations, &[], Limits::default()).unwrap()
}

fn selector(interface: &Interface, name: &str) -> usize {
    interface
        .members()
        .iter()
        .position(|source| source.member.name == name)
        .unwrap()
}

/// `Profile::new` over entries at `selectors`, each handler counting into
/// one shared cell. Returns the result, the calls and the cell's owners
/// after the call (1 means no entry was kept).
fn build(selectors: &[usize]) -> (Result<(), RunError>, usize, usize) {
    let calls = Rc::new(Cell::new(0));
    let entries = selectors
        .iter()
        .map(|&selector| {
            let calls = Rc::clone(&calls);
            Entry::new(
                selector,
                Transport::Value,
                move |&mut (), _: Invocation<'_>| {
                    calls.set(calls.get() + 1);
                    Reply::Value(Ok(fipe::value::Value::Unit))
                },
            )
        })
        .collect();
    let result = Profile::<(), Reply>::new(
        interface(),
        entries,
        ProfileLimits::default(),
    )
    .map(drop);
    (result, calls.get(), Rc::strong_count(&calls))
}

#[test]
fn profile_new_accepts_distinct_providers() {
    let interface = interface();
    let good = selector(&interface, "good");
    assert_eq!(build(&[good]), (Ok(()), 0, 1));
}

#[test]
fn profile_new_refuses_a_selector_outside_the_interface() {
    let interface = interface();
    let good = selector(&interface, "good");
    let outside = interface.members().len();
    for selectors in [&[outside][..], &[good, outside][..]] {
        assert_eq!(
            build(selectors),
            (Err(RunError::InvalidProfile { selector: outside }), 0, 1)
        );
    }
}

#[test]
fn profile_new_refuses_a_member_that_is_not_a_provider() {
    let interface = interface();
    let good = selector(&interface, "good");
    let twice = selector(&interface, "twice");
    assert!(!interface.members()[twice].member.provider);
    for selectors in [&[twice][..], &[good, twice][..]] {
        assert_eq!(
            build(selectors),
            (Err(RunError::InvalidProfile { selector: twice }), 0, 1)
        );
    }
}

#[test]
fn profile_new_refuses_a_duplicate_entry() {
    let interface = interface();
    let good = selector(&interface, "good");
    assert_eq!(
        build(&[good, good]),
        (Err(RunError::DuplicateEntry { selector: good }), 0, 1)
    );
    // Entries are checked in order: the invalid second entry is reported
    // before the third would duplicate the first.
    let outside = interface.members().len();
    assert_eq!(
        build(&[good, outside, good]),
        (Err(RunError::InvalidProfile { selector: outside }), 0, 1)
    );
}
