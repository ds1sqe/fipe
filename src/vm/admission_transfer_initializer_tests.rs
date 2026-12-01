use super::*;
use crate::admission::{
    Executable, Limits, ProducerLimits, RunError, TransferError, TransferLimits,
};
use crate::meter::transfer::TransferMeter;

#[test]
fn transfer_selects_only_pending_initializers_needed_by_unset_reads() {
    let code = Executable::check_source(
        "use state\nf: () -> Integer = _ => state.a\nf",
        crate::decl::Declarations::new(),
        alloc::vec![("state".into(), "pub a = 7\npub unrelated = 9".into())],
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let program = Rc::new(code.0.program.clone());
    let tables = program.tables.borrow();
    let a = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "a")
        .unwrap();
    let f = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "f")
        .unwrap();
    let body = program.definitions[f].unwrap();
    let sites = program.bodies[body]
        .blocks
        .iter()
        .enumerate()
        .map(|(block, _)| (body, block))
        .collect::<alloc::vec::Vec<_>>();
    let module = tables
        .modules
        .iter()
        .position(|module| module.label == "state")
        .unwrap();
    let init = program
        .inits
        .iter()
        .find(|(index, _)| *index == module)
        .unwrap()
        .1;
    assert!(
        program.globals[a].is_none(),
        "module store is the initializer"
    );
    let mut machine = super::super::Machine::new(None);
    machine.globals.resize(tables.definitions.len(), None);
    machine.initialized.resize(tables.modules.len(), false);
    drop(tables);
    machine.program = Some(Rc::clone(&program));
    let mut meter = TransferMeter::new(TransferLimits::default()).unwrap();
    assert_eq!(
        transfer_pending_initializers(&machine, &sites, &mut meter).unwrap(),
        [(module, init)]
    );
    machine.globals[a] = Some(crate::value::Value::Int(7));
    assert!(
        transfer_pending_initializers(&machine, &sites, &mut meter)
            .unwrap()
            .is_empty(),
        "completed value does not replay module effects"
    );
    machine.globals[a] = None;
    machine.initialized[module] = true;
    assert!(
        matches!(
            transfer_pending_initializers(&machine, &sites, &mut meter),
            Err(TransferError::Run(RunError::InvalidReference { .. }))
        ),
        "a completed module cannot invent an absent value"
    );
    machine.initialized[module] = false;
    let stores = program.bodies[init]
        .blocks
        .iter()
        .enumerate()
        .map(|(block, _)| (init, block))
        .collect::<alloc::vec::Vec<_>>();
    assert!(
        transfer_pending_initializers(&machine, &stores, &mut meter)
            .unwrap()
            .is_empty(),
        "a write alone never requests initialization"
    );
}
