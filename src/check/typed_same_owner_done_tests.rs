extern crate std;
use crate::{
    ast, check, decl::Declarations, hir, hir::origin::Origin, lex::lex, mir,
    parse::parse,
};
use crate::{
    typed::{DeclaredConstructor, DeclaredExpression, DefaultValue, Selected},
    types::Type,
};
use alloc::vec::Vec;

fn expressions<'a>(
    value: &'a DefaultValue,
    found: &mut Vec<&'a DeclaredExpression>,
) {
    match value {
        DefaultValue::Expression(instance) => found.push(instance),
        DefaultValue::Record { fields, .. } => {
            for (_, _, value) in fields {
                expressions(value, found);
            }
        }
        DefaultValue::Array { element, .. } => expressions(element, found),
        _ => {}
    }
}

fn identity(
    host: &str,
    module: &ast::Module,
) -> (ast::ExprId, (usize, usize), (usize, usize)) {
    let helper = host.find("helper:").unwrap();
    let root = module
        .entries
        .iter()
        .find_map(|entry| {
            let ast::Entry::Item(ast::Item {
                kind:
                    ast::ItemKind::Type {
                        name,
                        members: Some(members),
                        ..
                    },
                ..
            }) = entry
            else {
                return None;
            };
            if name.segments.as_slice() != ["R"] {
                return None;
            }
            members.iter().find_map(|member| {
                let ast::Member::Field(field) = member else {
                    return None;
                };
                (field.name.segments.as_slice() == ["checked"] && !field.public)
                    .then_some(field.default)
                    .flatten()
            })
        })
        .unwrap();
    let ast::ExprKind::Group(parts) = &module.expr(root).unwrap().kind else {
        panic!("grouped default")
    };
    let [call] = parts.as_slice() else {
        panic!("one default call")
    };
    let ast::ExprKind::Call { callee, .. } = &module.expr(*call).unwrap().kind
    else {
        panic!("helper call")
    };
    let read = module.expr(*callee).unwrap();
    assert_eq!(&host[read.span.start..read.span.end], "helper");
    (
        root,
        (helper, helper + "helper".len()),
        (read.span.start, read.span.end),
    )
}

fn predicate_arguments(
    predicate: &hir::Predicate,
    test: usize,
) -> Vec<hir::Type> {
    let mut pending = alloc::vec![predicate];
    let mut arguments = Vec::new();
    while let Some(predicate) = pending.pop() {
        match predicate {
            hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                pending.extend(parts);
            }
            hir::Predicate::Not(inner) => pending.push(inner),
            hir::Predicate::Test { index, meanings } if *index == test => {
                arguments.extend(meanings.iter().cloned());
            }
            _ => {}
        }
    }
    arguments
}

fn helper_predicate(
    host: &str,
    program: &mir::Program,
    tables: &hir::Tables,
    helper: usize,
    helper_body: usize,
) {
    let test = tables
        .tests
        .iter()
        .enumerate()
        .find(|(_, test)| {
            tables.namespaces[test.namespace] == "host"
                && host.get(test.span.start..test.span.end)
                    == Some("self.len > 0")
        })
        .map(|(index, _)| index)
        .unwrap();
    let hir::Type::Function { parameter, .. } = &tables.definitions[helper].ty
    else {
        panic!("helper callable")
    };
    let hir::Type::Meaning { arguments, .. } = parameter.as_ref() else {
        panic!("helper Vec")
    };
    let [element] = arguments.as_slice() else {
        panic!("one helper element")
    };
    let mut gates = 0;
    for block in &program.bodies[helper_body].blocks {
        for statement in &block.statements {
            if let mir::Statement::Enter { entry, .. } = statement {
                let arguments = predicate_arguments(
                    &tables.entries[*entry].predicate,
                    test,
                );
                if !arguments.is_empty() {
                    assert_eq!(
                        arguments.as_slice(),
                        core::slice::from_ref(element)
                    );
                    gates += 1;
                }
            }
        }
    }
    assert!(
        gates > 0,
        "the helper body owns its actual predicate with its own parameter"
    );
}

fn emitted_calls(
    host: &str,
    source: &str,
    declarations: &Declarations,
    predicate: bool,
) {
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, declarations, &[], check::Options::default())
            .unwrap();
    let program = crate::check::program(&unit);
    let tables = program.tables.borrow();
    let definition = |label: &str| {
        tables
            .definitions
            .iter()
            .enumerate()
            .find(|(_, definition)| {
                definition.label == label
                    && tables.namespaces[definition.namespace] == "host"
                    && host.get(definition.span.start..definition.span.end)
                        == Some(label)
            })
            .map(|(index, _)| index)
            .unwrap()
    };
    let helper = definition("helper");
    let build = definition("build");
    let helper_body = program.definitions[helper].unwrap();
    let build_body = program.definitions[build].unwrap();
    let hir::Type::Function { parameter, .. } = &tables.definitions[build].ty
    else {
        panic!("build callable")
    };
    let hir::Type::Meaning { index, arguments } = parameter.as_ref() else {
        panic!("actual build Vec")
    };
    assert_eq!(tables.meanings[*index].label, "Vec");
    let [element @ hir::Type::Parameter(parameter)] = arguments.as_slice()
    else {
        panic!("one actual build parameter")
    };
    assert_eq!(
        program.bodies[build_body].hidden,
        if predicate {
            alloc::vec![*parameter]
        } else {
            Vec::new()
        }
    );
    if predicate {
        helper_predicate(host, &program, &tables, helper, helper_body);
    }
    let mut count = 0;
    for block in &program.bodies[build_body].blocks {
        if let mir::Terminator::Call {
            callee: mir::Callee::Body(target),
            meanings,
            ..
        } = &block.terminator
        {
            if *target == helper_body {
                count += 1;
                assert_eq!(
                    meanings,
                    &if predicate {
                        alloc::vec![element.clone()]
                    } else {
                        Vec::new()
                    }
                );
            }
        }
    }
    assert!(
        count > 0,
        "the actual written build default calls its own helper"
    );
}

fn case(host: &str, source: &str, predicate: bool, reverse: bool) {
    std::println!("DONE_CASE_BEGIN predicate={predicate} reverse={reverse}");
    let host_module = parse(lex(host)).expect("written build source parses");
    let (root, helper, read) = identity(host, &host_module);
    let mut declarations = Declarations::new();
    declarations
        .module("host", host)
        .expect("written build header admits");
    let module = parse(lex(source)).unwrap();
    let resolved =
        crate::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        crate::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    std::println!("DONE_CASE_ADMITTED predicate={predicate} reverse={reverse}");
    let build = host.find("build:").unwrap();
    let checked = typed.constructors.iter().find(|checked|
        checked.home == Origin::Host("host".into()) && checked.typed.schemes.contains_key(&(build, build + "build".len())))
        .expect("actual completed written-build source, not a raw Host binding snapshot");
    let receiving_start = host.find("R { items: xs }").unwrap();
    let receiving =
        (receiving_start, receiving_start + "R { items: xs }".len());
    assert!(
        host_module.expressions.iter().any(|expression| (
            expression.span.start,
            expression.span.end
        ) == receiving
            && matches!(expression.kind, ast::ExprKind::Record { .. })),
        "actual written build record-construction AST"
    );
    let bound = checked
        .typed
        .bound
        .get(&receiving)
        .expect("actual executed build constructor binding");
    let mut candidates = Vec::new();
    for (spot, value) in &bound.defaults {
        match value {
            DefaultValue::Declared { origin, value } => {
                let instance = checked.typed.default_instances.get(&(receiving.0, receiving.1, *spot))
                    .expect("the exact executed default descriptor has its current lookup");
                assert_eq!(&instance.origin, origin);
                assert_eq!(&instance.value, value);
                candidates.push(instance);
            }
            _ => expressions(value, &mut candidates),
        }
    }
    let candidates: Vec<_> = candidates
        .into_iter()
        .filter(|instance| {
            instance.origin == checked.home && instance.value == root
        })
        .collect();
    assert_eq!(
        candidates.len(),
        1,
        "exact executed default snapshot from the build Bound"
    );
    let instance = candidates[0];
    assert!(
        matches!(instance.typed.selected.get(&read), Some(Selected::Value { origin: Origin::This, site })
        if (site.start, site.end) == helper),
        "actual helper read belongs to the same checked owner"
    );
    assert_eq!(instance.typed.schemes[&helper].variables.len(), 1);
    assert_eq!(checked.typed.schemes[&helper].variables.len(), 1);
    assert_eq!(
        checked.typed.body_parameters[&helper],
        alloc::vec![Type::Rigid("a".into())],
        "canonical helper owns its written annotated body parameter"
    );
    std::println!("DONE_CASE_LOCAL_ROUTE predicate={predicate} reverse={reverse} receiving={receiving:?}");
    std::println!("DONE_MASKS predicate={predicate} reverse={reverse} authoritative={:?} snapshot={:?}", checked.typed.hidden.get(&helper), instance.typed.hidden.get(&helper));
    let expected = if predicate {
        alloc::vec![0]
    } else {
        Vec::new()
    };
    assert_eq!(
        checked.typed.hidden[&helper], expected,
        "authoritative post-limits helper mask"
    );
    assert_eq!(
        instance.typed.hidden[&helper], checked.typed.hidden[&helper],
        "retained default sees final same-owner helper demand"
    );
    emitted_calls(host, source, &declarations, predicate);
    std::println!("DONE_CASE_END predicate={predicate} reverse={reverse}");
}

#[test]
fn same_owner_done_helper_masks_reach_retained_defaults() {
    const HOST: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub type R<T> { pub items: Vec<T>, checked: Integer = (helper items) }\nhelper: Vec<a> -> Integer = xs => {\n checked: Nonempty<a> = xs\n 0\n}\nimpl R<T> { build: Vec<T> -> Self = xs => R { items: xs } }\npub read: R<a> -> Integer = r => r.checked\n";
    const CONTROL: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub type R<T> { pub items: Vec<T>, checked: Integer = (helper items) }\nhelper: Vec<a> -> Integer = xs => 0\nimpl R<T> { build: Vec<T> -> Self = xs => R { items: xs } }\npub read: R<a> -> Integer = r => r.checked\n";
    for predicate in [true, false] {
        for reverse in [false, true] {
            let uses = if reverse {
                "(host.read (make [\"s\"]), host.read (make [1]))"
            } else {
                "(host.read (make [1]), host.read (make [\"s\"]))"
            };
            let source = alloc::format!(
                "use host\nmake = xs => host.R.build xs\n{uses}\n"
            );
            case(
                if predicate { HOST } else { CONTROL },
                &source,
                predicate,
                reverse,
            );
        }
    }
}

fn transitive_calls(
    host: &str,
    source: &str,
    declarations: &Declarations,
    predicate: bool,
) {
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, declarations, &[], check::Options::default())
            .unwrap();
    let program = crate::check::program(&unit);
    let tables = program.tables.borrow();
    let find = |label: &str| {
        tables
            .definitions
            .iter()
            .enumerate()
            .find(|(_, definition)| {
                definition.label == label
                    && tables.namespaces[definition.namespace] == "host"
                    && host.get(definition.span.start..definition.span.end)
                        == Some(label)
            })
            .map(|(index, _)| index)
            .unwrap()
    };
    let helper = find("helper");
    let leaf = find("predicate_helper");
    let build = find("build");
    if predicate {
        helper_predicate(
            host,
            &program,
            &tables,
            leaf,
            program.definitions[leaf].unwrap(),
        );
    }
    for (caller, callee) in [(build, helper), (helper, leaf)] {
        let caller_body = program.definitions[caller].unwrap();
        let target_body = program.definitions[callee].unwrap();
        let hir::Type::Function { parameter, .. } =
            &tables.definitions[caller].ty
        else {
            panic!("actual generic caller")
        };
        let hir::Type::Meaning { index, arguments } = parameter.as_ref() else {
            panic!("actual Vec input")
        };
        assert_eq!(tables.meanings[*index].label, "Vec");
        let [element @ hir::Type::Parameter(parameter)] = arguments.as_slice()
        else {
            panic!("one caller element")
        };
        assert_eq!(
            program.bodies[caller_body].hidden,
            if predicate {
                alloc::vec![*parameter]
            } else {
                Vec::new()
            }
        );
        let mut count = 0;
        for block in &program.bodies[caller_body].blocks {
            if let mir::Terminator::Call {
                callee: mir::Callee::Body(target),
                meanings,
                ..
            } = &block.terminator
            {
                if *target == target_body {
                    assert_eq!(
                        meanings,
                        &if predicate {
                            alloc::vec![element.clone()]
                        } else {
                            Vec::new()
                        }
                    );
                    count += 1;
                }
            }
        }
        assert!(count > 0, "the actual caller body passes its own element witness along the helper chain");
    }
}

fn transitive_aliases(
    checked: &DeclaredConstructor,
    receiving: (usize, usize),
    step_start: usize,
    root: ast::ExprId,
    read: crate::token::Span,
    helper: (usize, usize),
) -> usize {
    let steps = checked
        .typed
        .accesses
        .get(&receiving)
        .expect("actual written build access chain");
    let (index, step) = steps.iter().enumerate().find(|(_, step)| matches!(&step.selected,
        Selected::Value { origin: Origin::This, site } if site.start == step_start && site.end == step_start + "step".len())).unwrap();
    assert!(
        index + 1 < steps.len(),
        "the method is actually followed by a field read"
    );
    let bound = step
        .bound
        .as_ref()
        .expect("actual intermediate method application");
    let mut aliases = 0;
    for (spot, value) in &bound.defaults {
        let DefaultValue::Expression(instance) = value else {
            panic!("intermediate application must own its actual Expression snapshot")
        };
        assert_eq!(
            instance.origin, checked.home,
            "the actual intermediate default belongs to its checked owner"
        );
        assert_eq!(instance.value, root);
        let lookup = checked
            .typed
            .default_instances
            .get(&(receiving.0, receiving.1, *spot))
            .expect("same-invocation current lookup");
        assert_eq!(instance.origin, lookup.origin);
        assert_eq!(instance.value, lookup.value);
        assert!(alloc::rc::Rc::ptr_eq(&instance.typed, &lookup.typed), "same receiving/spot/origin/root aliases share final Typed identity");
        assert!(
            matches!(instance.typed.selected.get(&(read.start, read.end)), Some(Selected::Value { origin: Origin::This, site })
            if (site.start, site.end) == helper),
            "default helper is the same checked owner"
        );
        assert_eq!(
            instance.typed.hidden[&helper],
            checked.typed.hidden[&helper]
        );
        aliases += 1;
    }
    assert!(
        aliases > 0,
        "a genuine intermediate default alias was observed"
    );
    aliases
}

fn transitive_alias_case(
    host: &str,
    source: &str,
    predicate: bool,
    reverse: bool,
) {
    std::println!("TRANSITIVE_BEGIN predicate={predicate} reverse={reverse}");
    let host_module =
        parse(lex(host)).expect("transitive Access header parses");
    let mut declarations = Declarations::new();
    declarations
        .module("host", host)
        .expect("transitive Access header admits");
    let module = parse(lex(source)).unwrap();
    let resolved =
        crate::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        crate::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    std::println!(
        "TRANSITIVE_ADMITTED predicate={predicate} reverse={reverse}"
    );
    let build = host.find("build:").unwrap();
    let checked = typed
        .constructors
        .iter()
        .find(|checked| {
            checked.home == Origin::Host("host".into())
                && checked
                    .typed
                    .schemes
                    .contains_key(&(build, build + "build".len()))
        })
        .expect("actual checked build source");
    let chain_start = host.find("(Self xs).step.checked").unwrap();
    let receiving = (chain_start, chain_start + "(Self xs).step.checked".len());
    assert!(host_module.expressions.iter().any(|expression| (expression.span.start, expression.span.end) == receiving
        && matches!(&expression.kind, ast::ExprKind::Field { field, .. } if field.segments.as_slice() == ["step", "checked"])), "actual grouped Field chain");
    let root_start = host.find("(helper self.items)").unwrap();
    let root = host_module
        .expressions
        .iter()
        .enumerate()
        .find(|(_, expression)| {
            expression.span.start == root_start
                && expression.span.end
                    == root_start + "(helper self.items)".len()
                && matches!(expression.kind, ast::ExprKind::Group(_))
        })
        .map(|(index, _)| ast::ExprId(index))
        .unwrap();
    let ast::ExprKind::Group(parts) = &host_module.expr(root).unwrap().kind
    else {
        unreachable!()
    };
    let [call] = parts.as_slice() else {
        panic!("one actual signature-default call")
    };
    let ast::ExprKind::Call { callee, .. } =
        host_module.expr(*call).unwrap().kind
    else {
        panic!("actual helper call")
    };
    let read = host_module.expr(callee).unwrap().span;
    assert_eq!(&host[read.start..read.end], "helper");
    let helper_start = host.find("\nhelper:").unwrap() + 1;
    let helper = (helper_start, helper_start + "helper".len());
    let leaf_start = host.find("predicate_helper:").unwrap();
    let leaf = (leaf_start, leaf_start + "predicate_helper".len());
    let step_start = host.find("step:").unwrap();
    let aliases =
        transitive_aliases(checked, receiving, step_start, root, read, helper);
    let expected = if predicate {
        alloc::vec![0]
    } else {
        Vec::new()
    };
    for (site, name) in [(helper, "a"), (leaf, "b")] {
        assert_eq!(checked.typed.schemes[&site].variables.len(), 1);
        assert_eq!(
            checked.typed.body_parameters[&site],
            alloc::vec![Type::Rigid(name.into())]
        );
        assert_eq!(
            checked.typed.hidden[&site], expected,
            "predicate demand propagates through the fixed-result helper chain"
        );
    }
    std::println!("TRANSITIVE_ALIAS predicate={predicate} reverse={reverse} receiving={receiving:?} aliases={aliases}");
    transitive_calls(host, source, &declarations, predicate);
    std::println!("TRANSITIVE_END predicate={predicate} reverse={reverse}");
}

#[test]
fn same_owner_transitive_predicate_reaches_intermediate_default_alias() {
    const HOST: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub type Result<T> { pub items: Vec<T>, pub checked: Integer }\npub type Probe<T> { pub items: Vec<T> }\nhelper: Vec<a> -> Integer = xs => predicate_helper xs\npredicate_helper: Vec<b> -> Integer = ys => {\n checked: Nonempty<b> = ys\n 0\n}\nimpl Probe<T> {\n step: (self: Self) -> (checked: Integer = (helper self.items)) -> Result<T> = self checked => Result { items: self.items, checked: checked },\n build: Vec<T> -> Integer = xs => (Self xs).step.checked\n}\n";
    const CONTROL: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub type Result<T> { pub items: Vec<T>, pub checked: Integer }\npub type Probe<T> { pub items: Vec<T> }\nhelper: Vec<a> -> Integer = xs => predicate_helper xs\npredicate_helper: Vec<b> -> Integer = ys => 0\nimpl Probe<T> {\n step: (self: Self) -> (checked: Integer = (helper self.items)) -> Result<T> = self checked => Result { items: self.items, checked: checked },\n build: Vec<T> -> Integer = xs => (Self xs).step.checked\n}\n";
    for predicate in [true, false] {
        for reverse in [false, true] {
            let uses = if reverse {
                "(make [\"s\"], make [1])"
            } else {
                "(make [1], make [\"s\"])"
            };
            let source = alloc::format!(
                "use host\nmake = xs => host.Probe.build xs\n{uses}\n"
            );
            transitive_alias_case(
                if predicate { HOST } else { CONTROL },
                &source,
                predicate,
                reverse,
            );
        }
    }
}
