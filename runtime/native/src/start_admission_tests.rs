use super::*;
use fipe_admit::admit::RunError;
use fipe_embed::embed::Request;
use fipe_host::SourceProfile;
use fipe_mir::mir::{Callee, Terminator};
use fipe_native::codec::Unit;
use std::sync::atomic::{AtomicUsize, Ordering};

super::tests::counted_generated!();

fn std_sources() -> Vec<(String, String)> {
    fipe_host::sources()
        .iter()
        .map(|(name, text)| (String::from(*name), String::from(*text)))
        .collect()
}

#[test]
fn admission_compares_its_program_fingerprint_with_the_rebuilt_one() {
    let (unit, _) = Unit::new_checked("42", std_sources(), vec![]).unwrap();
    let bytes = unit.encode();
    let rebuilt = codec::rebuild(&bytes).unwrap();
    let (_, other) = Unit::new("x = 17\nx", vec![], vec![]).unwrap();
    let Host::Std(_, mut machine) =
        Host::std(SourceProfile::Legacy, None).unwrap()
    else {
        panic!("the std host");
    };
    let result =
        admitted(&mut machine, &rebuilt.code, &other, &rebuilt.sources);
    assert_eq!(result.err(), Some(2));
    let selected = machine.external_program().unwrap();
    assert_eq!(
        codec::fingerprint(selected),
        codec::fingerprint(&rebuilt.program)
    );
    assert_ne!(codec::fingerprint(selected), codec::fingerprint(&other));
}

#[test]
fn a_refused_run_or_program_starts_no_generated_code() {
    CALLS.store(0, Ordering::SeqCst);
    // A member the std host does not implement: the gate refuses it.
    let mut host = std_sources();
    host.push(("private".into(), "pub get: () -> Integer".into()));
    let (unit, _) =
        Unit::new_checked("use private\nprivate.get ()", host, vec![]).unwrap();
    let bytes = unit.encode();
    let rebuilt = codec::rebuild(&bytes).unwrap();
    let Host::Std(_, mut machine) =
        Host::std(SourceProfile::Legacy, None).unwrap()
    else {
        panic!("the std host");
    };
    let refused =
        machine.begin_external(&rebuilt.code, RunLimits::default(), |_| {
            Err::<Value, ()>(())
        });
    assert!(matches!(
        refused,
        Err(AcquireError::Refused(RunError::MissingMember { .. }))
    ));
    assert_eq!(started_on(&unit.encode(), generated, Host::std), 2);
    // Only the stored fingerprint changes.
    let (mut unit, _) = Unit::new_checked(
        "f: Integer -> Integer = n => n + 1\nf 2",
        std_sources(),
        vec![],
    )
    .unwrap();
    let intact = unit.encode();
    unit.fingerprint ^= 1;
    assert_eq!(started_on(&unit.encode(), generated, Host::std), 2);
    assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    assert_eq!(started_on(&intact, generated, Host::std), 0);
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
}

#[test]
fn a_forged_call_reaches_no_handler() {
    let (unit, _) = Unit::new_checked(
        "use time_effects\ntime_effects.wall_now ()",
        std_sources(),
        vec![],
    )
    .unwrap();
    let bytes = unit.encode();
    let rebuilt = codec::rebuild(&bytes).unwrap();
    let mut host = Host::std(SourceProfile::Legacy, None).unwrap();
    let Host::Std(_, machine) = &mut host else {
        panic!("the std host");
    };
    machine
        .begin_external(&rebuilt.code, RunLimits::default(), |_| {
            Err::<Value, ()>(())
        })
        .unwrap();
    let program = machine.external_program().unwrap().clone();
    // The call terminator the generated code reaches, as `ops::call`
    // names it.
    let (declaration, node, result) = program
        .bodies
        .iter()
        .flat_map(|body| body.blocks.iter().map(move |block| (body, block)))
        .find_map(|(body, block)| match &block.terminator {
            Terminator::Call {
                callee: Callee::Host(declaration),
                dest,
                ..
            } => Some((
                *declaration,
                block.nodes[block.statements.len()],
                body.locals[*dest].ty.clone(),
            )),
            _ => None,
        })
        .unwrap();
    let tables = program.tables.borrow();
    let call = |declaration| Request::Call {
        declaration,
        arguments: vec![Value::Unit],
        environment: Vec::new(),
    };
    let forged = [
        (declaration, node + 1),
        (declaration, usize::MAX),
        (declaration + 1, node),
        (usize::MAX, node),
    ];
    let refused = |reply: &Result<Result<Value, String>, _>| {
        matches!(reply, Ok(Err(reason))
                if reason == "the run cannot continue: error[ADM022] \
                     admission.invalid-call: the machine cannot accept \
                     this operation in its current state")
    };
    for (declaration, node) in forged {
        let reply =
            host.call(&call(declaration), (node, &result, &[]), &[], &tables);
        assert!(refused(&reply), "{declaration} at {node}");
    }
    // The real pair with a result type other than the site's: the
    // handler would issue, and a projection price, what the engine
    // chose.
    let forged_results = [
        hir::Type::Unit,
        hir::Type::Tuple(vec![result.clone(), result.clone()]),
    ];
    for forged in &forged_results {
        let reply =
            host.call(&call(declaration), (node, forged, &[]), &[], &tables);
        assert!(refused(&reply), "{forged:?}");
    }
    let reply =
        host.call(&call(declaration), (node, &result, &[]), &[], &tables);
    assert!(matches!(reply, Ok(Ok(_))));
}
