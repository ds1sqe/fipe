use super::*;
use fipe_native::codec::Unit;
use fipe_value::value;
use std::{
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
};
static ENTERED: AtomicBool = AtomicBool::new(false);
fn body_must_not_start(_out: &mut Value) -> u32 {
    ENTERED.store(true, Ordering::SeqCst);
    0
}

#[test]
fn data_scan_budget_fails_before_main_entry_or_line_effects() {
    let (_, program) = Unit::new(
        "use plain\nf: plain.Opaque -> Integer = _ => 7\nf",
        vec![("plain".into(), "pub type Opaque".into())],
        vec![],
    )
    .unwrap();
    let line = program.bodies[program.main].node;
    let spot = vm::input_spot(&program).unwrap();
    let input = Value::Tuple(Rc::new(vec![Value::Int(7), Value::Int(8)]));
    // The carrier scan's 5 units, then the fit's lookup of the pair
    // and `host_built`'s visit of it.
    for allowance in [0, 4, 6] {
        ENTERED.store(false, Ordering::SeqCst);
        STATE.set(Some(State::new(
            program.clone(),
            Some(allowance),
            Host::open(fipe_host::SourceProfile::Legacy, None).unwrap(),
        )));
        let result =
            ran(body_must_not_start, Some(input.clone()), Some(&spot), line);
        let state = STATE.take().unwrap();
        assert!(matches!(
            result,
            Err(vm::Fault {
                reason: value::Reason::Budget,
                ..
            })
        ));
        assert!(!ENTERED.load(Ordering::SeqCst));
        assert_eq!(state.charged, allowance);
        assert!(state.lines.is_empty());
    }
    STATE.set(Some(State::new(
        program,
        Some(7),
        Host::open(fipe_host::SourceProfile::Legacy, None).unwrap(),
    )));
    let admitted = ops::misfit(&input, &spot);
    let state = STATE.take().unwrap();
    assert_eq!(admitted, Ok(None));
    assert_eq!(state.charged, 7);
}
