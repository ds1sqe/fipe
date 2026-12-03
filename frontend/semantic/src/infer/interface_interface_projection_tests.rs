use super::*;
#[test]
fn shifted_default_has_identical_projection() {
    let mut a = Declarations::new();
    a.module("host", "pub f: (value: Integer = 10) -> Integer")
        .unwrap();
    let mut b = Declarations::new();
    b.module(
        "host",
        "## shifted\npub other: String\npub f: (value: Integer = 10) -> Integer",
    )
    .unwrap();
    let a = check(&a, &[], Limits::default()).unwrap();
    let b = check(&b, &[], Limits::default()).unwrap();
    let a = a.projections[0].atoms.get();
    let b = b.projections[1].atoms.get();
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert_eq!(
            x,
            y,
            "projection position {i}; prior A {:?}; prior B {:?}",
            &a[i.saturating_sub(12)..i],
            &b[i.saturating_sub(12)..i]
        );
    }
    assert_eq!(a.len(), b.len());
}
