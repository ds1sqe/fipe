//! Guard witnesses retained beyond a function return.
use super::*;

fn beyond_return_guard_case(sorted: bool) {
    use fipe::{
        embed::Reply,
        value::Value,
        vm::{Frame, Stop},
    };
    let mut declarations = Declarations::new();
    declarations.module("host", BEYOND_RETURN_HOST).unwrap();
    let module = parse(lex(BEYOND_RETURN_SOURCE)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("public beyond-arity guarded factory producer");
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(1 << 20));
    machine.begin(&program);
    let joined = machine.program().unwrap();
    let (test, test_body) =
        sorted_runtime_test_identity(joined, BEYOND_RETURN_SOURCE);
    let (apply, go, call_node) = beyond_return_bodies(joined);
    let mut before = None;
    let mut factory_seen = false;
    let mut tested = std::collections::BTreeSet::new();
    let mut requests = Vec::new();
    let mut finished = false;
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        observe_sorted_integer_witnesses(&machine, test_body, &mut tested);
        if let (Some((factory, _)), Some(Frame::Body(frame))) =
            (&before, machine.frames().last())
        {
            if frame.body == *factory {
                factory_seen = true;
            }
        }
        if matches!(&stop, Stop::Before(_)) {
            if let Some(observed) = observe_beyond_return_operand(
                &machine, apply, go, test, call_node,
            ) {
                assert!(before.is_none(), "one saturated factory transition");
                before = Some(observed);
            }
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(request) => {
                if requests.len() < 3 {
                    assert!(tested.is_empty(), "future Sorted argument is not tested before factory returns and relay");
                }
                let reply = beyond_return_reply(
                    &machine,
                    &request,
                    sorted,
                    before.as_ref(),
                    factory_seen,
                    test,
                    &mut requests,
                );
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Done(result) => {
                assert!(before.is_some(), "actual guarded factory operand");
                assert!(factory_seen, "actual factory body executed");
                assert!(!tested.is_empty(), "actual returned guard executes Sorted with creator Integer");
                if sorted {
                    assert_eq!(result, Ok(Value::Int(7)));
                    assert_eq!(requests, ["items", "made", "relay", "after"]);
                } else {
                    let fault = result.unwrap_err();
                    assert_sorted_runtime_failure(
                        machine.program().unwrap(),
                        &fault,
                        test,
                    );
                    assert_eq!(requests, ["items", "made", "relay"]);
                }
                finished = true;
                break;
            }
        }
    }
    assert!(finished, "bounded actual beyond-arity guard proof finishes");
}

#[test]
fn beyond_return_sorted_guard_shares_creator_witnesses() {
    beyond_return_guard_case(true);
}

#[test]
fn beyond_return_unsorted_guard_refuses_with_shared_creator_witnesses() {
    beyond_return_guard_case(false);
}
