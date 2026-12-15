//! Actual checked delayed requests; no native row operation substitutes for dispatch.
// Short names track records, Contexts, Hosts, executions and tickets.
// Each test keeps the metadata protocol transitions and assertions together.
#![allow(clippy::many_single_char_names)]
#![expect(clippy::too_many_lines)]
use fipe::value::{Reason, Value};
use fipe_lifecycle_host_proof::{data::*, work::*};
const fn grants() -> DataGrants {
    DataGrants {
        schema: true,
        read: true,
        write: true,
        atomic: true,
    }
}
fn setup(limits: DataLimits) -> (SharedRecord, GrantControl, Context, Host) {
    let record = SharedRecord::new([2, 7], limits).unwrap();
    let (attachment, control) = record.attach(grants()).unwrap();
    let mut host = Host::with_limits(Limits::default()).unwrap();
    host.register_data("r", attachment).unwrap();
    (record, control, Context::default(), host)
}
fn start(
    c: &mut Context,
    h: &mut Host,
    source: &str,
    input: Option<Value>,
) -> (Execution, Progress) {
    let checked = c.prepare(source).unwrap();
    c.execute(h, &checked, input).unwrap()
}
fn done(p: Progress) -> Value {
    match p {
        Progress::Done(Ok(v)) => v,
        _ => panic!("expected value"),
    }
}
fn fault(p: Progress, text: &str) {
    let Progress::Done(Err(f)) = p else {
        panic!("expected {text}")
    };
    assert_eq!(f.reason, Reason::Host(text.into()));
}
fn pending(
    c: &mut Context,
    h: &mut Host,
    source: &str,
    input: Option<Value>,
) -> (Execution, MetadataTicket) {
    let (e, p) = start(c, h, source, input);
    let Progress::Metadata(t) = p else {
        panic!("expected metadata")
    };
    (e, t)
}
fn request(c: &mut Context, h: &mut Host) -> (Execution, MetadataTicket) {
    pending(c,h,"data.read_schema (data.request_schema (data.record \"r\")) \"counter\"",None)
}
fn publish(e: &mut Execution, h: &mut Host, reply: MetadataReply) -> Progress {
    match e.publish_metadata(h, reply) {
        Ok(p) => p,
        Err(e) => panic!("publish: {:?}", e.error()),
    }
}
fn run(c: &mut Context, h: &mut Host, source: &str) -> Value {
    done(start(c, h, source, None).1)
}
#[test]
fn actual_delayed_schema_preserves_site_and_copies_once_before_row_read() {
    let (r, _, mut c, mut h) = setup(DataLimits::default());
    let before = r.status().unwrap();
    let (mut e, t) = request(&mut c, &mut h);
    let reply = e.take_metadata_reply(&h, &t).unwrap();
    let snapshot = reply.snapshot().clone();
    assert_eq!(reply.kind(), MetadataKind::Schema);
    assert!(reply.field().is_none());
    assert!(reply.site().source.contains("data.request_schema"));
    assert_eq!(reply.universal_positive(), Err(MetadataError::Unknown));
    assert_eq!(
        e.take_metadata_reply(&h, &t).err(),
        Some(MetadataError::AlreadyTaken)
    );
    let copied = r.status().unwrap();
    assert_eq!(copied.successful_reads(), before.successful_reads());
    assert!(
        copied.accounting().committed(Dimension::CopiedBytes)
            > before.accounting().committed(Dimension::CopiedBytes)
    );
    assert_eq!(done(publish(&mut e, &mut h, reply)), Value::Int(2));
    assert_eq!(r.status().unwrap().successful_reads(), 1);
    assert_eq!(snapshot.fields()[0].offset, 0);
}
#[test]
fn actual_reorder_and_binding_replacement_reject_old_reply_at_original_call() {
    for binding in [false, true] {
        let (r, _, mut c, mut h) = setup(DataLimits::default());
        let (mut e, t) = request(&mut c, &mut h);
        let reply = e.take_metadata_reply(&h, &t).unwrap();
        let history = reply.snapshot().clone();
        let replacement =
            SharedRecord::new([91, 17], DataLimits::default()).unwrap();
        if binding {
            h.replace_data("r", replacement.attach(grants()).unwrap().0)
                .unwrap();
        } else {
            r.reorder(FieldOrder::TagCounter).unwrap();
        }
        let Progress::Done(Err(f)) = publish(&mut e, &mut h, reply) else {
            panic!("stale")
        };
        assert_eq!(f.reason, Reason::Host("Stale".into()));
        assert_eq!(f.span, history.site().span);
        assert_eq!(r.status().unwrap().successful_reads(), 0);
        assert_eq!(replacement.status().unwrap().successful_reads(), 0);
        assert_eq!(history.fields()[0].offset, 0);
        let (mut fresh, t) = request(&mut c, &mut h);
        let reply = fresh.take_metadata_reply(&h, &t).unwrap();
        assert_eq!(
            done(publish(&mut fresh, &mut h, reply)),
            Value::Int(if binding { 91 } else { 2 })
        );
    }
}
#[test]
fn swapped_replies_are_recoverable_and_two_original_executions_finish() {
    let (r, _, mut c, mut h) = setup(DataLimits::default());
    let (mut a, ta) = request(&mut c, &mut h);
    let (mut b, tb) = request(&mut c, &mut h);
    assert_eq!(
        a.take_metadata_reply(&h, &tb).err(),
        Some(MetadataError::Association)
    );
    let ra = a.take_metadata_reply(&h, &ta).unwrap();
    let rb = b.take_metadata_reply(&h, &tb).unwrap();
    let Err(err) = b.publish_metadata(&mut h, ra) else {
        panic!("foreign reply")
    };
    assert_eq!(err.error(), &MetadataError::Association);
    assert_eq!(r.status().unwrap().successful_reads(), 0);
    assert_eq!(done(publish(&mut b, &mut h, rb)), Value::Int(2));
    assert_eq!(
        done(publish(&mut a, &mut h, err.into_reply())),
        Value::Int(2)
    );
}
#[test]
fn field_metadata_reuses_full_table_without_views_and_preserves_modes() {
    let (r, control, mut c, mut h) = setup(DataLimits::default());
    control
        .set(DataGrants {
            schema: true,
            read: true,
            ..DataGrants::default()
        })
        .unwrap();
    let fields: Vec<_> = (0..4)
        .map(|_| {
            run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"")
        })
        .collect();
    let before = r.status().unwrap().accounting().live(Dimension::Views);
    control.set(grants()).unwrap();
    let (mut e, t) = pending(
        &mut c,
        &mut h,
        "data.request_field",
        Some(fields[0].clone()),
    );
    let reply = e.take_metadata_reply(&h, &t).unwrap();
    assert_eq!(reply.kind(), MetadataKind::Field);
    assert_eq!(reply.field().unwrap().id, FieldId::Counter);
    let reused = done(publish(&mut e, &mut h, reply));
    assert_eq!(reused, fields[0]);
    assert_eq!(
        r.status().unwrap().accounting().live(Dimension::Views),
        before
    );
    fault(
        start(&mut c, &mut h, "f => data.write f 9", Some(reused)).1,
        "Denied",
    );
    fault(
        start(
            &mut c,
            &mut h,
            "data.field (data.record \"r\") \"counter\"",
            None,
        )
        .1,
        "Budget(Views)",
    );
}
#[test]
fn schema_data_history_survives_write_but_strict_field_reply_is_stale() {
    for field in [false, true] {
        let (r, _, mut c, mut h) = setup(DataLimits::default());
        let v =
            run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
        let (mut e, t) = if field {
            pending(
                &mut c,
                &mut h,
                "f => data.read (data.request_field f)",
                Some(v),
            )
        } else {
            request(&mut c, &mut h)
        };
        let reply = e.take_metadata_reply(&h, &t).unwrap();
        let old = reply.snapshot().observed_data_revision();
        let scalar = run(&mut c, &mut h, "data.get (data.record \"r\")");
        run(&mut c, &mut h, "data.set (data.record \"r\") 9");
        assert_eq!(scalar, Value::Int(2));
        assert!(r.status().unwrap().data_revision() > old);
        if field {
            fault(publish(&mut e, &mut h, reply), "Stale");
        } else {
            assert_eq!(done(publish(&mut e, &mut h, reply)), Value::Int(9));
        }
    }
}
#[test]
fn schema_rights_service_close_and_source_failures_are_distinct() {
    for expected in ["Denied", "Unavailable", "Closed", "Stale"] {
        let (r, control, mut c, mut h) = setup(DataLimits::default());
        let (mut e, t) = request(&mut c, &mut h);
        let reply = e.take_metadata_reply(&h, &t).unwrap();
        let history = reply.snapshot().clone();
        match expected {
            "Denied" => control.set(DataGrants::default()).unwrap(),
            "Unavailable" => h.set_metadata_available(false),
            "Closed" => r.close().unwrap(),
            _ => r.replace([91, 17]).unwrap(),
        }
        fault(publish(&mut e, &mut h, reply), expected);
        assert_eq!(r.status().unwrap().successful_reads(), 0);
        assert_eq!(history.fields()[0].name, "counter");
    }
    let (r, _, mut c, mut h) = setup(DataLimits::default());
    h.set_metadata_available(false);
    fault(
        start(
            &mut c,
            &mut h,
            "data.request_schema (data.record \"r\")",
            None,
        )
        .1,
        "Unavailable",
    );
    run(&mut c, &mut h, "data.schema (data.record \"r\")");
    assert_eq!(r.status().unwrap().successful_reads(), 0);
}
#[test]
fn cancellation_and_reset_release_pending_but_keep_exported_history() {
    for reset in [false, true] {
        let (r, _, mut c, mut h) = setup(DataLimits::default());
        let (mut e, t) = request(&mut c, &mut h);
        let reply = e.take_metadata_reply(&h, &t).unwrap();
        if reset {
            c.reset(&mut h).unwrap();
        } else {
            fault(e.cancel_metadata(&mut h, &t).unwrap(), "Cancelled");
        }
        let Err(error) = e.publish_metadata(&mut h, reply) else {
            panic!("late reply")
        };
        assert_eq!(error.error(), &MetadataError::Association);
        let reply = error.into_reply();
        assert_eq!(reply.snapshot().fields()[0].name, "counter");
        let cumulative = r
            .status()
            .unwrap()
            .accounting()
            .committed(Dimension::CopiedBytes);
        drop(reply);
        assert_eq!(
            r.status().unwrap().accounting().live(Dimension::CopyBytes),
            0
        );
        assert_eq!(
            r.status()
                .unwrap()
                .accounting()
                .committed(Dimension::CopiedBytes),
            cumulative
        );
        let (mut fresh, t) = request(&mut c, &mut h);
        let reply = fresh.take_metadata_reply(&h, &t).unwrap();
        assert_eq!(done(publish(&mut fresh, &mut h, reply)), Value::Int(2));
    }
}
#[test]
fn pending_and_schema_capacity_reservations_include_synchronous_admission() {
    let (_, _, mut c, mut h) = setup(DataLimits::default());
    let mut pending_requests = Vec::new();
    for _ in 0..4 {
        pending_requests.push(request(&mut c, &mut h));
    }
    fault(
        start(
            &mut c,
            &mut h,
            "data.request_schema (data.record \"r\")",
            None,
        )
        .1,
        "Profile",
    );
    fault(
        start(&mut c, &mut h, "data.schema (data.record \"r\")", None).1,
        "Profile",
    );
    let (mut e, t) = pending_requests.pop().unwrap();
    fault(e.cancel_metadata(&mut h, &t).unwrap(), "Cancelled");
    run(&mut c, &mut h, "data.schema (data.record \"r\")");
}
#[test]
fn dropped_reply_does_not_answer_and_execution_drop_releases_prepared_copy() {
    let (r, _, mut c, mut h) = setup(DataLimits::default());
    let (mut e, t) = request(&mut c, &mut h);
    drop(e.take_metadata_reply(&h, &t).unwrap());
    assert_eq!(
        r.status().unwrap().accounting().live(Dimension::CopyBytes),
        0
    );
    assert_eq!(
        e.take_metadata_reply(&h, &t).err(),
        Some(MetadataError::AlreadyTaken)
    );
    fault(e.cancel_metadata(&mut h, &t).unwrap(), "Cancelled");
    let (e, t) = request(&mut c, &mut h);
    drop(t);
    assert!(r.status().unwrap().accounting().live(Dimension::CopyBytes) > 0);
    drop(e);
    assert_eq!(
        r.status().unwrap().accounting().live(Dimension::CopyBytes),
        0
    );
}
#[test]
fn scope_publish_only_queues_and_drive_revalidates_actual_reorder() {
    let (r, _, mut c, mut h) = setup(DataLimits::default());
    let mut scope = h.scope(Limits::default()).unwrap();
    let checked=c.prepare("data.read_schema (data.request_schema (data.record \"r\")) \"counter\"").unwrap();
    let (task, _) = scope
        .execute(&mut c, &mut h, &checked, None, OperationOptions::None)
        .unwrap();
    let ticket = loop {
        if let Ok(t) = scope.metadata_ticket(&h, &task) {
            break t;
        }
        scope.drive(&mut h).unwrap();
    };
    let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
    assert!(matches!(
        scope.publish_metadata(&mut h, &task, reply),
        Ok(ScopedProgress::Waiting)
    ));
    assert_eq!(r.status().unwrap().successful_reads(), 0);
    r.reorder(FieldOrder::TagCounter).unwrap();
    let mut completed = false;
    for _ in 0..100 {
        if let ScopedProgress::Done(report) =
            scope.observe(&mut h, &task).unwrap()
        {
            let TaskEnd::Fault { fault, .. } = report.end else {
                panic!("stale")
            };
            assert_eq!(fault.reason, Reason::Host("Stale".into()));
            completed = true;
            break;
        }
    }
    assert!(completed);
    assert_eq!(r.status().unwrap().successful_reads(), 0);
}
#[test]
fn capture_limits_roll_back_without_copy_and_zero_pending_is_a_checked_refusal()
{
    for limits in [
        DataLimits::default().schemas(0).unwrap(),
        DataLimits::default().observations(0).unwrap(),
        DataLimits::default().observation_bytes(0).unwrap(),
        DataLimits::default().with(Dimension::CopyBytes, 0).unwrap(),
        DataLimits::default()
            .with(Dimension::CopiedBytes, 0)
            .unwrap(),
    ] {
        let (r, _, mut c, mut h) = setup(limits);
        let before = r.status().unwrap();
        assert!(matches!(
            start(
                &mut c,
                &mut h,
                "data.request_schema (data.record \"r\")",
                None
            )
            .1,
            Progress::Done(Err(_))
        ));
        assert_eq!(r.status().unwrap(), before);
    }
    let r = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
    let mut h = Host::with_metadata_limits(
        Limits::default(),
        MetadataLimits::default().pending(0).unwrap(),
    )
    .unwrap();
    h.register_data("r", r.attach(grants()).unwrap().0).unwrap();
    let mut c = Context::default();
    fault(
        start(
            &mut c,
            &mut h,
            "data.request_schema (data.record \"r\")",
            None,
        )
        .1,
        "Profile",
    );
    assert_eq!(
        r.status()
            .unwrap()
            .accounting()
            .committed(Dimension::CopiedBytes),
        0
    );
}
#[test]
fn provider_change_before_take_and_after_publish_is_checked_at_each_boundary() {
    for after_publish in [false, true] {
        for field in [false, true] {
            let (r, _, mut c, mut h) = setup(DataLimits::default());
            let v = run(
                &mut c,
                &mut h,
                "data.field (data.record \"r\") \"counter\"",
            );
            let (mut e, t) = if field {
                pending(&mut c, &mut h, "data.request_field", Some(v))
            } else {
                pending(
                    &mut c,
                    &mut h,
                    "data.request_schema (data.record \"r\")",
                    None,
                )
            };
            if !after_publish {
                r.reorder(FieldOrder::TagCounter).unwrap();
            }
            let reply = e.take_metadata_reply(&h, &t).unwrap();
            if after_publish {
                let descriptor = done(publish(&mut e, &mut h, reply));
                r.reorder(FieldOrder::TagCounter).unwrap();
                fault(
                    start(
                        &mut c,
                        &mut h,
                        if field {
                            "data.read"
                        } else {
                            "s => data.read_schema s \"counter\""
                        },
                        Some(descriptor),
                    )
                    .1,
                    "Stale",
                );
            } else {
                fault(publish(&mut e, &mut h, reply), "Stale");
            }
            assert_eq!(r.status().unwrap().successful_reads(), 0);
        }
    }
}
#[test]
fn schema_only_and_row_only_rights_do_not_upgrade_field_modes() {
    let (r, control, mut c, mut h) = setup(DataLimits::default());
    control
        .set(DataGrants {
            schema: true,
            ..DataGrants::default()
        })
        .unwrap();
    let v = run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
    let (mut e, t) = pending(&mut c, &mut h, "data.request_field", Some(v));
    let reply = e.take_metadata_reply(&h, &t).unwrap();
    control.set(grants()).unwrap();
    let v = done(publish(&mut e, &mut h, reply));
    fault(start(&mut c, &mut h, "data.read", Some(v)).1, "Denied");
    let (mut e, t) = pending(
        &mut c,
        &mut h,
        "data.request_schema (data.record \"r\")",
        None,
    );
    let reply = e.take_metadata_reply(&h, &t).unwrap();
    control
        .set(DataGrants {
            schema: true,
            ..DataGrants::default()
        })
        .unwrap();
    let schema = done(publish(&mut e, &mut h, reply));
    fault(
        start(
            &mut c,
            &mut h,
            "s => data.read_schema s \"counter\"",
            Some(schema),
        )
        .1,
        "Denied",
    );
    control
        .set(DataGrants {
            read: true,
            ..DataGrants::default()
        })
        .unwrap();
    fault(
        start(
            &mut c,
            &mut h,
            "data.request_schema (data.record \"r\")",
            None,
        )
        .1,
        "Denied",
    );
    assert_eq!(r.status().unwrap().successful_reads(), 0);
}
#[test]
fn host_drop_clears_unexported_history_despite_retirement_and_scope_handles() {
    let (r, _, mut c, mut h) = setup(DataLimits::default());
    let (mut e, t) = request(&mut c, &mut h);
    let retirement = h.retirement();
    let other = SharedRecord::new([3, 4], DataLimits::default()).unwrap();
    let mut unrelated = Host::default();
    unrelated
        .register_data("r", other.attach(grants()).unwrap().0)
        .unwrap();
    drop(h);
    assert_eq!(
        r.status().unwrap().accounting().live(Dimension::CopyBytes),
        0
    );
    assert_eq!(
        e.take_metadata_reply(&unrelated, &t).err(),
        Some(MetadataError::Association)
    );
    assert_eq!(
        run(
            &mut Context::default(),
            &mut unrelated,
            "data.get (data.record \"r\")"
        ),
        Value::Int(3)
    );
    drop(retirement);
}

#[test]
fn real_scope_cancel_close_and_sibling_fault_discard_queued_metadata() {
    for action in ["cancel", "close", "sibling"] {
        let (r, _, mut c, mut h) = setup(DataLimits::default());
        h.grant_cancel(true);
        let mut scope = h.scope(Limits::default()).unwrap();
        let checked = c.prepare("data.read_schema (data.request_schema (data.record \"r\")) \"counter\"").unwrap();
        let (task, _) = scope
            .execute(&mut c, &mut h, &checked, None, OperationOptions::None)
            .unwrap();
        let mut ticket = None;
        for _ in 0..100 {
            ticket = scope.metadata_ticket(&h, &task).ok();
            if ticket.is_some() {
                break;
            }
            scope.drive(&mut h).unwrap();
        }
        let reply = scope
            .take_metadata_reply(&h, &task, &ticket.unwrap())
            .unwrap();
        if action == "sibling" {
            // Keep the metadata externally taken so the failing task can win first.
            let fail = c.prepare("data.record \"missing\"").unwrap();
            let (failed, _) = scope
                .execute(&mut c, &mut h, &fail, None, OperationOptions::None)
                .unwrap();
            for _ in 0..100 {
                if matches!(
                    scope.observe(&mut h, &failed).unwrap(),
                    ScopedProgress::Done(_)
                ) {
                    break;
                }
            }
        } else {
            assert!(scope.publish_metadata(&mut h, &task, reply).is_ok());
            if action == "cancel" {
                scope.cancel(&mut h).unwrap();
                assert!(
                    r.status().unwrap().accounting().live(Dimension::CopyBytes)
                        > 0
                );
                scope.drive(&mut h).unwrap();
            } else {
                scope.close(&mut h).unwrap();
            }
            assert_eq!(
                r.status().unwrap().accounting().live(Dimension::CopyBytes),
                0
            );
            assert_eq!(r.status().unwrap().successful_reads(), 0);
            continue;
        }
        let Err(err) = scope.publish_metadata(&mut h, &task, reply) else {
            panic!("late sibling reply")
        };
        assert_eq!(err.error(), &MetadataError::Association);
        drop(err);
        assert_eq!(
            r.status().unwrap().accounting().live(Dimension::CopyBytes),
            0
        );
        assert_eq!(r.status().unwrap().successful_reads(), 0);
    }
}

#[test]
fn complete_capture_take_publication_use_revision_and_authority_matrix() {
    for field in [false, true] {
        for interval in ["before_take", "taken", "after_publish"] {
            for change in [
                "data",
                "schema",
                "source",
                "binding",
                "schema_revoke",
                "row_revoke",
                "regrant",
                "close",
            ] {
                let (r, control, mut c, mut h) = setup(DataLimits::default());
                let input = if field {
                    Some(run(
                        &mut c,
                        &mut h,
                        "data.field (data.record \"r\") \"counter\"",
                    ))
                } else {
                    None
                };
                let (mut e, t) = pending(
                    &mut c,
                    &mut h,
                    if field {
                        "data.request_field"
                    } else {
                        "data.request_schema (data.record \"r\")"
                    },
                    input,
                );
                let mutate = |c: &mut Context, h: &mut Host| match change {
                    "data" => {
                        run(c, h, "data.set (data.record \"r\") 2");
                    }
                    "schema" => r.reorder(FieldOrder::TagCounter).unwrap(),
                    "source" => r.replace([91, 17]).unwrap(),
                    "binding" => {
                        let replacement =
                            SharedRecord::new([91, 17], DataLimits::default())
                                .unwrap();
                        h.replace_data(
                            "r",
                            replacement.attach(grants()).unwrap().0,
                        )
                        .unwrap();
                    }
                    "schema_revoke" => control
                        .set(DataGrants {
                            schema: false,
                            ..grants()
                        })
                        .unwrap(),
                    "row_revoke" => control
                        .set(DataGrants {
                            schema: true,
                            ..DataGrants::default()
                        })
                        .unwrap(),
                    "regrant" => {
                        control.set(DataGrants::default()).unwrap();
                        control.set(grants()).unwrap();
                    }
                    "close" => r.close().unwrap(),
                    _ => unreachable!(),
                };
                if interval == "before_take" {
                    mutate(&mut c, &mut h);
                }
                let reply = e.take_metadata_reply(&h, &t).unwrap();
                let history = reply.snapshot().clone();
                assert_eq!(
                    reply.universal_positive(),
                    Err(MetadataError::Unknown)
                );
                if interval == "taken" {
                    mutate(&mut c, &mut h);
                }
                let publication = publish(&mut e, &mut h, reply);
                let publish_error = if interval == "after_publish" {
                    None
                } else {
                    match change {
                        "data" if field => Some("Stale"),
                        "schema" | "source" | "binding" => Some("Stale"),
                        "schema_revoke" => Some("Denied"),
                        "close" => Some("Closed"),
                        _ => None,
                    }
                };
                if let Some(error) = publish_error {
                    fault(publication, error);
                } else {
                    let descriptor = done(publication);
                    if interval == "after_publish" {
                        mutate(&mut c, &mut h);
                    }
                    let read = start(
                        &mut c,
                        &mut h,
                        if field {
                            "data.read"
                        } else {
                            "s => data.read_schema s \"counter\""
                        },
                        Some(descriptor),
                    )
                    .1;
                    let expected = match change {
                        "data" if field => Some("Stale"),
                        "schema" | "source" => Some("Stale"),
                        "binding" => Some("Key"),
                        "schema_revoke" if !field => Some("Denied"),
                        "row_revoke" => Some("Denied"),
                        "close" => Some("Closed"),
                        _ => None,
                    };
                    if let Some(error) = expected {
                        fault(read, error);
                    } else {
                        assert_eq!(done(read), Value::Int(2));
                    }
                }
                assert_eq!(history.fields()[0].name, "counter");
                assert_eq!(history.fields()[0].offset, 0);
                println!("metadata matrix field={field} interval={interval} change={change} original_history_offset=0 reads={}", r.status().unwrap().successful_reads());
            }
        }
    }
}
