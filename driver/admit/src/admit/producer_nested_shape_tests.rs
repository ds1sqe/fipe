use super::checked_session::CheckedSession;
use super::preparation::CompileContext;
use super::*;
use crate::check;
use crate::check::Preparation;
use crate::embed::{Outcome, Reply, Request};
use crate::hir;
use crate::{
    admit::{Limits, ProducerLimits},
    value::{Prelude, Value},
    vm::Machine,
};
use core::fmt::Write as _;
#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn nested_show_eq_cmp_sort_and_count_keep_original_generic_types() {
    for order in [["Integer", "String"], ["String", "Integer"]] {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub type Token<T>: Eq & Ord & Show { pub value: Bool }\nimpl Token<a>: Eq { eq: Self -> (self: Self) -> Bool }\nimpl Token<a>: Ord { cmp: Self -> (self: Self) -> Ordering }\nimpl Token<a>: Show { show: (self: Self) -> String }").unwrap();
        let mut checked = CheckedSession::new(
            declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut source = String::from(
            "use host\ntype Box<T: Ord & Show>: Eq & Ord & Show { value: T }\n",
        );
        for (index, ty) in order.iter().enumerate() {
            let _ = write!(source, "x{index}: host.Token<{ty}> = host.Token\ny{index}: host.Token<{ty}> = host.Token\nv{index} = (show ([Box x{index}], (x{index}, x{index})), (Box x{index}, 1) == (Box y{index}, 1), [Box x{index}] < [Box y{index}], [x{index}, y{index}] | sort --by (x => Box x), [x{index}, y{index}] | count)\n");
        }
        source.push_str("(v0, v1)");
        let Outcome::Done(Ok(report)) = checked.line(&source) else {
            panic!("genuine nested source")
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
        let mut calls = [0_usize; 2];
        let mut operations = [0_usize; 3];
        while let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        {
            let tables = code.program.tables.borrow();
            let name = tables.declarations[declaration].label.as_str();
            let operation = ["show", "eq", "cmp"]
                .iter()
                .position(|candidate| *candidate == name)
                .expect("actual supplied structural operation");
            let (parameters, result, witnesses) =
                crate::admit::machine::pending_shape(&machine)
                    .expect("actual nested invocation shape");
            assert_eq!(parameters.len(), arguments.len());
            assert_eq!(witnesses.len(), 1, "one original Token source binder");
            let hir::Type::Meaning { index, arguments } = &witnesses[0] else {
                panic!("actual generic witness")
            };
            assert!(arguments.is_empty());
            let expected = order
                .iter()
                .position(|label| *label == tables.meanings[*index].label)
                .expect("Integer or String witness");
            for parameter in parameters {
                let hir::Type::Meaning { index, arguments } = parameter else {
                    panic!("nested Token formal")
                };
                assert_eq!(tables.meanings[*index].label, "Token");
                assert!(
                    matches!(arguments.as_slice(), [hir::Type::Meaning { index, arguments }] if tables.meanings[*index].label == order[expected] && arguments.is_empty())
                );
            }
            let hir::Type::Meaning { index, arguments } = result else {
                panic!("actual scalar result")
            };
            assert_eq!(
                tables.meanings[*index].label,
                ["String", "Bool", "Ordering"][operation]
            );
            assert!(arguments.is_empty());
            calls[expected] += 1;
            operations[operation] += 1;
            let prelude = Prelude::new(&tables);
            let reply = match operation {
                0 => Value::text("token word"),
                1 => prelude.bool(false),
                _ => prelude.ordering(core::cmp::Ordering::Less),
            };
            drop(tables);
            outcome = machine.reply(&code.program, Reply::Value(Ok(reply)));
        }
        assert!(
            matches!(outcome, Outcome::Done(Ok(Value::Tuple(_)))),
            "nested execution must finish"
        );
        assert!(
            calls.iter().all(|count| *count >= 7),
            "both actual instantiations reached nested handlers: {calls:?}"
        );
        assert!(operations.iter().all(|count| *count > 0));
    }
}
