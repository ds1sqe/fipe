//! Consistent validation of resources, names, claims and supplied types.

use super::*;

#[test]
fn coherent_resource_forms_use_declaration_validation() {
    use fipe::{
        ast::{Entry, ItemKind},
        decl::{Kind, Namespace, Reason},
    };
    for ordinary in [
        "pub type R {pub x: Integer}",
        "pub type R {}",
        "pub type R { Make(value: Integer) }",
        "pub type R: Integer",
        "pub type R: Integer where self < 10",
    ] {
        let ordinary = format!("{ordinary}\npub f: R -> Integer");
        let invalid_source = ordinary.replacen("type R", "type resource R", 1);
        for name in ["host", "commands"] {
            let mut d = Declarations::new();
            if name == "commands" {
                d.commands(&ordinary).unwrap();
            } else {
                d.module(name, &ordinary).unwrap();
            }
            CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
            let errors = Namespace::parse(name, &invalid_source).unwrap_err();
            let expected_site = errors
                .iter()
                .find(|e| matches!(e.reason, Reason::ResourceForm))
                .unwrap()
                .span;
            let namespace = if name == "commands" {
                d.commands.as_mut().unwrap()
            } else {
                &mut d.modules[0]
            };
            let Entry::Item(item) = &mut namespace.module.entries[0] else {
                panic!()
            };
            let ItemKind::Type { resource, name, .. } = &mut item.kind else {
                panic!()
            };
            let site = name.span;
            assert_eq!(
                site.end - site.start,
                expected_site.end - expected_site.start
            );
            *resource = true;
            let Kind::Type { resource, .. } = &mut namespace.types[0].kind
            else {
                panic!()
            };
            *resource = true;
            assert!(matches!(
                CheckedDeclarations::check(&d, &[], Limits::default()),
                Err(Error::InvalidContract { module: 1, site: actual }) if actual == site
            ));
        }
    }
    matches(
        "pub type resource R<T>\npub f: R<a> -> a",
        "pub type resource R<U>\npub f: R<b> -> b",
        "f",
    );
    let mut d = Declarations::new();
    d.commands("pub type resource R<T>\npub f: R<a> -> a")
        .unwrap();
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
}

#[test]
fn resources_require_host_registration_in_each_source_context() {
    use fipe::{
        ast::{Entry, ItemKind},
        decl::{Kind, Namespace, Reason},
    };
    let mut d = Declarations::new();
    let donor = Namespace::parse("host", "pub type R").unwrap();
    d.prelude
        .module
        .entries
        .push(donor.module.entries[0].clone());
    d.prelude.types.push(donor.types[0].clone());
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
    assert!(Namespace::parse("prelude", "pub type resource R")
        .unwrap_err()
        .iter()
        .any(|e| matches!(e.reason, Reason::ResourceForm)));
    let Entry::Item(item) = d.prelude.module.entries.last_mut().unwrap() else {
        panic!()
    };
    let ItemKind::Type { resource, name, .. } = &mut item.kind else {
        panic!()
    };
    let site = name.span;
    *resource = true;
    let Kind::Type { resource, .. } =
        &mut d.prelude.types.last_mut().unwrap().kind
    else {
        panic!()
    };
    *resource = true;
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], Limits::default()),
        Err(Error::InvalidContract { module: 0, site: actual }) if actual == site
    ));
    let d = host("pub f: Integer -> Integer");
    let ordinary = parse(lex("pub type R")).unwrap();
    CheckedDeclarations::check(
        &d,
        &[("helper".into(), ordinary)],
        Limits::default(),
    )
    .unwrap();
    let resource = parse(lex("pub type resource R")).unwrap();
    let site = resource.span;
    assert!(matches!(
        CheckedDeclarations::check(&d, &[("helper".into(), resource)], Limits::default()),
        Err(Error::InvalidContract { module: 2, site: actual }) if actual == site
    ));
}

#[test]
fn coherent_duplicate_fields_and_signature_labels_are_invalid() {
    use fipe::{
        ast::{Entry, ItemKind, Member, TypeKind},
        decl::{Kind, Namespace, Reason, Spot},
    };
    for (source, replacement) in [
        ("pub type R {pub x: Integer, pub y: Integer}\npub f: R -> Integer", "x"),
        ("type Flag: Bool\npub type R {pub first: Flag, pub other: Flag}\npub f: R -> Integer", "further"),
    ] {
        let mut d = host(source);
        CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
        let invalid = source.replace(
            if replacement == "x" { "pub y:" } else { "pub other:" },
            &format!("pub {replacement}:"),
        );
        assert!(Namespace::parse("host", &invalid)
            .unwrap_err()
            .iter()
            .any(|e| matches!(e.reason, Reason::Spots { .. })));
        let field = d.modules[0].module.entries.iter_mut().find_map(|entry| {
            let Entry::Item(item) = entry else { return None };
            let ItemKind::Type { members: Some(members), .. } = &mut item.kind else { return None };
            match &mut members[1] {
                Member::Field(field) => Some(field),
                Member::Constructor { .. } => None,
            }
        }).unwrap();
        let site = field.name.span;
        field.name.segments[0] = replacement.into();
        assert!(matches!(
            CheckedDeclarations::check(&d, &[], Limits::default()),
            Err(Error::InvalidContract { module: 1, site: actual }) if actual == site
        ));
    }
    let source = "pub f: (x: Integer) -> (y: Integer) -> Integer";
    let mut d = host(source);
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
    let invalid = source.replace("y:", "x:");
    assert!(Namespace::parse("host", &invalid)
        .unwrap_err()
        .iter()
        .any(|e| matches!(e.reason, Reason::Spots { .. })));
    let valid_file = parse(lex(source)).unwrap();
    CheckedDeclarations::check(
        &d,
        &[("helper".into(), valid_file)],
        Limits::default(),
    )
    .unwrap();
    let module = parse(lex(&invalid)).unwrap();
    assert!(matches!(
        CheckedDeclarations::check(
            &d,
            &[("helper".into(), module.clone())],
            Limits::default()
        ),
        Err(Error::InvalidContract { module: 2, .. })
    ));
    // Build coherent public metadata using only IDs from the actual parsed input.
    let Entry::Item(item) = &module.entries[0] else {
        panic!()
    };
    let ItemKind::Declare { ty, .. } = &item.kind else {
        panic!()
    };
    let mut current = *ty;
    let mut spots = Vec::new();
    while let TypeKind::Function { parameter, result } =
        module.ty(current).unwrap().kind
    {
        let node = module.ty(parameter).unwrap();
        let TypeKind::Labeled { name, ty, default } = &node.kind else {
            panic!()
        };
        spots.push(Spot {
            name: name.segments.last().cloned(),
            ty: *ty,
            default: *default,
            span: node.span,
        });
        current = result;
    }
    d.modules[0].values[0].kind = Kind::Function {
        constraints: 0,
        spots,
        result: current,
    };
    d.modules[0].module = module;
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], Limits::default()),
        Err(Error::InvalidContract { module: 1, .. })
    ));
}

#[test]
fn coherent_claim_blocks_use_shared_declaration_rules() {
    use fipe::{
        ast::{Entry, ItemKind},
        decl::Reason,
    };
    let source = "type V\nimpl V: Zero { zero: Self }\npub f: V -> V";
    for (mode, invalid) in [
        (0, "type V\nimpl V: Zero {}\npub f: V -> V"),
        (1, "type V\nimpl V: Zero {zero: Self, zero: Self}\npub f: V -> V"),
        (2, "type V\nimpl V: Zero {other: Self}\npub f: V -> V"),
        (3, "type V\nimpl V: Zero {zero: Self}\nimpl V: Zero {zero: Self}\npub f: V -> V"),
    ] {
        let mut d = host(source);
        CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
        let mut parsed = d.clone();
        assert!(parsed.module("host", invalid).unwrap_err().iter().any(|e| matches!(e.reason, Reason::ClaimBlock { .. })));
        let Entry::Item(item) = &mut d.modules[0].module.entries[1] else { panic!() };
        let ItemKind::Impl { members, .. } = &mut item.kind else { panic!() };
        match mode {
            0 => members.clear(),
            1 => members.push(members[0].clone()),
            2 => {
                let fipe::ast::ImplMember::Named { name, .. } = &mut members[0] else { panic!() };
                name.segments[0] = "other".into();
            }
            _ => {
                let block = d.modules[0].module.entries[1].clone();
                d.modules[0].module.entries.push(block);
            }
        }
        assert!(matches!(CheckedDeclarations::check(&d, &[], Limits::default()), Err(Error::InvalidContract { module: 1, .. })));
    }
    let mut d = Declarations::new();
    d.module("limits", "pub type Probe<T> where self.inspect: T")
        .unwrap();
    d.module("nested.host", "pub type R<T>\nimpl R<T>: limits.Probe<T> {inspect: (self: Self) -> T}\npub f: R<a> -> a").unwrap();
    d.commands("pub type C\nimpl C: limits.Probe<Integer> {inspect: (self: Self) -> Integer}").unwrap();
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
}

#[test]
fn coherent_namespace_names_use_registration_rules() {
    use fipe::decl::Reason;
    let source = "pub f: Integer -> Integer";
    for name in ["Upper", "prelude", "commands", "bad..path", "parent.child"] {
        let mut d = host(source);
        if name == "parent.child" {
            d.module("parent", "pub child: Integer").unwrap();
        }
        CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
        let mut actual = d.clone();
        assert!(actual.module(name, source).unwrap_err().iter().any(
            |e| matches!(
                e.reason,
                Reason::ModuleName { .. } | Reason::ModuleConflict { .. }
            )
        ));
        d.modules[0].name = name.into();
        assert!(matches!(
            CheckedDeclarations::check(&d, &[], Limits::default()),
            Err(Error::InvalidContract { module: 1, .. })
        ));
    }
    let mut d = Declarations::new();
    d.module("parent.child", source).unwrap();
    d.module("parent.sibling", "pub g: Integer -> String")
        .unwrap();
    d.module("parent", "pub extra: Integer").unwrap();
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
    let original = d.clone();
    assert!(d
        .module("parent", "pub child: Integer")
        .unwrap_err()
        .iter()
        .any(|e| matches!(e.reason, Reason::ModuleConflict { .. })));
    assert_eq!(d, original);
    let donor = host("pub child: Integer");
    let parent = d.modules.iter_mut().find(|n| n.name == "parent").unwrap();
    parent.module = donor.modules[0].module.clone();
    parent.types = donor.modules[0].types.clone();
    parent.values = donor.modules[0].values.clone();
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], Limits::default()),
        Err(Error::InvalidContract { .. })
    ));
}

#[test]
fn coherent_supplied_member_types_use_the_real_declaration_checker() {
    use fipe::{
        ast::{Entry, ImplMember, ItemKind},
        decl::{Kind, Namespace, Reason},
    };
    let source =
        "type V\nimpl V: Zero { zero: Self }\npub donor: String\npub f: V -> V";
    for name in ["host", "commands"] {
        let mut d = Declarations::new();
        if name == "commands" {
            d.commands(source).unwrap();
        } else {
            d.module(name, source).unwrap();
        }
        CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
        assert!(Namespace::parse(
            name,
            &source.replace("zero: Self", "zero: String")
        )
        .unwrap_err()
        .iter()
        .any(|e| matches!(e.reason, Reason::ClaimBlock { .. })));
        let namespace = if name == "commands" {
            d.commands.as_mut().unwrap()
        } else {
            &mut d.modules[0]
        };
        let Kind::Value { ty } = namespace.value("donor").unwrap().kind else {
            panic!()
        };
        let Entry::Item(item) = &mut namespace.module.entries[1] else {
            panic!()
        };
        let site = item.span;
        let ItemKind::Impl { members, .. } = &mut item.kind else {
            panic!()
        };
        let ImplMember::Named { annotation, .. } = &mut members[0] else {
            panic!()
        };
        *annotation = Some(ty);
        assert!(
            matches!(CheckedDeclarations::check(&d, &[], Limits::default()), Err(Error::InvalidContract { module: 1, site: actual }) if actual == site)
        );
    }
}
