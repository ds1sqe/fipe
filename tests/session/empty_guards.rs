//! Empty guard associations during partial application and withdrawal.

use super::*;

const SESSION_EMPTY_HOST: &str = "pub type Box<T>: Ord { pub payload: Vec<T>, pub rank: Integer }\nimpl Box<a>: Eq { eq: Self -> (self: Self) -> Bool = other self => self.rank == other.rank }\nimpl Box<a>: Ord { cmp: Self -> (self: Self) -> Ordering = other self => self.rank.cmp other.rank }\npub relay: a -> a\npub items: [a; 2] -> Vec<a>\npub after: () -> Integer\npub load: () -> a\n";
const SESSION_EMPTY_SETUP: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Integer -> Sorted<a> -> Integer = n xs => host.after ()\napply_one = fn x y => {\n partial = fn x\n next = host.relay partial\n next y\n}\n";
const SESSION_EMPTY_PRODUCE: &str = "apply_one keep 7 (host.items boxes)\n";
const SESSION_EMPTY_FIX_CALL: &str = "fixed: [host.Box<Integer>; 2] = boxes\nloaded: Vec<host.Box<Integer>> -> Integer = host.load ()\nloaded (host.items fixed)\n";
struct SessionEmptyGuardSaved {
    function: std::rc::Rc<fipe::value::Closure>,
    guard: fipe::value::Guard,
    slot: usize,
    test: usize,
}

fn assert_session_empty_template(
    program: &fipe::mir::Program,
    saved: &SessionEmptyGuardSaved,
    unresolved: bool,
) {
    use fipe::hir::Type as IrType;
    assert!(
        saved.guard.witnesses.is_empty(),
        "empty association is real, not absence of semantic Guard"
    );
    let arguments =
        session_guard_test_arguments(&saved.guard.predicate, saved.test)
            .unwrap();
    let [IrType::Meaning { index, arguments }] = arguments else {
        panic!(
            "direct Test Box<Session>, not a Parameter template: {arguments:?}"
        )
    };
    let tables = program.tables.borrow();
    assert_eq!(tables.meanings[*index].label, "Box");
    assert_eq!(tables.namespaces[tables.meanings[*index].namespace], "host");
    assert!(
        matches!(arguments.as_slice(), [IrType::Session(slot)] if *slot == saved.slot),
        "immutable predicate must retain its live Session slot: {arguments:?}"
    );
    if unresolved {
        assert!(tables.session_meanings[saved.slot].is_none());
    } else {
        assert_session_guard_fixed_slot(&tables, saved.slot);
    }
}

fn assert_session_empty_partial(value: &Value, saved: &SessionEmptyGuardSaved) {
    let Value::Function(function) = value else {
        panic!("actual observed partial Function")
    };
    assert_eq!(function.body, saved.function.body);
    assert_eq!(function.filled, [Value::Int(7)]);
    let guard = function
        .guards
        .iter()
        .find(|guard| {
            guard.entry == saved.guard.entry
                && guard.spot == 1
                && session_guard_test_arguments(&guard.predicate, saved.test)
                    .is_some()
        })
        .expect("same actual semantic Guard");
    assert!(guard.witnesses.is_empty());
    assert!(
        std::rc::Rc::ptr_eq(&guard.witnesses, &saved.guard.witnesses),
        "same empty association Rc through partial and Host receipt"
    );
    assert_eq!(
        session_guard_test_arguments(&guard.predicate, saved.test),
        session_guard_test_arguments(&saved.guard.predicate, saved.test)
    );
}

fn session_empty_helper(program: &fipe::mir::Program) -> (usize, usize) {
    use fipe::{hir, mir};
    let tables = program.tables.borrow();
    let definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "apply_one"
                && tables.namespaces[definition.namespace] == "line 1"
        })
        .unwrap();
    let body = program.definitions[definition].expect("actual helper body");
    assert_eq!(program.bodies[body].arity, 3);
    assert!(
        !program.bodies[body]
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .any(|statement| {
                matches!(
                    statement,
                    mir::Statement::Assign(_, mir::Rvalue::Closure { .. })
                )
            }),
        "closed dynamic helper, not a generated wrapper"
    );
    let mut found = Vec::new();
    for block in &program.bodies[body].blocks {
        let mir::Terminator::Call {
            callee: mir::Callee::Value(_),
            args,
            dest,
            ..
        } = &block.terminator
        else {
            continue;
        };
        let Some(node) = block.nodes.last() else {
            continue;
        };
        let site = &tables.nodes[*node];
        if tables.namespaces[site.namespace] != "line 1"
            || SESSION_EMPTY_SETUP.get(site.span.start..site.span.end)
                != Some("fn x")
        {
            continue;
        }
        assert_eq!(args.len(), 1);
        assert!(matches!(
            program.bodies[body].locals[*dest].ty,
            hir::Type::Function { .. }
        ));
        let hir::Kind::Call { open, .. } = &site.kind else {
            panic!("actual fn x IR call")
        };
        assert!(open.is_empty());
        found.push(*node);
    }
    assert_eq!(found.len(), 1);
    (body, found[0])
}

fn observe_session_empty_raw(
    machine: &Machine,
    helper: usize,
    call_node: usize,
    test: usize,
) -> Option<SessionEmptyGuardSaved> {
    use fipe::{mir, vm::Frame};
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return None;
    };
    if frame.body != helper {
        return None;
    }
    let program = machine.program().unwrap();
    let block = &program.bodies[helper].blocks[frame.block];
    if frame.statement != block.statements.len() {
        return None;
    }
    let mir::Terminator::Call {
        callee: mir::Callee::Value(operand),
        args,
        ..
    } = &block.terminator
    else {
        return None;
    };
    if block.nodes.last() != Some(&call_node) {
        return None;
    }
    let mir::Operand::Local(local) = operand else {
        panic!("actual source-linked fn x requires its Local operand")
    };
    assert_eq!(args.len(), 1);
    let Value::Function(function) = &frame.locals[*local] else {
        panic!("actual raw Function operand")
    };
    assert_eq!(program.bodies[function.body].arity, 2);
    assert!(function.filled.is_empty());
    let tables = program.tables.borrow();
    let node = &tables.nodes[program.bodies[function.body].node];
    assert_eq!(tables.namespaces[node.namespace], "line 1");
    assert_eq!(
        SESSION_EMPTY_SETUP.get(node.span.start..node.span.end),
        Some("n xs => host.after ()")
    );
    let guard = function
        .guards
        .iter()
        .find(|guard| {
            session_guard_test_arguments(&guard.predicate, test).is_some()
        })
        .expect("creation attachment: real semantic Guard before partial");
    assert_eq!(guard.spot, 1);
    assert!(guard.witnesses.is_empty(), "creation attachment: live Session does not invent captured Parameter IDs");
    let arguments =
        session_guard_test_arguments(&guard.predicate, test).unwrap();
    let [meaning] = arguments else {
        panic!("one direct Test argument")
    };
    let slot = assert_session_guard_box(meaning, &tables, None);
    Some(SessionEmptyGuardSaved {
        function: std::rc::Rc::clone(function),
        guard: guard.clone(),
        slot,
        test,
    })
}

fn session_empty_creation_reply(
    machine: &Machine,
    request: &Request,
    saved: &mut Option<SessionEmptyGuardSaved>,
    requests: &mut Vec<String>,
    test_seen: bool,
    cmp_seen: bool,
) -> Value {
    let Request::Call {
        declaration,
        arguments,
        ..
    } = request
    else {
        panic!("actual creation request")
    };
    let label = machine.program().unwrap().tables.borrow().declarations
        [*declaration]
        .label
        .clone();
    requests.push(label.clone());
    match label.as_str() {
        "items" => {
            assert_eq!(requests.as_slice(), ["items"]);
            Value::seq(assert_session_empty_items(machine, arguments))
        }
        "relay" => {
            assert_eq!(requests.as_slice(), ["items", "relay"]);
            let saved = saved
                .as_mut()
                .expect("raw empty-context Guard observed before partial");
            let [value @ Value::Function(function)] = arguments.as_slice()
            else {
                panic!("actual partial at relay")
            };
            assert_session_empty_partial(value, saved);
            saved.function = std::rc::Rc::clone(function);
            value.clone()
        }
        "after" => {
            assert_eq!(requests.as_slice(), ["items", "relay", "after"]);
            assert_eq!(arguments, &[Value::Unit]);
            assert!(test_seen && cmp_seen, "unfixed Session Test and written rank cmp execute before after");
            Value::Int(7)
        }
        _ => panic!("unexpected creation effect {label}"),
    }
}

fn session_empty_creation_observation(
    machine: &Machine,
    helper: usize,
    saved: &SessionEmptyGuardSaved,
    final_called: &mut bool,
    observed: &mut [bool; 2],
) {
    use fipe::{mir, vm::Frame};
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return;
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    if frame.body == program.tests[saved.test].unwrap() {
        assert!(
            *final_called,
            "unfixed Test executes only after actual guarded next y call"
        );
        let hidden = &program.bodies[frame.body].hidden;
        assert!(!hidden.is_empty());
        assert_eq!(hidden.len(), frame.meanings.len());
        for meaning in &frame.meanings {
            assert_eq!(
                assert_session_guard_box(meaning, &tables, None),
                saved.slot
            );
        }
        observed[0] = true;
    }
    if tables
        .definitions
        .iter()
        .enumerate()
        .any(|(index, definition)| {
            definition.label == "cmp"
                && tables.namespaces[definition.namespace] == "host"
                && program.definitions[index] == Some(frame.body)
        })
    {
        observed[1] = true;
    }
    if frame.body != helper {
        return;
    }
    let block = &program.bodies[helper].blocks[frame.block];
    if frame.statement != block.statements.len() {
        return;
    }
    let mir::Terminator::Call {
        callee: mir::Callee::Value(mir::Operand::Local(local)),
        args,
        ..
    } = &block.terminator
    else {
        return;
    };
    let site = &tables.nodes[*block.nodes.last().unwrap()];
    if SESSION_EMPTY_SETUP.get(site.span.start..site.span.end) != Some("next y")
    {
        return;
    }
    assert_eq!(args.len(), 1);
    assert_session_empty_partial(&frame.locals[*local], saved);
    *final_called = true;
}

fn create_session_empty_guard(
    session: &mut Session,
    machine: &mut Machine,
) -> SessionEmptyGuardSaved {
    use fipe::vm::Stop;
    let setup =
        session_guard_line(session, SESSION_EMPTY_SETUP, "empty stage1 setup");
    assert!(matches!(
        machine.run(&check::program(setup.unit.as_ref().unwrap())),
        Outcome::Done(Ok(_))
    ));
    let weak = session_guard_line(
        session,
        SESSION_GUARD_WEAK,
        "empty stage2 weak Box array",
    );
    assert!(!weak.typed.as_ref().unwrap().session_variables.is_empty());
    assert!(matches!(
        machine.run(&check::program(weak.unit.as_ref().unwrap())),
        Outcome::Done(Ok(_))
    ));
    let produced = session_guard_line(
        session,
        SESSION_EMPTY_PRODUCE,
        "empty stage3 producer admission",
    );
    let program = check::program(produced.unit.as_ref().unwrap());
    machine.begin(&program);
    let joined = machine.program().unwrap();
    let test = session_guard_source_test(joined);
    let (helper, call_node) = session_empty_helper(joined);
    let mut saved = None;
    let mut final_called = false;
    let mut observed = [false; 2];
    let mut requests = Vec::new();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        if let Some(saved) = &saved {
            session_empty_creation_observation(
                machine,
                helper,
                saved,
                &mut final_called,
                &mut observed,
            );
        }
        if matches!(&stop, Stop::Before(_)) {
            if let Some(value) =
                observe_session_empty_raw(machine, helper, call_node, test)
            {
                assert!(
                    saved.replace(value).is_none(),
                    "one observed runtime partial transition"
                );
            }
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(request) => {
                let reply = session_empty_creation_reply(
                    machine,
                    &request,
                    &mut saved,
                    &mut requests,
                    observed[0],
                    observed[1],
                );
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Done(result) => {
                assert_eq!(
                    result,
                    Ok(Value::Int(7)),
                    "empty stage3 unfixed rank-only Guard run"
                );
                assert!(final_called && observed.into_iter().all(|seen| seen));
                assert_eq!(requests, ["items", "relay", "after"]);
                let saved = saved.expect(
                    "actual saved partial, not a manufactured Function",
                );
                assert_eq!(saved.function.filled, [Value::Int(7)]);
                assert_session_empty_template(
                    machine.program().unwrap(),
                    &saved,
                    true,
                );
                return saved;
            }
        }
    }
    panic!("empty stage3 bounded creation/partial/unfixed invocation")
}
fn session_empty_fix_reply(
    machine: &Machine,
    request: &Request,
    saved: &SessionEmptyGuardSaved,
    verdict: SessionGuardVerdict,
    requests: &mut Vec<String>,
) -> Value {
    let Request::Call {
        declaration,
        arguments,
        ..
    } = request
    else {
        panic!("empty fix actual request")
    };
    let label = machine.program().unwrap().tables.borrow().declarations
        [*declaration]
        .label
        .clone();
    requests.push(label.clone());
    match label.as_str() {
        "load" => {
            assert_eq!(requests.as_slice(), ["load"]);
            assert_eq!(arguments, &[Value::Unit]);
            assert_session_empty_template(
                machine.program().unwrap(),
                saved,
                false,
            );
            Value::Function(std::rc::Rc::clone(&saved.function))
        }
        "items" => {
            assert_eq!(requests.as_slice(), ["load", "items"]);
            let mut reply = assert_session_empty_items(machine, arguments);
            if matches!(verdict, SessionGuardVerdict::SortedFault) {
                reply.reverse();
            }
            Value::seq(reply)
        }
        "after" => {
            assert!(!matches!(verdict, SessionGuardVerdict::SortedFault));
            assert_eq!(requests.as_slice(), ["load", "items", "after"]);
            assert_eq!(arguments, &[Value::Unit]);
            if matches!(verdict, SessionGuardVerdict::HostFault) {
                Value::text("wrong")
            } else {
                Value::Int(7)
            }
        }
        _ => panic!("unexpected empty fix effect {label}"),
    }
}

fn observe_session_empty_fix(
    machine: &Machine,
    saved: &SessionEmptyGuardSaved,
    offset: usize,
    observed: &mut [bool; 3],
) {
    use fipe::{mir, vm::Frame};
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return;
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    if frame.body == program.tests[saved.test].unwrap() {
        assert!(observed[2], "empty fix: Test AFTER actual retained partial call, not source gate");
        assert!(!program.bodies[frame.body].hidden.is_empty());
        assert_eq!(
            program.bodies[frame.body].hidden.len(),
            frame.meanings.len()
        );
        for meaning in &frame.meanings {
            assert_session_guard_box(meaning, &tables, Some(saved.slot));
        }
        observed[0] = true;
    }
    if tables
        .definitions
        .iter()
        .enumerate()
        .any(|(index, definition)| {
            definition.label == "cmp"
                && tables.namespaces[definition.namespace] == "host"
                && program.definitions[index] == Some(frame.body)
        })
    {
        observed[1] = true;
    }
    if frame.body != program.main {
        return;
    }
    let block = &program.bodies[frame.body].blocks[frame.block];
    if frame.statement != block.statements.len() {
        return;
    }
    let mir::Terminator::Call {
        callee: mir::Callee::Value(operand),
        args,
        ..
    } = &block.terminator
    else {
        return;
    };
    let site = &tables.nodes[*block.nodes.last().unwrap()];
    if site.span.start
        != offset + SESSION_EMPTY_FIX_CALL.find("loaded (").unwrap()
        || site.span.end != offset + SESSION_EMPTY_FIX_CALL.trim_end().len()
    {
        return;
    }
    assert_eq!(tables.namespaces[site.namespace], "line 4");
    assert_eq!(
        args.len(),
        1,
        "actual partial needs only its remaining vector argument"
    );
    let value = match operand {
        mir::Operand::Global(index) => {
            machine
                .globals()
                .find(|(definition, _)| definition == index)
                .unwrap()
                .1
        }
        mir::Operand::Local(index) => &frame.locals[*index],
        mir::Operand::Capture(index) => &frame.captures[*index],
        mir::Operand::Const(index) => &program.constants[*index],
        mir::Operand::Hidden(_) => {
            panic!("loaded partial is not a witness operand")
        }
    };
    assert_session_empty_partial(value, saved);
    assert_eq!(program.bodies[saved.function.body].arity, 2);
    observed[2] = true;
}

fn assert_session_empty_fix_result(
    machine: &Machine,
    saved: &SessionEmptyGuardSaved,
    verdict: SessionGuardVerdict,
    result: Result<Value, fipe::vm::Fault>,
    requests: &[String],
    observed: [bool; 3],
) {
    use fipe::value::Reason as ValueReason;
    assert!(
        observed.into_iter().all(|seen| seen),
        "empty fix actual call then Integer Test/written cmp: {observed:?}"
    );
    match verdict {
        SessionGuardVerdict::Healthy => {
            assert_eq!(result, Ok(Value::Int(7)));
            assert_eq!(requests, ["load", "items", "after"]);
        }
        SessionGuardVerdict::HostFault => {
            let fault = result.expect_err("wrong after reply must refuse");
            assert!(
                matches!(&fault.reason, ValueReason::Host(message) if message.contains("Integer")),
                "{fault:?}"
            );
            assert_eq!(requests, ["load", "items", "after"]);
        }
        SessionGuardVerdict::SortedFault => {
            let fault = result.expect_err(
                "actual retained Guard refuses unsorted after call",
            );
            let ValueReason::Failed { entry, .. } = &fault.reason else {
                panic!("{fault:?}")
            };
            assert!(session_guard_test_arguments(
                &machine.program().unwrap().tables.borrow().entries[*entry]
                    .predicate,
                saved.test
            )
            .is_some());
            assert_eq!(requests, ["load", "items"]);
        }
    }
    assert_session_empty_template(machine.program().unwrap(), saved, false);
}

fn exercise_session_empty_fix(
    session: &mut Session,
    machine: &mut Machine,
    saved: &SessionEmptyGuardSaved,
    verdict: SessionGuardVerdict,
) -> Report {
    use fipe::vm::Stop;
    let report = session_guard_line(
        session,
        SESSION_EMPTY_FIX_CALL,
        "empty stage4 fixing/ordinary loaded admission",
    );
    let program = check::program(report.unit.as_ref().unwrap());
    machine.begin(&program);
    let joined = machine.program().unwrap();
    assert_eq!(session_guard_source_test(joined), saved.test);
    assert_no_session_sorted_argument_entry(joined, saved.test);
    assert_session_empty_template(joined, saved, false);
    let mut observed = [false; 3];
    let mut requests = Vec::new();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        observe_session_empty_fix(machine, saved, report.offset, &mut observed);
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(request) => {
                let reply = session_empty_fix_reply(
                    machine,
                    &request,
                    saved,
                    verdict,
                    &mut requests,
                );
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Done(result) => {
                assert_session_empty_fix_result(
                    machine, saved, verdict, result, &requests, observed,
                );
                return report;
            }
        }
    }
    panic!("empty stage4 bounded loaded invocation")
}

fn withdraw_session_empty_fix(
    session: &mut Session,
    machine: &mut Machine,
    saved: &SessionEmptyGuardSaved,
    report: &Report,
) {
    let removed = session
        .withdraw(report.accepted.unwrap())
        .expect("latest faulted fixing line only");
    machine.withdraw(&removed);
    for name in ["fixed", "loaded"] {
        assert!(
            !unknown_name(&done(session.query(name))).is_empty(),
            "withdrawn {name} must be unknown"
        );
    }
    assert!(
        done(session.query("boxes")).diagnostics.is_empty(),
        "weak source remains accepted"
    );
    assert_eq!(
        session.lines().count(),
        3,
        "setup/weak/actual producer histories retained"
    );
    assert_session_empty_template(machine.program().unwrap(), saved, true);
    assert_session_empty_partial(
        &Value::Function(std::rc::Rc::clone(&saved.function)),
        saved,
    );
}

#[test]
fn predicate_guard_empty_associations_follow_live_session_fix_and_withdrawal() {
    let mut declarations = Declarations::new();
    declarations
        .module("host", SESSION_EMPTY_HOST)
        .expect("empty stage0 rank-only Box/array2 to Vec declarations");
    let mut session = Session::new(declarations);
    let mut machine = Machine::new(Some(1 << 20));
    let saved = create_session_empty_guard(&mut session, &mut machine);
    for verdict in [
        SessionGuardVerdict::HostFault,
        SessionGuardVerdict::SortedFault,
    ] {
        let report = exercise_session_empty_fix(
            &mut session,
            &mut machine,
            &saved,
            verdict,
        );
        withdraw_session_empty_fix(&mut session, &mut machine, &saved, &report);
    }
    let _healthy = exercise_session_empty_fix(
        &mut session,
        &mut machine,
        &saved,
        SessionGuardVerdict::Healthy,
    );
    assert_session_empty_template(machine.program().unwrap(), &saved, false);
}
