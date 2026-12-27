use super::*;
use crate::{host::Host, ops::State};
use fipe_base::token;
use fipe_check::check;
use fipe_lex::lex;
use fipe_parse::parse;
use fipe_semantic::decl;

#[test]
fn dynamic_value_members_use_the_same_global_as_static_reads() {
    let ast = parse::parse(lex::lex(
        "type Leaf: Default { n: Integer = 5 }\n\
             impl Leaf: Default { default = Leaf 73 }\n\
             (Leaf.default).n",
    ))
    .unwrap();
    let unit = check::check(
        &ast,
        &decl::Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    let program = check::program(&unit);
    let definition = program
        .globals
        .iter()
        .position(Option::is_some)
        .expect("the written value has a global computation");
    let state = State::new(program, None, Host::unreached());
    start::test_with_state(state, || {
        let ctx = Ctx::get();
        assert!(matches!(
            definition_invoke(&ctx, definition, Vec::new(), Vec::new()),
            Invoke::Global(index) if index == definition
        ));
        start::with(|state| {
            assert!(state.globals[definition].is_none());
            state.globals[definition] = Some(Value::Int(73));
        });
        assert_eq!(
            invoke(&ctx, Invoke::Global(definition), 0).unwrap(),
            Value::Int(73)
        );
        assert!(matches!(
            definition_invoke(&ctx, definition, Vec::new(), Vec::new()),
            Invoke::Value(Value::Int(73))
        ));
        ctx.program.tables.borrow_mut().definitions[definition]
            .hidden
            .push(0);
        start::with(|state| state.globals[definition] = None);
        assert!(matches!(
            definition_invoke(&ctx, definition, Vec::new(), Vec::new()),
            Invoke::Body { .. }
        ));
        {
            let mut tables = ctx.program.tables.borrow_mut();
            tables.definitions[definition].hidden.clear();
            tables.definitions[definition].parameters.push(0);
        }
        assert!(matches!(
            definition_invoke(&ctx, definition, Vec::new(), Vec::new()),
            Invoke::Body { .. }
        ));
    });
}

fn source(body: usize, with_guards: bool) -> Closure {
    let mut meaning = hir::Type::Unit;
    let mut predicate = hir::Predicate::Nonzero { when_integer: true };
    for _ in 0..20_000 {
        meaning = hir::Type::Not(Box::new(meaning));
        predicate = hir::Predicate::Not(Box::new(predicate));
    }
    let guards = if with_guards {
        vec![
            Guard {
                spot: 0,
                entry: 0,
                predicate: hir::Predicate::Nonzero { when_integer: true },
                witnesses: Rc::from([]),
            },
            Guard {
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
        drop(predicates::OwnedPredicates(vec![predicate]));
        Vec::new()
    };
    Closure {
        body,
        captures: vec![Value::Int(3)],
        meanings: vec![meaning],
        filled: vec![Value::Int(7)],
        guards,
    }
}

fn copied(
    program: &mir::Program,
    source: &Closure,
    budget: Option<u64>,
) -> (Result<Closure, Faulted>, State) {
    let state = State::new(program.clone(), budget, Host::unreached());
    start::test_with_state(state, || {
        copied_guarded_closure(&Ctx::get(), source, 0)
    })
}

fn guard_cost(program: &mir::Program, guard: &Guard) -> u64 {
    let state = State::new(program.clone(), None, Host::unreached());
    let (copy, state) = start::test_with_state(state, || {
        predicates::copy_guard(&Ctx::get(), guard, 0)
    });
    drop(copy.unwrap());
    state.charged
}

#[test]
fn guarded_copy_late_budget_failure_drains_deep_owned_forests() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            // This metadata only locates Budget; no executable body is needed.
            let mut tables = hir::Tables::default();
            tables.nodes.push(hir::Node {
                namespace: 0,
                span: token::Span::default(),
                ty: hir::Type::Unit,
                kind: hir::Kind::Tuple(Vec::new()),
            });
            let program = mir::Program {
                host_contracts: None,
                tables: Rc::new(std::cell::RefCell::new(tables)),
                bodies: Vec::new(),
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
            let prefix_source = source(program.main, false);
            let (prefix_copy, prefix_state) =
                copied(&program, &prefix_source, None);
            drop(prefix_copy.unwrap());
            drop(prefix_source);
            let source = source(program.main, true);
            let first = guard_cost(&program, &source.guards[0]);
            let second = guard_cost(&program, &source.guards[1]);
            let prefix = prefix_state
                .charged
                .checked_add(u64::try_from(source.guards.len()).unwrap())
                .unwrap();
            let later = prefix
                .checked_add(first)
                .unwrap()
                .checked_add(second / 2)
                .unwrap();
            assert!(
                later > prefix + first + 8,
                "later failure follows the second guard's first built child"
            );
            assert!(later < prefix + first + second);
            let final_finish = prefix
                .checked_add(first)
                .unwrap()
                .checked_add(second)
                .unwrap()
                .checked_sub(1)
                .unwrap();
            for allowance in [prefix, later, final_finish] {
                let (result, state) =
                    copied(&program, &source, Some(allowance));
                assert!(result.is_err());
                assert!(matches!(
                    state.fault.as_ref().map(|fault| &fault.reason),
                    Some(Reason::Budget)
                ));
                assert_eq!(state.charged, allowance);
                assert_eq!(state.budget, Some(allowance));
            }
            let (copy, state) = copied(&program, &source, None);
            let copy = copy.unwrap();
            assert_eq!(copy.guards.len(), 2);
            assert_eq!(state.charged, prefix + first + second);
            drop(copy);
            drop(source);
            drop(prefix_state);
            drop(state);
        })
        .unwrap()
        .join()
        .unwrap();
}

fn session_copy_program(fixed: bool, integer: &hir::Type) -> mir::Program {
    let mut tables = hir::Tables::default();
    tables.nodes.push(hir::Node {
        namespace: 0,
        span: token::Span::default(),
        ty: hir::Type::Unit,
        kind: hir::Kind::Tuple(Vec::new()),
    });
    tables.meanings = vec![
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
    ];
    tables
        .session_meanings
        .push(fixed.then_some(integer.clone()));
    mir::Program {
        host_contracts: None,
        tables: Rc::new(std::cell::RefCell::new(tables)),
        bodies: Vec::new(),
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
        // Private copy-engine input; executable Unit startup does not create Session slots.
        let source = Closure {
            body: 0,
            captures: Vec::new(),
            meanings: vec![raw.clone()],
            filled: Vec::new(),
            guards: vec![Guard {
                spot: 0,
                entry: 0,
                predicate: hir::Predicate::Test {
                    index: 0,
                    meanings: vec![hir::Type::Session(0)],
                },
                witnesses: Rc::from([]),
            }],
        };
        let (copy, state) = copied(&program, &source, None);
        let copy = copy.unwrap();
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
            state.charged, expected,
            "fixed={fixed}, exact semantic-copy events"
        );
        let raw_state = State::new(program.clone(), None, Host::unreached());
        let (raw_copy, raw_state) = start::test_with_state(raw_state, || {
            predicates::copy_predicate(
                &Ctx::get(),
                &source.guards[0].predicate,
                0,
            )
        });
        assert_eq!(
            raw_copy.unwrap().0,
            [hir::Predicate::Test {
                index: 0,
                meanings: vec![hir::Type::Session(0)]
            }]
        );
        assert_eq!(
            raw_state.charged, 4,
            "raw syntax never follows the fixed Session"
        );
        let (short, short_state) =
            copied(&program, &source, Some(expected - 1));
        assert!(short.is_err());
        assert!(matches!(
            short_state.fault.as_ref().map(|fault| &fault.reason),
            Some(Reason::Budget)
        ));
        assert_eq!(short_state.charged, expected - 1);
        assert_eq!(source.meanings, [raw]);
    }
}

/// What a run leaves behind, a global and the value of a line, may be lists
/// directly in lists: the state lets them go without a deep stack.
#[test]
fn the_state_of_a_run_lets_nested_lists_go_on_a_small_stack() {
    let ends = || {
        let (_, program) =
            fipe_native::codec::Unit::new("()", vec![], vec![]).unwrap();
        let nested = || {
            (0..100_000).fold(Value::seq(Vec::new()), |layers, _| {
                Value::seq(vec![layers])
            })
        };
        let mut state = State::new(program, None, Host::unreached());
        state.globals.push(Some(nested()));
        state.lines.push((0, nested()));
        drop(state);
    };
    let small = std::thread::Builder::new().stack_size(2 << 20);
    small.spawn(ends).unwrap().join().unwrap();
}
