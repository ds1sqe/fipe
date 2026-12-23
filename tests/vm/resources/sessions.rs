//! Resource stamps, retired arguments and aliases across session changes.
use super::*;

#[test]
fn resource_session_forks_are_fresh_before_and_after_first_stamp() {
    for populated in [false, true] {
        let mut host = Declarations::new();
        host.module("csv", "pub type resource Table\npub open: Table")
            .unwrap();
        let mut original = fipe::session::Session::new(host);
        let program = session_program(&mut original, "use csv\ncsv.open");
        let mut fork = (!populated).then(|| original.clone());
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let ty = machine.pending_resource_type().unwrap();
        if populated {
            fork = Some(original.clone());
        }
        let value = ResourceDomain::new().issue(&ty, Rc::from(&b"entry"[..]));
        let fork_program = session_program(fork.as_mut().unwrap(), "csv.open");
        assert!(machine.abandon());
        assert!(matches!(machine.run(&fork_program), Outcome::Request(_)));
        assert_ne!(ty, machine.pending_resource_type().unwrap());
        assert!(matches!(
            machine.reply(&fork_program, Reply::Value(Ok(value))),
            Outcome::Done(Err(_))
        ));
    }
}
#[test]
fn resource_withdrawal_rejects_reused_ordinary_argument_slot() {
    let mut host = Declarations::new();
    host.module("csv", "pub type resource Rd<T>\npub open: () -> Rd<a>")
        .unwrap();
    let mut session = fipe::session::Session::new(host);
    let _ = session_program(
        &mut session,
        "use csv\nf: csv.Rd<()> -> csv.Rd<()> = x => x",
    );
    let mut prior = None;
    let mut prior_index = None;
    let domain = ResourceDomain::new();
    for _ in 0..2 {
        assert!(matches!(
            session.line("use tags\nx: csv.Rd<tags.Mark> = csv.open ()\nx"),
            Outcome::Request(_)
        ));
        let Outcome::Done(report) =
            session.reply(Reply::File(Some("pub type Mark {}".into())))
        else {
            panic!("checked file")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let program = check::program(report.unit.as_ref().unwrap());
        let index = program
            .tables
            .borrow()
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Mark")
            .unwrap();
        if let Some(old) = prior_index {
            assert_eq!(old, index);
        }
        prior_index = Some(index);
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let ty = machine.pending_resource_type().unwrap();
        let value = domain.issue(&ty, Rc::from(&b"same-live-entry"[..]));
        if let Some((old_ty, old_value)) = prior.take() {
            assert_ne!(old_ty, ty);
            assert!(matches!(
                machine.reply(&program, Reply::Value(Ok(old_value))),
                Outcome::Done(Err(_))
            ));
        } else {
            assert!(machine.abandon());
        }
        prior = Some((ty, value));
        assert!(session.withdraw(report.accepted.unwrap()).is_some());
    }
}

fn resource_parameters(
    program: &fipe::mir::Program,
    label: &str,
) -> (usize, Vec<usize>) {
    let tables = program.tables.borrow();
    let index = tables
        .meanings
        .iter()
        .position(|meaning| meaning.label == label)
        .unwrap();
    (index, tables.meanings[index].parameters.clone())
}
#[test]
fn resource_stable_metadata_preserves_alias_and_retires_removed_argument() {
    const SOURCE: &str = "use tags\nx: csv.Rd<tags.Mark> = csv.open ()\nx";
    let mut host = Declarations::new();
    host.module(
        "csv",
        "pub type resource Rd<T>\npub unit: Rd<()>\npub open: () -> Rd<a>",
    )
    .unwrap();
    let mut session = fipe::session::Session::new(host);
    let mut machine = Machine::new(None);
    let domain = ResourceDomain::new();
    let first = session_program(&mut session, "use csv\ncsv.unit");
    let (root, original_parameters) = resource_parameters(&first, "Rd");
    assert!(!original_parameters.is_empty());
    let original_meaning = first.tables.borrow().meanings[root].clone();
    assert!(matches!(machine.run(&first), Outcome::Request(_)));
    let original_type = machine.pending_resource_type().unwrap();
    let original =
        domain.issue(&original_type, Rc::from(&b"retained-entry"[..]));
    assert!(
        matches!(machine.reply(&first,Reply::Value(Ok(original.clone()))),Outcome::Done(Ok(value)) if value==original)
    );
    assert!(matches!(session.line(SOURCE), Outcome::Request(_)));
    let Outcome::Done(report) =
        session.reply(Reply::File(Some("pub type Mark {}".into())))
    else {
        panic!("new argument")
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let second = check::program(report.unit.as_ref().unwrap());
    let removed_index = {
        let tables = second.tables.borrow();
        assert_eq!(
            tables
                .meanings
                .iter()
                .position(|meaning| meaning.label == "Rd"),
            Some(root)
        );
        assert_eq!(
            tables.meanings[root], original_meaning,
            "a complete resource shape must keep its original metadata"
        );
        tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Mark")
            .unwrap()
    };
    assert!(matches!(machine.run(&second), Outcome::Request(_)));
    let removed_type = machine.pending_resource_type().unwrap();
    let removed =
        domain.issue(&removed_type, Rc::from(&b"removed-argument-entry"[..]));
    assert!(machine.abandon());
    let withdrawn = session.withdraw(report.accepted.unwrap()).unwrap();
    machine.withdraw(&withdrawn);
    {
        let tables = first.tables.borrow();
        assert_eq!(tables.meanings[root].parameters, original_parameters);
        assert_eq!(tables.meanings[root], original_meaning);
        assert!(!tables
            .meanings
            .iter()
            .any(|meaning| meaning.label == "Mark"));
    }
    let healthy = session_program(&mut session, "csv.unit");
    assert!(matches!(machine.run(&healthy), Outcome::Request(_)));
    assert_eq!(machine.pending_resource_type().unwrap(), original_type);
    assert!(
        matches!(machine.reply(&healthy,Reply::Value(Ok(original.clone()))),Outcome::Done(Ok(value)) if value==original)
    );
    assert!(matches!(session.line(SOURCE), Outcome::Request(_)));
    let Outcome::Done(report) =
        session.reply(Reply::File(Some("pub type Mark {}".into())))
    else {
        panic!("reused argument")
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let reused = check::program(report.unit.as_ref().unwrap());
    assert_eq!(
        reused
            .tables
            .borrow()
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Mark"),
        Some(removed_index)
    );
    assert!(matches!(machine.run(&reused), Outcome::Request(_)));
    assert_ne!(machine.pending_resource_type().unwrap(), removed_type);
    assert!(matches!(
        machine.reply(&reused, Reply::Value(Ok(removed))),
        Outcome::Done(Err(fipe::vm::Fault {
            reason: fipe::value::Reason::Host(_),
            ..
        }))
    ));
}

#[test]
fn subsequent_session_host_call_accepts_a_saved_resource_packed_as_eq() {
    let mut header = Declarations::new();
    header.module("csv", "pub type resource Table\npub open: Table\npub echo: Eq -> Eq\npub get: () -> Eq\nimpl Table: Eq { eq: Self -> (self: Self) -> Bool }").unwrap();
    let mut session = fipe::session::Session::new(header);
    let mut line = |text| {
        let Outcome::Done(report) = session.line(text) else {
            panic!("unexpected file request")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        check::program(report.unit.as_ref().unwrap())
    };
    let issuer = line("use csv\ncsv.echo csv.open");
    let consumer = line("csv.get ()");
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&issuer), Outcome::Request(_)));
    let stamp = machine.pending_resource_type().unwrap();
    let reference =
        ResourceDomain::new().issue(&stamp, Rc::from(&b"saved"[..]));
    let Outcome::Request(fipe::embed::Request::Call { arguments, .. }) =
        machine.reply(&issuer, Reply::Value(Ok(reference)))
    else {
        panic!("expected the echo call")
    };
    let saved = arguments[0].clone();
    assert!(matches!(saved, Value::Packed(_)));
    assert_eq!(
        machine.reply(&issuer, Reply::Value(Ok(saved.clone()))),
        Outcome::Done(Ok(saved.clone()))
    );
    assert!(matches!(machine.run(&consumer), Outcome::Request(_)));
    assert_eq!(
        machine.reply(&consumer, Reply::Value(Ok(saved.clone()))),
        Outcome::Done(Ok(saved))
    );
    // The reply fit's lookup of the saved pack's allocation and the look at
    // its content included.
    assert_eq!(machine.charged(), 46);
}
