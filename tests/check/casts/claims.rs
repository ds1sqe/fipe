//! Constraints on local and supplied claims.

use super::*;

#[test]
fn claim_qualifiers_local_contract_controls() {
    for (bound, member) in [
        ("", "inspect = self => 1"),
        (": Eq", "inspect: Eq U => Self -> Integer = self => 1"),
    ] {
        let source = format!("type Key where self.inspect: Integer\ntype Cell<T{bound}>: Key {{ value: T }}\nimpl Cell<U>: Key {{ {member} }}\n0");
        let module = fipe::parse::parse(fipe::lex::lex(&source)).unwrap();
        let result = fipe::check::check(
            &module,
            &Declarations::new(),
            &[],
            fipe::check::Options::default(),
        );
        assert!(result.is_ok(), "{source}: {result:?}");
    }
}

#[test]
fn claim_qualifiers_local_written_and_inferred_are_not_extra_assumptions() {
    for member in [
        "inspect: Eq U => Self -> Integer = self => 1",
        "inspect = self => if self.value == self.value { 1 } else { 0 }",
    ] {
        for (bound, valid) in [("", false), (": Eq", true)] {
            let source = format!("type Key where self.inspect: Integer\ntype Cell<T{bound}>: Key {{ value: T }}\nimpl Cell<U>: Key {{ {member} }}\n0");
            let module = fipe::parse::parse(fipe::lex::lex(&source)).unwrap();
            let result = fipe::check::check(
                &module,
                &Declarations::new(),
                &[],
                fipe::check::Options::default(),
            );
            assert_eq!(result.is_ok(), valid, "{source}: {result:?}");
            if let Err(errors) = result {
                assert!(
                    errors.iter().any(|e| match e {
                        fipe::check::Error::Type(fipe::infer::Error {
                            reason:
                                fipe::infer::Reason::ClaimBlock { problem, .. },
                            ..
                        }) => problem == "has stronger member prerequisites",
                        fipe::check::Error::Type(fipe::infer::Error {
                            reason:
                                fipe::infer::Reason::MissingClaim { claim, .. },
                            ..
                        }) =>
                            member.starts_with("inspect =")
                                && claim.to_string() == "Eq",
                        _ => false,
                    }),
                    "{errors:?}"
                );
            }
        }
    }
}

#[test]
fn claim_qualifiers_supplied_bounds_and_conditional_derived_controls() {
    let mut host = Declarations::new();
    host.module("csv", "pub type Key where self.inspect: Integer\npub type Packet\npub type resource Rd<T: Eq>\npub get: Rd<Integer>\npub bad: Rd<Packet>\npub echo: Key -> Key\nimpl Rd<T>: Key { inspect: Eq T => (self: Self) -> Integer }").unwrap();
    for text in ["use csv\ncsv.echo csv.get", "use csv\n(csv.get).inspect"] {
        let module = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
        assert!(
            fipe::check::check(
                &module,
                &host,
                &[],
                fipe::check::Options::default()
            )
            .is_ok(),
            "{text}"
        );
    }
    for text in ["use csv\ncsv.echo csv.bad", "use csv\n(csv.bad).inspect"] {
        let module = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
        let errors = fipe::check::check(
            &module,
            &host,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap_err();
        assert!(
            errors.iter().any(|e| matches!(
                e,
                fipe::check::Error::Type(fipe::infer::Error {
                    reason: fipe::infer::Reason::MissingClaim { .. },
                    ..
                })
            )),
            "{errors:?}"
        );
    }
    for container in ["Vec", "Deque"] {
        for class in ["Eq", "Ord", "Show"] {
            for (element, valid) in [("Integer", true), ("Packet", false)] {
                let source = format!("use csv\nf: {container}<{element}> -> () = x => {{ y: {class} = x\n() }}");
                let module =
                    fipe::parse::parse(fipe::lex::lex(&source)).unwrap();
                let result = fipe::check::check(
                    &module,
                    &host,
                    &[],
                    fipe::check::Options::default(),
                );
                assert_eq!(result.is_ok(), valid, "{source}: {result:?}");
            }
        }
    }
    let source = "type Pair<T: Eq & Show>: Eq & Show { value: T }\nf: Pair<Integer> -> Eq = p => p\ng: Pair<Integer> -> Show = p => p";
    let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
    let result = fipe::check::check(
        &module,
        &Declarations::new(),
        &[],
        fipe::check::Options::default(),
    );
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn claim_qualifiers_inferred_literal_keeps_its_owner_mapping() {
    for (bound, valid) in [("", false), (": Literal", true)] {
        let source = format!("type Key<T> where self.make: T\ntype Cell<T{bound}>: Key<T> {{ value: T }}\nimpl Cell<T>: Key<T> {{ make: Self -> T = self => 1 }}\n0");
        let module = fipe::parse::parse(fipe::lex::lex(&source)).unwrap();
        let result = fipe::check::check(
            &module,
            &Declarations::new(),
            &[],
            fipe::check::Options::default(),
        );
        assert_eq!(result.is_ok(), valid, "{source}: {result:?}");
        if let Err(errors) = result {
            assert!(
                errors.iter().any(|e| matches!(
                    e,
                    fipe::check::Error::Type(fipe::infer::Error {
                        reason: fipe::infer::Reason::ClaimBlock { .. },
                        ..
                    })
                )),
                "{errors:?}"
            );
        }
    }
}

#[test]
fn claim_qualifiers_local_receiver_cannot_narrow_universal_owner() {
    let source = "type Key where self.inspect: Integer\ntype Cell<T>: Key { value: T }\nimpl Cell<U>: Key { inspect: Cell<Integer> -> Integer = self => 1 }\n0";
    let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
    let errors = fipe::check::check(
        &module,
        &Declarations::new(),
        &[],
        fipe::check::Options::default(),
    )
    .unwrap_err();
    assert!(
        errors.iter().any(|e| matches!(
            e,
            fipe::check::Error::Type(fipe::infer::Error {
                reason: fipe::infer::Reason::Mismatch { .. },
                ..
            })
        )),
        "{errors:?}"
    );
}

#[test]
fn local_limited_impl_rejects_written_eq_ord_and_show() {
    for source in [
        "type Key: Eq\nimpl Key: Eq { eq: Self -> (self: Self) -> Bool = other self => True }\ntype P: Key { n: Integer }\nx: Key = P 1\ny: Key = P 2\n(x, 0) == (y, 0)",
        "type Key: Ord\nimpl Key: Ord { cmp: Self -> (self: Self) -> Ordering = other self => Greater }\ntype P: Key { n: Integer }\na: Key = P 1\nb: Key = P 2\na < b",
        "type Key: Show\nimpl Key: Show { show: (self: Self) -> String = self => \"key word\" }\ntype P: Key { n: Integer }\ntype Holder { item: Key }\nx: Key = P 7\nshow (x, Holder x)",
    ] {
        let module = parse(lex(source)).unwrap();
        let targets: Vec<_> = module
            .entries
            .iter()
            .filter_map(|entry| {
                let fipe::ast::Entry::Item(item) = entry else {
                    return None;
                };
                let fipe::ast::ItemKind::Impl { target, .. } = &item.kind
                else {
                    return None;
                };
                let target = module.ty(*target).expect("actual impl target");
                let fipe::ast::TypeKind::Named { name, .. } = &target.kind
                else {
                    panic!("the literal impl targets Key");
                };
                assert_eq!(name.segments, ["Key"]);
                Some(target.span)
            })
            .collect();
        assert_eq!(targets.len(), 1, "{source}");
        let target_span = targets[0];
        assert_eq!(&source[target_span.start..target_span.end], "Key");
        let errors = checker::check(
            &module,
            &Declarations::new(),
            &[],
            checker::Options::default(),
        )
        .expect_err("a local limited impl must refuse");
        let limited: Vec<_> = errors
            .iter()
            .filter_map(|error| match error {
                checker::Error::Resolve(error)
                    if matches!(
                        &error.reason,
                        fipe::resolve::Reason::LimitedImpl
                    ) =>
                {
                    Some(error.span)
                }
                _ => None,
            })
            .collect();
        assert_eq!(limited, [target_span], "{source}: {errors:?}");
    }
}
