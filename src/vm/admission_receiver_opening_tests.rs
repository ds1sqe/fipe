use super::*;
use crate::value::typework::{self, copy_type};
use crate::{
    admission::producer::Executable,
    admission::{Limits, ProducerLimits},
    embed::Outcome,
    value::{Prelude, Value},
    vm::Machine,
};

#[test]
fn comparison_false_discards_staged_receiver_openings_without_changing_operands(
) {
    let source="type Key: Eq & Show\ntype C: Key { n: Integer }\ntype D: Key { m: Integer }\nk: Key = C 1\nd: Key = D 1\n(k, d, k == d)";
    let executable = Executable::check_source(
        source,
        crate::decl::Declarations::new(),
        alloc::vec::Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = Machine::new(None);
    let Outcome::Done(Ok(Value::Tuple(values))) =
        machine.run(&executable.0.program)
    else {
        panic!("original packed comparison source")
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    assert_eq!(values[2], Prelude::new(&tables).bool(false));
    let (Value::Packed(left), Value::Packed(right)) = (&values[0], &values[1])
    else {
        panic!("actual C/D packed values")
    };
    let mut receiver = copy_type(
        left.source_type(),
        &Rc::new(RunMeter::new(crate::admission::RunLimits::default())),
    )
    .unwrap();
    let mut row = super::super::calls::receiver_row(receiver.0.pop().unwrap());
    let meter = Rc::new(RunMeter::new(crate::admission::RunLimits::default()));
    let work = typework::Work::bounded(Rc::clone(&meter));
    work.nodes(1).unwrap();
    let mut staged = alloc::vec::Vec::new();
    let result = super::super::dispatch::unpack_borrowed(
        (2, &|index| &values[index]),
        0,
        (&row, &[]),
        (true, false),
        &tables,
        &work,
        |index, value| {
            work.edges(1)?;
            staged.push((index, value));
            Ok(())
        },
    )
    .unwrap();
    assert!(!result);
    assert!(
        matches!(staged.first(),Some((0,value)) if core::ptr::eq(*value,left.value())),
        "receiver opening is staged before paired C/D mismatch"
    );
    let mut operands = alloc::vec![values[0].clone(), values[1].clone()];
    assert!(!super::super::dispatch::unpack(
        &mut operands,
        0,
        &row,
        &[],
        (true, false),
        &tables,
        &typework::Work::bounded(Rc::new(RunMeter::new(
            crate::admission::RunLimits::default()
        )))
    )
    .unwrap());
    assert!(
        matches!(&operands[0],Value::Packed(value) if Rc::ptr_eq(value,left))
    );
    assert!(
        matches!(&operands[1],Value::Packed(value) if Rc::ptr_eq(value,right))
    );
    receiver
        .0
        .push(core::mem::replace(&mut row.receiver, Type::Unit));
}
