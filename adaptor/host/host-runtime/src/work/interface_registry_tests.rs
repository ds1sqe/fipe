use super::*;
use crate::work::Context;
use fipe_base::meter::{RunError, RunLimits};
use fipe_embed::embed::Outcome;
use fipe_library::library;
use fipe_semantic::resolve;

// Exhaustive independently of the registry table: a new enum variant also
// needs an expected canonical member here before this test can compile.
fn expected(op: Op) -> (&'static str, &'static str, &'static str) {
    match op {
            Op::Time(op) => ("time_effects", match op {
                TimeOp::MonotonicNow => "monotonic_now", TimeOp::Elapsed => "elapsed", TimeOp::WallNow => "wall_now", TimeOp::Sleep => "sleep",
            }, match op {
                TimeOp::MonotonicNow => "time.monotonic_now ()", TimeOp::Elapsed => "time.now () | { Ok a => time.elapsed a a, Err e => Err e }", TimeOp::WallNow => "time.wall_now ()", TimeOp::Sleep => "time.sleep (time.Duration 0)",
            }),
            Op::Work(op) => ("app.work", match op {
                WorkOp::File => "file",
                WorkOp::Stream => "stream",
                WorkOp::StartRead => "start_read",
                WorkOp::StartStreamRead => "start_stream_read",
                WorkOp::Wait => "wait",
                WorkOp::View => "view",
                WorkOp::StartReadInto => "start_read_into",
            }, match op {
                WorkOp::File => "work.file \"f\"",
                WorkOp::Stream => "work.stream \"s\"",
                WorkOp::StartRead => "work.start_read (work.file \"f\")",
                WorkOp::StartStreamRead => "work.start_stream_read (work.stream \"s\")",
                WorkOp::Wait => "work.wait (work.start_read (work.file \"f\"))",
                WorkOp::View => "work.view \"v\"",
                WorkOp::StartReadInto => "work.start_read_into (work.file \"f\") (work.view \"v\")",
            }),
            Op::Data(op) => ("app.data", match op {
                DataOp::Record => "record",
                DataOp::Field => "field",
                DataOp::Read => "read",
                DataOp::Write => "write",
                DataOp::Schema => "schema",
                DataOp::RequestSchema => "request_schema",
                DataOp::RequestField => "request_field",
                DataOp::ReadSchema => "read_schema",
                DataOp::Get => "get",
                DataOp::Set => "set",
                DataOp::Load => "load",
                DataOp::Store => "store",
                DataOp::FetchAdd => "fetch_add",
            }, match op {
                DataOp::Record => "data.record \"r\"",
                DataOp::Field => "data.field (data.record \"r\") \"counter\"",
                DataOp::Read => "data.read (data.field (data.record \"r\") \"counter\")",
                DataOp::Write => "data.write (data.field (data.record \"r\") \"counter\") 1",
                DataOp::Schema => "data.schema (data.record \"r\")",
                DataOp::RequestSchema => "data.request_schema (data.record \"r\")",
                DataOp::RequestField => "data.request_field (data.field (data.record \"r\") \"counter\")",
                DataOp::ReadSchema => "data.read_schema (data.schema (data.record \"r\")) \"counter\"",
                DataOp::Get => "data.get (data.record \"r\")",
                DataOp::Set => "data.set (data.record \"r\") 1",
                DataOp::Load => "data.load (data.record \"r\")",
                DataOp::Store => "data.store (data.record \"r\") 1",
                DataOp::FetchAdd => "data.fetch_add (data.record \"r\") 1",
            }),
        }
}

fn context(time: bool) -> Context {
    let mut imports = String::new();
    if time {
        imports.push_str("use std.time\n");
    }
    if cfg!(feature = "native-io") {
        imports.push_str("use app.work\n");
    }
    if cfg!(feature = "data") {
        imports.push_str("use app.data\n");
    }
    Context::new(
        &Selection {
            time: time.then_some(TimeGroups {
                monotonic: true,
                wall: true,
                timer: time,
            }),
            io: None,
            work: cfg!(feature = "native-io").then_some(Withheld(&[])),
            data: cfg!(feature = "data").then_some(Withheld(&[])),
        },
        library::time::SOURCES,
        &imports,
    )
    .unwrap()
}

#[test]
fn registry_and_profiles_have_exactly_the_selected_members() {
    for time in [false, true] {
        let context = context(time);
        let members = context.profile.checked_declarations().members();
        let mut actual: Vec<_> = members
            .iter()
            .filter_map(|member| {
                let resolve::Origin::Host(namespace) = &member.member.origin
                else {
                    return None;
                };
                member.member.provider.then_some((
                    namespace.as_str(),
                    member.member.name.as_str(),
                ))
            })
            .collect();
        let mut expected_members = if time {
            vec![
                ("time_effects", "monotonic_now"),
                ("time_effects", "elapsed"),
                ("time_effects", "wall_now"),
                ("time_effects", "sleep"),
            ]
        } else {
            vec![]
        };
        if cfg!(feature = "native-io") {
            expected_members.extend(
                [
                    "file",
                    "stream",
                    "start_read",
                    "start_stream_read",
                    "wait",
                    "view",
                    "start_read_into",
                ]
                .map(|label| ("app.work", label)),
            );
        }
        if cfg!(feature = "data") {
            expected_members.extend(
                [
                    "record",
                    "field",
                    "read",
                    "write",
                    "schema",
                    "request_schema",
                    "request_field",
                    "read_schema",
                    "get",
                    "set",
                    "load",
                    "store",
                    "fetch_add",
                ]
                .map(|label| ("app.data", label)),
            );
        }
        actual.sort_unstable();
        expected_members.sort_unstable();
        assert_eq!(actual, expected_members);
        let mut compiled: Vec<_> = Op::MEMBERS
            .iter()
            .filter_map(|&(namespace, label, op)| {
                let (expected_ns, expected_label, _) = expected(op);
                assert_eq!((namespace, label), (expected_ns, expected_label));
                let compiled = match op {
                    Op::Time(_) => time,
                    Op::Work(_) => cfg!(feature = "native-io"),
                    Op::Data(_) => cfg!(feature = "data"),
                };
                compiled.then_some((namespace, label))
            })
            .collect();
        compiled.sort_unstable();
        assert_eq!(compiled, actual);
    }
}

#[test]
fn every_registered_operation_has_an_entry_and_withholding_removes_it() {
    let mut full = context(true);
    for &(namespace, label, op) in Op::MEMBERS {
        let compiled = match op {
            Op::Time(_) => true,
            Op::Work(_) => cfg!(feature = "native-io"),
            Op::Data(_) => cfg!(feature = "data"),
        };
        if !compiled {
            continue;
        }
        let (_, _, source) = expected(op);
        let checked = full.prepare(source).unwrap();
        let mut machine = Machine::new(full.profile.clone(), Some(100_000));
        assert!(
            matches!(
                machine.run(&checked.code, RunLimits::default()),
                Ok(Outcome::Request(_))
            ),
            "{namespace}.{label}"
        );
        let labels = [label];
        let selection = Selection {
            time: Some(TimeGroups {
                monotonic: !matches!(
                    op,
                    Op::Time(TimeOp::MonotonicNow | TimeOp::Elapsed)
                ),
                wall: !matches!(op, Op::Time(TimeOp::WallNow)),
                timer: !matches!(op, Op::Time(TimeOp::Sleep)),
            }),
            io: None,
            work: cfg!(feature = "native-io").then_some(Withheld(&labels)),
            data: cfg!(feature = "data").then_some(Withheld(&labels)),
        };
        let withheld = profile(&full.declarations, &selection);
        let mut machine = Machine::new(withheld, Some(100_000));
        assert!(
            matches!(
                machine.run(&checked.code, RunLimits::default()),
                Err(RunError::MissingMember { .. })
            ),
            "{namespace}.{label}"
        );
    }
}

#[test]
fn every_entry_dispatches_its_own_operation() {
    use fipe_embed::embed::{Reply, Request};
    use fipe_value::value::{resource::ResourceDomain, Value};
    let mut context = context(true);
    let domain = ResourceDomain::new();
    for &(_, _, op) in Op::MEMBERS {
        let compiled = match op {
            Op::Time(_) => true,
            Op::Work(_) => cfg!(feature = "native-io"),
            Op::Data(_) => cfg!(feature = "data"),
        };
        if !compiled {
            continue;
        }
        let checked = context.prepare(expected(op).2).unwrap();
        let mut machine = Machine::new(context.profile.clone(), Some(100_000));
        let limits = RunLimits::default();
        let mut outcome = machine.run(&checked.code, limits).unwrap();
        let mut seen = vec![];
        while let Outcome::Request(Request::Call { declaration, .. }) = outcome
        {
            let member = {
                let view = machine.view().unwrap();
                let tables = view.tables();
                let declaration = &tables.declarations[declaration];
                (
                    tables.namespaces[declaration.namespace].clone(),
                    declaration.label.clone(),
                )
            };
            let (id, call) =
                machine.dispatch(&mut (), limits).unwrap().into_parts();
            let (namespace, label, _) = expected(call.op);
            assert_eq!(
                (member.0.as_str(), member.1.as_str()),
                (namespace, label)
            );
            seen.push(call.op);
            let value = if call.op == Op::Time(TimeOp::Elapsed) {
                Value::Int(0)
            } else {
                call.witness.as_ref().map_or_else(
                    || match call.op {
                        Op::Work(WorkOp::Wait) => Value::text(""),
                        Op::Time(TimeOp::Sleep)
                        | Op::Data(
                            DataOp::Write | DataOp::Set | DataOp::Store,
                        ) => Value::Unit,
                        _ => Value::Int(0),
                    },
                    |witness| domain.issue(witness, Rc::from([0u8; 8])),
                )
            };
            let value = match &call.time_reply {
                Some(schema) => schema.encode(Ok(value)).unwrap(),
                None => value,
            };
            outcome =
                machine.reply(&id, Reply::Value(Ok(value)), limits).unwrap();
        }
        assert!(matches!(outcome, Outcome::Done(Ok(_))));
        assert!(seen.contains(&op), "{op:?}");
    }
}

#[test]
fn known_source_is_not_requested_again_after_the_constructor_supplies_it() {
    let mut context = Context::new(
        &Selection {
            time: Some(TimeGroups::default()),
            ..Selection::default()
        },
        library::time::SOURCES,
        "use std.time",
    )
    .unwrap();
    assert!(matches!(
        context.session.line("use std.time\ntime.duration 1"),
        Outcome::Done(Ok(_))
    ));
}
