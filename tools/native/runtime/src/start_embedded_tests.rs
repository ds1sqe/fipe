use super::*;
use crate::codec::Unit;
use fipe_host::SourceProfile;
use std::sync::atomic::{AtomicUsize, Ordering};

static CALLS: AtomicUsize = AtomicUsize::new(0);

fn generated(out: &mut Value) -> u32 {
    CALLS.fetch_add(1, Ordering::SeqCst);
    *out = Value::Int(1);
    0
}

/// The std host binds its interface from the entries too, and an
/// entry that misses starts cold, with the same result.
#[test]
fn an_embedded_start_runs_as_a_cold_one() {
    let recorded = codec::Recorded::default();
    let (unit, _) = Unit::new_cached(
        "use time_effects\ntime_effects.wall_now ()",
        fipe_host::sources()
            .iter()
            .map(|(name, text)| (String::from(*name), String::from(*text)))
            .collect(),
        vec![],
        &recorded,
    )
    .unwrap();
    let bytes =
        codec::embedded(&unit.encode(), SourceProfile::Legacy, recorded);
    let mut flipped = bytes.clone();
    let last = flipped.len() - 1;
    // The last byte is inside the last entry's payload.
    flipped[last] ^= 0x40;
    CALLS.store(0, Ordering::SeqCst);
    for start in [&bytes, &flipped, &unit.encode()] {
        assert_eq!(started_on(start, generated, Host::std), 0);
    }
    assert_eq!(CALLS.load(Ordering::SeqCst), 3);
}
