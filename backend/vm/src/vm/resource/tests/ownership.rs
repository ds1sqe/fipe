extern crate std;
use super::super::*;
use crate::value::typework::{materialize, Work};
use alloc::boxed::Box;

fn deep(depth: usize) -> Type {
    let mut ty = Type::Unit;
    for _ in 0..depth {
        ty = Type::Not(Box::new(ty));
    }
    ty
}
fn small_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}
fn copy_failure_source(
    body: usize,
    with_guards: bool,
) -> crate::value::Closure {
    let mut predicate = hir::Predicate::Nonzero { when_integer: true };
    for _ in 0..20_000 {
        predicate = hir::Predicate::Not(Box::new(predicate));
    }
    let guards = if with_guards {
        vec![
            crate::value::Guard {
                spot: 0,
                entry: 0,
                predicate: hir::Predicate::Nonzero { when_integer: true },
                witnesses: Rc::from([]),
            },
            crate::value::Guard {
                spot: 1,
                entry: 0,
                predicate: hir::Predicate::All(vec![
                    hir::Predicate::Nonzero { when_integer: true },
                    predicate,
                ]),
                witnesses: Rc::from([]),
            },
        ]
    } else {
        drop(crate::hir::owned::Predicates(vec![predicate]));
        Vec::new()
    };
    crate::value::Closure {
        body,
        captures: vec![Value::Int(3)],
        meanings: vec![deep(20_000)],
        filled: vec![Value::Int(7)],
        guards,
    }
}

#[test]
fn guarded_copy_late_budget_failure_drains_deep_owned_forests() {
    small_stack(|| {
        // Copy-engine metadata only: no parsing, prelude or executable body.
        let program = crate::mir::Program {
            host_contracts: None,
            tables: Rc::new(core::cell::RefCell::new(hir::Tables::default())),
            bodies: vec![crate::mir::Body {
                node: 0,
                arity: 0,
                captures: 0,
                binding: None,
                hidden: vec![0],
                locals: Vec::new(),
                blocks: Vec::new(),
            }],
            receiver_adapters: Vec::new(),
            receiver_contexts: Vec::new(),
            constants: Vec::new(),
            definitions: Vec::new(),
            tests: Vec::new(),
            inits: Vec::new(),
            globals: Vec::new(),
            main: 0,
            input: None,
        };
        let tables = program.tables.borrow();
        let prefix_work = Work::new(None);
        let prefix_source = copy_failure_source(program.main, false);
        let prefix_copy = copy_guarded_closure(
            &prefix_source,
            &program,
            &tables,
            &prefix_work,
        )
        .unwrap();
        drop(prefix_copy);
        drop(prefix_source);
        let source = copy_failure_source(program.main, true);
        let first = Work::new(None);
        drop(copy_guard(&source.guards[0], &tables, &first).unwrap());
        let second = Work::new(None);
        drop(copy_guard(&source.guards[1], &tables, &second).unwrap());
        let prefix = prefix_work
            .spent()
            .checked_add(u64::try_from(source.guards.len()).unwrap())
            .unwrap();
        let later = prefix
            .checked_add(first.spent())
            .unwrap()
            .checked_add(second.spent() / 2)
            .unwrap();
        assert!(
            later > prefix + first.spent() + 8,
            "later failure follows the second guard's first built child"
        );
        assert!(later < prefix + first.spent() + second.spent());
        let final_finish = prefix
            .checked_add(first.spent())
            .unwrap()
            .checked_add(second.spent())
            .unwrap()
            .checked_sub(1)
            .unwrap();
        for allowance in [prefix, later, final_finish] {
            let work = Work::new(Some(allowance));
            let result =
                copy_guarded_closure(&source, &program, &tables, &work);
            assert!(matches!(result, Err(Reason::Budget)));
            assert_eq!(work.spent(), allowance);
        }
        let work = Work::new(None);
        let copied =
            copy_guarded_closure(&source, &program, &tables, &work).unwrap();
        assert_eq!(copied.guards.len(), 2);
        assert_eq!(work.spent(), prefix + first.spent() + second.spent());
        drop(copied);
        drop(source);
    });
}

#[test]
fn resource_partial_builder_and_last_descriptor_drop_are_iterative() {
    small_stack(|| {
        let input = Forest(vec![Type::Tuple(vec![deep(5000), deep(5000)])]);
        let work = Work::new(Some(20_000));
        assert!(matches!(
            materialize(
                &input.0[0],
                &[],
                &[],
                &hir::Tables::default(),
                &work,
                &mut Ok
            ),
            Err(Reason::Budget)
        ));
        assert_eq!(work.spent(), 20_000);
        let descriptor = ResourceType(Rc::new(Descriptor {
            root: Forest(vec![Type::Meaning {
                index: 0,
                arguments: vec![deep(5000)],
            }]),
            stamps: vec![Rc::new(())],
        }));
        let last = descriptor.clone();
        drop(descriptor);
        drop(last);
    });
}
#[test]
fn resource_selection_guards_rejected_and_unselected_deep_bindings() {
    small_stack(|| {
        let input = Forest(vec![deep(5000)]);
        let work = Work::new(None);
        let mut tables = hir::Tables::default();
        tables.dispatch.push(hir::Dispatch {
            label: "member".into(),
            rows: vec![
                hir::DispatchRow {
                    input_contract: None,
                    ty: Type::Unit,
                    declared_arity: Some(0),
                    receiver: Type::Parameter(0),
                    receiver_spot: None,
                    argument: None,
                    target: hir::Implementation::Declared(0),
                },
                hir::DispatchRow {
                    input_contract: None,
                    ty: Type::Unit,
                    declared_arity: None,
                    receiver: Type::Parameter(1),
                    receiver_spot: None,
                    argument: None,
                    target: hir::Implementation::Field(0),
                },
            ],
        });
        let selected = select(&tables, 0, &input.0[0], None, &work)
            .unwrap()
            .unwrap();
        assert_eq!(selected.row, 1);
        drop(selected);
        let pattern = Type::Tuple(vec![Type::Parameter(0), Type::Parameter(0)]);
        let mut input_copy =
            materialize(&input.0[0], &[], &[], &tables, &work, &mut Ok)
                .unwrap();
        let actual = Forest(vec![Type::Tuple(vec![
            input_copy.0.pop().unwrap(),
            Type::Unit,
        ])]);
        assert!(
            !matches(&pattern, &actual.0[0], &mut Vec::new(), &work).unwrap()
        );
    });
}
