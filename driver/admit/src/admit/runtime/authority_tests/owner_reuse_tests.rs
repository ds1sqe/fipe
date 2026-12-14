use super::super::*;
use super::support::{checked, meter, source};
use crate::admit::OfferLimits;
use crate::embed::Outcome;

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn authentic_runtime_owner_checks_join_keys_before_body_reuse() {
    let mut producer = source();
    let first = checked(
        &mut producer,
        "f: Integer -> Integer = value => value\n(f, ())",
    );
    let code = first.executable().unwrap();
    let offers = Rc::new(
        Offers::new(
            (*code.0.catalog.checked_declarations).clone(),
            Vec::<super::super::super::offers::Offer<'_, (), ()>>::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut machine = CheckedMachine::new(offers, None);
    let prepared = machine.prepare_code(code, &meter()).unwrap();
    let f = prepared
        .program()
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "f")
        .unwrap();
    let old_body = prepared.program().definitions[f].unwrap();
    let ready = prepared.finish(&[], &meter()).unwrap();
    let (program, bodies, code) = ready.install(&mut machine.machine);
    machine.installed =
        Some(Installed::bare(code, bodies, Rc::clone(&machine.offers)));
    assert!(matches!(
        crate::admit::machine::run_installed(&mut machine.machine),
        Outcome::Done(Ok(Value::Tuple(_)))
    ));
    let second = checked(
        &mut producer,
        "g: Integer -> Integer = value => value\n(f, g, ())",
    );
    let prepared = machine
        .prepare_code(second.executable().unwrap(), &meter())
        .unwrap();
    assert_eq!(prepared.program().definitions[f], Some(old_body));
    assert!(Rc::ptr_eq(
        &prepared.owners()[old_body],
        &machine.installed.as_ref().unwrap().bodies[old_body]
    ));
    let g = prepared
        .program()
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "g")
        .unwrap();
    let ready = prepared.finish(&[], &meter()).unwrap();
    let (_new_program, bodies, code) = ready.install(&mut machine.machine);
    machine.installed =
        Some(Installed::bare(code, bodies, Rc::clone(&machine.offers)));
    assert!(matches!(
        crate::admit::machine::run_installed(&mut machine.machine),
        Outcome::Done(Ok(Value::Tuple(_)))
    ));
    let accepted = second.accepted().unwrap().clone();
    let withdrawal = producer.withdraw(&accepted).unwrap().unwrap();
    let replaced = checked(
        &mut producer,
        "g: Integer -> Integer = value => 7\n(f, g, ())",
    );
    assert_ne!(
        withdrawal
            .catalog
            .generations
            .get(super::super::super::producer::Space::Definition, g),
        machine
            .installed
            .as_ref()
            .unwrap()
            .catalog
            .generations
            .get(super::super::super::producer::Space::Definition, g)
    );
    let before = core::ptr::from_ref::<crate::mir::Program>(
        machine.machine.program().unwrap(),
    );
    let fuel = machine.machine.charged();
    assert!(
        matches!(
            machine.prepare_code(replaced.executable().unwrap(), &meter()),
            Err(RunError::StaleContext { .. })
        ),
        "source withdrawal alone cannot authorize live indexed body reuse"
    );
    assert_eq!(
        core::ptr::from_ref(machine.machine.program().unwrap()),
        before
    );
    assert_eq!(machine.machine.charged(), fuel);
    let mut other = source();
    let foreign =
        checked(&mut other, "f: Integer -> Integer = value => 7\n(f, ())");
    let prepared = machine
        .prepare_code(foreign.executable().unwrap(), &meter())
        .unwrap();
    assert!(prepared.owners().iter().all(|owner| Rc::ptr_eq(owner, &foreign.executable().unwrap().0.catalog)),
        "foreign producer preparation is fresh rather than an index correspondence");
    assert_eq!(
        core::ptr::from_ref(machine.machine.program().unwrap()),
        before
    );
    assert_eq!(machine.machine.charged(), fuel);
    drop(program);
}
