//! Default values, their scope and their dependencies in the indexed tree.

use super::*;

#[test]
fn indexed_raw_records_keep_instantiated_defaults() {
    let module = parse(lex(
        "type Point { x: Integer, y: Integer = x }\nPoint { x: 3 }",
    ))
    .unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    assert!(unit.tables().nodes.iter().any(|node| matches!(&node.kind, hir::Kind::Call { defaults, .. } if defaults.len() == 1)));
}

#[test]
fn indexed_local_defaults_keep_each_call_and_lexical_scope() {
    {
        let source = "copy = x (other = x) => other\n(copy 1, copy \"text\")";
        let module = parse(lex(source)).unwrap();
        let unit = check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap();
        let tables = unit.tables();
        let mut calls = Vec::new();
        for node in &tables.nodes {
            if let hir::Kind::Call {
                slots, defaults, ..
            } = &node.kind
            {
                for (spot, value) in defaults {
                    if let hir::Kind::Local { slot, .. } =
                        tables.nodes[*value].kind
                    {
                        assert!(slots[..*spot].contains(&slot));
                        calls.push(slot);
                    }
                }
            }
        }
        assert_eq!(calls.len(), 2);
        assert_ne!(calls[0], calls[1]);
    }
}

#[test]
fn defaults_reject_enclosing_function_locals_at_the_name() {
    let source = "outer = x => (copy = (other = x) => other\ncopy)";
    let module = parse(lex(source)).unwrap();
    let errors = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap_err();
    assert!(errors.iter().any(|error| matches!(error, check::Error::Resolve(error) if error.reason == fipe::resolve::Reason::DefaultScope && &source[error.span.start..error.span.end] == "x")));
    for source in [
        "value = 7\ncopy = (other = value) => other\ncopy",
        "copy = x (other = x) => other\ncopy 1",
    ] {
        let module = parse(lex(source)).unwrap();
        check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap();
    }
}

#[test]
fn a_default_naming_its_own_binding_is_refused_before_lowering() {
    for source in [
        "f = (n = f) => n\nf",
        "h = (n = 1) (m = h) => n + m\nh",
        "a = (n = 1) (m = (a 2)) => n + m",
    ] {
        let module = parse(lex(source)).unwrap();
        let errors = check::check(
            &module,
            &Declarations::new(),
            &[],
            check::Options::default(),
        )
        .unwrap_err();
        assert!(
            errors.iter().any(|error| matches!(
                error,
                check::Error::Resolve(error)
                    if error.reason == fipe::resolve::Reason::SelfDefault
            )),
            "{source}: {errors:?}"
        );
    }
}

#[test]
fn no_derived_constructor_outside_over_a_private_field_without_default() {
    let file = parse(lex("pub type Hidden { pub x: I64, secret: U64 }\n\
         pub type Filled { pub x: I64, secret: U64 = 1 }\n\
         pub type Listed { pub x: I64, secret: Vec<U8> }\n\
         pub w = Hidden 1 2"))
    .unwrap();
    let files = [("pq".to_string(), file)];
    let refused = |source: &str| {
        let module = parse(lex(source)).unwrap();
        let errors = check::check(
            &module,
            &Declarations::new(),
            &files,
            check::Options::default(),
        )
        .unwrap_err();
        let [check::Error::Type(error)] = errors.as_slice() else {
            panic!("{source}: {errors:?}")
        };
        assert_eq!(
            error.reason,
            fipe::infer::Reason::NoConstructor {
                field: "secret".into()
            },
            "{source}"
        );
        source[error.span.start..error.span.end].to_string()
    };
    assert_eq!(refused("use pq\npq.Hidden 1"), "pq.Hidden");
    assert_eq!(refused("use pq\nhh = pq.Hidden 1"), "pq.Hidden");
    assert_eq!(refused("use pq\npq.Hidden { x: 1 }"), "pq.Hidden { x: 1 }");
    // Every private field defaults, by declaration or by type: the
    // constructor exists outside, and the module's own value is fine.
    for source in ["use pq\npq.Filled 1", "use pq\npq.Listed 1", "use pq\npq.w"]
    {
        let module = parse(lex(source)).unwrap();
        check::check(
            &module,
            &Declarations::new(),
            &files,
            check::Options::default(),
        )
        .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    }
}

#[test]
fn indexed_constant_defaults_share_nodes() {
    let mut declarations = Declarations::new();
    declarations
        .commands("copy: (value: Integer = 7) -> Integer")
        .unwrap();
    let module = parse(lex("copy\ncopy")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let tables = unit.tables();
    let defaults: Vec<_> = unit
        .main
        .iter()
        .map(|index| {
            let hir::Kind::Call { defaults, .. } = &tables.nodes[*index].kind
            else {
                panic!("default call")
            };
            defaults[0].1
        })
        .collect();
    assert_eq!(defaults.len(), 2);
    assert_eq!(defaults[0], defaults[1]);
}

#[test]
fn indexed_field_defaults_select_written_default_members() {
    let module = parse(lex("type D: Default { value: Integer }\nimpl D: Default { default = Self 7 }\ntype Box { value: D }\nBox {}" )).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let defaults: Vec<_> = tables
        .nodes
        .iter()
        .filter_map(|node| {
            let hir::Kind::Call { defaults, .. } = &node.kind else {
                return None;
            };
            defaults
                .first()
                .map(|(_, index)| &tables.nodes[*index].kind)
        })
        .collect();
    assert!(defaults.iter().any(|kind| matches!(kind, hir::Kind::Definition { index, .. } if tables.definitions[*index].label == "default")));
}

#[test]
fn indexed_nested_defaults_keep_field_dependencies() {
    let source = "type Inner { x: Integer = 7, y: Integer = x }\ntype Outer { inner: Inner, copies: [Inner; 2] }\nOuter {}";
    let module = parse(lex(source)).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    check_indices(&unit);
    let tables = unit.tables();
    assert!(tables
        .nodes
        .iter()
        .any(|node| matches!(node.kind, hir::Kind::Repeat { .. })));
    let mut records = 0;
    for node in &tables.nodes {
        let hir::Kind::Call {
            slots,
            defaults,
            callee,
            ..
        } = &node.kind
        else {
            continue;
        };
        let hir::Kind::Constructor { meaning, .. } = tables.nodes[*callee].kind
        else {
            continue;
        };
        if tables.meanings[meaning].label != "Inner" {
            continue;
        }
        records += 1;
        assert_eq!(defaults.len(), 2);
        let value = defaults[1].1;
        assert!(
            matches!(tables.nodes[value].kind, hir::Kind::Local { slot, .. } if slot == slots[0])
        );
    }
    assert_eq!(records, 2);
}

#[test]
fn indexed_private_constructor_fields_keep_defaults() {
    let file = parse(lex(
        "pub type Record { secret: Integer = 7, pub value: Integer }",
    ))
    .unwrap();
    let module = parse(lex("use data\ndata.Record 3")).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[("data".into(), file)],
        check::Options::default(),
    )
    .unwrap();
    check_indices(&unit);
    let tables = unit.tables();
    let node = &tables.nodes[*unit.main.last().unwrap()];
    let hir::Kind::Call {
        slots,
        defaults,
        callee,
        ..
    } = &node.kind
    else {
        panic!("constructor call")
    };
    assert_eq!(slots.len(), 2);
    assert_eq!(defaults.len(), 1);
    let hir::Kind::Constructor { fields, .. } = &tables.nodes[*callee].kind
    else {
        panic!("raw constructor")
    };
    assert_eq!(fields, &[1, 0]);
}

#[test]
fn indexed_derived_defaults_construct_written_field_values() {
    let module =
        parse(lex("type D: Default { value: Integer = 7 }\nD.default"))
            .unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    check_indices(&unit);
    let tables = unit.tables();
    assert!(tables.nodes.iter().any(|node| matches!(&node.kind, hir::Kind::Call { callee, defaults, .. } if defaults.len() == 1 && matches!(tables.nodes[*callee].kind, hir::Kind::Constructor { .. }))));
}
