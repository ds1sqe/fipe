extern crate std;
use super::super::{
    pending::Pending,
    resource::{copy_closure, copy_predicates},
    walk::Walk,
    BodyFrame, Frame, NativeFrame, Return,
};
use super::*;
use crate::{
    hir::{
        owned::{Forest, Predicates},
        Predicate, Type,
    },
    value::{Closure, Value},
};
use alloc::{boxed::Box, vec, vec::Vec};

const DEPTH: usize = 20_000;

fn deep() -> Type {
    (0..DEPTH).fold(Type::Unit, |ty, _| Type::Not(Box::new(ty)))
}

fn native(pending: Pending) -> Frame {
    Frame::Native(NativeFrame {
        node: 0,
        pending,
        back: Return::Continue,
        result: None,
    })
}

/// Each place where the machine owns a type or a test and does not share it.
/// None of these is run.
#[test]
fn a_copy_of_deep_types_and_tests_needs_no_deep_stack() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let ty = || Some(Forest(vec![deep()]));
            let (a, b) = (Value::Int(1), Value::Int(2));
            let mut machine = Machine::new(None);
            machine.frames.push(Frame::Body(BodyFrame {
                body: 0,
                block: 0,
                statement: 0,
                locals: vec![a.clone()],
                captures: Vec::new(),
                meanings: vec![deep(), Type::Unit],
                back: Return::Finish,
                announced: None,
            }));
            for walk in [
                Walk::eq(a.clone(), b.clone()).with_type(ty()),
                Walk::cmp(a.clone(), b).with_type(ty()),
                Walk::show(a).with_type(ty()),
                Walk::default(deep()),
            ] {
                machine.frames.push(native(Pending::Walk(walk)));
            }
            for original_first in [false, true] {
                let mut copy = machine.copy();
                assert_eq!(copy.frames.len(), machine.frames.len());
                let other = machine.copy();
                if original_first {
                    core::mem::swap(&mut machine, &mut copy);
                }
                drop(copy);
                drop(other);
            }

            let closure = Closure {
                body: 0,
                captures: Vec::new(),
                meanings: vec![deep()],
                filled: vec![Value::Int(3)],
                guards: Vec::new(),
            };
            let copy = copy_closure(&closure);
            drop(closure);
            assert_eq!(copy.meanings.len(), 1);
            assert_eq!(copy.filled, [Value::Int(3)]);

            let leaf = Predicate::Test {
                index: 0,
                meanings: vec![deep()],
            };
            let test =
                (0..DEPTH).fold(leaf, |test, _| Predicate::Not(Box::new(test)));
            let tests = Predicates(vec![test]);
            let copy = Predicates(copy_predicates(&tests.0));
            drop(tests);
            assert_eq!(copy.0.len(), 1);
        })
        .unwrap()
        .join()
        .unwrap();
}
