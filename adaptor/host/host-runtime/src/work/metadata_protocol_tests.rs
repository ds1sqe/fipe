// Short names track record, Context, Host, execution and request. Each
// test keeps one complete metadata protocol scenario together.
#![allow(clippy::many_single_char_names)]

use super::*;
use crate::data::{DataGrants, DataLimits, MetadataError, SharedRecord};
use fipe_value::value;
fn setup() -> (SharedRecord, Context, Host, Execution, MetadataTicket) {
    let r = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
    let mut h = Host::default();
    h.register_data(
        "r",
        r.attach(DataGrants {
            schema: true,
            read: true,
            write: true,
            atomic: true,
        })
        .unwrap()
        .0,
    )
    .unwrap();
    let mut c = Context::default();
    let p = c
        .prepare("data.request_schema (data.record \"r\")")
        .unwrap();
    let (e, p) = c.execute(&mut h, &p, None).unwrap();
    let Progress::Metadata(t) = p else {
        panic!("metadata")
    };
    (r, c, h, e, t)
}
fn active(h: &Host) -> usize {
    h.state
        .borrow()
        .data
        .metadata
        .iter()
        .filter(|c| c.borrow().active)
        .count()
}
#[test]
fn failed_reset_preserves_prepared_cell_and_rerun_metadata_waits_again() {
    let (r, mut c, mut h, mut e, t) = setup();
    let before = r.status().unwrap();
    c.serial = u64::MAX;
    assert_eq!(c.reset(&mut h).err(), Some(Refusal::Exhausted));
    assert_eq!(active(&h), 1);
    assert_eq!(r.status().unwrap(), before);
    let reply = e.take_metadata_reply(&h, &t).unwrap();
    assert!(matches!(
        e.publish_metadata(&mut h, reply),
        Ok(Progress::Done(Ok(_)))
    ));
    assert_eq!(active(&h), 0);
    c.serial = 0;
    let checked = c
        .prepare("data.request_schema (data.record \"r\")")
        .unwrap();
    let p = e.run(&c, &mut h, &checked, None).unwrap();
    assert!(matches!(p, Progress::Metadata(_)));
    assert_eq!(active(&h), 1);
}
#[test]
fn cancellation_before_take_and_wrong_host_leave_exact_cells() {
    let (r, _c, mut h, mut e, t) = setup();
    let mut other = Host::default();
    let before = r.status().unwrap();
    assert_eq!(
        e.take_metadata_reply(&other, &t).err(),
        Some(MetadataError::Association)
    );
    assert_eq!(
        e.cancel_metadata(&mut other, &t).err().unwrap(),
        MetadataError::Association
    );
    assert_eq!(active(&h), 1);
    assert_eq!(r.status().unwrap(), before);
    assert!(matches!(
        e.cancel_metadata(&mut h, &t),
        Ok(Progress::Done(Err(_)))
    ));
    assert_eq!(active(&h), 0);
    assert_eq!(
        r.status().unwrap().accounting().live(Dimension::CopyBytes),
        0
    );
    assert_eq!(
        e.cancel_metadata(&mut h, &t).err().unwrap(),
        MetadataError::Association
    );
}
#[test]
fn schema_reservation_replacement_preflight_and_tombstone_are_observable() {
    let (r, mut c, mut h, mut e, t) = setup();
    let reply = e.take_metadata_reply(&h, &t).unwrap();
    let bad =
        SharedRecord::new([91, 17], DataLimits::default().bindings(0).unwrap())
            .unwrap();
    assert_eq!(
        h.replace_data(
            "r",
            bad.attach(DataGrants {
                schema: true,
                ..DataGrants::default()
            })
            .unwrap()
            .0
        ),
        Err(crate::data::DataError::Profile)
    );
    assert_eq!(active(&h), 1);
    let p = c.prepare("data.schema (data.record \"r\")").unwrap();
    for _ in 0..3 {
        assert!(matches!(
            c.execute(&mut h, &p, None).unwrap().1,
            Progress::Done(Ok(_))
        ));
    }
    assert!(matches!(
        c.execute(&mut h, &p, None).unwrap().1,
        Progress::Done(Err(_))
    ));
    let replacement =
        SharedRecord::new([91, 17], DataLimits::default()).unwrap();
    h.replace_data(
        "r",
        replacement
            .attach(DataGrants {
                schema: true,
                ..DataGrants::default()
            })
            .unwrap()
            .0,
    )
    .unwrap();
    assert_eq!(active(&h), 1);
    for _ in 0..4 {
        assert!(matches!(
            c.execute(&mut h, &p, None).unwrap().1,
            Progress::Done(Ok(_))
        ));
    }
    assert!(
        matches!(e.publish_metadata(&mut h,reply),Ok(Progress::Done(Err(f))) if f.reason==value::Reason::Host("Stale".into()))
    );
    assert_eq!(active(&h), 0);
    assert_eq!(r.status().unwrap().successful_reads(), 0);
    assert_eq!(replacement.status().unwrap().successful_reads(), 0);
}
