use super::checked_session::CheckedSession;
use super::preparation::CompileContext;
use super::*;
use crate::check;
use crate::check::Preparation;
use crate::embed::{Outcome, Reply, Request};
use crate::hir;
use crate::{
    admit::{Limits, ProducerLimits},
    value::{Prelude, Record, Value},
    vm::Machine,
};
use core::fmt::Write as _;

#[test]
fn actual_generic_read_keeps_arguments_results_and_witnesses() {
    supplied_shapes("read");
}
#[test]
fn actual_generic_default_keeps_arguments_results_and_witnesses() {
    supplied_shapes("default");
}
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn supplied_shapes(operation: &str) {
    for order in [["Integer", "String"], ["String", "Integer"]] {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub type Token<T>: Read & Default { value: Bool }\nimpl Token<a>: Read { read: String -> Result<Self, ParseError> }\nimpl Token<a>: Default { default: Self }").unwrap();
        let mut checked = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut source = String::from("use host\n");
        for (index, ty) in order.iter().enumerate() {
            if operation == "read" {
                let _ = writeln!(source, "v{index}: Result<host.Token<{ty}>, ParseError> = read \"{ty}\"");
            } else {
                let _ = writeln!(
                    source,
                    "v{index}: host.Token<{ty}> = host.Token.default"
                );
            }
        }
        source.push_str("(v0, v1)");
        let Outcome::Done(Ok(report)) = checked.line(&source) else {
            panic!("genuine checked source")
        };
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
        let mut outcome = crate::vm::retained::evaluate_prepared(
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
        let mut actual_calls = 0;
        for expected in order {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("actual supplied {operation} request: {outcome:?}")
            };
            let tables = code.program.tables.borrow();
            assert_eq!(tables.declarations[declaration].label, operation);
            let (parameters, result, witnesses) =
                crate::admit::machine::pending_shape(&machine)
                    .expect("actual selected invocation");
            if operation == "read" {
                assert_eq!(parameters.len(), 1);
                assert!(
                    matches!(&parameters[0], hir::Type::Meaning { index, .. } if tables.meanings[*index].label == "String")
                );
                assert!(
                    matches!(arguments.as_slice(), [Value::Text(text)] if text.as_str() == expected)
                );
            } else {
                assert!(parameters.is_empty());
                assert!(arguments.is_empty());
            }
            let token = if operation == "read" {
                let hir::Type::Meaning { arguments, .. } = result else {
                    panic!("actual Result")
                };
                &arguments[0]
            } else {
                result
            };
            let hir::Type::Meaning {
                index: token_index,
                arguments: types,
            } = token
            else {
                panic!("actual Token")
            };
            assert_eq!(tables.meanings[*token_index].label, "Token");
            assert!(
                matches!(types.as_slice(), [hir::Type::Meaning { index, .. }] if tables.meanings[*index].label == expected)
            );
            assert_eq!(
                witnesses.len(),
                1,
                "one actual source binder, not duplicate operation records"
            );
            assert!(
                matches!(&witnesses[0], hir::Type::Meaning { index, .. } if tables.meanings[*index].label == expected)
            );
            // This handler mutates real state and returns the actual row's type.
            actual_calls += 1;
            let prelude = Prelude::new(&tables);
            let value = Value::Record(Rc::new(Record {
                meaning: *token_index,
                constructor: 0,
                fields: alloc::vec![prelude.bool(actual_calls % 2 == 0)],
            }));
            let reply = if operation == "read" {
                prelude.ok(value)
            } else {
                value
            };
            drop(tables);
            outcome = machine.reply(&code.program, Reply::Value(Ok(reply)));
        }
        assert_eq!(actual_calls, 2);
        assert!(matches!(outcome, Outcome::Done(Ok(Value::Tuple(_)))));
    }
}
