//! Members with no written type: the whole member is recorded, with what
//! its body calls, and members with a written type are recorded without
//! their body.
use super::*;

const INFERRED_A: &str = "pub fn_a: Integer -> Integer = x => x\n";
const INFERRED_B: &str = "use a\npub inferred = a.fn_a 3\n";

fn inferred(b: &str) -> Prepared {
    library(
        &Declarations::new(),
        &[("a", INFERRED_A, &[]), ("b", b, &["a"])],
    )
}

#[test]
fn a_value_with_no_written_type_keeps_its_body_and_what_it_calls() {
    let bytes = write(&inferred(INFERRED_B), &["b.inferred"], None).unwrap();
    let view = parse_bytes(&bytes);
    let value = member(&view, "b.inferred");
    let text = source(&view, "b").declarations;
    let slice =
        |r: &std::ops::Range<u32>| &text[r.start as usize..r.end as usize];
    assert_eq!(slice(&value.declaration), "pub inferred = a.fn_a 3");
    assert_eq!(slice(&value.signature), "inferred");
    let names: Vec<_> = value
        .dependencies
        .iter()
        .map(|&at| view.members()[at as usize].name)
        .collect();
    assert!(names.contains(&"a.fn_a"), "{names:?}");
}

#[test]
fn an_edit_of_a_body_with_no_written_type_changes_its_source_and_record() {
    let before = write(&inferred(INFERRED_B), &["b.inferred"], None).unwrap();
    let edited = "use a\npub inferred = a.fn_a 4\n";
    let after = write(&inferred(edited), &["b.inferred"], None).unwrap();
    let (old, new) = (parse_bytes(&before), parse_bytes(&after));
    assert_ne!(source(&old, "b").digest, source(&new, "b").digest);
    assert_ne!(
        source(&old, "b").declarations,
        source(&new, "b").declarations
    );
    let next = write(&inferred(edited), &["b.inferred"], Some(&old)).unwrap();
    assert_eq!(source(&parse_bytes(&next), "b").revision, 2);
    assert_eq!(source(&parse_bytes(&next), "a").revision, 1);
}

const POINT_A: &str = "pub fn_a: Integer -> Integer = x => x\n";
const POINT_T: &str = "use a\n\
    pub type Point { pub x: Integer, pub y: Integer }\n\
    impl Point {\n    pub origin = Self (a.fn_a 1) 0,\n}\n";

fn point(t: &str) -> Prepared {
    library(
        &Declarations::new(),
        &[("a", POINT_A, &[]), ("t", t, &["a"])],
    )
}

#[test]
fn an_impl_member_with_no_written_type_keeps_its_body_and_what_it_calls() {
    let bytes = write(&point(POINT_T), &["t.Point.origin"], None).unwrap();
    let view = parse_bytes(&bytes);
    let value = member(&view, "t.Point.origin");
    let text = source(&view, "t").declarations;
    let slice =
        |r: &std::ops::Range<u32>| &text[r.start as usize..r.end as usize];
    assert!(
        slice(&value.declaration).contains("pub origin = Self (a.fn_a 1) 0"),
        "{}",
        slice(&value.declaration)
    );
    assert_eq!(slice(&value.signature), "origin");
    let names: Vec<_> = value
        .dependencies
        .iter()
        .map(|&at| view.members()[at as usize].name)
        .collect();
    assert!(names.contains(&"a.fn_a"), "{names:?}");
    assert!(names.contains(&"t.Point"), "{names:?}");
}

#[test]
fn an_edit_of_an_impl_body_with_no_written_type_changes_its_source_and_record()
{
    let before = write(&point(POINT_T), &["t.Point.origin"], None).unwrap();
    let edited = POINT_T.replace("a.fn_a 1", "a.fn_a 2");
    let after = write(&point(&edited), &["t.Point.origin"], None).unwrap();
    let (old, new) = (parse_bytes(&before), parse_bytes(&after));
    assert_ne!(source(&old, "t").digest, source(&new, "t").digest);
    assert_ne!(
        source(&old, "t").declarations,
        source(&new, "t").declarations
    );
}

#[test]
fn a_binding_and_an_impl_member_with_a_written_type_are_recorded_without_a_body(
) {
    let t = "use a\n\
        pub type Point { pub x: Integer, pub y: Integer }\n\
        impl Point {\n    pub origin: Point = Self (a.fn_a 1) 0,\n}\n\
        pub shift: Integer -> Integer = x => a.fn_a x\n";
    let prepared = point(t);
    let bytes = write(&prepared, &["t.Point.origin", "t.shift"], None).unwrap();
    let view = parse_bytes(&bytes);
    let text = source(&view, "t").declarations;
    let slice =
        |r: &std::ops::Range<u32>| &text[r.start as usize..r.end as usize];
    assert_eq!(
        slice(&member(&view, "t.shift").declaration),
        "pub shift: Integer -> Integer"
    );
    let origin = slice(&member(&view, "t.Point.origin").declaration);
    assert!(origin.ends_with("pub origin: Point }"), "{origin}");
    assert!(!text.contains("a.fn_a"), "{text}");
    // What a written body calls is not part of the contract.
    for name in ["t.shift", "t.Point.origin"] {
        let called = member(&view, name)
            .dependencies
            .iter()
            .any(|&at| view.members()[at as usize].name == "a.fn_a");
        assert!(!called, "{name}");
    }
}

#[test]
fn the_nominal_types_of_an_inferred_scheme_are_dependencies() {
    // `a.Pt` reaches `z` only through its scheme: the body names `a.mk`.
    let a = "pub type Pt { pub n: Integer }\n\
        pub mk: Integer -> Pt = n => Pt { n: n }\n";
    let prepared = library(
        &Declarations::new(),
        &[("a", a, &[]), ("b", "use a\npub z = a.mk 3\n", &["a"])],
    );
    let bytes = write(&prepared, &["b.z"], None).unwrap();
    let view = parse_bytes(&bytes);
    let names: Vec<_> = member(&view, "b.z")
        .dependencies
        .iter()
        .map(|&at| view.members()[at as usize].name)
        .collect();
    assert!(names.contains(&"a.Pt"), "{names:?}");
    assert!(names.contains(&"a.mk"), "{names:?}");
}

#[test]
fn a_plain_value_with_no_written_type_is_recorded_with_its_body() {
    let prepared = library(
        &Declarations::new(),
        &[("lib", "## The module.\n\n## Five.\npub plain = 5\n", &[])],
    );
    let bytes = write(&prepared, &["lib.plain"], None).unwrap();
    let view = parse_bytes(&bytes);
    let value = member(&view, "lib.plain");
    let text = source(&view, "lib").declarations;
    let slice =
        |r: &std::ops::Range<u32>| &text[r.start as usize..r.end as usize];
    assert_eq!(slice(&value.declaration), "pub plain = 5");
    assert_eq!(slice(&value.signature), "plain");
    assert_eq!(slice(&value.docs), "## Five.");
}
