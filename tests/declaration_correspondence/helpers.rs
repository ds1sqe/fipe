//! Selected helper bodies, recursive references and cycles.

use super::*;

#[test]
fn helper_bodies_are_rooted_and_local_binders_are_canonical() {
    matches("helper = x => (local = x + 1\n local)\nother = x => x + 2\npub f: (value: Integer = (helper 3)) -> Integer","## shift\nhelper = x => (renamed = x + 1\n renamed)\nother = x => x + 900\npub f: (value: Integer = (helper 3)) -> Integer","f");
    refuses(
        "helper = x => x + 1\npub f: (value: Integer = (helper 3)) -> Integer",
        "helper = x => x + 2\npub f: (value: Integer = (helper 3)) -> Integer",
        "f",
    );
    matches(
        "pub f: Integer -> Integer = x => x + 1",
        "pub f: Integer -> Integer = x => x + 2",
        "f",
    );
}

#[test]
fn recursive_code_and_aliases_use_original_identity() {
    let a="helper: Integer -> Integer = n => if n == 0 { 0 } else { helper (n - 1) }\npub f: (value: Integer = (helper 2)) -> Integer";
    matches(a, a, "f");
    let mut a = Declarations::new();
    a.module("source", "pub helper: Integer -> Integer = n => n + 1")
        .unwrap();
    a.module(
        "host",
        "use source.helper as first\npub f: (value: Integer = (first 3)) -> Integer",
    )
    .unwrap();
    let mut b = Declarations::new();
    b.module(
        "source",
        "## shifted\npub helper: Integer -> Integer = n => n + 1",
    )
    .unwrap();
    b.module(
        "host",
        "use source.helper as second\npub f: (value: Integer = (second 3)) -> Integer",
    )
    .unwrap();
    let a = CheckedDeclarations::check(&a, &[], Limits::default()).unwrap();
    let b = CheckedDeclarations::check(&b, &[], Limits::default()).unwrap();
    b.compatible(&a, &[index(&a, "f")], Limits::default())
        .unwrap();
}

#[test]
fn non_callable_source_cycles_remain_invalid() {
    let declarations = host("pub bad: Integer = bad");
    assert!(matches!(
        CheckedDeclarations::check(&declarations, &[], Limits::default()),
        Err(Error::InvalidContract { .. })
    ));
}

#[test]
fn generic_helper_actual_equality_and_builtin_walkers_follow_written_code() {
    let required = "pub type R: Eq {pub n: Integer}\nimpl R: Eq {eq: Self -> (self: Self) -> Bool = other self => True}\nhelper: Eq a => a -> Bool = value => value == value\npub f: (value: Bool = (helper (R 1))) -> Bool";
    matches(required, required, "f");
    refuses(required, &required.replace("=> True", "=> False"), "f");
    let show = "pub type R: Show {pub n: Integer}\nimpl R: Show {show: (self: Self) -> String = self => \"before\"}\nhelper: Show a => a -> String = value => show value\npub f: (value: String = (helper (R 1))) -> String";
    matches(show, show, "f");
    refuses(show, &show.replace("\"before\"", "\"after\""), "f");
    matches(
        show,
        &format!("{show}\nunrelated: Integer -> Integer = n => n + 500"),
        "f",
    );
}
#[test]
fn derived_helper_walk_and_code_only_layout_are_checked() {
    let source = "pub type S: Eq {pub n: Integer}\nimpl S: Eq {eq: Self -> (self: Self) -> Bool = other self => True}\npub type R: Eq {pub s: S}\nhelper: Eq a => a -> Bool = value => value == value\npub f: (value: Bool = (helper (R (S 1)))) -> Bool";
    matches(source, source, "f");
    refuses(source, &source.replace("=> True", "=> False"), "f");
    let record = "pub type R {pub n: Integer}\npub f: (value: Integer = ((R {n: 1}).n)) -> Integer";
    matches(record, record, "f");
    refuses(record, &record.replace("pub n:", "n:"), "f");
}

#[test]
fn generic_supplied_resource_and_container_helper_code_is_selected() {
    let resource = "pub type resource Rd<T>\npub get: Rd<Integer>\nimpl Rd<a>: Show {show: (self: Self) -> String = self => \"before\"}\nhelper: Show a => a -> String = value => show value\npub f: (value: String = (helper get)) -> String";
    matches(resource, resource, "f");
    refuses(resource, &resource.replace("\"before\"", "\"after\""), "f");
    let container = "pub type R: Show {pub n: Integer}\nimpl R: Show {show: (self: Self) -> String = self => \"before\"}\nhelper: Show a => a -> String = value => show value\npub f: (value: String = (helper [R 1])) -> String";
    matches(container, container, "f");
    refuses(
        container,
        &container.replace("\"before\"", "\"after\""),
        "f",
    );
}
