use super::*;
use crate::value::typework::copy_type;
use crate::{
    admission::{Limits, ProducerLimits, RunLimits},
    embed::{Outcome, Reply, Request},
    value::{structural::DefaultLeaf, Record, Value},
    vm::Machine,
};
use alloc::vec::Vec;

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn actual_external_default_override_and_resource_schema_cannot_issue_intrinsic_leaf(
) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub type Token<T>: Default { Only }\nimpl Token<a>: Default { default: Self }").unwrap();
    let code = crate::admission::producer::Executable::check_source(
        "use host\ntype Holder: Default { xs: [host.Token<Integer>; 0] }\ntype Plain: Default {}\n(Holder.default, Plain.default)",
        declarations, Vec::new(), crate::check::Options::default(),
        Limits::default(), ProducerLimits::default()).unwrap();
    let mut ordinary = Machine::new(None);
    let outcome = ordinary.run(&code.0.program);
    assert!(
        matches!(outcome, Outcome::Request(Request::Call {arguments, ..}) if arguments.is_empty())
    );
    let mut checked = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let ready = prepare_program(&checked, &code, &[], None, true, &setup)
        .unwrap()
        .finish(&[], &setup)
        .unwrap();
    let (installed, _owners, _lease) = ready.install(&mut checked);
    let outcome = run_installed(&mut checked);
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    else {
        panic!("original selected external default executes before zero array result");
    };
    assert!(arguments.is_empty());
    assert_eq!(
        code.0.program.tables.borrow().declarations[declaration].label,
        "default"
    );
    let (parameters, result, witnesses) = pending_shape(&checked).unwrap();
    assert!(parameters.is_empty());
    assert_eq!(witnesses.len(), 1);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let actual = copy_type(result, &meter).unwrap();
    let Type::Meaning {
        index: token,
        arguments,
    } = &actual.0[0]
    else {
        panic!("actual Token result");
    };
    assert!(matches!(arguments.as_slice(), [Type::Meaning {index, ..}]
        if Some(*index) == crate::value::Prelude::new(&code.0.program.tables.borrow()).integer));
    let token = *token;
    let fresh = Machine::new(None);
    let prepared =
        prepare_program(&fresh, &code, &[], None, true, &meter).unwrap();
    let program = prepared.program();
    assert!(matches!(crate::value::structural::default_leaf(&actual.0[0],
        &program.tables.borrow(), prepared.prelude()), Some(DefaultLeaf::Record {meaning, constructor: 0}) if meaning == token),
        "the nominal leaf alone would incorrectly bypass this actual written override");
    let site = program
        .bodies
        .iter()
        .enumerate()
        .find_map(|(body, value)| {
            value.blocks.iter().enumerate().find_map(|(block, value)| {
                let crate::mir::Terminator::Call { callee, .. } =
                    &value.terminator
                else {
                    return None;
                };
                let actual = match callee {
                    crate::mir::Callee::Host(index) => *index == declaration,
                    crate::mir::Callee::Native(index) => matches!(
                        checked_native(program, *index, &meter),
                        Ok(crate::vm::natives::Native::Default(_))
                    ),
                    crate::mir::Callee::Derived {
                        kind: hir::Derived::Default,
                        ..
                    } => true,
                    _ => false,
                };
                actual.then_some((body, block))
            })
        })
        .expect("actual source Host/Native/Derived default operation locator");
    assert!(classify_default_leaf(program, prepared.shapes(), site, &actual.0[0],
        prepared.prelude(), &meter, Some(&prepared)).unwrap().is_none(),
        "the actual nonnative Declared route cannot yield intrinsic leaf evidence");
    let plain = program
        .tables
        .borrow()
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Plain")
        .unwrap();
    let plain_type = Type::Meaning {
        index: plain,
        arguments: Vec::new(),
    };
    let accepted = classify_default_leaf(
        program,
        prepared.shapes(),
        site,
        &plain_type,
        prepared.prelude(),
        &meter,
        Some(&prepared),
    )
    .unwrap()
    .unwrap();
    assert!(
        matches!(accepted.leaf, DefaultLeaf::Record {meaning, constructor: 0} if meaning == plain)
    );
    assert!(accepted.selected.is_some() && accepted.intrinsic.is_none());
    // Mechanical resource-schema corruption isolates the VM's resource
    // prerequisite; it is not a source-valid resource-default Executable.
    program.tables.borrow_mut().meanings[plain].resource = true;
    let refused = classify_default_leaf(
        program,
        prepared.shapes(),
        site,
        &plain_type,
        prepared.prelude(),
        &meter,
        Some(&prepared),
    );
    program.tables.borrow_mut().meanings[plain].resource = false;
    assert!(refused.unwrap().is_none());
    let reply = Value::Record(Rc::new(Record {
        meaning: token,
        constructor: 0,
        fields: Vec::new(),
    }));
    for (machine, program) in [
        (&mut ordinary, &code.0.program),
        (&mut checked, installed.as_ref()),
    ] {
        let Outcome::Done(Ok(Value::Tuple(values))) =
            machine.reply(program, Reply::Value(Ok(reply.clone())))
        else {
            panic!("one external default then original completion");
        };
        assert!(
            matches!(&values[0], Value::Record(holder) if matches!(holder.fields.as_slice(),
            [Value::Seq(values)] if values.is_empty()))
        );
        assert!(
            matches!(&values[1], Value::Record(value) if value.meaning == plain && value.fields.is_empty())
        );
    }
    assert_eq!(ordinary.charged(), checked.charged());
    assert!(fresh.program().is_none());
    assert_eq!(fresh.charged(), 0);
}
