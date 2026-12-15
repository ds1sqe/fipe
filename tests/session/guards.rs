//! Guard ownership and witnesses across fixing, cloning and withdrawal.

use super::*;

const SESSION_GUARD_FIX_CALL: &str =
    "fixed: [host.Box<Integer>; 2] = boxes\nloaded: Integer -> Vec<host.Box<Integer>> -> Integer = host.load ()\nloaded 7 (host.items (fixed | to<Vec<host.Box<Integer>>>))\n";
struct SessionGuardSaved {
    function: std::rc::Rc<fipe::value::Closure>,
    guard: fipe::value::Guard,
    slot: usize,
    test: usize,
    creator: usize,
    definition: usize,
}

fn observe_session_guard_store(
    machine: &Machine,
    arguments: &[Value],
) -> SessionGuardSaved {
    use fipe::{hir, vm::Frame};
    let [Value::Function(function)] = arguments else {
        panic!("stage attachment: relay must receive actual Function")
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let test = session_guard_source_test(program);
    let node = &tables.nodes[program.bodies[function.body].node];
    assert_eq!(tables.namespaces[node.namespace], "line 1");
    assert_eq!(
        SESSION_GUARD_SETUP.get(node.span.start..node.span.end),
        Some("n xs => host.after ()"),
        "stage attachment: raw keep body, not generated wrapper"
    );
    assert_eq!(program.bodies[function.body].arity, 2);
    assert!(function.filled.is_empty());
    let guard = function
        .guards
        .iter()
        .find(|guard| {
            session_guard_test_arguments(&guard.predicate, test).is_some()
        })
        .unwrap_or_else(|| {
            panic!(
                "stage attachment: actual semantic Sorted Guard absent: {:?}",
                function.guards
            )
        });
    assert_eq!(guard.spot, 1);
    assert!(
        !guard.witnesses.is_empty(),
        "stage attachment: actual captured associations required"
    );
    let creator_definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "make_guard"
                && tables.namespaces[definition.namespace] == "line 1"
        })
        .unwrap();
    let creator =
        program.definitions[creator_definition].expect("actual creator body");
    let frame = machine.frames().iter().find_map(|frame| match frame {
        Frame::Body(frame) if frame.body == creator => Some(frame), _ => None,
    }).expect("stage attachment: actual make_guard creator frame still owns request");
    assert_eq!(program.bodies[creator].hidden.len(), frame.meanings.len());
    let mut slots = std::collections::BTreeSet::new();
    for template in
        session_guard_test_arguments(&guard.predicate, test).unwrap()
    {
        let hir::Type::Parameter(parameter) = template else {
            panic!(
                "creator template must use its actual Parameter: {template:?}"
            )
        };
        assert!(program.bodies[creator].hidden.contains(parameter));
        let (_, meaning) = guard
            .witnesses
            .iter()
            .find(|(id, _)| id == parameter)
            .unwrap();
        slots.insert(assert_session_guard_box(
            meaning.as_type(),
            &tables,
            None,
        ));
    }
    assert_eq!(
        slots.len(),
        1,
        "stage attachment: exactly one live captured weak slot"
    );
    SessionGuardSaved {
        function: std::rc::Rc::clone(function),
        guard: guard.clone(),
        slot: *slots.first().unwrap(),
        test,
        creator,
        definition: usize::MAX,
    }
}

fn assert_session_guard_saved_value(value: &Value, saved: &SessionGuardSaved) {
    let Value::Function(function) = value else {
        panic!("retained f is an actual Function")
    };
    assert_eq!(function.body, saved.function.body);
    assert!(function.filled.is_empty());
    let guard = function
        .guards
        .iter()
        .find(|guard| {
            guard.entry == saved.guard.entry
                && guard.spot == saved.guard.spot
                && session_guard_test_arguments(&guard.predicate, saved.test)
                    .is_some()
        })
        .expect("same retained semantic guard");
    assert!(std::rc::Rc::ptr_eq(
        &guard.witnesses,
        &saved.guard.witnesses
    ));
    assert_eq!(guard.witnesses.len(), saved.guard.witnesses.len());
    for ((id, witness), (old_id, old)) in
        guard.witnesses.iter().zip(saved.guard.witnesses.iter())
    {
        assert_eq!(id, old_id);
        assert!(
            std::rc::Rc::ptr_eq(witness, old),
            "individual owned Meaning Rc is retained"
        );
    }
}

fn assert_session_guard_global(machine: &Machine, saved: &SessionGuardSaved) {
    let (_, value) = machine
        .globals()
        .find(|(definition, _)| *definition == saved.definition)
        .expect("saved language binding f remains in the accepted prefix");
    assert_session_guard_saved_value(value, saved);
}

fn create_session_guard(
    session: &mut Session,
    machine: &mut Machine,
) -> SessionGuardSaved {
    let setup = session_guard_line(
        session,
        SESSION_GUARD_SETUP,
        "stage1 setup admission",
    );
    let setup_program = check::program(setup.unit.as_ref().unwrap());
    assert!(
        matches!(machine.run(&setup_program), Outcome::Done(Ok(_))),
        "stage1 setup runtime"
    );
    let weak = session_guard_line(
        session,
        SESSION_GUARD_WEAK,
        "stage2 weak Box admission",
    );
    assert!(
        !weak.typed.as_ref().unwrap().session_variables.is_empty(),
        "stage2 actual weak variables"
    );
    let weak_program = check::program(weak.unit.as_ref().unwrap());
    assert!(
        matches!(machine.run(&weak_program), Outcome::Done(Ok(_))),
        "stage2 weak value construction"
    );
    let stored = session_guard_line(
        session,
        SESSION_GUARD_STORE,
        "stage3 guard store admission",
    );
    let program = check::program(stored.unit.as_ref().unwrap());
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("stage3 runtime must request relay with the actual guarded keep")
    };
    assert_eq!(
        machine.program().unwrap().tables.borrow().declarations[declaration]
            .label,
        "relay"
    );
    let mut saved = observe_session_guard_store(machine, &arguments);
    let result =
        machine.reply(&program, Reply::Value(Ok(arguments[0].clone())));
    assert!(
        matches!(result, Outcome::Done(Ok(_))),
        "stage3 exact Function reply/store: {result:?}"
    );
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    let site = stored.offset + SESSION_GUARD_STORE.find('f').unwrap();
    saved.definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "f"
                && definition.span.start == site
                && definition.span.end == site + 1
        })
        .expect("actual source f definition");
    drop(tables);
    assert_session_guard_global(machine, &saved);
    saved
}

fn session_guard_clone_isolation(
    session: &Session,
    machine: &Machine,
    saved: &SessionGuardSaved,
) -> Session {
    let mut fork = session.clone();
    let forked = session_guard_line(
        &mut fork,
        "fixed: [host.Box<Integer>; 2] = boxes",
        "stage4 metadata clone fix",
    );
    let fork_program = check::program(forked.unit.as_ref().unwrap());
    let original = machine.program().unwrap();
    assert!(
        !std::rc::Rc::ptr_eq(&original.tables, &fork_program.tables),
        "Session clone has separate compiler tables; Machine is not cloned"
    );
    assert_session_guard_fixed_slot(&fork_program.tables.borrow(), saved.slot);
    let tables = original.tables.borrow();
    assert!(
        tables.session_meanings[saved.slot].is_none(),
        "clone fix must not mutate active original weak slot"
    );
    for (_, meaning) in saved.guard.witnesses.iter() {
        assert_eq!(
            assert_session_guard_box(meaning.as_type(), &tables, None),
            saved.slot
        );
    }
    assert_session_guard_global(machine, saved);
    fork
}

fn session_guard_fix_reply(
    machine: &Machine,
    request: &Request,
    saved: &SessionGuardSaved,
    verdict: SessionGuardVerdict,
    requests: &mut Vec<String>,
) -> Value {
    let Request::Call {
        declaration,
        arguments,
        ..
    } = request
    else {
        panic!("stage5 actual declared request")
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
            assert_session_guard_fixed_slot(
                &machine.program().unwrap().tables.borrow(),
                saved.slot,
            );
            assert_session_guard_global(machine, saved);
            // This exact observed Function already belongs to this Machine's
            // retained program; no closure or Guard is manufactured.
            Value::Function(std::rc::Rc::clone(&saved.function))
        }
        "items" => {
            assert_eq!(requests.as_slice(), ["load", "items"]);
            let [Value::Seq(values)] = arguments.as_slice() else {
                panic!("actual checked Box vector")
            };
            assert_eq!(values.len(), 2);
            let mut reply = values.as_ref().clone();
            if matches!(verdict, SessionGuardVerdict::SortedFault) {
                reply.reverse();
            }
            Value::seq(reply)
        }
        "after" => {
            assert!(
                !matches!(verdict, SessionGuardVerdict::SortedFault),
                "unsorted refuses before after"
            );
            assert_eq!(requests.as_slice(), ["load", "items", "after"]);
            assert_eq!(arguments, &[Value::Unit]);
            if matches!(verdict, SessionGuardVerdict::HostFault) {
                Value::text("wrong")
            } else {
                Value::Int(7)
            }
        }
        _ => panic!("unexpected effect {label}"),
    }
}
fn observe_session_guard_fix(
    machine: &Machine,
    saved: &SessionGuardSaved,
    offset: usize,
    observed: &mut [bool; 3],
) {
    use fipe::{mir, vm::Frame};
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return;
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let test_body =
        program.tests[saved.test].expect("current joined semantic Sorted body");
    if frame.body == test_body {
        assert!(observed[2], "stage5 captured Guard Test must run AFTER actual retained loaded call, never a masking caller-side entry");
        let hidden = &program.bodies[test_body].hidden;
        assert!(
            !hidden.is_empty(),
            "stage5 actual generic Sorted frame witnesses"
        );
        assert_eq!(hidden.len(), frame.meanings.len());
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
    // The shared IR call node can label argument-evaluation and return
    // blocks too. Only an actual main Value terminator is the call event.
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
    let Some(node) = block.nodes.last() else {
        return;
    };
    let site = &tables.nodes[*node];
    let start = offset + SESSION_GUARD_FIX_CALL.find("loaded 7").unwrap();
    let end = offset + SESSION_GUARD_FIX_CALL.trim_end().len();
    if site.span.start != start || site.span.end != end {
        return;
    }
    assert_eq!(tables.namespaces[site.namespace], "line 4");
    assert_eq!(args.len(), 2);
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
        mir::Operand::Hidden(_) => panic!("source f is not a witness operand"),
    };
    assert_session_guard_saved_value(value, saved);
    observed[2] = true;
}

fn assert_session_guard_fix_result(
    machine: &Machine,
    saved: &SessionGuardSaved,
    verdict: SessionGuardVerdict,
    result: Result<Value, fipe::vm::Fault>,
    requests: &[String],
    observed: [bool; 3],
) {
    use fipe::value::Reason as ValueReason;
    assert!(observed.into_iter().all(|seen| seen), "stage5 post-call captured Sorted Box<Integer>/written cmp/retained loaded call: {observed:?}");
    match verdict {
        SessionGuardVerdict::Healthy => {
            assert_eq!(result, Ok(Value::Int(7)));
            assert_eq!(requests, ["load", "items", "after"]);
        }
        SessionGuardVerdict::HostFault => {
            let fault = result
                .expect_err("stage5 deliberately wrong after reply faults");
            assert!(
                matches!(&fault.reason, ValueReason::Host(message) if message.contains("Integer")),
                "{fault:?}"
            );
            assert_eq!(requests, ["load", "items", "after"]);
        }
        SessionGuardVerdict::SortedFault => {
            let fault = result.expect_err(
                "stage5 reversed sequence faults at actual Sorted test",
            );
            let ValueReason::Failed { entry, .. } = &fault.reason else {
                panic!("{fault:?}")
            };
            let program = machine.program().unwrap();
            assert!(session_guard_test_arguments(&program.tables.borrow().entries[*entry].predicate, saved.test).is_some(),
                "failure must name same semantic source Test, not just a display label");
            assert_eq!(requests, ["load", "items"]);
        }
    }
    assert_session_guard_global(machine, saved);
}

fn exercise_session_guard_fix(
    session: &mut Session,
    machine: &mut Machine,
    saved: &SessionGuardSaved,
    verdict: SessionGuardVerdict,
) -> Report {
    use fipe::vm::Stop;
    let report = session_guard_line(
        session,
        SESSION_GUARD_FIX_CALL,
        "stage5 fixing/invocation admission",
    );
    let program = check::program(report.unit.as_ref().unwrap());
    assert_session_guard_fixed_slot(&program.tables.borrow(), saved.slot);
    machine.begin(&program);
    let joined = machine.program().unwrap();
    assert_eq!(
        session_guard_source_test(joined),
        saved.test,
        "semantic source identity survives later program joins"
    );
    assert_session_guard_fixed_slot(&joined.tables.borrow(), saved.slot);
    assert_no_session_sorted_argument_entry(joined, saved.test);
    let creator = &joined.bodies[saved.creator];
    let tables = joined.tables.borrow();
    let node = &tables.nodes[creator.node];
    assert_eq!(tables.namespaces[node.namespace], "line 1");
    assert_eq!(
        SESSION_GUARD_SETUP.get(node.span.start..node.span.end),
        Some("sample => host.relay keep<a>")
    );
    for (_, meaning) in saved.guard.witnesses.iter() {
        let fipe::hir::Type::Meaning { arguments, .. } = meaning.as_type()
        else {
            panic!("captured Box root")
        };
        assert!(matches!(arguments.as_slice(), [fipe::hir::Type::Session(slot)] if *slot == saved.slot),
            "stored witness is immutable Session template, not eagerly rewritten");
    }
    drop(tables);
    let mut requests = Vec::new();
    let mut observed = [false; 3];
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        observe_session_guard_fix(machine, saved, report.offset, &mut observed);
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(request) => {
                let reply = session_guard_fix_reply(
                    machine,
                    &request,
                    saved,
                    verdict,
                    &mut requests,
                );
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Done(result) => {
                assert_session_guard_fix_result(
                    machine, saved, verdict, result, &requests, observed,
                );
                return report;
            }
        }
    }
    panic!("stage5 bounded guarded invocation must complete or fault")
}

fn withdraw_session_guard_fix(
    session: &mut Session,
    machine: &mut Machine,
    saved: &SessionGuardSaved,
    report: &Report,
) {
    let removed = session
        .withdraw(report.accepted.expect("latest accepted fixing line"))
        .expect("stage6 only the latest faulted fixing line is withdrawn");
    machine.withdraw(&removed);
    let unknown = done(session.query("fixed"));
    assert!(
        !unknown_name(&unknown).is_empty(),
        "stage6 withdrawn fixed is an ordinary unknown name"
    );
    let unknown_loaded = done(session.query("loaded"));
    assert!(
        !unknown_name(&unknown_loaded).is_empty(),
        "stage6 withdrawn loaded is an ordinary unknown name"
    );
    let retained = done(session.query("f"));
    assert!(
        retained.diagnostics.is_empty(),
        "stage6 creator f remains in accepted prefix"
    );
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    assert!(
        tables.session_meanings[saved.slot].is_none(),
        "stage6 rollback restores unresolved weak slot"
    );
    for (_, meaning) in saved.guard.witnesses.iter() {
        assert_eq!(
            assert_session_guard_box(meaning.as_type(), &tables, None),
            saved.slot
        );
    }
    assert_session_guard_global(machine, saved);
}

#[test]
fn predicate_guard_session_witnesses_follow_clone_fix_withdraw_and_retry() {
    let mut declarations = Declarations::new();
    declarations
        .module("host", SESSION_GUARD_HOST)
        .expect("stage0 lawful rank-only Host Box Eq/Ord admission");
    let mut session = Session::new(declarations);
    let mut machine = Machine::new(Some(1 << 20));
    let saved = create_session_guard(&mut session, &mut machine);
    let _fork = session_guard_clone_isolation(&session, &machine, &saved);
    for verdict in [
        SessionGuardVerdict::HostFault,
        SessionGuardVerdict::SortedFault,
    ] {
        let report = exercise_session_guard_fix(
            &mut session,
            &mut machine,
            &saved,
            verdict,
        );
        withdraw_session_guard_fix(&mut session, &mut machine, &saved, &report);
    }
    let _healthy = exercise_session_guard_fix(
        &mut session,
        &mut machine,
        &saved,
        SessionGuardVerdict::Healthy,
    );
    assert_session_guard_global(&machine, &saved);
}

#[test]
fn session_guard_body_owns_the_actual_unfixed_box_meaning() {
    let mut declarations = Declarations::new();
    declarations.module("host", SESSION_GUARD_HOST).unwrap();
    let mut session = Session::new(declarations);
    let mut machine = Machine::new(None);
    let _saved = create_owned_session_meaning(&mut session, &mut machine);
}
