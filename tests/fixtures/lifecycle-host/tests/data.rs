//! Public checked record consumers; native controls never substitute for language calls.
use fipe::{
    value::{Reason, Value},
    vm::Fault,
};
use fipe_lifecycle_host_proof::{data::*, work::*};

const fn full() -> DataGrants {
    DataGrants {
        schema: true,
        read: true,
        write: true,
        atomic: true,
    }
}
fn setup(limits: DataLimits) -> (SharedRecord, GrantControl, Context, Host) {
    let record = SharedRecord::new([2, 7], limits).unwrap();
    let (attachment, control) = record.attach(full()).unwrap();
    let mut host = Host::with_limits(Limits::default()).unwrap();
    host.register_data("r", attachment).unwrap();
    (record, control, Context::default(), host)
}
fn execute(
    c: &mut Context,
    h: &mut Host,
    source: &str,
    input: Option<Value>,
) -> Progress {
    let checked = c.prepare(source).unwrap();
    c.execute(h, &checked, input).unwrap().1
}
fn value(p: Progress) -> Value {
    match p {
        Progress::Done(Ok(v)) => v,
        _ => panic!("expected completed value"),
    }
}
fn run(c: &mut Context, h: &mut Host, source: &str) -> Value {
    value(execute(c, h, source, None))
}
fn error(p: Progress, expected: &str) -> Fault {
    let Progress::Done(Err(f)) = p else {
        panic!("expected {expected}")
    };
    assert_eq!(f.reason, Reason::Host(expected.into()));
    f
}
fn field(c: &mut Context, h: &mut Host, name: &str) -> Value {
    run(c, h, &format!("data.field (data.record \"r\") \"{name}\""))
}
fn read(c: &mut Context, h: &mut Host, v: &Value) -> Progress {
    execute(c, h, "data.read", Some(v.clone()))
}

#[test]
fn actual_checked_fields_schema_and_live_record_have_distinct_revisions() {
    let (record, _, mut c, mut h) = setup(DataLimits::default());
    let counter = field(&mut c, &mut h, "counter");
    assert_eq!(value(read(&mut c, &mut h, &counter)), Value::Int(2));
    let schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
    let observation = h.data_schema(&schema).unwrap();
    assert_eq!(observation.layout().shape, [2]);
    assert_eq!(observation.layout().stride, 8);
    assert_eq!(observation.layout().alignment, 1);
    assert_eq!(observation.fields()[0].name, "counter");
    assert_eq!(observation.fields()[0].offset, 0);
    assert!(!observation.fields()[0].nullable);
    assert_eq!(
        run(&mut c, &mut h, "data.set (data.record \"r\") 9"),
        Value::Unit
    );
    error(read(&mut c, &mut h, &counter), "Stale");
    assert_eq!(
        value(execute(
            &mut c,
            &mut h,
            "s => data.read_schema s \"counter\"",
            Some(schema.clone())
        )),
        Value::Int(9)
    );
    assert_eq!(
        h.data_schema(&schema).unwrap().observed_data_revision(),
        observation.observed_data_revision()
    );
    let old = field(&mut c, &mut h, "counter");
    record.reorder(FieldOrder::TagCounter).unwrap();
    error(read(&mut c, &mut h, &old), "Stale");
    error(
        execute(
            &mut c,
            &mut h,
            "s => data.read_schema s \"counter\"",
            Some(schema.clone()),
        ),
        "Stale",
    );
    assert_eq!(h.data_schema(&schema).err(), Some(DataError::Stale));
    let fresh = field(&mut c, &mut h, "counter");
    assert_eq!(value(read(&mut c, &mut h, &fresh)), Value::Int(9));
    let tag = field(&mut c, &mut h, "tag");
    assert_eq!(value(read(&mut c, &mut h, &tag)), Value::Int(7));
    let before = record.status().unwrap();
    record.reorder(FieldOrder::TagCounter).unwrap();
    assert_eq!(record.status().unwrap(), before);
    assert_eq!(
        run(&mut c, &mut h, "data.fetch_add (data.record \"r\") 1"),
        Value::Int(9)
    );
    assert_eq!(
        run(&mut c, &mut h, "data.load (data.record \"r\")"),
        Value::Int(10)
    );
    error(read(&mut c, &mut h, &tag), "Stale");
    let f = error(read(&mut c, &mut h, &fresh), "Stale");
    assert_eq!(&c.source()[f.span.start..f.span.end], "data.read");
}

#[test]
fn captured_modes_current_grants_and_schema_visibility_are_independent() {
    let (record, control, mut c, mut h) = setup(DataLimits::default());
    control
        .set(DataGrants {
            schema: true,
            ..DataGrants::default()
        })
        .unwrap();
    let inert = field(&mut c, &mut h, "counter");
    let schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
    assert!(h.data_schema(&schema).is_ok());
    let before = record.status().unwrap();
    for source in [
        "data.get (data.record \"r\")",
        "data.load (data.record \"r\")",
        "data.fetch_add (data.record \"r\") 1",
    ] {
        error(execute(&mut c, &mut h, source, None), "Denied");
    }
    assert_eq!(record.status().unwrap(), before);
    control.set(full()).unwrap();
    error(read(&mut c, &mut h, &inert), "Denied");
    let valid = field(&mut c, &mut h, "counter");
    control
        .set(DataGrants {
            read: true,
            ..DataGrants::default()
        })
        .unwrap();
    assert_eq!(value(read(&mut c, &mut h, &valid)), Value::Int(2));
    assert_eq!(h.data_schema(&schema).err(), Some(DataError::Denied));
    error(
        execute(
            &mut c,
            &mut h,
            "data.field (data.record \"r\") \"counter\"",
            None,
        ),
        "Denied",
    );
    error(
        execute(&mut c, &mut h, "f => data.write f 3", Some(valid.clone())),
        "Denied",
    );
    control.set(DataGrants::default()).unwrap();
    error(read(&mut c, &mut h, &valid), "Denied");
    control.set(full()).unwrap();
    assert_eq!(value(read(&mut c, &mut h, &valid)), Value::Int(2));
    run(&mut c, &mut h, "data.store (data.record \"r\") 2");
    error(read(&mut c, &mut h, &valid), "Stale");
    for grants in [
        DataGrants {
            atomic: true,
            ..DataGrants::default()
        },
        DataGrants {
            read: true,
            atomic: true,
            ..DataGrants::default()
        },
        DataGrants {
            write: true,
            atomic: true,
            ..DataGrants::default()
        },
    ] {
        control.set(grants).unwrap();
        let before = record.status().unwrap();
        error(
            execute(
                &mut c,
                &mut h,
                "data.fetch_add (data.record \"r\") 1",
                None,
            ),
            "Denied",
        );
        assert_eq!(record.status().unwrap(), before);
    }
}

#[test]
fn source_binding_domain_and_reset_never_retarget_old_resources() {
    let (record, control, mut c, mut h) = setup(DataLimits::default());
    let old_record = run(&mut c, &mut h, "data.record \"r\"");
    let old_field = field(&mut c, &mut h, "counter");
    let old_schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
    record.replace([31, 73]).unwrap();
    error(read(&mut c, &mut h, &old_field), "Stale");
    assert_eq!(h.data_schema(&old_schema).err(), Some(DataError::Stale));
    assert_eq!(
        value(execute(
            &mut c,
            &mut h,
            "data.get",
            Some(old_record.clone())
        )),
        Value::Int(31)
    );
    let (other, _, mut other_c, mut other_h) = setup(DataLimits::default());
    let foreign = field(&mut other_c, &mut other_h, "counter");
    // Another session's nominal Field is refused at the input gate, before
    // any effect, where the legacy VM faulted at run time.
    let checked = c.prepare("data.read").unwrap();
    assert_eq!(
        c.execute(&mut h, &checked, Some(foreign)).err(),
        Some(Refusal::Input)
    );
    assert_eq!(other.status().unwrap().successful_reads(), 0);
    let (same_context_attachment, _) = other.attach(full()).unwrap();
    let mut same_context_host = Host::default();
    same_context_host
        .register_data("r", same_context_attachment)
        .unwrap();
    let same_context_foreign = field(&mut c, &mut same_context_host, "counter");
    error(read(&mut c, &mut h, &same_context_foreign), "Issuer");
    let replacement =
        SharedRecord::new([91, 17], DataLimits::default()).unwrap();
    let (a, new_control) = replacement.attach(full()).unwrap();
    h.replace_data("r", a).unwrap();
    assert_eq!(control.set(full()), Err(DataError::Closed));
    error(execute(&mut c, &mut h, "data.get", Some(old_record)), "Key");
    error(read(&mut c, &mut h, &old_field), "Key");
    assert_eq!(h.data_schema(&old_schema).err(), Some(DataError::Key));
    let fresh = run(&mut c, &mut h, "data.record \"r\"");
    let checked = c.prepare("data.get").unwrap();
    c.reset(&mut h).unwrap();
    assert_eq!(
        c.execute(&mut h, &checked, Some(fresh.clone())).err(),
        Some(Refusal::Context)
    );
    let checked = c.prepare("data.get").unwrap();
    assert_eq!(
        c.execute(&mut h, &checked, Some(fresh)).err(),
        Some(Refusal::Input)
    );
    assert_eq!(
        run(&mut c, &mut h, "data.get (data.record \"r\")"),
        Value::Int(91)
    );
    assert_eq!(replacement.status().unwrap().lifetime_attachments(), 1);
    drop(h);
    assert_eq!(new_control.set(full()), Err(DataError::Closed));
}

#[test]
fn exact_i64_inputs_atomic_old_values_and_overflow_leave_no_partial_effect() {
    let (record, _, mut c, mut h) = setup(DataLimits::default());
    for n in [i64::MIN, i64::MAX, 0] {
        assert_eq!(
            run(&mut c, &mut h, &format!("data.set (data.record \"r\") {n}")),
            Value::Unit
        );
        assert_eq!(
            run(&mut c, &mut h, "data.load (data.record \"r\")"),
            Value::Int(n)
        );
    }
    for literal in ["9223372036854775808", "-9223372036854775809"] {
        let before = record.status().unwrap();
        error(
            execute(
                &mut c,
                &mut h,
                &format!("data.store (data.record \"r\") {literal}"),
                None,
            ),
            "Overflow",
        );
        assert_eq!(record.status().unwrap(), before);
    }
    for (n, delta) in [(i64::MAX, 1), (i64::MIN, -1)] {
        run(
            &mut c,
            &mut h,
            &format!("data.store (data.record \"r\") {n}"),
        );
        let before = record.status().unwrap();
        error(
            execute(
                &mut c,
                &mut h,
                &format!("data.fetch_add (data.record \"r\") {delta}"),
                None,
            ),
            "Overflow",
        );
        assert_eq!(record.status().unwrap(), before);
    }
    run(&mut c, &mut h, "data.store (data.record \"r\") 8");
    assert_eq!(
        run(&mut c, &mut h, "data.fetch_add (data.record \"r\") -3"),
        Value::Int(8)
    );
    assert_eq!(
        run(&mut c, &mut h, "data.get (data.record \"r\")"),
        Value::Int(5)
    );
}

#[test]
fn checked_field_write_stales_itself_and_unsupported_names_do_not_charge() {
    let (record, _, mut c, mut h) = setup(DataLimits::default());
    let f = field(&mut c, &mut h, "tag");
    assert_eq!(
        value(execute(
            &mut c,
            &mut h,
            "f => data.write f 7",
            Some(f.clone())
        )),
        Value::Unit
    );
    error(read(&mut c, &mut h, &f), "Stale");
    let before = record.status().unwrap();
    error(
        execute(
            &mut c,
            &mut h,
            "data.field (data.record \"r\") \"missing\"",
            None,
        ),
        "Unsupported",
    );
    assert_eq!(record.status().unwrap(), before);
    record.close().unwrap();
    error(execute(&mut c, &mut h, "data.record \"r\"", None), "Closed");
}

#[test]
fn native_descriptor_admission_checks_encoding_before_access() {
    let layout = RecordLayout::default();
    for offset in [0, 8] {
        assert_eq!(SharedRecord::validate_layout(layout, offset, 8), Ok(()));
    }
    for (offset, len) in [(1, 8), (8, 9), (16, 8), (usize::MAX, 8), (0, 0)] {
        assert_eq!(
            SharedRecord::validate_layout(layout, offset, len),
            Err(DataError::Bounds)
        );
    }
    assert_eq!(
        SharedRecord::validate_layout(
            RecordLayout {
                shape: [1],
                ..layout
            },
            0,
            8
        ),
        Err(DataError::Bounds)
    );
    assert_eq!(
        SharedRecord::validate_layout(
            RecordLayout {
                stride: 16,
                ..layout
            },
            0,
            8
        ),
        Err(DataError::Bounds)
    );
    assert_eq!(
        SharedRecord::validate_layout(
            RecordLayout {
                dtype: DType::Unsupported(0),
                ..layout
            },
            0,
            8
        ),
        Err(DataError::DType)
    );
    assert_eq!(
        SharedRecord::validate_layout(
            RecordLayout {
                device: Device::Unsupported(0),
                ..layout
            },
            0,
            8
        ),
        Err(DataError::Device)
    );
    assert_eq!(
        SharedRecord::validate_layout(
            RecordLayout {
                alignment: 8,
                ..layout
            },
            0,
            8
        ),
        Err(DataError::Alignment)
    );
}

#[test]
fn scoped_closed_data_expression_uses_original_running_route() {
    let (_, _, mut c, mut h) = setup(DataLimits::default());
    let mut scope = h.scope(Limits::default()).unwrap();
    let checked = c.prepare("data.fetch_add (data.record \"r\") 1").unwrap();
    let (task, _) = scope
        .execute(&mut c, &mut h, &checked, None, OperationOptions::None)
        .unwrap();
    let report = loop {
        if let ScopedProgress::Done(r) = scope.observe(&mut h, &task).unwrap() {
            break r;
        }
    };
    assert!(matches!(
        report.end,
        TaskEnd::Computed {
            value: Value::Int(2),
            ..
        }
    ));
    assert!(matches!(scope.join(&mut h).unwrap(), Join::Done(_)));
}
