//! Predicate binders and helper calls in raw host defaults.

use super::*;

fn raw_host_default_expressions<'a>(
    value: &'a fipe::typed::DefaultValue,
    found: &mut Vec<&'a fipe::typed::DeclaredExpression>,
) {
    use fipe::typed::DefaultValue;
    match value {
        DefaultValue::Expression(instance) => found.push(instance),
        DefaultValue::Record { fields, .. } => {
            for (_, _, value) in fields {
                raw_host_default_expressions(value, found);
            }
        }
        DefaultValue::Array { element, .. } => {
            raw_host_default_expressions(element, found);
        }
        _ => {}
    }
}
fn raw_host_vec_element(ty: &hir::Type, tables: &hir::Tables) -> hir::Type {
    let hir::Type::Meaning { index, arguments } = ty else {
        panic!("actual Vec input")
    };
    assert_eq!(tables.meanings[*index].label, "Vec");
    assert_eq!(
        tables.namespaces[tables.meanings[*index].namespace],
        "prelude"
    );
    let [element] = arguments.as_slice() else {
        panic!("one actual Vec argument")
    };
    element.clone()
}
fn raw_host_default_identity(
    host: &str,
    host_module: &fipe::ast::Module,
) -> (fipe::ast::ExprId, (usize, usize), (usize, usize)) {
    let helper_start = host.find("helper:").unwrap();
    let helper_site = (helper_start, helper_start + "helper".len());
    let default_root = host_module
        .entries
        .iter()
        .find_map(|entry| {
            let fipe::ast::Entry::Item(item) = entry else {
                return None;
            };
            let fipe::ast::ItemKind::Type {
                name,
                members: Some(members),
                ..
            } = &item.kind
            else {
                return None;
            };
            if name.segments.as_slice() != ["R"] {
                return None;
            }
            members.iter().find_map(|member| {
                let fipe::ast::Member::Field(field) = member else {
                    return None;
                };
                (field.name.segments.as_slice() == ["checked"] && !field.public)
                    .then_some(field.default)
                    .flatten()
            })
        })
        .expect("actual private field default");
    let root = host_module.expr(default_root).unwrap();
    assert_eq!(
        host.get(root.span.start..root.span.end),
        Some("(helper items)")
    );
    let fipe::ast::ExprKind::Group(parts) = &root.kind else {
        panic!("grouped field default")
    };
    let [call] = parts.as_slice() else {
        panic!("one default call")
    };
    let fipe::ast::ExprKind::Call { callee, .. } =
        &host_module.expr(*call).unwrap().kind
    else {
        panic!("actual helper call")
    };
    let read = host_module.expr(*callee).unwrap();
    assert_eq!(host.get(read.span.start..read.span.end), Some("helper"));
    let read_site = (read.span.start, read.span.end);
    (default_root, helper_site, read_site)
}

fn raw_host_helper_case(
    host: &str,
    source: &str,
    predicate: bool,
    default_root: fipe::ast::ExprId,
    helper_site: (usize, usize),
    read_site: (usize, usize),
) {
    use fipe::{resolve::Origin, types::Type};
    let mut declarations = Declarations::new();
    declarations
        .module("host", host)
        .expect("raw Host fixture admits");
    let module = parse(lex(source)).unwrap();
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let make_start = source.find("make =").unwrap();
    let make_site = (make_start, make_start + "make".len());
    let scheme = &typed.schemes[&make_site];
    let [variable] = scheme.variables.as_slice() else {
        panic!("one canonical maker variable")
    };
    let Type::Function { parameter, result } = &scheme.ty else {
        panic!("actual maker callable")
    };
    for (ty, label, origin) in [
        (parameter.as_ref(), "Vec", Origin::Prelude),
        (result.as_ref(), "R", Origin::Host("host".into())),
    ] {
        let Type::Named { name, arguments } = ty else {
            panic!("actual generic maker type")
        };
        assert_eq!((&name.name, &name.origin), (&label.to_string(), &origin));
        assert_eq!(
            arguments,
            &[Type::Var(*variable)],
            "raw helper Rigids must not leak into maker"
        );
    }
    assert_eq!(
        typed.hidden[&make_site],
        if predicate { vec![0] } else { Vec::new() }
    );
    let (receiving, bound) = typed
        .bound
        .iter()
        .find(|(site, _)| {
            source.get(site.0..site.1) == Some("host.R { items: xs }")
        })
        .expect("actual constructor/default receiving call");
    let mut retained = 0;
    for (spot, value) in &bound.defaults {
        let mut instances = Vec::new();
        raw_host_default_expressions(value, &mut instances);
        for instance in instances {
            if instance.origin == Origin::Host("host".into())
                && instance.value == default_root
            {
                retained += 1;
                assert!(!typed.default_instances.contains_key(&(receiving.0, receiving.1, *spot)), "the private default is retained without its temporary lookup");
                assert!(
                    matches!(instance.typed.selected.get(&read_site), Some(fipe::typed::Selected::Value { origin: Origin::Host(name), site }) if name == "host" && (site.start, site.end) == helper_site)
                );
                assert_eq!(
                    instance.typed.meaning_arguments[&read_site],
                    [Type::Var(*variable)]
                );
            }
        }
    }
    assert!(retained > 0, "actual private default Group is retained");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let tables = unit.tables();
    let helper = tables
        .definitions
        .iter()
        .position(|definition| {
            tables.namespaces[definition.namespace] == "host"
                && definition.label == "helper"
                && (definition.span.start, definition.span.end) == helper_site
        })
        .expect("canonical Host helper definition");
    let maker = tables
        .definitions
        .iter()
        .position(|definition| {
            tables.namespaces[definition.namespace] == "main"
                && definition.label == "make"
                && (definition.span.start, definition.span.end) == make_site
        })
        .expect("actual maker definition");
    raw_host_helper_emission(&program, &tables, host, helper, maker, predicate);
}

fn raw_host_helper_calls(
    program: &mir::Program,
    tables: &hir::Tables,
    helper_body: usize,
    maker_body: usize,
    maker_element: &hir::Type,
    predicate: bool,
) {
    let helper_calls: Vec<_> = program.bodies[maker_body]
        .blocks
        .iter()
        .filter_map(|block| {
            let mir::Terminator::Call {
                callee: mir::Callee::Body(body),
                meanings,
                ..
            } = &block.terminator
            else {
                return None;
            };
            (*body == helper_body).then_some(meanings)
        })
        .collect();
    assert!(!helper_calls.is_empty());
    for meanings in helper_calls {
        assert_eq!(
            *meanings,
            if predicate {
                vec![(*maker_element).clone()]
            } else {
                Vec::new()
            }
        );
    }
    let mut concrete = Vec::new();
    for block in program.bodies.iter().flat_map(|body| &body.blocks) {
        let mir::Terminator::Call {
            callee: mir::Callee::Body(body),
            meanings,
            ..
        } = &block.terminator
        else {
            continue;
        };
        if *body == maker_body {
            if predicate {
                let [hir::Type::Meaning { index, arguments }] =
                    meanings.as_slice()
                else {
                    panic!("actual concrete maker witness")
                };
                assert!(arguments.is_empty());
                assert_eq!(
                    tables.namespaces[tables.meanings[*index].namespace],
                    "prelude"
                );
                concrete.push(tables.meanings[*index].label.as_str());
            } else {
                assert!(meanings.is_empty());
                concrete.push("unused");
            }
        }
    }
    concrete.sort_unstable();
    assert_eq!(
        concrete,
        if predicate {
            vec!["Integer", "String"]
        } else {
            vec!["unused", "unused"]
        }
    );
}

fn raw_host_helper_emission(
    program: &mir::Program,
    tables: &hir::Tables,
    host: &str,
    helper: usize,
    maker: usize,
    predicate: bool,
) {
    let helper_body = program.definitions[helper].unwrap();
    let maker_body = program.definitions[maker].unwrap();
    let helper_element =
        raw_host_vec_element(&program.bodies[helper_body].locals[1].ty, tables);
    let maker_element =
        raw_host_vec_element(&program.bodies[maker_body].locals[1].ty, tables);
    for (definition, body, input) in [
        (helper, helper_body, &helper_element),
        (maker, maker_body, &maker_element),
    ] {
        assert_eq!(tables.definitions[definition].parameters.len(), 1);
        let hir::Type::Parameter(parameter) = input else {
            panic!("actual creator element parameter")
        };
        assert_eq!(tables.definitions[definition].parameters, [*parameter]);
        let hidden = if predicate {
            vec![*parameter]
        } else {
            Vec::new()
        };
        assert_eq!(tables.definitions[definition].hidden, hidden);
        assert_eq!(program.bodies[body].hidden, hidden);
    }
    let test = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (tables.namespaces[test.namespace] == "host"
                && host.get(test.span.start..test.span.end)
                    == Some("self.len > 0"))
            .then_some(index)
        })
        .collect::<Vec<_>>();
    if predicate {
        assert_eq!(test.len(), 1, "one canonical supplied predicate test");
    }
    let mut actual_tests = 0;
    for statement in program.bodies[helper_body]
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
    {
        let mir::Statement::Enter { entry, .. } = statement else {
            continue;
        };
        for test in &test {
            let arguments = predicate_conformance_entry(
                &tables.entries[*entry].predicate,
                *test,
            );
            if !arguments.is_empty() {
                assert_eq!(
                    arguments.as_slice(),
                    std::slice::from_ref(&helper_element)
                );
                actual_tests += 1;
            }
        }
    }
    assert_eq!(
        actual_tests > 0,
        predicate,
        "helper's own actual Nonempty validation"
    );
    raw_host_helper_calls(
        program,
        tables,
        helper_body,
        maker_body,
        &maker_element,
        predicate,
    );
}

#[test]
fn raw_host_helper_predicates_keep_canonical_binders_and_retained_calls() {
    const HOST: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub type R<T> { pub items: Vec<T>, checked: Integer = (helper items) }\npub helper: Vec<a> -> Integer = xs => {\n checked: Nonempty<a> = xs\n 0\n}\npub read: R<a> -> Integer = r => r.checked\n";
    const CONTROL_HOST: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub type R<T> { pub items: Vec<T>, checked: Integer = (helper items) }\npub helper: Vec<a> -> Integer = xs => 0\npub read: R<a> -> Integer = r => r.checked\n";
    for predicate in [true, false] {
        let host = if predicate { HOST } else { CONTROL_HOST };
        let host_module = parse(lex(host)).expect("raw Host fixture parses");
        let (default_root, helper_site, read_site) =
            raw_host_default_identity(host, &host_module);
        for reverse in [false, true] {
            let uses = if reverse {
                "(host.read (make [\"s\"]), host.read (make [1]))"
            } else {
                "(host.read (make [1]), host.read (make [\"s\"]))"
            };
            let source = format!(
                "use host\nmake = xs => host.R {{ items: xs }}\n{uses}\n"
            );
            raw_host_helper_case(
                host,
                &source,
                predicate,
                default_root,
                helper_site,
                read_site,
            );
        }
    }
}
