use super::super::metadata::SchemaPayload;
use super::super::operation::integer;
use super::super::registry::FieldEntry;
use super::super::*;
use super::support::*;
use crate::work::{Context, DataOp, Host, Site};
use fipe_value::value::{resource::ResourceType, Value};
use std::{
    mem::size_of,
    rc::Rc,
    sync::mpsc::{self, Sender},
    thread::{self, JoinHandle},
};

#[test]
fn get_uses_read_rights_without_atomic_authority() {
    let (provider, grant, mut context, mut host) = setup(DataLimits::default());
    grant
        .set(DataGrants {
            atomic: false,
            ..full()
        })
        .unwrap();
    assert_eq!(
        run(&mut context, &mut host, "data.get (data.record \"r\")"),
        Value::Int(2)
    );
    let checked = context.prepare("data.load (data.record \"r\")").unwrap();
    refusal(
        context.execute(&mut host, &checked, None).unwrap().1,
        "Denied",
    );
    assert_eq!(provider.status().unwrap().successful_reads(), 1);
}

fn site() -> Site {
    Site {
        source: "test".into(),
        namespace: 0,
        span: fipe_base::token::Span::default(),
    }
}

// Obtain genuine witnesses from the checked host, then use a local
// registry so the tests can inspect key allocation on refusal.
fn record_registry(
    provider: &SharedRecord,
    grants: DataGrants,
) -> (Registry, Value, ResourceType) {
    let (_, _, mut context, mut host) = setup(DataLimits::default());
    let mut witness = |source| {
        let Value::Resource(resource) = run(&mut context, &mut host, source)
        else {
            panic!("expected a checked resource")
        };
        resource.resource_type().clone()
    };
    let record = witness("data.record \"r\"");
    let field = witness("data.field (data.record \"r\") \"counter\"");
    let mut registry = Registry::default();
    registry
        .register("r", provider.attach(grants).unwrap().0, false)
        .unwrap();
    let key = registry
        .prepare(DataOp::Record, &[Value::text("r")], Some(record), site())
        .unwrap()
        .run()
        .unwrap();
    (registry, key, field)
}

#[test]
fn prepare_checks_schema_access_before_field_name_and_witness() {
    let provider = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
    let grants = DataGrants {
        schema: false,
        ..full()
    };
    let (mut registry, record, _) = record_registry(&provider, grants);
    let before = provider.status().unwrap();
    let next = registry.next;
    let args = [record, Value::text("unknown")];
    assert_eq!(
        registry.prepare(DataOp::Field, &args, None, site()).err(),
        Some(DataError::Denied)
    );
    assert_eq!(registry.next, next);
    assert!(registry.fields.is_empty());
    assert_eq!(provider.status().unwrap(), before);
}

#[test]
fn capture_metadata_checks_field_witness_before_stale_revision() {
    let provider = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
    let (mut registry, record, field_type) = record_registry(&provider, full());
    let (_, record_type) = registry.decode(&record, 0).unwrap();
    let key = registry
        .prepare(
            DataOp::Field,
            &[record, Value::text("counter")],
            Some(field_type.clone()),
            site(),
        )
        .unwrap()
        .run()
        .unwrap();
    provider.reorder(FieldOrder::TagCounter).unwrap();
    let before = provider.status().unwrap();
    let next = registry.next;
    for (witness, expected) in [
        (record_type, DataError::Type),
        (field_type, DataError::Stale),
    ] {
        assert_eq!(
            registry
                .capture_metadata(MetadataKind::Field, &key, witness, site())
                .err(),
            Some(expected)
        );
        assert_eq!(registry.next, next);
        assert_eq!(registry.fields.len(), 1);
        assert!(registry.schemas.is_empty());
        assert!(registry.reservations.is_empty());
        assert_eq!(provider.status().unwrap(), before);
    }
}

#[test]
fn encoded_bytes_reorder_write_and_numeric_admission_are_real() {
    use fipe_base::token::Magnitude;
    use fipe_value::value::BigInt;
    let (p, _, mut c, mut h) = setup(DataLimits::default());
    let initial = physical(&p);
    assert_eq!(&initial.0[..8], &2i64.to_le_bytes());
    assert_eq!(&initial.0[8..], &7i64.to_le_bytes());
    let field =
        run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
    assert_eq!(
        value(apply(&mut c, &mut h, "f => data.write f -5", field.clone())),
        Value::Unit
    );
    let changed = physical(&p);
    assert_eq!(&changed.0[..8], &(-5i64).to_le_bytes());
    assert_eq!(&changed.0[8..], &7i64.to_le_bytes());
    refusal(apply(&mut c, &mut h, "data.read", field), "Stale");
    p.reorder(FieldOrder::TagCounter).unwrap();
    let reordered = physical(&p);
    assert_eq!(reordered.1, [-5, 7]);
    assert_eq!(&reordered.0[..8], &7i64.to_le_bytes());
    assert_eq!(&reordered.0[8..], &(-5i64).to_le_bytes());
    for (negative, magnitude, want) in
        [(false, 7u64, 7), (true, 0, 0), (true, 1u64 << 63, i64::MIN)]
    {
        let noncanonical = Value::Big(Rc::new(BigInt {
            negative,
            magnitude: Magnitude::from(magnitude),
        }));
        assert_eq!(integer(&noncanonical), Ok(want));
        assert_eq!(
            value(apply(
                &mut c,
                &mut h,
                "x => data.set (data.record \"r\") x",
                noncanonical
            )),
            Value::Unit
        );
        assert_eq!(physical(&p).1[0], want);
    }
    assert_eq!(integer(&Value::text("7")), Err(DataError::Type));
    assert_eq!(
        integer(&Value::Big(Rc::new(BigInt {
            negative: false,
            magnitude: Magnitude::from(u64::MAX)
        }))),
        Err(DataError::Overflow)
    );
    println!(
        "actual encoded16 before={:?} after={:?}; reordered={:?}",
        initial.0, changed.0, reordered.0
    );
}

struct GateRescue {
    release: Sender<()>,
    worker: Option<JoinHandle<(i64, String)>>,
}
impl Drop for GateRescue {
    fn drop(&mut self) {
        let _ = self.release.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn gated_checked_use(write: bool) {
    let (p, parent_control, mut c, mut h) = setup(DataLimits::default());
    let book = p.0.book.clone();
    let weak = Arc::downgrade(&p.0);
    let before = physical(&p).0;
    let schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
    let observation = h.data_schema(&schema).unwrap();
    let alias = observation.clone();
    let m = size_of::<SchemaPayload>() as u64;
    assert!(m <= 256);
    assert_eq!(Ledger::accounting(&book).live(Dimension::CopyBytes), m);
    let (attachment, control) = p.attach(full()).unwrap();
    let (admitted_tx, admitted) = mpsc::channel();
    let (release_tx, release) = mpsc::channel();
    *p.0.gate.lock().unwrap() = Some(Arc::new(TestGate {
        admitted: admitted_tx,
        release: Mutex::new(release),
    }));
    let weak_worker = weak.clone();
    let mut rescue = GateRescue {
        release: release_tx,
        worker: None,
    };
    rescue.worker = Some(
        thread::Builder::new()
            .name("checked-field-owner".into())
            .spawn(move || {
                let mut c = Context::default();
                let mut h = Host::default();
                h.register_data("r", attachment).unwrap();
                let f = run(
                    &mut c,
                    &mut h,
                    "data.field (data.record \"r\") \"counter\"",
                );
                let source = if write {
                    "f => data.write f 9"
                } else {
                    "data.read"
                };
                let result = value(apply(&mut c, &mut h, source, f.clone()));
                assert_eq!(
                    result,
                    if write { Value::Unit } else { Value::Int(2) }
                );
                refusal(apply(&mut c, &mut h, "data.read", f), "Denied");
                let provider = SharedRecord(weak_worker.upgrade().unwrap());
                let n = physical(&provider).1[0];
                drop(provider);
                drop(h);
                drop(c);
                (n, native_tid())
            })
            .unwrap(),
    );
    admitted.recv_timeout(WAIT).unwrap();
    assert!(p.status().unwrap().active_field_lease());
    assert_eq!(p.reorder(FieldOrder::TagCounter), Err(DataError::Busy));
    assert_eq!(p.replace([99, 88]), Err(DataError::Busy));
    refusal(
        {
            let checked = c.prepare("data.get (data.record \"r\")").unwrap();
            c.execute(&mut h, &checked, None).unwrap().1
        },
        "Busy",
    );
    control.set(DataGrants::default()).unwrap();
    p.close().unwrap();
    drop(h);
    drop(c);
    drop(p);
    assert_eq!(parent_control.set(full()), Err(DataError::Closed));
    assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 1);
    rescue.release.send(()).unwrap();
    let (n, tid) = rescue.worker.take().unwrap().join().unwrap();
    assert_eq!(n, if write { 9 } else { 2 });
    assert!(weak.upgrade().is_none());
    assert_eq!(control.set(full()), Err(DataError::Closed));
    let accounting = Ledger::accounting(&book);
    assert_eq!(accounting.live(Dimension::Backings), 0);
    assert_eq!(accounting.live(Dimension::BackingBytes), 0);
    assert_eq!(accounting.live(Dimension::Views), 0);
    assert_eq!(accounting.live(Dimension::CopyBytes), m);
    assert_eq!(accounting.committed(Dimension::CopiedBytes), m);
    drop(observation);
    assert_eq!(Ledger::accounting(&book).live(Dimension::CopyBytes), m);
    drop(alias);
    assert_eq!(Ledger::accounting(&book).live(Dimension::CopyBytes), 0);
    assert_eq!(
        Ledger::accounting(&book).committed(Dimension::CopiedBytes),
        m
    );
    println!("checked gated {} pid={} worker={tid} original16={before:?} accepted completion={n}; joined/backing0/views0, descriptive payload={m} until final alias",if write{"write"}else{"read"},std::process::id());
}
#[test]
fn checked_read_lease_retains_original_storage_through_revoke_close_and_join() {
    gated_checked_use(false);
}
#[test]
fn checked_write_lease_retains_original_storage_through_revoke_close_and_join()
{
    gated_checked_use(true);
}

#[test]
fn unattempted_lease_and_poison_refuse_without_leaking_unrelated_charges() {
    let (p, _, mut c, mut h) = setup(DataLimits::default());
    let f = run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
    let (a, _) = p.attach(full()).unwrap();
    let entry = FieldEntry {
        access: a.access.clone(),
        binding: 0,
        binding_revision: 1,
        source: 1,
        schema: 1,
        data: 1,
        field: p.lock().unwrap().fields()[0],
        layout: RecordLayout::default(),
        read: true,
        write: true,
        _charge: charge(&p.0.book, &[(Dimension::Views, 1)]).unwrap(),
    };
    let before = physical(&p);
    let old = p.status().unwrap();
    let lease = entry.lease(Some(&Value::Int(4))).unwrap();
    assert!(p.status().unwrap().active_field_lease());
    drop(lease);
    assert_eq!(physical(&p), before);
    assert_eq!(p.status().unwrap(), old);
    drop(entry);
    drop(a);
    let book = p.0.book.clone();
    let provider = p.clone();
    let failed = thread::spawn(move || {
        let _guard = provider.0.state.lock().unwrap();
        panic!("test-only record poison")
    })
    .join();
    assert!(failed.is_err());
    refusal(apply(&mut c, &mut h, "data.read", f), "Failed");
    assert_eq!(p.status().err(), Some(DataError::Failed));
    assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 1);
    drop(h);
    drop(p);
    assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 0);
    assert_eq!(Ledger::accounting(&book).live(Dimension::Views), 0);
}
