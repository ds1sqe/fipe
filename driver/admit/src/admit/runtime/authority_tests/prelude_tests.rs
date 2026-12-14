use super::super::proof::ProvedCalls;
use super::super::*;
use super::support::{checked, meter, source};
use crate::admit::producer::CheckedSession;
use crate::admit::{Limits, OfferLimits, ProducerLimits, RunLimits};

#[test]
fn minimal_reordered_prelude_uses_captured_selected_native_identity() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.prelude = crate::decl::Namespace::parse(
        "prelude",
        "pub mystery: a -> a\npub log: a -> a",
    )
    .unwrap();
    let mut producer = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let report = checked(&mut producer, "log ()");
    let code = report.executable().unwrap();
    let offers = Rc::new(
        Offers::new(
            (*code.0.catalog.checked_declarations).clone(),
            Vec::<super::super::super::offers::Offer<'_, (), ()>>::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let owner = CheckedMachine::new(offers, None);
    let setup = meter();
    let prepared = owner.prepare_code(code, &setup).unwrap();
    let program = prepared.program();
    let declaration = program
        .tables
        .borrow()
        .declarations
        .iter()
        .position(|declaration| declaration.label == "log")
        .unwrap();
    let ordinal = program.tables.borrow().declarations[declaration].index;
    assert_eq!(ordinal, 1);
    let selector = code.0.catalog.prelude_selectors[ordinal].unwrap();
    assert_eq!(
        code.0.catalog.checked_declarations.members()[selector]
            .member
            .name,
        "log"
    );
    assert_ne!(
        crate::lowering::declaration_names(
            &crate::decl::Declarations::new().prelude.module
        )
        .nth(ordinal)
        .unwrap()
        .segments
        .last()
        .unwrap()
        .as_str(),
        "log"
    );
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &setup,
    )
    .unwrap();
    let roots = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    };
    let trace = roots
        .calls_prepared(&prepared, &references, &owner.machine, &setup)
        .unwrap();
    let proved_calls =
        CheckedMachine::prove_calls(&owner.offers, &prepared, &trace, &setup)
            .unwrap();
    assert!(proved_calls.hosts.is_empty());
    assert_eq!(proved_calls.natives, [declaration]);
    let ProvedCalls {
        natives, deferred, ..
    } = proved_calls;
    assert!(deferred.is_empty());
    drop(deferred);
    drop(trace);
    assert!(
        prepared.finish(&natives, &meter()).is_ok(),
        "unused mystery is not selected for native construction"
    );
    assert!(owner.machine.program().is_none());
    assert_eq!(owner.machine.charged(), 0);
}

/// The full install of every valid Prelude native is charged to the
/// run meter: it succeeds at its exact charges and refuses one less.
#[test]
fn every_valid_prelude_native_is_installed_within_the_run_meter() {
    let mut producer = source();
    let report = checked(&mut producer, "1");
    let code = report.executable().unwrap();
    let offers = Rc::new(
        Offers::new(
            (*code.0.catalog.checked_declarations).clone(),
            Vec::<super::super::super::offers::Offer<'_, (), ()>>::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let owner = CheckedMachine::new(offers, None);
    let prepared = owner.prepare_code(code, &meter()).unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter(),
    )
    .unwrap();
    let trace = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &owner.machine, &meter())
    .unwrap();
    let install = |limits: RunLimits| {
        let meter = Rc::new(RunMeter::new(limits));
        let tables = prepared.program().tables.borrow();
        let mut natives = Vec::new();
        CheckedMachine::<(), ()>::valid_natives(
            &prepared,
            &trace,
            &tables,
            &mut natives,
            &meter,
        )?;
        drop(tables);
        let table = crate::admit::machine::checked_native_table(
            &prepared.program().tables.borrow(),
            &natives,
            &meter,
        )?;
        Ok::<_, RunError>((natives, table, meter.charges()))
    };
    let (natives, table, used) = install(RunLimits::default()).unwrap();
    {
        // No call is traced, yet every Prelude declaration is installed.
        let tables = prepared.program().tables.borrow();
        let prelude = tables
            .declarations
            .iter()
            .enumerate()
            .filter(|(_, declaration)| {
                Some(declaration.namespace) == tables.prelude_namespace
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        assert!(!prelude.is_empty());
        assert_eq!(natives, prelude);
        assert!(table.covers(&tables));
    }
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    assert!(install(exact).is_ok());
    for limits in [
        RunLimits {
            nodes: used.nodes - 1,
            ..exact
        },
        RunLimits {
            edges: used.edges - 1,
            ..exact
        },
        RunLimits {
            work: used.work - 1,
            ..exact
        },
    ] {
        assert!(
            matches!(install(limits), Err(RunError::LimitExceeded { .. })),
            "{limits:?}"
        );
    }
    if used.members > 0 {
        assert!(matches!(
            install(RunLimits {
                members: used.members - 1,
                ..exact
            }),
            Err(RunError::LimitExceeded { .. })
        ));
    }
}
