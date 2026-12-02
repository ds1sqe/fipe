use crate::meter::{RunLimits, RunMeter};
use crate::value::typework;
use crate::vm::natives::{CheckedNativeError, Native, Natives};
use alloc::rc::Rc;

#[test]
fn checked_table_uses_actual_selected_subset_and_refuses_unknown() {
    let source = "pub type Integer\npub add: Integer -> Integer -> Integer\npub unknown: () -> Integer\n";
    let mut declarations = crate::decl::Declarations::new();
    declarations.prelude =
        crate::decl::Namespace::parse("prelude", source).unwrap();
    let module =
        crate::parse::parse(crate::lex::lex("add (unknown ()) (unknown ())"))
            .unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let add = tables
        .declarations
        .iter()
        .position(|declaration| declaration.label == "add")
        .unwrap();
    let unknown = tables
        .declarations
        .iter()
        .position(|declaration| declaration.label == "unknown")
        .unwrap();
    let work =
        typework::Work::bounded(Rc::new(RunMeter::new(RunLimits::default())));
    let natives = Natives::checked(&tables, &[add], &work).ok().unwrap();
    assert_eq!(natives.get(add), Some(Native::Add));
    assert_eq!(natives.get(unknown), None);
    assert!(
        matches!(Natives::checked(&tables, &[unknown], &work), Err(CheckedNativeError::Unknown(index)) if index == unknown)
    );
}
