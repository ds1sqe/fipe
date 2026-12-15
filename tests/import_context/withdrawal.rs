//! Session context after withdrawal, queries and replacement.

use super::*;

#[test]
fn withdrawn_failed_query_and_replaced_sessions_keep_coherent_contexts() {
    let first = fixture();
    let mut session = Session::with_prepared(first);
    line(&mut session, "use std.env");
    let Outcome::Done(failed) = session.line("bad = missing") else {
        panic!("unexpected request");
    };
    assert!(!failed.diagnostics.is_empty());
    let accepted = line(&mut session, "gone = env.cwd ()").accepted.unwrap();
    assert!(session.withdraw(accepted).is_some());
    line(&mut session, "kept = env.cwd ()");
    let mut clone = session.clone();
    match clone.query("env.cwd ()") {
        Outcome::Done(report) => {
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        }
        Outcome::Request(_) => panic!("unexpected request"),
    }
    let mut sources = SMALL.to_vec();
    sources[2].text = "use path\npub cwd: () -> Integer = _ => 18";
    let mut replacement =
        Session::with_prepared(prepared(&sources, &[ROW]).unwrap());
    line(&mut replacement, "use std.env\nx: Integer = env.cwd ()");
    line(&mut session, "use std.path\nold: path.Path = kept");
}

#[test]
fn withdrawing_a_faulted_shadow_restores_the_shared_owner_value() {
    use fipe::{
        ast::Entry,
        embed::{Reply, Request},
    };

    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub fail: Integer -> Integer")
        .unwrap();
    let prepared = library::prepare_bound(
        &[Source {
            name: "owner",
            text: "## Owner module\n\n## Owner value\npub value = 7",
            dependencies: &[],
        }],
        &["owner"],
        &declarations,
        LIMITS,
        &[],
    )
    .unwrap();
    let reference = Session::with_prepared(prepared.clone());
    let mut session = Session::with_prepared(prepared);
    let mut machine = Machine::new(Some(100_000));
    let imports = "use owner\nuse owner.value as x";
    let initial = line(&mut session, imports);
    assert_eq!(
        machine.run(&check::program(initial.unit.as_ref().unwrap())),
        Outcome::Done(Ok(Value::Unit))
    );
    let globals: Vec<_> =
        machine.globals().map(|(i, v)| (i, v.clone())).collect();
    let shadow = line(&mut session, "x = owner.value\nhost.fail x");
    let program = check::program(shadow.unit.as_ref().unwrap());
    let Outcome::Request(Request::Call { arguments, .. }) =
        machine.run(&program)
    else {
        panic!("expected host.fail to receive the shadowing value");
    };
    assert_eq!(arguments, [Value::Int(7)]);
    let Outcome::Done(Err(fault)) =
        machine.reply(&program, Reply::Value(Err("shadow fault".into())))
    else {
        panic!("expected host.fail to fault the accepted line");
    };
    assert_eq!(
        fault.reason,
        fipe::value::Reason::Host("shadow fault".into())
    );
    machine.withdraw(&session.withdraw(shadow.accepted.unwrap()).unwrap());
    assert!(session.lines().eq([imports]));
    assert!(machine.globals().eq(globals.iter().map(|(i, v)| (*i, v))));

    let Outcome::Done(query) = session.query("x") else {
        panic!("unexpected source request");
    };
    assert_eq!(query.diagnostics, []);
    let [Entry::Line(id)] = query.entries() else {
        panic!("expected the queried name");
    };
    // Documentation borrows its string from the resolved owner's module.
    let original = reference.documentation(&query, *id).unwrap();
    assert_eq!(original, "Owner value");
    let mut cloned = session.clone();
    for restored in [&session, &cloned] {
        assert!(std::ptr::eq(
            original,
            restored.documentation(&query, *id).unwrap()
        ));
    }
    let later = line(&mut cloned, "x");
    assert_eq!(
        machine.run(&check::program(later.unit.as_ref().unwrap())),
        Outcome::Done(Ok(Value::Int(7)))
    );
}
