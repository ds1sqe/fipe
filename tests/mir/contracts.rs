//! Method contracts, callable metadata and higher-order result proofs.

use super::*;

/// Read the same one-step scheme-to-body substitution used by `lower::slot`.
/// Actual body parameters are not substituted a second time.
fn exposure_bound_parameter<'a>(
    ty: &'a fipe::types::Type,
    scheme: &fipe::types::Scheme,
    body_parameters: &'a [fipe::types::Type],
) -> &'a fipe::types::Type {
    let fipe::types::Type::Var(variable) = ty else {
        return ty;
    };
    let position = scheme
        .variables
        .iter()
        .position(|known| known == variable)
        .expect("contract variable belongs to the exact checked scheme");
    &body_parameters[position]
}

fn exposure_contract_name(
    ty: &fipe::types::Type,
) -> (&fipe::types::TypeName, &[fipe::types::Type]) {
    match ty {
        fipe::types::Type::Named { name, arguments } => (name, arguments),
        fipe::types::Type::Limited { name, .. } => exposure_contract_name(name),
        other => {
            panic!("checked signature must retain its named limit: {other:?}")
        }
    }
}

fn exposure_method_source<'a>(
    module: &'a fipe::ast::Module,
    resolved: &fipe::resolve::Resolved,
) -> (
    fipe::token::Span,
    usize,
    fipe::types::TypeName,
    &'a fipe::ast::Name,
) {
    use fipe::{ast, resolve::Target};
    let methods: Vec<_> = module
        .entries
        .iter()
        .filter_map(|entry| {
            let ast::Entry::Item(ast::Item {
                kind: ast::ItemKind::Impl { members, .. },
                ..
            }) = entry
            else {
                return None;
            };
            Some(members)
        })
        .flatten()
        .filter_map(|member| {
            let ast::ImplMember::Named {
                name,
                annotation: Some(annotation),
                value: Some(value),
                ..
            } = member
            else {
                return None;
            };
            Some((name, *annotation, *value))
        })
        .collect();
    let [(name, annotation, value)] = methods.as_slice() else {
        panic!("one actual annotated method producer");
    };
    let site = name.span;
    let ast::ExprKind::Arms(arms) = &module.expr(*value).unwrap().kind else {
        panic!("actual body-backed callable");
    };
    let arity = arms[0].patterns.len();
    assert_eq!(arity, 1, "written body, not the full result-function spine");
    assert!(arms.iter().all(|arm| arm.patterns.len() == arity));
    let ast::TypeKind::Function { result, .. } =
        &module.ty(*annotation).unwrap().kind
    else {
        panic!("checked method arrow");
    };
    let ast::TypeKind::Function {
        parameter: limit, ..
    } = &module.ty(*result).unwrap().kind
    else {
        panic!("declared returned-function contract");
    };
    let Target::Type {
        origin,
        name: limit_name,
    } = resolved.ty(*limit).unwrap()
    else {
        panic!("the actual annotation names a limit type");
    };
    let expected_name = fipe::types::TypeName {
        origin: origin.clone(),
        name: limit_name.clone(),
    };
    (site, arity, expected_name, *name)
}

fn exposure_predicate_only_contract(
    scheme: &fipe::types::Scheme,
    body_parameters: &[fipe::types::Type],
    raw: &hir::Definition,
    rows: &[&fipe::typed::DispatchRow],
    tables: &hir::Tables,
    definition: usize,
    hidden: &[usize],
) {
    use fipe::types::Type;
    let Type::Function { result, .. } = &scheme.ty else {
        panic!("full checked method scheme");
    };
    let Type::Function { parameter, .. } = &**result else {
        panic!("scheme retains returned function");
    };
    let (_, arguments) = exposure_contract_name(parameter);

    let [argument] = arguments else {
        panic!("actual generic named predicate has one parameter");
    };
    let Type::Var(variable) = argument else {
        panic!("scheme parameter is genuinely generic");
    };
    let position = scheme
        .variables
        .iter()
        .position(|known| known == variable)
        .unwrap();
    assert_eq!(
        exposure_bound_parameter(argument, scheme, body_parameters),
        &body_parameters[position]
    );
    assert!(!hidden.contains(&position), "required nonvacuity: predicate variable is not a raw body runtime read");
    let canonical = raw.parameters[position];
    let Type::Function {
        parameter: owner, ..
    } = &scheme.ty
    else {
        unreachable!();
    };
    let (_, owner_arguments) = exposure_contract_name(owner);
    assert_eq!(
        owner_arguments, arguments,
        "predicate argument is the checked owner binder"
    );
    let hir::Type::Function {
        parameter: owner, ..
    } = &raw.ty
    else {
        panic!("canonical erased raw prototype");
    };
    let hir::Type::Meaning {
        arguments: owner_arguments,
        ..
    } = &**owner
    else {
        panic!("canonical nominal self");
    };
    assert_eq!(
        owner_arguments,
        &[hir::Type::Parameter(canonical)],
        "actual slot conversion maps the same owner binder to its canonical ID"
    );
    assert!(!raw.hidden.contains(&canonical));
    for row in rows {
        let Type::Named {
            arguments: owner_arguments,
            ..
        } = &row.receiver
        else {
            panic!("checked generic nominal owner");
        };
        let [actual] = owner_arguments.as_slice() else {
            panic!("owner carries the predicate argument");
        };
        assert_eq!(
            &row.meanings[position], actual,
            "full checked row map retains the predicate-only actual"
        );
    }
    assert!(tables.dispatch.iter().flat_map(|dispatch| &dispatch.rows).any(|row| {
            matches!(&row.target, hir::Implementation::Definition { index, meanings } if *index == definition && meanings.len() == raw.hidden.len())
        }), "raw target forwards only its original hidden subset");
}

fn exposure_raw_method<'a>(
    tables: &'a hir::Tables,
    program: &mir::Program,
    typed: &'a fipe::typed::Typed,
    site: fipe::token::Span,
    definition: usize,
    arity: usize,
    parameter_count: usize,
) -> (&'a hir::Definition, &'a [usize]) {
    let raw = &tables.definitions[definition];
    assert_eq!(tables.slots[raw.slot].name, Some((raw.namespace, site)));
    assert_eq!(tables.slots[raw.slot].parameters, raw.parameters);
    assert_eq!(raw.parameters.len(), parameter_count);
    let hidden = typed
        .hidden
        .get(&(site.start, site.end))
        .map_or(&[][..], Vec::as_slice);
    assert_eq!(
        raw.hidden,
        hidden
            .iter()
            .map(|position| raw.parameters[*position])
            .collect::<Vec<_>>()
    );
    let body = &program.bodies
        [program.definitions[definition].expect("raw selected method body")];
    assert_eq!(body.arity, arity);
    assert_eq!(body.hidden, raw.hidden);
    assert!(
        program.globals[definition].is_none(),
        "do not invent a value-backed initializer"
    );
    (raw, hidden)
}

fn exposure_method_metadata(source: &str, header: &str, predicate_only: bool) {
    use fipe::{resolve::Origin, typed::Selected, types::Type};
    let mut declarations = Declarations::new();
    declarations.module("host", header).unwrap();
    let module = parse(lex(source)).expect("prototype syntax");
    let resolved = fipe::resolve::resolve(&module, &declarations, &[])
        .expect("prototype resolves");
    let typed = fipe::infer::infer(&module, &resolved, &declarations, &[])
        .unwrap_or_else(|errors| {
            panic!("prototype admission remains evidence: {errors:?}")
        });
    let (site, arity, expected_name, name) =
        exposure_method_source(&module, &resolved);
    let scheme = &typed.schemes[&(site.start, site.end)];
    let body_parameters = typed
        .body_parameters
        .get(&(site.start, site.end))
        .cloned()
        .unwrap_or_else(|| {
            scheme.variables.iter().copied().map(Type::Var).collect()
        });
    assert_eq!(scheme.variables.len(), body_parameters.len());
    let Type::Function { result, .. } = &scheme.ty else {
        panic!("full checked method scheme");
    };
    let Type::Function { parameter, result } = &**result else {
        panic!("scheme retains returned function");
    };
    let (actual_name, _) = exposure_contract_name(parameter);
    assert_eq!(
        actual_name, &expected_name,
        "full scheme retains the exact resolved annotation identity"
    );
    if !predicate_only {
        assert_eq!(
            exposure_contract_name(result).0,
            &expected_name,
            "original signed result limit is retained too"
        );
    }
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let tables = unit.tables();
    let definitions: Vec<_> = tables
        .definitions
        .iter()
        .enumerate()
        .filter_map(|(index, definition)| {
            (definition.span == site
                && tables.namespaces[definition.namespace] == "main")
                .then_some(index)
        })
        .collect();
    let [definition] = definitions.as_slice() else {
        panic!("exact AST method site owns one raw definition");
    };
    let (raw, hidden) = exposure_raw_method(
        &tables,
        &program,
        &typed,
        site,
        *definition,
        arity,
        body_parameters.len(),
    );
    let rows: Vec<_> = typed.dispatch.iter().flat_map(|dispatch| &dispatch.rows).filter(|row| {
        matches!(&row.selected, Selected::Value { origin: Origin::This, site: actual } if *actual == site)
    }).collect();
    assert!(
        !rows.is_empty(),
        "actual dynamic row owns this exact checked method"
    );
    assert!(rows
        .iter()
        .all(|row| row.meanings.len() == raw.parameters.len()));
    let reads = resolved.expressions().filter_map(|(id, _)| {
        let span = module.expr(id).unwrap().span;
        matches!(typed.selected.get(&(span.start, span.end)), Some(Selected::Member { name: selected, .. }) if Some(selected) == name.segments.last()).then_some(id)
    }).count();
    assert_eq!(
        reads, 1,
        "the generic member read is an actual checked selection"
    );
    if predicate_only {
        exposure_predicate_only_contract(
            scheme,
            &body_parameters,
            raw,
            &rows,
            &tables,
            *definition,
            hidden,
        );
    }
}

#[test]
fn selected_method_full_contract_keeps_original_signed_limits_and_raw_provenance(
) {
    const SOURCE: &str = "use host\ntype M { n: Integer }\nimpl M { op: Self -> U8 -> U8 = self => (x => x) }\nget = m => m.op\nf = get (M 7)\nhost.after ()\nf (host.arg ())";
    exposure_method_metadata(
        SOURCE,
        "pub after: () -> Integer\npub arg: () -> Integer\n",
        false,
    );
}

#[test]
fn selected_method_full_contract_retains_a_genuine_predicate_only_binder() {
    const SOURCE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\ntype M<T: Ord> { n: Integer }\nimpl M<a> { op: Self -> Sorted<a> -> Integer = self => (xs => host.after ()) }\nget = m => m.op\nx: M<Integer> = M 7\nf = get x\nf (host.items ())";
    exposure_method_metadata(
        SOURCE,
        "pub items: () -> Vec<Integer>\npub after: () -> Integer\n",
        true,
    );
}

#[test]
fn higher_order_result_proof_is_not_replaced_by_a_function_parameter_guard() {
    const BAD: &str = "use host\nneed: (Integer -> U8) -> Integer = f => f 3\nprovide: Integer -> Integer = x => host.arg ()\nneed provide";
    const GOOD: &str = "use host\nf: U8 -> U8 = n => n\nid = x => x\nh2 = g x => g x\nk = n => h2 (id f) n\nk (host.arg ())";
    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub arg: () -> Integer\n")
        .unwrap();
    let bad = parse(lex(BAD)).unwrap();
    fipe::resolve::resolve(&bad, &declarations, &[])
        .expect("negative fixture resolves before function proof");
    let fipe::ast::Entry::Line(last) = bad.entries.last().unwrap() else {
        panic!("actual higher-order call");
    };
    let fipe::ast::ExprKind::Call { arguments, .. } =
        &bad.expr(*last).unwrap().kind
    else {
        panic!("actual higher-order call");
    };
    let fipe::ast::ArgumentKind::Positional(value) = arguments[0].kind else {
        panic!("actual function argument");
    };
    let span = bad.expr(value).unwrap().span;
    let errors =
        check::check(&bad, &declarations, &[], check::Options::default())
            .unwrap_err();
    assert!(errors.iter().any(|error| matches!(error,
        check::Error::Type(fipe::infer::Error { span: actual, reason: fipe::infer::Reason::Limit { message } })
        if *actual == span && message.starts_with("unproved function entry"))), "unproved higher-order result must remain a checker refusal: {errors:?}");
    let good = parse(lex(GOOD)).unwrap();
    let resolved = fipe::resolve::resolve(&good, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&good, &resolved, &declarations, &[]).unwrap();
    let unit =
        check::check(&good, &declarations, &[], check::Options::default())
            .unwrap();
    let tables = unit.tables();
    let opens: Vec<_> = typed
        .checks
        .iter()
        .filter(|check| {
            matches!(check.target, Some(fipe::types::Type::Function { .. }))
        })
        .collect();
    assert!(
        !opens.is_empty(),
        "existing variable-function route plans a real function entry"
    );
    assert!(tables.nodes.iter().any(|node| {
        let hir::Kind::Enter { entry, .. } = node.kind else { return false; };
        let entry = &tables.entries[entry];
        tables.namespaces[entry.namespace] == "main"
            && opens.iter().any(|check| check.place == entry.span)
            && matches!(entry.predicate, hir::Predicate::Function { .. })
    }), "actual positive function entry is lowered, rather than treating Function as true");
}

fn member_contract_has_u8(ty: &fipe::types::Type) -> bool {
    use fipe::{resolve::Origin, types::Type};
    match ty {
        Type::Named { name, arguments } => {
            (name.origin == Origin::Prelude && name.name == "U8")
                || arguments.iter().any(member_contract_has_u8)
        }
        Type::Limited { name, .. } => member_contract_has_u8(name),
        Type::Function { parameter, result } => {
            member_contract_has_u8(parameter) || member_contract_has_u8(result)
        }
        Type::Tuple(parts) | Type::Both(parts) | Type::Either(parts) => {
            parts.iter().any(member_contract_has_u8)
        }
        Type::Array { element, .. } | Type::Not(element) => {
            member_contract_has_u8(element)
        }
        _ => false,
    }
}

fn member_contract_binding_site(
    module: &fipe::ast::Module,
    binding_name: &str,
) -> fipe::token::Span {
    use fipe::ast;
    let sites: Vec<_> = module
        .entries
        .iter()
        .filter_map(|entry| {
            let ast::Entry::Line(id) = entry else {
                return None;
            };
            let ast::ExprKind::Bind { pattern, .. } =
                module.expr(*id).unwrap().kind
            else {
                return None;
            };
            let ast::PatternKind::Name(name) =
                &module.pattern(pattern).unwrap().kind
            else {
                return None;
            };
            (name
                .segments
                .last()
                .is_some_and(|name| name == binding_name))
            .then_some(name.span)
        })
        .collect();
    let [site] = sites.as_slice() else {
        panic!("exact source binding");
    };
    *site
}

#[test]
fn member_callable_contract_metadata_keeps_declared_places_separate_from_meaning_schemes(
) {
    use fipe::{resolve::Origin, types::Type};
    let prefix = "use host\ntype M { n: Integer }\nimpl M { op: Self -> Vec<Integer -> U8> -> Integer = self => (fs => host.after ()) }\n";
    for (binding_name, route, call) in [
        ("get", "get = m => m.op\nf = get (M 7)\n", "f [provide]"),
        (
            "invoke",
            "invoke = m fs => m.op fs\n",
            "invoke (M 7) [provide]",
        ),
    ] {
        let source =
            format!("{prefix}{route}provide: Integer -> U8 = n => 3\n{call}");
        let mut declarations = Declarations::new();
        declarations
            .module("host", "pub after: () -> Integer\n")
            .unwrap();
        let module = parse(lex(&source)).unwrap();
        let resolved =
            fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
        let typed =
            fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
        let site = member_contract_binding_site(&module, binding_name);
        let scheme = &typed.schemes[&(site.start, site.end)];
        assert!(
            !member_contract_has_u8(&scheme.ty),
            "generic meaning scheme stays unchanged"
        );
        let reads = &typed.member_contract_reads[&(site.start, site.end)];
        assert_eq!(reads.len(), scheme.obligations.len());
        let contracts: Vec<_> = typed
            .member_contracts
            .iter()
            .filter(|(key, _)| {
                key.origin == Origin::This && key.binding == site
            })
            .collect();
        assert_eq!(
            contracts.len(),
            1,
            "one actual binding instantiation provider"
        );
        let (key, contract) = contracts[0];
        assert!(
            member_contract_has_u8(&contract.callable),
            "authored nested function result remains a declaration place"
        );
        assert_eq!(contract.reads, reads[key.obligation]);
        assert_eq!(contract.reads.len(), 1);
        assert_eq!(
            &source[contract.reads[0].span.start..contract.reads[0].span.end],
            "m.op"
        );
        assert!(
            matches!(&contract.selected, fipe::typed::Selected::Value { origin: Origin::This, site } if &source[site.start..site.end] == "op")
        );
        assert!(contract.meanings.is_empty());
        if binding_name == "invoke" {
            assert!(scheme.obligations.iter().any(|obligation| matches!(
                obligation,
                fipe::types::Obligation::Member {
                    ty: Type::Function { .. },
                    ..
                }
            )));
            assert!(typed.bound.values().any(|bound| bound.spots.len() == 2 && !member_contract_has_u8(&bound.spots[1].1)), "meaning Bound remains separate; exact receiving obligations are checked per use");
        } else {
            assert!(
                typed.callee_types.values().any(member_contract_has_u8),
                "actual f callee place retains its contract"
            );
        }
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let tables = unit.tables();
        let methods = tables
            .definitions
            .iter()
            .filter(|definition| {
                tables.namespaces[definition.namespace] == "main"
                    && definition.label == "op"
            })
            .count();
        assert_eq!(
            methods, 1,
            "no generated exposure body or runtime schema change"
        );
        let _ = check::program(&unit);
    }
}
