//! Predicate checks and capture costs for projected components.
use super::*;

const PROJECTED_COMPONENT_HOST: &str =
    "pub batches: a -> Vec<Vec<a>>\npub after: () -> Integer\n";
const PROJECTED_COMPONENT_SOURCE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\ngo: Ord a => a -> Integer = seed => {\n xs: Vec<Sorted<a>> = host.batches seed\n host.after ()\n}\ngo 7\n";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProjectedComponentCase {
    Empty,
    Sorted,
    Unsorted,
}

fn projected_component_program() -> fipe::mir::Program {
    let mut declarations = Declarations::new();
    declarations
        .module("host", PROJECTED_COMPONENT_HOST)
        .expect("projected entry Host schema admission");
    let module = parse(lex(PROJECTED_COMPONENT_SOURCE)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("public generic projected entry producer admission");
    check::program(&unit)
}

fn projected_component_go(program: &fipe::mir::Program) -> usize {
    let tables = program.tables.borrow();
    let definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "go"
                && tables.namespaces[definition.namespace] == "main"
        })
        .unwrap();
    let body = program.definitions[definition].expect("actual go body");
    assert_eq!(program.bodies[body].arity, 1);
    let site = &tables.nodes[program.bodies[body].node];
    assert_eq!(tables.namespaces[site.namespace], "main");
    assert_eq!(PROJECTED_COMPONENT_SOURCE.get(site.span.start..site.span.end),
        Some("seed => {\n xs: Vec<Sorted<a>> = host.batches seed\n host.after ()\n}"));
    body
}

fn observe_projected_component_entry(
    machine: &Machine,
    go: usize,
    test: usize,
    case: ProjectedComponentCase,
) -> Option<(usize, usize, usize, u64)> {
    use fipe::{hir, mir, vm::Frame};
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return None;
    };
    if frame.body != go {
        return None;
    }
    let program = machine.program().unwrap();
    let body = &program.bodies[go];
    let block = &body.blocks[frame.block];
    let Some(mir::Statement::Enter {
        entry,
        value: mir::Operand::Local(local),
    }) = block.statements.get(frame.statement)
    else {
        return None;
    };
    let tables = program.tables.borrow();
    let entry = &tables.entries[*entry];
    let parameters =
        fully_applied_partial_test_parameters(&entry.predicate, test)?;
    assert_eq!(
        entry.path,
        [hir::Projection::Element],
        "actual ordinary entry projection, not a whole-vector guard"
    );
    assert!(!matches!(entry.predicate, hir::Predicate::Function { .. }));
    let fipe::value::Value::Seq(outer) = &frame.locals[*local] else {
        panic!("actual ordinary outer vector, not a Function")
    };
    assert_eq!(
        outer.len(),
        usize::from(case != ProjectedComponentCase::Empty)
    );
    assert!(
        !parameters.is_empty(),
        "nonvacuous demanded generic Test argument"
    );
    assert!(!body.hidden.is_empty());
    assert_eq!(body.hidden.len(), frame.meanings.len());
    for parameter in parameters {
        let position = body
            .hidden
            .iter()
            .position(|id| *id == parameter)
            .expect("actual go owns each demanded Test parameter");
        let hir::Type::Meaning { index, arguments } = &frame.meanings[position]
        else {
            panic!("actual creator Integer")
        };
        assert_eq!(tables.meanings[*index].label, "Integer");
        assert_eq!(
            tables.namespaces[tables.meanings[*index].namespace],
            "prelude"
        );
        assert!(arguments.is_empty());
    }
    let hir::Predicate::All(parts) = &entry.predicate else {
        panic!("the actual projected Sorted entry")
    };
    let [hir::Predicate::All(base), hir::Predicate::Test { index, meanings }] =
        parts.as_slice()
    else {
        panic!("the empty base and one actual Sorted Test")
    };
    assert!(base.is_empty());
    assert_eq!(*index, test);
    assert!(matches!(meanings.as_slice(), [hir::Type::Parameter(_)]));
    // Snapshot syntax: outer All Read/2edges/Finish; empty All Read/Finish;
    // Test Read/meaning-slot/raw Parameter Read/Finish. No capture or run.
    let snapshot_work = (1_u64 + 2 + 1) + (1 + 1) + (1 + 1 + 1 + 1);
    if case == ProjectedComponentCase::Empty {
        assert!(!matches!(block.statements.get(frame.statement + 1), Some(mir::Statement::Charge(_))),
            "empty projection adjacent checkpoint must not include unrelated charge");
    }
    Some((frame.body, frame.block, frame.statement, snapshot_work))
}

fn projected_component_reply(
    machine: &Machine,
    request: &fipe::embed::Request,
    case: ProjectedComponentCase,
    requests: &mut Vec<String>,
    entered: bool,
    tested: bool,
) -> fipe::value::Value {
    use fipe::{embed::Request, value::Value};
    let Request::Call {
        declaration,
        arguments,
        ..
    } = request
    else {
        panic!("actual declared request")
    };
    let label = machine.program().unwrap().tables.borrow().declarations
        [*declaration]
        .label
        .clone();
    requests.push(label.clone());
    match label.as_str() {
        "batches" => {
            assert_eq!(requests.as_slice(), ["batches"]);
            assert_eq!(arguments, &[Value::Int(7)]);
            let outer = match case {
                ProjectedComponentCase::Empty => Vec::new(),
                ProjectedComponentCase::Sorted => {
                    vec![Value::seq(vec![Value::Int(1), Value::Int(2)])]
                }
                ProjectedComponentCase::Unsorted => {
                    vec![Value::seq(vec![Value::Int(2), Value::Int(1)])]
                }
            };
            Value::seq(outer)
        }
        "after" => {
            assert!(
                entered,
                "actual projected entry must execute before after"
            );
            assert_ne!(
                case,
                ProjectedComponentCase::Unsorted,
                "unsorted refuses before after"
            );
            assert_eq!(tested, case != ProjectedComponentCase::Empty);
            assert_eq!(requests.as_slice(), ["batches", "after"]);
            assert_eq!(arguments, &[Value::Unit]);
            Value::Int(7)
        }
        _ => panic!("unexpected projected-entry effect {label}"),
    }
}

fn assert_projected_component_result(
    machine: &Machine,
    case: ProjectedComponentCase,
    test: usize,
    result: Result<fipe::value::Value, fipe::vm::Fault>,
    requests: &[String],
    tested: bool,
) {
    if case == ProjectedComponentCase::Unsorted {
        assert!(tested, "nonempty projected Test executes");
        assert_sorted_runtime_failure(
            machine.program().unwrap(),
            &result.unwrap_err(),
            test,
        );
        assert_eq!(requests, ["batches"]);
    } else {
        assert_eq!(result, Ok(fipe::value::Value::Int(7)));
        assert_eq!(requests, ["batches", "after"]);
        assert_eq!(tested, case != ProjectedComponentCase::Empty);
    }
}

fn projected_empty_checkpoint(
    machine: &Machine,
    stop: &fipe::vm::Stop,
    position: (usize, usize, usize, u64),
    entered: Option<u64>,
    requests: &[String],
    tests_empty: bool,
) -> u64 {
    use fipe::vm::{Frame, Stop};
    assert!(
        matches!(stop, Stop::Before(_)),
        "next stop must be adjacent go instruction"
    );
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        panic!("same go frame after empty ordinary entry")
    };
    assert_eq!(
        (frame.body, frame.block, frame.statement),
        (position.0, position.1, position.2 + 1)
    );
    assert_eq!(
        machine.charged(),
        entered
            .expect("before snapshot")
            .checked_add(position.3)
            .unwrap(),
        "empty projection pays only the exact raw snapshot"
    );
    assert!(tests_empty);
    assert_eq!(requests, ["batches"]);
    machine.charged()
}

fn projected_component_run(
    program: &fipe::mir::Program,
    case: ProjectedComponentCase,
    budget: Option<u64>,
    abandon_after_empty_entry: bool,
) -> u64 {
    use fipe::{embed::Reply, vm::Stop};
    let mut machine = Machine::new(budget);
    machine.begin(program);
    let joined = machine.program().unwrap();
    let (test, test_body) =
        sorted_runtime_test_identity(joined, PROJECTED_COMPONENT_SOURCE);
    let go = projected_component_go(joined);
    let mut entered: Option<u64> = None;
    let mut adjacent: Option<(usize, usize, usize, u64)> = None;
    let mut after_empty_snapshot = None;
    let mut empty_boundary_seen = false;
    let mut tested = std::collections::BTreeSet::new();
    let mut requests = Vec::new();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        observe_sorted_integer_witnesses(&machine, test_body, &mut tested);
        if let Some(position) = adjacent.take() {
            let snapshot_charge = projected_empty_checkpoint(
                &machine,
                &stop,
                position,
                entered,
                &requests,
                tested.is_empty(),
            );
            empty_boundary_seen = true;
            after_empty_snapshot = Some(snapshot_charge);
            if abandon_after_empty_entry {
                assert_eq!(budget, Some(machine.charged()), "exact measured allowance has zero remaining after the snapshot");
                assert!(machine.abandon(), "checkpoint reached then deliberately abandoned, not whole-program success");
                return machine.charged();
            }
        }
        if matches!(&stop, Stop::Before(_)) {
            if let Some(position) =
                observe_projected_component_entry(&machine, go, test, case)
            {
                assert!(
                    entered.replace(machine.charged()).is_none(),
                    "one actual semantic projected entry"
                );
                if case == ProjectedComponentCase::Empty {
                    adjacent = Some(position);
                }
            }
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(request) => {
                let reply = projected_component_reply(
                    &machine,
                    &request,
                    case,
                    &mut requests,
                    entered.is_some(),
                    !tested.is_empty(),
                );
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Done(result) => {
                let charge =
                    entered.expect("actual emitted projected entry executed");
                assert!(
                    !abandon_after_empty_entry,
                    "finite run must reach its exact adjacent checkpoint"
                );
                assert_eq!(
                    empty_boundary_seen,
                    case == ProjectedComponentCase::Empty
                );
                assert_projected_component_result(
                    &machine,
                    case,
                    test,
                    result,
                    &requests,
                    !tested.is_empty(),
                );
                return if case == ProjectedComponentCase::Empty {
                    after_empty_snapshot
                        .expect("actual post-snapshot checkpoint")
                } else {
                    charge
                };
            }
        }
    }
    panic!("bounded public projected-entry run finishes")
}

#[test]
fn empty_projected_predicate_entry_skips_capture_work_at_exact_budget() {
    let program = projected_component_program();
    let measured = projected_component_run(
        &program,
        ProjectedComponentCase::Empty,
        None,
        false,
    );
    assert_eq!(
        projected_component_run(
            &program,
            ProjectedComponentCase::Empty,
            Some(measured),
            true
        ),
        measured
    );
}

#[test]
fn sorted_projected_predicate_entry_runs_actual_integer_test() {
    projected_component_run(
        &projected_component_program(),
        ProjectedComponentCase::Sorted,
        None,
        false,
    );
}

#[test]
fn unsorted_projected_predicate_entry_refuses_before_after() {
    projected_component_run(
        &projected_component_program(),
        ProjectedComponentCase::Unsorted,
        None,
        false,
    );
}
