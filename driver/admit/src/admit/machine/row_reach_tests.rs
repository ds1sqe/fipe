//! Which function values read code counts as made by the calling body. The
//! bodies are written by hand, as compile emits few of these forms.
use super::row_reach::Reach;
use super::{checked_native, hir, Rc, RunMeter, Type};
use crate::admit::RunLimits;
use crate::mir::{
    Block, Body, Callee, Local, Operand, Program, Rvalue, Statement,
    Terminator, Witness,
};
use crate::value::{Closure, Value};
use crate::vm::natives::Callback;
use alloc::{vec, vec::Vec};

fn compiled(text: &str) -> Program {
    let mut source = crate::admit::producer::CheckedSession::new(
        crate::decl::Declarations::new(),
        crate::check::Options::default(),
        crate::admit::Limits::default(),
        crate::admit::ProducerLimits::default(),
    )
    .unwrap();
    let crate::embed::Outcome::Done(Ok(report)) = source.line(text) else {
        panic!("no file modules are used")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let mut program = report.into_executable().unwrap().0.program.clone();
    // The session takes its own tables back when it is dropped.
    let tables = program.tables.borrow().clone();
    program.tables = Rc::new(core::cell::RefCell::new(tables));
    program
}

fn body(arity: usize, blocks: Vec<(Vec<Statement>, Terminator)>) -> Body {
    let local = || Local {
        ty: Type::Unit,
        slot: None,
    };
    Body {
        node: 0,
        arity,
        captures: 0,
        binding: None,
        hidden: Vec::new(),
        locals: (0..9).map(|_| local()).collect(),
        blocks: blocks
            .into_iter()
            .map(|(statements, terminator)| Block {
                nodes: vec![0; statements.len() + 1],
                statements,
                terminator,
            })
            .collect(),
    }
}

const fn call(callee: Callee, args: Vec<Operand>, target: usize) -> Terminator {
    Terminator::Call {
        callee,
        args,
        meanings: Vec::new(),
        dest: 8,
        target,
    }
}

const X: Operand = Operand::Local(7);
const F: Operand = Operand::Local(2);

/// Whether read code may call any function, when it is one body of `blocks`
/// that takes one argument, the local 1. Two more bodies take one and two.
fn any(
    program: &Program,
    blocks: impl Fn(usize, usize) -> Vec<(Vec<Statement>, Terminator)>,
) -> bool {
    let mut program = program.clone();
    let one = program.bodies.len();
    let end = || vec![(Vec::new(), Terminator::Return)];
    program.bodies.push(body(1, end()));
    program.bodies.push(body(2, end()));
    let mut blocks = blocks(one, one + 1);
    blocks.push((Vec::new(), Terminator::Return));
    program.bodies.push(body(1, blocks));
    program.receiver_contexts.resize(program.bodies.len(), None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let mut reach = Reach::new(&program, &meter).unwrap();
    reach.body(one + 2).unwrap();
    reach.any_function
}

const fn closure(body: usize) -> Rvalue {
    Rvalue::Closure {
        body,
        captures: Vec::new(),
        meanings: Vec::new(),
    }
}

/// A body that writes the local 2 by `writes` and calls it with `count`
/// arguments.
fn written(
    program: &Program,
    writes: impl Fn(usize, usize) -> Vec<Rvalue>,
    count: usize,
) -> bool {
    any(program, |one, two| {
        let writes = writes(one, two)
            .into_iter()
            .map(|value| Statement::Assign(2, value))
            .collect();
        vec![(writes, call(Callee::Value(F), vec![X; count], 1))]
    })
}

#[test]
fn a_function_the_body_made_is_known_for_the_arguments_it_takes() {
    let program = compiled("k = 1\nk");
    let other = || Rvalue::Use(Operand::Local(1));
    for (writes, count, expected) in [
        ((|one, _| vec![closure(one)]) as fn(_, _) -> _, 1, false),
        (|one, _| vec![closure(one)], 2, true),
        (|_, two| vec![closure(two)], 1, false),
        // The fewest of two writes, in either order.
        (|one, two| vec![closure(one), closure(two)], 1, false),
        (|one, two| vec![closure(one), closure(two)], 2, true),
        (|one, two| vec![closure(two), closure(one)], 2, true),
        (|_, _| vec![Rvalue::Use(Operand::Capture(0))], 1, true),
        (|_, _| vec![Rvalue::Use(Operand::Global(0))], 1, true),
        (|_, _| vec![Rvalue::Field(Operand::Local(3), 0)], 1, true),
    ] {
        assert_eq!(written(&program, writes, count), expected);
    }
    assert!(written(&program, |one, _| vec![closure(one), other()], 1));
    assert!(written(&program, |one, _| vec![other(), closure(one)], 1));
}

#[test]
fn a_parameter_and_the_result_of_a_call_are_not_made() {
    let program = compiled("1");
    for local in [1, 8] {
        assert!(any(&program, |one, _| {
            let write = |at| Statement::Assign(at, closure(one));
            let called = Callee::Value(Operand::Local(local));
            vec![
                (
                    vec![write(2), write(local)],
                    call(Callee::Value(F), vec![X], 1),
                ),
                (Vec::new(), call(called, vec![X], 2)),
            ]
        }));
    }
}

#[test]
fn a_later_write_reaches_an_earlier_read_through_a_loop() {
    let program = compiled("1");
    assert!(any(&program, |one, _| vec![
        (
            vec![Statement::Assign(3, closure(one))],
            Terminator::Goto(1)
        ),
        (
            vec![
                Statement::Assign(2, Rvalue::Use(Operand::Local(3))),
                Statement::Assign(3, Rvalue::Use(Operand::Local(1))),
            ],
            call(Callee::Value(F), vec![X], 1),
        ),
    ]));
}

#[test]
fn an_admitted_argument_keeps_its_function_known() {
    let program = compiled("1");
    let admitted = |part, function: fn(usize) -> Rvalue| {
        any(&program, |one, _| {
            let admit = Rvalue::Admit {
                values: [F, X],
                spot: 0,
            };
            let writes = vec![
                Statement::Assign(2, function(one)),
                Statement::Assign(3, admit),
                Statement::Assign(4, Rvalue::Field(Operand::Local(3), part)),
            ];
            let called = Callee::Value(Operand::Local(4));
            vec![(writes, call(called, vec![X], 1))]
        })
    };
    assert!(!admitted(0, closure));
    assert!(admitted(1, closure));
    assert!(admitted(0, |_| Rvalue::Use(Operand::Local(1))));
}

#[test]
fn a_constant_function_takes_what_is_not_filled() {
    let mut program = compiled("1");
    let one = program.bodies.len();
    program.constants.push(Value::Function(Rc::new(Closure {
        // The body of two arguments that `any` adds.
        body: one + 1,
        captures: Vec::new(),
        meanings: Vec::new(),
        filled: vec![Value::Unit],
        guards: Vec::new(),
    })));
    let constant = Operand::Const(program.constants.len() - 1);
    for (count, expected) in [(1, false), (2, true)] {
        let found = any(&program, |_, _| {
            vec![(Vec::new(), call(Callee::Value(constant), vec![X; count], 1))]
        });
        assert_eq!(found, expected, "{count}");
    }
}

#[test]
fn a_native_is_given_a_known_function_or_calls_any() {
    let program = compiled("([1].fold 0 (a n => a + n), [1].map (n => n))");
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let named = |callback| {
        let count = program.tables.borrow().declarations.len();
        (0..count)
            .find(|at| {
                checked_native(&program, *at, &meter)
                    .is_ok_and(|native| native.callback() == Some(callback))
            })
            .unwrap()
    };
    let given =
        |callback, args: &[Operand], write: fn(usize, usize) -> Rvalue| {
            any(&program, |one, two| {
                vec![(
                    vec![Statement::Assign(2, write(one, two))],
                    call(Callee::Native(named(callback)), args.to_vec(), 1),
                )]
            })
        };
    let (one, two): (fn(_, _) -> _, fn(_, _) -> _) =
        (|one, _| closure(one), |_, two| closure(two));
    assert!(!given(Callback::Map, &[F, X], one));
    assert!(given(Callback::Map, &[X, F], one));
    assert!(!given(Callback::Fold, &[X, F, X], two));
    // Fold applies the result of a function of one argument again.
    assert!(given(Callback::Fold, &[X, F, X], one));
    assert!(given(Callback::Fold, &[X], two));
}

#[test]
fn a_constant_and_a_stored_value_are_read_for_their_functions() {
    let mut program = compiled("k = 1\nk");
    let main = program.main;
    program
        .constants
        .push(Value::Tuple(Rc::new(vec![Value::Function(Rc::new(
            Closure {
                body: main,
                captures: Vec::new(),
                meanings: Vec::new(),
                filled: Vec::new(),
                guards: Vec::new(),
            },
        ))])));
    let constant = Operand::Const(program.constants.len() - 1);
    program.globals = vec![Some(main)];
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    for operand in [constant, Operand::Global(0)] {
        let mut reach = Reach::new(&program, &meter).unwrap();
        reach.operands(&[operand]).unwrap();
        assert!(reach.bodies[main], "{operand:?}");
        // A global that has a body may hold a value of an earlier line.
        let stored: &[usize] = match operand {
            Operand::Global(_) => &[0],
            _ => &[],
        };
        assert_eq!(reach.stored, stored);
    }
}

/// The member `label` of `program`, and whether its call with `count`
/// arguments may call any function.
fn dispatched(program: &Program, label: &str, count: usize) -> bool {
    let member = program
        .tables
        .borrow()
        .dispatch
        .iter()
        .position(|dispatch| dispatch.label == label)
        .unwrap();
    any(program, |_, _| {
        let callee = Callee::Dispatch {
            member,
            witness: Witness::Meaning(Type::Unit),
        };
        vec![(Vec::new(), call(callee, vec![X; count], 1))]
    })
}

#[test]
fn a_row_given_more_arguments_than_it_takes_calls_any_function() {
    let written = "type M { n: Integer }\nimpl M { op: Self -> Integer -> Integer = self => (x => x) }\nget = m => m.op\nget (M 1)";
    let field = "type E { op: Integer }\nget = e => e.op\nget (E 1)";
    for text in [written, field] {
        let program = compiled(text);
        assert!(!dispatched(&program, "op", 1), "{text}");
        assert!(dispatched(&program, "op", 2), "{text}");
    }
    let program = compiled("x: Show = 1\nshow x");
    assert!(!dispatched(&program, "show", 1));
    assert!(dispatched(&program, "show", 2));
    // A native row calls a function that this call does not show.
    let program = compiled("total: Items<Integer> c => c -> Integer = v => v.fold 0 (a n => a + n)\ntotal [1]");
    assert!(dispatched(&program, "fold", 3));
    // A member written as a value takes none.
    let mut program = compiled("type M: Show { n: Integer }\nimpl M: Show { show = self => \"m\" }\nx: Show = M 1\nshow x");
    let walks = |program: &Program| {
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut reach = Reach::new(program, &meter).unwrap();
        reach.label("show").unwrap();
        (reach.any_function, reach.stored)
    };
    assert_eq!(walks(&program), (false, vec![]));
    let index = {
        let tables = program.tables.borrow();
        let mut rows =
            tables.dispatch.iter().flat_map(|dispatch| &dispatch.rows);
        rows.find_map(|row| match row.target {
            hir::Implementation::Definition { index, .. } => Some(index),
            _ => None,
        })
        .unwrap()
    };
    program.definitions[index] = None;
    assert_eq!(walks(&program), (true, vec![index]));
}

#[test]
fn the_adapter_of_a_row_is_read_and_takes_its_own_arguments() {
    let mut program = compiled("type M { n: Integer }\nimpl M { op: Integer -> Self -> Integer = x self => x }\nget = m => m.op\n(get (M 1)) 2");
    let adapter = program.receiver_adapters[0].clone();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let fewest = |program: &Program| {
        let mut reach = Reach::new(program, &meter).unwrap();
        let fewest = reach.member(adapter.member).unwrap();
        assert!(reach.bodies[adapter.body]);
        fewest
    };
    assert_eq!(fewest(&program), 2);
    program.bodies[adapter.body].arity = 1;
    assert_eq!(fewest(&program), 1);
}

#[test]
fn the_tests_of_an_input_contract_are_read() {
    let mut program = compiled(
        "type P: Integer where (self % 2) == 0\nf: P -> Integer = p => p\ng: Integer -> Integer = n => f n\ng 2",
    );
    let test = program.tests.iter().copied().flatten().next().unwrap();
    let entry = program
        .tables
        .borrow()
        .entries
        .iter()
        .position(|entry| {
            !matches!(entry.predicate, hir::Predicate::Function { .. })
        })
        .unwrap();
    let end = vec![(Vec::new(), Terminator::Return)];
    program.bodies.push(body(1, end));
    program.receiver_contexts.resize(program.bodies.len(), None);
    let last = program.bodies.len() - 1;
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    for contract in [None, Some(entry)] {
        program.receiver_contexts[last] = Some(crate::mir::ReceiverContext {
            input_contract: contract,
            input_parameters: Vec::new(),
            receiver_meaning: 0,
            comparison: crate::mir::ReceiverComparison::Other,
            protocol_result: None,
        });
        let mut reach = Reach::new(&program, &meter).unwrap();
        reach.body(last).unwrap();
        assert_eq!(reach.bodies[test], contract.is_some());
    }
}
