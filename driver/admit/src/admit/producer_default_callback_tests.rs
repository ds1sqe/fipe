use super::checked_session::CheckedSession;
use super::preparation::CompileContext;
use super::*;
use crate::check;
use crate::check::Preparation;
use crate::embed::{Outcome, Reply, Request};
use crate::hir;
use crate::{
    admit::{Limits, ProducerLimits},
    value::{Record, Value},
    vm::Machine,
};

#[test]
fn genuine_zero_length_array_default_still_calls_element_default_once() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host","pub type Token<T>: Default { value: Bool }\nimpl Token<a>: Default { default: Self }").unwrap();
    let mut checked = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report))=checked.line("use host\ntype Holder: Default { xs: [host.Token<Integer>; 0] }\nHolder.default") else {panic!("source")};
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = &report.executable().unwrap().0;
    let context = CompileContext::new(
        Rc::clone(&checked.owner),
        Rc::new(RunMeter::new(ProducerLimits::default())),
        Limits::default(),
    );
    let mut machine = Machine::new(None);
    let outcome = crate::vm::retained::evaluate_prepared(
        &mut machine,
        &code.program,
        |machine, program, mapping| {
            crate::vm::retained::install_shapes(
                machine,
                program,
                mapping,
                &code.shapes,
                context.meter(),
            )?;
            context.install(
                machine,
                program,
                checked.source.admission_declarations(),
                checked.source.admission_sources(),
            )
        },
    )
    .unwrap();
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        environment,
    }) = outcome
    else {
        panic!("element default must run before empty array result")
    };
    assert!(arguments.is_empty() && environment.is_empty());
    let tables = code.program.tables.borrow();
    assert_eq!(tables.declarations[declaration].label, "default");
    let (parameters, result, witnesses) =
        crate::admit::machine::pending_shape(&machine).unwrap();
    assert!(parameters.is_empty());
    assert_eq!(witnesses.len(), 1);
    let hir::Type::Meaning { index, arguments } = result else {
        panic!("Token result")
    };
    assert_eq!(tables.meanings[*index].label, "Token");
    assert!(
        matches!(arguments.as_slice(),[hir::Type::Meaning {index,..}] if tables.meanings[*index].label=="Integer")
    );
    let prelude = crate::value::Prelude::new(&tables);
    let reply = Value::Record(Rc::new(Record {
        meaning: *index,
        constructor: 0,
        fields: alloc::vec![prelude.bool(true)],
    }));
    let weak = if let Value::Record(record) = &reply {
        Rc::downgrade(record)
    } else {
        unreachable!()
    };
    drop(tables);
    let outcome = machine.reply(&code.program, Reply::Value(Ok(reply)));
    let Outcome::Done(Ok(Value::Record(holder))) = outcome else {
        panic!("one callback then finished Holder")
    };
    assert!(
        matches!(holder.fields.as_slice(),[Value::Seq(parts)] if parts.is_empty())
    );
    assert!(
        weak.upgrade().is_none(),
        "completed element was evaluated, then retired"
    );
}
