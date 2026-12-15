//! Guarded partial applications, fixed meanings and budget boundaries.

use super::*;

const OWNED_SESSION_PARTIAL_DRIVER: &str = "apply_one = fn x y => {\n partial = fn x\n next = host.relay partial\n next y\n}\nrun: Ord a => [a; 2] -> Integer = sample => {\n loaded: Integer -> Vec<a> -> Integer = host.load ()\n apply_one loaded 7 (host.items (sample | to<Vec<a>>))\n}\n";

fn owned_partial_raw_aliases(
    machine: &Machine,
    saved: &OwnedSessionCopySaved,
    fixed: bool,
) {
    use fipe::hir::Type;
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    let raw = &saved.original.meanings[saved.meaning_position];
    let Type::Meaning { arguments, .. } = raw else {
        panic!("actual owned Box root")
    };
    assert!(
        matches!(arguments.as_slice(), [Type::Session(slot)] if *slot == saved.slot)
    );
    assert_eq!(saved.canonical.meanings[saved.meaning_position], *raw);
    assert_eq!(saved.original.guards.len(), 1);
    assert_eq!(saved.canonical.guards.len(), 2);
    assert!(
        saved.original.filled.is_empty() && saved.canonical.filled.is_empty()
    );
    assert_eq!(saved.original.body, saved.canonical.body);
    let (_, Value::Function(global)) = machine
        .globals()
        .find(|(index, _)| *index == saved.definition)
        .unwrap()
    else {
        panic!("canonical global f")
    };
    assert!(std::rc::Rc::ptr_eq(global, &saved.canonical));
    if fixed {
        assert_session_guard_fixed_slot(&tables, saved.slot);
    } else {
        assert!(tables.session_meanings[saved.slot].is_none());
    }
    let captured = &saved.canonical.guards[0];
    assert_eq!(captured.entry, saved.original.guards[0].entry);
    assert_eq!(captured.predicate, saved.original.guards[0].predicate);
    assert!(std::rc::Rc::ptr_eq(
        &captured.witnesses,
        &saved.original.guards[0].witnesses
    ));
    assert!(!captured.witnesses.is_empty());
    for (_, witness) in captured.witnesses.iter() {
        assert_eq!(witness.as_type(), raw);
    }
    let direct = &saved.canonical.guards[1];
    assert_ne!(direct.entry, captured.entry);
    assert!(direct.witnesses.is_empty());
    assert_eq!(
        session_guard_test_arguments(&direct.predicate, saved.test).unwrap(),
        std::slice::from_ref(raw)
    );
}

fn owned_partial_value(
    machine: &Machine,
    saved: &OwnedSessionCopySaved,
    partial: &std::rc::Rc<fipe::value::Closure>,
    fixed: bool,
) {
    assert_eq!(partial.body, saved.canonical.body);
    assert_eq!(machine.program().unwrap().bodies[partial.body].arity, 2);
    assert_eq!(partial.filled, [Value::Int(7)]);
    assert_eq!(partial.captures, saved.canonical.captures);
    assert!(!std::rc::Rc::ptr_eq(partial, &saved.canonical));
    assert!(!std::rc::Rc::ptr_eq(partial, &saved.original));
    let tables = machine.program().unwrap().tables.borrow();
    assert_eq!(partial.meanings.len(), saved.canonical.meanings.len());
    assert_session_guard_box(
        &partial.meanings[saved.meaning_position],
        &tables,
        fixed.then_some(saved.slot),
    );
    assert_eq!(
        partial.guards.len(),
        2,
        "both ordered guard records survive the Integer prefix"
    );
    for (guard, original) in partial.guards.iter().zip(&saved.canonical.guards)
    {
        assert_eq!(guard.entry, original.entry);
        assert_eq!(guard.spot, 1);
        assert_eq!(
            guard.predicate, original.predicate,
            "raw Predicate remains unchanged even when owned meanings resolve"
        );
        assert!(std::rc::Rc::ptr_eq(&guard.witnesses, &original.witnesses));
        assert_eq!(guard.witnesses.len(), original.witnesses.len());
        for ((id, witness), (old_id, old_witness)) in
            guard.witnesses.iter().zip(original.witnesses.iter())
        {
            assert_eq!(id, old_id);
            assert!(std::rc::Rc::ptr_eq(witness, old_witness));
        }
    }
    drop(tables);
    owned_partial_raw_aliases(machine, saved, fixed);
}

fn owned_partial_entry_position(body: &fipe::mir::Body) -> usize {
    use fipe::mir::{Statement, Terminator};
    for block in &body.blocks {
        let edges: Vec<_> = match &block.terminator {
            Terminator::Goto(target) | Terminator::Call { target, .. } => {
                vec![*target]
            }
            Terminator::Switch {
                cases, otherwise, ..
            } => cases
                .iter()
                .map(|(_, target)| *target)
                .chain(otherwise.iter().copied())
                .collect(),
            Terminator::Test { pass, fail, .. } => vec![*pass, *fail],
            Terminator::Return | Terminator::Unreachable => Vec::new(),
        };
        assert!(
            !edges.contains(&0),
            "source entry must not have a backedge when counting activations"
        );
    }
    body.blocks[0]
        .statements
        .iter()
        .position(|statement| !matches!(statement, Statement::Charge(_)))
        .unwrap_or(body.blocks[0].statements.len())
}

fn owned_partial_metadata(
    program: &fipe::mir::Program,
    offset: usize,
    test: usize,
) -> (usize, usize, usize, usize) {
    use fipe::{hir, mir};
    let tables = program.tables.borrow();
    let definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "apply_one"
                && definition.span.start
                    == offset
                        + OWNED_SESSION_PARTIAL_DRIVER
                            .find("apply_one")
                            .unwrap()
        })
        .expect("source apply_one binding");
    let helper = program.definitions[definition].unwrap();
    let run_definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "run"
                && definition.span.start
                    == offset
                        + OWNED_SESSION_PARTIAL_DRIVER.find("run:").unwrap()
        })
        .expect("source run binding");
    let run = program.definitions[run_definition].unwrap();
    assert_eq!(program.bodies[helper].arity, 3);
    assert!(
        program.bodies[helper]
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .all(|statement| !matches!(
                statement,
                mir::Statement::Assign(_, mir::Rvalue::Closure { .. })
            )),
        "dynamic helper must not manufacture a wrapper"
    );
    for body in [program.main, run, helper] {
        for statement in program.bodies[body]
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
        {
            if let mir::Statement::Enter { entry, .. } = statement {
                assert!(
                    session_guard_test_arguments(
                        &tables.entries[*entry].predicate,
                        test
                    )
                    .is_none(),
                    "caller-side Sorted entry must not mask retained guards"
                );
            }
        }
    }
    let start = offset + OWNED_SESSION_PARTIAL_DRIVER.find("fn x\n").unwrap();
    let mut found = Vec::new();
    for block in &program.bodies[helper].blocks {
        let mir::Terminator::Call {
            callee: mir::Callee::Value(_),
            args,
            dest,
            target,
            ..
        } = &block.terminator
        else {
            continue;
        };
        let Some(node) = block.nodes.last() else {
            continue;
        };
        let site = &tables.nodes[*node];
        if site.span.start != start || site.span.end != start + "fn x".len() {
            continue;
        }
        let hir::Kind::Call { open, .. } = &site.kind else {
            panic!("source fn x IR")
        };
        assert!(open.is_empty());
        assert_eq!(args.len(), 1);
        assert!(matches!(
            program.bodies[helper].locals[*dest].ty,
            hir::Type::Function { .. }
        ));
        found.push((*dest, *target, *node));
    }
    assert_eq!(found.len(), 1);
    (helper, found[0].0, found[0].1, found[0].2)
}

#[derive(Default, Debug)]
struct OwnedPartialObservation {
    before: Option<u64>,
    ready: Option<u64>,
    relay: bool,
    test_entries: usize,
    body_entered: bool,
    calls: Vec<String>,
    partial: Option<std::rc::Rc<fipe::value::Closure>>,
    result: Option<Result<Value, fipe::vm::Fault>>,
}

#[derive(Clone, Copy)]
struct OwnedPartialSite {
    helper: usize,
    dest: usize,
    target: usize,
    call_node: usize,
    test_body: usize,
    test_position: usize,
    body_position: usize,
}

fn observe_owned_partial_before(
    machine: &Machine,
    saved: &OwnedSessionCopySaved,
    site: &OwnedPartialSite,
    fixed: bool,
    healthy: bool,
    stop_ready: bool,
    observed: &mut OwnedPartialObservation,
) -> bool {
    use fipe::{mir, vm::Frame};
    if let Some(Frame::Body(frame)) = machine.frames().last() {
        let joined = machine.program().unwrap();
        if frame.body == site.helper {
            let block = &joined.bodies[site.helper].blocks[frame.block];
            if frame.statement == block.statements.len()
                && block.nodes.last() == Some(&site.call_node)
            {
                let mir::Terminator::Call {
                    callee: mir::Callee::Value(mir::Operand::Local(local)),
                    args,
                    ..
                } = &block.terminator
                else {
                    panic!("actual closed fn x Local call")
                };
                let Value::Function(function) = &frame.locals[*local] else {
                    panic!("actual Host-loaded canonical Function")
                };
                assert!(std::rc::Rc::ptr_eq(function, &saved.canonical));
                assert!(function.filled.is_empty());
                assert_eq!(joined.bodies[function.body].arity, 2);
                assert_eq!(args.len(), 1);
                owned_partial_raw_aliases(machine, saved, fixed);
                assert!(observed.before.replace(machine.charged()).is_none());
            }
            if frame.block == site.target
                && observed.before.is_some()
                && observed.ready.is_none()
            {
                let Value::Function(partial) = &frame.locals[site.dest] else {
                    panic!("actual completed partial destination")
                };
                owned_partial_value(machine, saved, partial, fixed);
                assert!(!observed.relay && observed.test_entries == 0);
                observed.partial = Some(partial.clone());
                observed.ready = Some(machine.charged());
                if stop_ready {
                    return true;
                }
            }
        }
        if frame.body == site.test_body
            && frame.block == 0
            && frame.statement == site.test_position
        {
            assert!(
                observed.relay && !observed.body_entered,
                "retained guards run after relay and before keep body"
            );
            let tables = joined.tables.borrow();
            assert_eq!(
                joined.bodies[site.test_body].hidden.len(),
                frame.meanings.len()
            );
            assert!(!frame.meanings.is_empty());
            for meaning in &frame.meanings {
                assert_session_guard_box(
                    meaning,
                    &tables,
                    fixed.then_some(saved.slot),
                );
            }
            observed.test_entries += 1;
            assert!(
                observed.test_entries <= 2,
                "exactly E0/E1, not duplicate replay or caller gates"
            );
        }
        if frame.body == saved.canonical.body
            && frame.block == 0
            && frame.statement == site.body_position
        {
            assert_eq!(
                observed.test_entries, 2,
                "both owned guards precede actual body entry"
            );
            assert!(healthy);
            observed.body_entered = true;
        }
    }
    false
}

fn owned_partial_reply(
    machine: &Machine,
    saved: &OwnedSessionCopySaved,
    fixed: bool,
    healthy: bool,
    observed: &mut OwnedPartialObservation,
    label: &str,
    arguments: &[Value],
) -> Value {
    match label {
        "load" => {
            assert_eq!(observed.calls, ["load"]);
            assert_eq!(arguments, [Value::Unit]);
            Value::Function(saved.canonical.clone())
        }
        "items" => {
            assert_eq!(observed.calls, ["load", "items"]);
            let mut items = assert_session_empty_items(machine, arguments);
            if !healthy {
                items.reverse();
            }
            Value::seq(items)
        }
        "relay" => {
            assert_eq!(observed.calls, ["load", "items", "relay"]);
            let [Value::Function(partial)] = arguments else {
                panic!("actual private partial publication")
            };
            owned_partial_value(machine, saved, partial, fixed);
            assert!(std::rc::Rc::ptr_eq(
                partial,
                observed
                    .partial
                    .as_ref()
                    .expect("completed private partial observed")
            ));
            assert_eq!(observed.test_entries, 0);
            observed.relay = true;
            arguments[0].clone()
        }
        "after" => {
            assert!(healthy && observed.body_entered);
            assert_eq!(observed.test_entries, 2);
            assert_eq!(arguments, [Value::Unit]);
            Value::Int(7)
        }
        _ => panic!("unexpected source effect {label}"),
    }
}

fn run_owned_session_partial(
    machine: &mut Machine,
    program: &fipe::mir::Program,
    saved: &OwnedSessionCopySaved,
    driver_offset: usize,
    fixed: bool,
    healthy: bool,
    stop_ready: bool,
) -> OwnedPartialObservation {
    use fipe::vm::Stop;
    let budget = machine.budget();
    machine.begin(program);
    let (helper, dest, target, call_node) = owned_partial_metadata(
        machine.program().unwrap(),
        driver_offset,
        saved.test,
    );
    let (test_body, test_position, body_position) = {
        let joined = machine.program().unwrap();
        let test_body =
            joined.tests[saved.test].expect("actual compiled source Test");
        (
            test_body,
            owned_partial_entry_position(&joined.bodies[test_body]),
            owned_partial_entry_position(&joined.bodies[saved.canonical.body]),
        )
    };
    let site = OwnedPartialSite {
        helper,
        dest,
        target,
        call_node,
        test_body,
        test_position,
        body_position,
    };
    let mut observed = OwnedPartialObservation::default();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        if matches!(&stop, Stop::Before(_))
            && observe_owned_partial_before(
                machine,
                saved,
                &site,
                fixed,
                healthy,
                stop_ready,
                &mut observed,
            )
        {
            return observed;
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                assert!(environment.is_empty());
                let label =
                    machine.program().unwrap().tables.borrow().declarations
                        [declaration]
                        .label
                        .clone();
                observed.calls.push(label.clone());
                let reply = owned_partial_reply(
                    machine,
                    saved,
                    fixed,
                    healthy,
                    &mut observed,
                    &label,
                    &arguments,
                );
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Request(other) => {
                panic!("ordinary typed callback only: {other:?}")
            }
            Stop::Done(result) => {
                println!("OWNED_PARTIAL fixed={fixed} healthy={healthy} budget={budget:?} charged={} observed={observed:?} result={result:?}", machine.charged());
                observed.result = Some(result);
                owned_partial_raw_aliases(machine, saved, fixed);
                return observed;
            }
        }
    }
    panic!("bounded owned Session partial must finish");
}

fn assert_owned_partial_measured(measured: &OwnedPartialObservation) {
    assert!(matches!(measured.result, Some(Ok(Value::Int(7)))));
    assert_eq!(measured.test_entries, 2);
    assert!(measured.relay && measured.body_entered);
    assert_eq!(measured.calls, ["load", "items", "relay", "after"]);
}

fn assert_owned_partial_reversed(
    reversed: &OwnedPartialObservation,
    saved: &OwnedSessionCopySaved,
) {
    let Some(Err(fipe::vm::Fault {
        reason: fipe::value::Reason::Failed { entry, .. },
        ..
    })) = &reversed.result
    else {
        panic!("reversed input must fail its first retained guard")
    };
    assert_eq!(*entry, saved.canonical.guards[0].entry);
    assert_eq!(reversed.test_entries, 1);
    assert!(!reversed.body_entered);
    assert_eq!(reversed.calls, ["load", "items", "relay"]);
}

fn assert_owned_partial_refused(
    machine: &Machine,
    refused: &OwnedPartialObservation,
    short: u64,
) {
    assert!(matches!(
        refused.result,
        Some(Err(fipe::vm::Fault {
            reason: fipe::value::Reason::Budget,
            ..
        }))
    ));
    assert_eq!(machine.charged(), short);
    assert!(
        refused.ready.is_none()
            && !refused.relay
            && refused.test_entries == 0
            && !refused.body_entered
    );
    assert_eq!(refused.calls, ["load", "items"]);
}

fn assert_owned_partial_exact(
    machine: &Machine,
    exact: &OwnedPartialObservation,
    ready: u64,
) {
    assert_eq!(exact.ready, Some(ready));
    assert_eq!(machine.charged(), ready);
    assert!(
        exact.result.is_none()
            && !exact.relay
            && exact.test_entries == 0
            && !exact.body_entered
    );
    assert_eq!(exact.calls, ["load", "items"]);
}

fn fix_owned_session_partial(session: &mut Session, machine: &mut Machine) {
    let fix = session_guard_line(
        session,
        "fixed: [host.Box<Integer>; 2] = boxes\n",
        "owned Session fixed array admission",
    );
    assert!(matches!(
        machine.run(&check::program(fix.unit.as_ref().unwrap())),
        Outcome::Done(Ok(_))
    ));
}

fn owned_session_partial_case(fixed: bool) {
    let mut declarations = Declarations::new();
    declarations.module("host", SESSION_GUARD_HOST).unwrap();
    let mut session = Session::new(declarations);
    let mut machine = Machine::new(None);
    let saved = create_owned_session_meaning(&mut session, &mut machine);
    let driver = session_guard_line(
        &mut session,
        OWNED_SESSION_PARTIAL_DRIVER,
        "owned Session partial driver admission",
    );
    assert!(matches!(
        machine.run(&check::program(driver.unit.as_ref().unwrap())),
        Outcome::Done(Ok(_))
    ));
    if fixed {
        fix_owned_session_partial(&mut session, &mut machine);
    }
    let call = session_guard_line(
        &mut session,
        if fixed { "run fixed\n" } else { "run boxes\n" },
        "owned Session partial call admission",
    );
    let program = check::program(call.unit.as_ref().unwrap());
    machine.set_budget(None);
    let warm = run_owned_session_partial(
        &mut machine,
        &program,
        &saved,
        driver.offset,
        fixed,
        true,
        false,
    );
    assert!(matches!(warm.result, Some(Ok(Value::Int(7)))));
    machine.set_budget(None);
    let measured = run_owned_session_partial(
        &mut machine,
        &program,
        &saved,
        driver.offset,
        fixed,
        true,
        false,
    );
    assert_owned_partial_measured(&measured);
    machine.set_budget(None);
    let reversed = run_owned_session_partial(
        &mut machine,
        &program,
        &saved,
        driver.offset,
        fixed,
        false,
        false,
    );
    assert_owned_partial_reversed(&reversed, &saved);
    let before = measured.before.expect("actual before dynamic partial");
    let ready = measured.ready.expect("actual completed partial checkpoint");
    assert!(ready > before);
    let short = ready.checked_sub(1).unwrap();
    machine.set_budget(Some(short));
    let refused = run_owned_session_partial(
        &mut machine,
        &program,
        &saved,
        driver.offset,
        fixed,
        true,
        false,
    );
    assert_owned_partial_refused(&machine, &refused, short);
    machine.set_budget(Some(ready));
    let exact = run_owned_session_partial(
        &mut machine,
        &program,
        &saved,
        driver.offset,
        fixed,
        true,
        true,
    );
    assert_owned_partial_exact(&machine, &exact, ready);
    machine.set_budget(None);
    let retry = run_owned_session_partial(
        &mut machine,
        &program,
        &saved,
        driver.offset,
        fixed,
        true,
        false,
    );
    assert!(matches!(retry.result, Some(Ok(Value::Int(7)))));
    assert_eq!(retry.test_entries, 2);
    assert_eq!(retry.calls, ["load", "items", "relay", "after"]);
    println!("OWNED_PARTIAL_BOUNDARY fixed={fixed} before={before} ready={ready} transaction={}", ready - before);
}

#[test]
fn owned_guarded_partial_keeps_unfixed_session_meanings_and_budget_boundaries()
{
    owned_session_partial_case(false);
}
#[test]
fn owned_guarded_partial_resolves_fixed_session_meanings_and_budget_boundaries()
{
    owned_session_partial_case(true);
}
