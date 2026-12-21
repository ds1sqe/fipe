//! Public namespace metadata, name validation and error precedence.

use super::*;

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn public_namespace_metadata_must_match_its_source() {
    use fipe::decl::Kind;
    let original = host("pub x = 1\npub f: (n: Integer = x) -> Integer\npub g: String -> String\npub v: Integer\npub type R {pub x: Integer}");
    let rejected = |d: &Declarations| {
        assert!(matches!(
            CheckedDeclarations::check(d, &[], Limits::default()),
            Err(Error::InvalidContract { .. })
        ));
    };
    let donor = host(&format!("pub a: {}Integer", "Integer -> ".repeat(20)));
    let Kind::Function {
        result: foreign, ..
    } = donor.modules[0].values[0].kind
    else {
        panic!()
    };
    let mut d = original.clone();
    d.modules[0].values[0].kind = Kind::Binding {
        annotation: Some(foreign),
    };
    rejected(&d);
    // Genuine in-range IDs from a different source declaration are not coherent.
    let Kind::Function { result: wrong, .. } =
        original.modules[0].values[2].kind
    else {
        panic!()
    };
    for replacement in [
        Kind::Binding {
            annotation: Some(wrong),
        },
        Kind::Value { ty: wrong },
    ] {
        let mut d = original.clone();
        d.modules[0].values[0].kind = replacement;
        rejected(&d);
    }
    for id in [foreign, wrong] {
        let mut d = original.clone();
        d.modules[0].values[3].kind = Kind::Value { ty: id };
        rejected(&d);
    }
    let parsed = parse(lex("x = 1 + 2 + 3 + 4 + 5 + 6 + 7 + 8 + 9")).unwrap();
    let fipe::ast::Entry::Line(default) = parsed.entries[0] else {
        panic!()
    };
    for replacement in [Some(default), None] {
        let mut d = original.clone();
        let Kind::Function { spots, .. } = &mut d.modules[0].values[1].kind
        else {
            panic!()
        };
        spots[0].default = replacement;
        rejected(&d);
    }
    for mutation in 0..8 {
        let mut d = original.clone();
        let f = &mut d.modules[0].values[1];
        let Kind::Function {
            constraints,
            spots,
            result,
        } = &mut f.kind
        else {
            panic!()
        };
        match mutation {
            0 => *result = foreign,
            1 => *result = wrong,
            2 => spots[0].ty = foreign,
            3 => spots[0].ty = wrong,
            4 => spots[0].default = None,
            5 => spots[0].span.end += 1,
            6 => spots[0].name = Some("other".into()),
            _ => *constraints += 1,
        }
        rejected(&d);
    }
    for mutation in 0..9 {
        let mut d = original.clone();
        match mutation {
            0 => d.modules[0].values[0].name = "other".into(),
            1 => d.modules[0].values[0].public = false,
            2 => {
                let copy = d.modules[0].values[0].clone();
                d.modules[0].values.push(copy);
            }
            3 => {
                d.modules[0].values.pop();
            }
            _ => {
                let Kind::Type {
                    resource,
                    parameters,
                    opaque,
                    constructors,
                } = &mut d.modules[0].types[0].kind
                else {
                    panic!()
                };
                match mutation {
                    4 => *resource = true,
                    5 => *parameters += 1,
                    6 => *opaque = true,
                    7 => constructors.push("Other".into()),
                    _ => constructors[0] = "Other".into(),
                }
            }
        }
        rejected(&d);
    }
    let mut d = original.clone();
    d.prelude.values[0].name = "forged".into();
    rejected(&d);
    let mut d = original.clone();
    d.commands("pub f: Integer -> Integer").unwrap();
    d.commands.as_mut().unwrap().values[0].public = false;
    rejected(&d);
    let mut d = original;
    d.modules[0].values.reverse();
    d.modules[0].types.reverse();
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
}

#[test]
fn public_names_require_components_before_shared_validation() {
    use fipe::ast::{Entry, ImplMember, ItemKind, Limit, Member};
    for (source, position) in [
        ("pub f: Integer", "declaration"),
        ("type V\nimpl V: Zero {zero: Self}", "implementation"),
        ("pub type Probe where self.inspect: Integer", "limit"),
        ("pub type R<T>", "parameter"),
        ("pub type R {pub value: Integer}", "field"),
        ("pub type R {Make(value: Integer)}", "constructor"),
    ] {
        let d = host(source);
        CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
        for empty_component in [false, true] {
            let mut changed = d.clone();
            let module = &mut changed.modules[0].module;
            let name = module
                .entries
                .iter_mut()
                .find_map(|e| {
                    let Entry::Item(item) = e else { return None };
                    match &mut item.kind {
                        ItemKind::Declare { name, .. }
                            if position == "declaration" =>
                        {
                            Some(name)
                        }
                        ItemKind::Impl { members, .. }
                            if position == "implementation" =>
                        {
                            members.iter_mut().find_map(|m| match m {
                                ImplMember::Named { name, .. } => Some(name),
                                ImplMember::Constructor { .. } => None,
                            })
                        }
                        ItemKind::Type { limits, .. }
                            if position == "limit" =>
                        {
                            limits.iter_mut().find_map(|l| match l {
                                Limit::Member { name, .. } => Some(name),
                                Limit::Test(_) => None,
                            })
                        }
                        ItemKind::Type { parameters, .. }
                            if position == "parameter" =>
                        {
                            parameters.first_mut().map(|p| &mut p.name)
                        }
                        ItemKind::Type {
                            members: Some(members),
                            ..
                        } => members.iter_mut().find_map(|m| match m {
                            Member::Field(field) if position == "field" => {
                                Some(&mut field.name)
                            }
                            Member::Constructor { name, .. }
                                if position == "constructor" =>
                            {
                                Some(name)
                            }
                            _ => None,
                        }),
                        _ => None,
                    }
                })
                .unwrap();
            let site = name.span;
            name.segments.clear();
            if empty_component {
                name.segments.push(String::new());
            }
            assert!(
                matches!(CheckedDeclarations::check(&changed, &[], Limits::default()), Err(Error::InvalidContract { module: 1, site: actual }) if actual == site),
                "{position} component={empty_component}"
            );
        }
    }
    let mut d = Declarations::new();
    d.module("source", "pub helper: Integer -> Integer")
        .unwrap();
    d.module("host", "use source.helper as renamed\npub f: Integer")
        .unwrap();
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
    for empty_component in [false, true] {
        let mut changed = d.clone();
        let Entry::Item(item) = &mut changed.modules[1].module.entries[0]
        else {
            panic!()
        };
        let ItemKind::Use { names } = &mut item.kind else {
            panic!()
        };
        let name = names[0].alias.as_mut().unwrap();
        let site = name.span;
        name.segments.clear();
        if empty_component {
            name.segments.push(String::new());
        }
        assert!(
            matches!(CheckedDeclarations::check(&changed, &[], Limits::default()), Err(Error::InvalidContract { module: 2, site: actual }) if actual == site)
        );
    }
}

#[test]
fn name_preflight_preserves_module_indices_and_work_precedence() {
    use fipe::ast::{Entry, ItemKind};
    let mut d = host("pub host_value: Integer");
    d.commands("pub command_value: Integer").unwrap();
    let file = parse(lex("pub file_value: Integer")).unwrap();
    CheckedDeclarations::check(
        &d,
        &[("helper".into(), file.clone())],
        Limits::default(),
    )
    .unwrap();
    for index in 0..4 {
        let mut changed = d.clone();
        let mut files = vec![("helper".into(), file.clone())];
        let module = match index {
            0 => &mut changed.prelude.module,
            1 => &mut changed.commands.as_mut().unwrap().module,
            2 => &mut changed.modules[0].module,
            _ => &mut files[0].1,
        };
        let name = module
            .entries
            .iter_mut()
            .find_map(|e| match e {
                Entry::Item(item) => match &mut item.kind {
                    ItemKind::Declare { name, .. } => Some(name),
                    _ => None,
                },
                Entry::Line(_) => None,
            })
            .unwrap();
        let site = name.span;
        name.segments.clear();
        assert!(
            matches!(CheckedDeclarations::check(&changed, &files, Limits::default()),
            Err(Error::InvalidContract {module, site: actual}) if module == index && actual == site)
        );
        assert!(matches!(
            CheckedDeclarations::check(
                &changed,
                &files,
                Limits {
                    work: 0,
                    ..Limits::default()
                }
            ),
            Err(Error::LimitExceeded { bound: Bound::Work })
        ));
    }
}
