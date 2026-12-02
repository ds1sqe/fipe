use super::super::*;
use crate::value::typework::{predicate::copy_predicate, Work};

fn session_copy_program(fixed: bool, integer: &Type) -> crate::mir::Program {
    let mut tables = hir::Tables {
        meanings: vec![
            hir::Meaning {
                parameter_kinds: Vec::new(),
                resource: false,
                label: "Integer".into(),
                namespace: 0,
                parameters: Vec::new(),
                constructors: Vec::new(),
            },
            hir::Meaning {
                parameter_kinds: Vec::new(),
                resource: false,
                label: "Box".into(),
                namespace: 0,
                parameters: Vec::new(),
                constructors: Vec::new(),
            },
        ],
        ..Default::default()
    };
    tables
        .session_meanings
        .push(fixed.then_some(integer.clone()));
    crate::mir::Program {
        host_contracts: None,
        tables: Rc::new(core::cell::RefCell::new(tables)),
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
    }
}

#[test]
fn guarded_closure_session_meanings_are_semantic_but_test_syntax_is_raw() {
    for fixed in [false, true] {
        let integer = hir::Type::Meaning {
            index: 0,
            arguments: Vec::new(),
        };
        let raw = hir::Type::Meaning {
            index: 1,
            arguments: vec![hir::Type::Session(0)],
        };
        let program = session_copy_program(fixed, &integer);
        // Private copy-engine input, not a public compiler-produced closure.
        let source = crate::value::Closure {
            body: 0,
            captures: Vec::new(),
            meanings: vec![raw.clone()],
            filled: Vec::new(),
            guards: vec![crate::value::Guard {
                spot: 0,
                entry: 0,
                predicate: hir::Predicate::Test {
                    index: 0,
                    meanings: vec![hir::Type::Session(0)],
                },
                witnesses: Rc::from([]),
            }],
        };
        let tables = program.tables.borrow();
        let work = Work::new(None);
        let copy =
            copy_guarded_closure(&source, &program, &tables, &work).unwrap();
        let expected_meaning = if fixed {
            hir::Type::Meaning {
                index: 1,
                arguments: vec![integer],
            }
        } else {
            raw.clone()
        };
        assert_eq!(copy.meanings, [expected_meaning]);
        assert_eq!(source.meanings.as_slice(), core::slice::from_ref(&raw));
        assert_eq!(copy.guards[0].predicate, source.guards[0].predicate);
        assert!(Rc::ptr_eq(
            &copy.guards[0].witnesses,
            &source.guards[0].witnesses
        ));
        let expected = if fixed { 15 } else { 13 };
        assert_eq!(
            work.spent(),
            expected,
            "fixed={fixed}, exact semantic-copy events"
        );
        let raw_work = Work::new(None);
        let raw_copy =
            copy_predicate(&source.guards[0].predicate, &tables, &raw_work)
                .unwrap();
        assert_eq!(
            raw_copy.0,
            [hir::Predicate::Test {
                index: 0,
                meanings: vec![hir::Type::Session(0)]
            }]
        );
        assert_eq!(
            raw_work.spent(),
            4,
            "raw syntax never follows the fixed Session"
        );
        let short = Work::new(Some(expected - 1));
        assert!(matches!(
            copy_guarded_closure(&source, &program, &tables, &short),
            Err(Reason::Budget)
        ));
        assert_eq!(short.spent(), expected - 1);
        assert_eq!(source.meanings, [raw]);
    }
}
