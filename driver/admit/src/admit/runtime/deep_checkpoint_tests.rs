//! A checkpoint taken while a host call waits inside a walk, where the types
//! that the walk and the generic bodies carry are 20,000 levels deep. The
//! parser makes no such type, so the test puts it in place of the argument of
//! a type whose values do not show it.
use super::test_host::{checked, offers, request, session, Host, IO};
use super::CheckedMachine;
use crate::{
    admit::RunLimits,
    embed::Reply,
    hir::Type,
    value::Value,
    vm::{
        pending::Pending,
        walk::{Order, Piece, Walk},
        Fault, Frame, Stop,
    },
};
use alloc::{boxed::Box, format, vec::Vec};

extern crate std;

const DEPTH: usize = 20_000;

fn deep() -> Type {
    (0..DEPTH).fold(Type::Unit, |ty, _| Type::Not(Box::new(ty)))
}

fn depth(mut ty: &Type) -> usize {
    let mut depth = 0;
    while let Type::Not(inner) = ty {
        ty = inner;
        depth += 1;
    }
    depth
}

/// The argument of each `Tagged` in the frames: in the bodies that run at it,
/// and in the parts that the walk has still to visit.
fn arguments(frames: &mut [Frame]) -> (Vec<&mut Type>, Vec<&mut Type>) {
    let (mut bodies, mut walked) = (Vec::new(), Vec::new());
    for frame in frames {
        let types: Vec<_> = match frame {
            Frame::Body(frame) => {
                bodies.extend(&mut frame.meanings);
                continue;
            }
            Frame::Native(frame) => match &mut frame.pending {
                Pending::Walk(Walk::Eq { work }) => {
                    work.iter_mut().map(|(_, _, ty)| ty).collect()
                }
                Pending::Walk(Walk::Cmp { work }) => work
                    .iter_mut()
                    .filter_map(|item| match item {
                        Order::Pair(_, _, ty) => Some(ty),
                        Order::Decided(_) => None,
                    })
                    .collect(),
                Pending::Walk(Walk::Show { work, .. }) => work
                    .iter_mut()
                    .filter_map(|piece| match piece {
                        Piece::Value(_, _, ty) => Some(ty),
                        Piece::Text(_) => None,
                    })
                    .collect(),
                _ => continue,
            },
        };
        for ty in types.into_iter().flatten().flat_map(|ty| &mut ty.0) {
            if let Type::Meaning { arguments, .. } = ty {
                walked.extend(arguments);
            }
        }
    }
    (bodies, walked)
}

fn finish(
    machine: &mut CheckedMachine<'_, Host, Reply>,
) -> (Result<Value, Fault>, u64) {
    let (mut host, limits) = (Host::default(), RunLimits::default());
    loop {
        match machine.next_stop(limits).unwrap() {
            Stop::Done(end) => return (end, machine.charged()),
            Stop::Request(_) => {
                let (call, reply) =
                    machine.dispatch(&mut host, limits).unwrap().into_parts();
                machine.answer(&call, reply, limits).unwrap();
            }
            _ => (),
        }
    }
}

fn goes_on_from_the_middle_of(walk: &str) {
    let text = format!(
        "use io\ntype Tagged<T>: Eq & Ord & Show {{ x: Integer }}\n\
         impl Tagged<a>: Eq {{ eq = other self => \
         self.x * (io.read ()) == other.x }}\n\
         impl Tagged<a>: Ord {{ cmp = other self => \
         (self.x * (io.read ())).cmp other.x }}\n\
         impl Tagged<a>: Show {{ show = self => show (self.x + (io.read ())) }}\n\
         walk: a -> Tagged<a> -> Tagged<a> -> String = tag one two => \
         {{ xs = [one, two, one]\nshow ({walk}) }}\nwalk True (Tagged 1) (Tagged 2)"
    );
    let modules = [("io", IO)];
    let mut source = session(&modules);
    let code = checked(&mut source, &text);
    let offers = offers(&modules, &["read"], None);
    let mut machine = CheckedMachine::new(offers, None).at_call();
    let limits = RunLimits::default();
    machine.begin(&code, limits).unwrap();
    let plain = finish(&mut machine);
    assert!(plain.0.is_ok(), "{plain:?}");

    machine.begin(&code, limits).unwrap();
    request(&mut machine);
    let (bodies, walked) = arguments(&mut machine.machine.frames);
    assert!(!bodies.is_empty(), "{walk}");
    assert!(!walked.is_empty(), "{walk}");
    for ty in bodies.into_iter().chain(walked) {
        *ty = deep();
    }
    let kept = machine.checkpoint().unwrap();
    let mut started = kept.start(None);
    let (bodies, walked) = arguments(&mut started.machine.frames);
    for ty in bodies.into_iter().chain(walked) {
        assert_eq!(depth(ty), DEPTH, "{walk}");
    }
    // The run pays for the size of its types, the copies do not.
    let ended = finish(&mut started);
    assert_eq!(ended.0, plain.0, "{walk}");
    drop(started);
    assert_eq!(finish(&mut machine), ended, "{walk}");
    drop(machine);
    // One that ends before its run does.
    drop(kept.start(None));
    assert_eq!(finish(&mut kept.start(None)), ended, "{walk}");
}

#[test]
fn a_walk_over_deep_types_goes_on_from_its_host_call_on_a_small_stack() {
    // The source is checked on a stack of its own size; only the types that
    // the test puts in are deep.
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            goes_on_from_the_middle_of("xs");
            goes_on_from_the_middle_of("xs == xs");
            goes_on_from_the_middle_of("xs < xs");
        })
        .unwrap()
        .join()
        .unwrap();
}
