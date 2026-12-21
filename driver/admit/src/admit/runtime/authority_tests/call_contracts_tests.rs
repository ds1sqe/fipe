use super::super::proof::source_selector;
use super::super::*;
use super::support::{checked, meter};
use crate::admit::producer::CheckedSession;
use crate::admit::{Limits, OfferLimits, ProducerLimits, RunLimits};
use crate::meter::Locator;

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn actual_call_contracts_select_the_bound_profile_and_concrete_transport() {
    use super::super::super::offers::{Offer, Transport};
    fn offers(
        declaration: &str,
        installed: bool,
        transport: Transport,
    ) -> Rc<Offers<'static, usize, usize>> {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", declaration).unwrap();
        let checked_declarations =
            crate::infer::catalog::CheckedDeclarations::check(
                &declarations,
                &[],
                Limits::default(),
            )
            .unwrap();
        let selector = checked_declarations
            .members()
            .iter()
            .position(|source| source.member.name == "echo");
        let mut offer_rows = Vec::new();
        if installed {
            offer_rows.push(Offer::new(
                checked_declarations.declaration(selector.unwrap()).unwrap(),
                transport,
                |count: &mut usize, _| {
                    *count += 1;
                    *count
                },
            ));
        }
        Rc::new(
            Offers::new(
                checked_declarations,
                offer_rows,
                OfferLimits::default(),
            )
            .unwrap(),
        )
    }
    let available = offers(
        "pub echo: a -> a\npub unused: () -> Integer",
        true,
        Transport::Scalar,
    );
    let empty = offers(
        "pub echo: a -> a\npub unused: () -> Integer",
        false,
        Transport::Value,
    );
    let incompatible =
        offers("pub echo: Integer -> Integer", true, Transport::Value);
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub unused: () -> Integer\npub echo: a -> a")
        .unwrap();
    let mut producer = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let report = checked(
        &mut producer,
        "use host\n((host.echo 7), (host.echo \"text\"))",
    );
    let mut owner = CheckedMachine::new(Rc::clone(&available), None);
    let setup = meter();
    let prepared = owner
        .prepare_code(report.executable().unwrap(), &setup)
        .unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &report.executable().unwrap().0.catalog,
        &setup,
    )
    .unwrap();
    let roots = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    };
    let trace = roots
        .calls_prepared(&prepared, &references, &owner.machine, &setup)
        .unwrap();
    let proof = meter();
    let proved_calls =
        CheckedMachine::prove_calls(&owner.offers, &prepared, &trace, &proof)
            .unwrap();
    assert_eq!(proved_calls.hosts.len(), 1);
    // Every valid Prelude native is installed; no Host declaration is.
    {
        let tables = program.tables.borrow();
        assert!(!proved_calls.natives.is_empty());
        assert!(proved_calls.natives.iter().all(|&native| {
            Some(tables.declarations[native].namespace)
                == tables.prelude_namespace
        }));
    }
    let (declaration, selector) = proved_calls.hosts[0];
    assert_eq!(
        available.checked_declarations().members()[selector]
            .member
            .name,
        "echo"
    );
    let original = source_selector(
        &report.executable().unwrap().0.catalog.checked_declarations,
        &available.checked_declarations().members()[selector],
        &setup,
        Locator::default(),
    );
    assert!(original.is_err(), "source sites are local; cross-profile identity uses original corresponding");
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "echo"
    );
    let used = proof.charges();
    for limits in [
        RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        },
        RunLimits {
            nodes: 0,
            ..RunLimits::default()
        },
        RunLimits {
            edges: 0,
            ..RunLimits::default()
        },
        RunLimits {
            members: 0,
            ..RunLimits::default()
        },
        RunLimits {
            work: 0,
            ..RunLimits::default()
        },
        RunLimits {
            nodes: used.nodes - 1,
            ..RunLimits::default()
        },
        RunLimits {
            edges: used.edges - 1,
            ..RunLimits::default()
        },
        RunLimits {
            members: used.members - 1,
            ..RunLimits::default()
        },
        RunLimits {
            work: used.work - 1,
            ..RunLimits::default()
        },
    ] {
        let exact = limits.nodes == used.nodes
            && limits.edges == used.edges
            && limits.members == used.members
            && limits.work == used.work;
        let result = CheckedMachine::prove_calls(
            &owner.offers,
            &prepared,
            &trace,
            &Rc::new(RunMeter::new(limits)),
        );
        if exact {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result, Err(RunError::LimitExceeded { .. })));
        }
    }
    drop(trace);
    owner.offers = empty;
    let trace = roots
        .calls_prepared(&prepared, &references, &owner.machine, &meter())
        .unwrap();
    assert!(matches!(
        CheckedMachine::prove_calls(&owner.offers, &prepared, &trace, &meter()),
        Err(RunError::MissingMember { .. })
    ));
    drop(trace);
    owner.offers = incompatible;
    let trace = roots
        .calls_prepared(&prepared, &references, &owner.machine, &meter())
        .unwrap();
    assert!(matches!(
        CheckedMachine::prove_calls(&owner.offers, &prepared, &trace, &meter()),
        Err(RunError::IncompatibleDeclaration { .. })
    ));
    drop(trace);
    assert!(owner.machine.program().is_none());
    assert_eq!(owner.machine.charged(), 0);
    let array = checked(&mut producer, "host.echo [7, 8]");
    owner.offers = available;
    let prepared = owner
        .prepare_code(array.executable().unwrap(), &meter())
        .unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &array.executable().unwrap().0.catalog,
        &meter(),
    )
    .unwrap();
    let trace = roots
        .calls_prepared(&prepared, &references, &owner.machine, &meter())
        .unwrap();
    assert!(matches!(CheckedMachine::prove_calls(&owner.offers, &prepared, &trace, &meter()), Err(RunError::UnsupportedTransport {..})),
        "generic source compatibility does not erase the actual array transport");
    assert!(owner.machine.program().is_none());
    assert_eq!(owner.machine.charged(), 0);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn retained_generic_transport_is_deferred_only_at_its_actual_call_owner() {
    use super::super::super::offers::{Offer, Transport};
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub echo: a -> a").unwrap();
    let checked_declarations =
        crate::infer::catalog::CheckedDeclarations::check(
            &declarations,
            &[],
            Limits::default(),
        )
        .unwrap();
    let selector = checked_declarations
        .members()
        .iter()
        .position(|source| source.member.name == "echo")
        .unwrap();
    let offers = Rc::new(
        Offers::new(
            checked_declarations.clone(),
            Vec::<Offer<'_, (), ()>>::from([Offer::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Scalar,
                |(), _| (),
            )]),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut owner = CheckedMachine::new(offers, None);
    let mut producer = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut retained = None;
    for (text, expected) in [
        (
            "use host\nrelay: a -> a = value => host.echo value\n(relay, ())",
            2,
        ),
        ("relay 7", 0),
        ("relay [7, 8]", usize::MAX),
    ] {
        let report = checked(&mut producer, text);
        if expected == 2 {
            retained = Some(report.executable().unwrap().clone());
        }
        let setup = meter();
        let prepared = owner
            .prepare_code(report.executable().unwrap(), &setup)
            .unwrap();
        let program = prepared.program();
        let references = crate::admit::machine::program_generation_references(
            program,
            prepared.shapes(),
            &[program.main],
            crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
            &report.executable().unwrap().0.catalog,
            &setup,
        )
        .unwrap();
        let roots = super::super::super::graph::InputRoots {
            callables: Vec::new(),
        };
        let trace = roots
            .calls_prepared(&prepared, &references, &owner.machine, &setup)
            .unwrap();
        let result = CheckedMachine::prove_calls(
            &owner.offers,
            &prepared,
            &trace,
            &setup,
        );
        if expected == usize::MAX {
            assert!(matches!(
                result,
                Err(RunError::UnsupportedTransport { .. })
            ));
        } else {
            let proved_calls = result.unwrap();
            assert_eq!(proved_calls.hosts.len(), 1);
            assert_eq!(proved_calls.deferred.len(), expected);
            if expected == 2 {
                assert!(
                    proved_calls.deferred.iter().all(|obligation| trace
                        .contexts[obligation.call.context]
                        .entered_by
                        .is_none()),
                    "retaining a generic callable does not enter its Host call"
                );
                assert_eq!(
                    proved_calls.deferred[0].place,
                    TransportPlace::Parameter(0)
                );
                assert_eq!(
                    proved_calls.deferred[1].place,
                    TransportPlace::Result
                );
                assert!(core::ptr::eq(
                    proved_calls.deferred[0].call,
                    proved_calls.deferred[1].call
                ));
                assert!(trace.calls.iter().any(|call| core::ptr::eq(
                    call,
                    proved_calls.deferred[0].call
                )));
            } else {
                let mut invoked = 0;
                for call in &trace.calls {
                    if matches!(
                        program.bodies[call.site.0].blocks[call.site.1]
                            .terminator,
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Host(_),
                            ..
                        }
                    ) {
                        assert!(trace.contexts[call.context].entered_by.is_some(),
                            "the actual relay invocation activates its concrete Host obligation");
                        invoked += 1;
                    }
                }
                assert_ne!(invoked, 0);
            }
        }
        assert!(owner.machine.program().is_none());
        assert_eq!(owner.machine.charged(), 0);
    }
    owner.offers = Rc::new(
        Offers::new(checked_declarations, Vec::new(), OfferLimits::default())
            .unwrap(),
    );
    let prepared = owner
        .prepare_code(retained.as_ref().unwrap(), &meter())
        .unwrap();
    let references = crate::admit::machine::program_references(
        prepared.program(),
        prepared.shapes(),
        &[prepared.program().main],
        &meter(),
    )
    .unwrap();
    let roots = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    };
    let trace = roots
        .calls_prepared(&prepared, &references, &owner.machine, &meter())
        .unwrap();
    assert!(
        matches!(
            CheckedMachine::prove_calls(
                &owner.offers,
                &prepared,
                &trace,
                &meter()
            ),
            Err(RunError::MissingMember { .. })
        ),
        "retained code still needs its actual member binding before invocation"
    );
}
