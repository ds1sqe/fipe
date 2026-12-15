//! Instantiation, recursive references and hidden type arguments.

use super::*;

#[test]
fn generic_whole_literal_is_checked_at_its_use() {
    let text = "big = _ => 9007199254740993\nx: F64 = big ()";
    let (_, _, errors) = check(text, &Declarations::new());
    assert!(
        errors
            .iter()
            .any(|e| matches!(e.reason, Reason::NotExact { .. })),
        "{errors:?}"
    );
}

#[test]
fn recursive_literal_error_names_the_use_and_literal() {
    let text = "f = x => {\n    _ = f \"a\"\n    f True\n}";
    let (_, _, errors) = check(text, &Declarations::new());
    assert!(errors.iter().any(|e| matches!(e.reason, Reason::Mismatch { other, .. } if &text[other.start..other.end] == "\"a\"" && &text[e.span.start..e.span.end] == "True")), "{errors:?}");
}

#[test]
fn calls_retain_implementations_and_instantiated_meanings() {
    let (module, typed, errors) =
        super::check("inc = n => n + 1\ninc 2.0", &Declarations::new());
    assert_eq!(errors, []);
    let fipe::ast::Entry::Line(call) = module.entries.last().unwrap() else {
        panic!()
    };
    let span = module.expr(*call).unwrap().span;
    let site = (span.start, span.end);
    assert!(matches!(
        typed.selected.get(&site),
        Some(fipe::typed::Selected::Value { .. })
    ));
    assert_eq!(
        typed.meaning_arguments[&site]
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["F64"]
    );
    assert_eq!(typed.callee_types[&site].to_string(), "F64 -> F64");
}

#[test]
fn function_references_record_instantiation_without_a_call() {
    let source = "inc = n => n + 1\nf: F64 -> F64 = inc";
    let (module, typed, errors) = super::check(source, &Declarations::new());
    assert_eq!(errors, []);
    let fipe::ast::Entry::Line(binding) = module.entries.last().unwrap() else {
        panic!()
    };
    let fipe::ast::ExprKind::Bind { value, .. } =
        module.expr(*binding).unwrap().kind
    else {
        panic!()
    };
    let reference = module.expr(value).unwrap();
    let site = (reference.span.start, reference.span.end);
    assert_eq!(
        typed.meaning_arguments[&site]
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["F64"]
    );
    assert!(matches!(
        typed.selected[&site],
        fipe::typed::Selected::Value { .. }
    ));
}

#[test]
fn recursive_references_supply_the_generalized_meanings() {
    let source = "f = n => if n == 0 { n } else { f (n - 1) }";
    let (_, typed, errors) = super::check(source, &Declarations::new());
    assert_eq!(errors, []);
    let recursive = source.rfind("f (").unwrap();
    let selected = &typed.selected[&(recursive, recursive + 1)];
    let fipe::typed::Selected::Value { site, .. } = selected else {
        panic!()
    };
    let scheme = &typed.schemes[&(site.start, site.end)];
    assert_ne!(scheme.variables.len(), 0);
    assert_eq!(
        typed.meaning_arguments[&(recursive, recursive + 1)].len(),
        scheme.variables.len()
    );
}

#[test]
fn type_layouts_keep_parameters_distinct_from_fixed_fields() {
    let source = "type Pair<T> { fixed: Integer, value: T }\na = Pair 1 2\nb = Pair 3 \"text\"";
    let (_, typed, errors) = super::check(source, &Declarations::new());
    assert_eq!(errors, []);
    let shapes: Vec<_> = typed.shapes.iter().filter(|s| matches!(&s.ty, fipe::types::Type::Named { name, .. } if name.name == "Pair")).collect();
    assert_eq!(shapes.len(), 1);
    let fipe::types::Type::Named { arguments, .. } = &shapes[0].ty else {
        panic!()
    };
    let fields = &shapes[0].constructors[0].fields;
    assert_eq!(fields[0].ty.to_string(), "Integer");
    assert_eq!(fields[1].ty, arguments[0]);
    assert_ne!(fields[0].ty, fields[1].ty);
}

#[test]
fn hidden_meanings_follow_actual_runtime_callable_reads() {
    let source = "id = x => x\ninc = x => x + 1\nshow = x => x.show";
    let (module, typed, errors) = super::check(source, &Declarations::new());
    assert_eq!(errors, []);
    let hidden: Vec<_> = module
        .entries
        .iter()
        .filter_map(|entry| {
            let fipe::ast::Entry::Line(id) = entry else {
                return None;
            };
            let fipe::ast::ExprKind::Bind { pattern, .. } =
                module.expr(*id)?.kind
            else {
                return None;
            };
            let span = module.pattern(pattern)?.span;
            Some(typed.hidden[&(span.start, span.end)].len())
        })
        .collect();
    assert_eq!(hidden, [0, 1, 2]);
    let show = source.rfind("show =").unwrap();
    let site = (show, show + "show".len());
    let parameters = &typed.body_parameters[&site];
    assert_eq!(parameters.len(), 2);
    assert_ne!(
        parameters[0], parameters[1],
        "receiver and result are independent type variables"
    );
    assert_eq!(typed.hidden[&site], [0, 1]);
    let access = typed.accesses.values().flatten().find(|access| matches!(&access.selected, fipe::typed::Selected::Member { name, .. } if name == "show")).expect("actual generic member read");
    assert_eq!(&access.head, &parameters[0]);
    assert_eq!(&access.result, &parameters[1]);
    let unit = fipe::check::check(
        &module,
        &Declarations::new(),
        &[],
        fipe::check::Options::default(),
    )
    .expect("same original source fullchecks");
    let program = fipe::check::program(&unit);
    let tables = program.tables.borrow();
    let main = callable_main_namespace(&tables);
    let (definition, value) = tables
        .definitions
        .iter()
        .enumerate()
        .find(|(_, value)| value.namespace == main && value.label == "show")
        .expect("actual show wrapper");
    let [receiver, result] = value.parameters.as_slice() else {
        panic!("two independent lowered binder IDs")
    };
    assert_ne!(receiver, result);
    assert_eq!(
        value.hidden, value.parameters,
        "both actual callable type reads need witnesses"
    );
    let body = &program.bodies
        [program.definitions[definition].expect("show body is emitted")];
    assert_eq!(body.hidden, value.parameters);
    let expected = fipe::hir::Type::Function {
        parameter: Box::new(fipe::hir::Type::Parameter(*receiver)),
        result: Box::new(fipe::hir::Type::Parameter(*result)),
    };
    let mut found = 0;
    for block in &body.blocks {
        if let fipe::mir::Terminator::Call {
            callee:
                fipe::mir::Callee::Dispatch {
                    witness: fipe::mir::Witness::Value(value),
                    ..
                },
            args,
            meanings,
            dest,
            ..
        } = &block.terminator
        {
            assert_eq!(
                args.as_slice(),
                [*value],
                "bound member read supplies only its receiver"
            );
            assert_eq!(
                meanings,
                std::slice::from_ref(&expected),
                "actual dispatch transports the full receiver/result callable"
            );
            assert_eq!(
                body.locals[*dest].ty,
                fipe::hir::Type::Parameter(*result)
            );
            found += 1;
        }
    }
    assert_eq!(
        found, 1,
        "one actual dynamic show read, not an inferred mask-only assertion"
    );
}

#[test]
fn unused_static_constraints_do_not_need_hidden_meanings() {
    let (_, typed, errors) =
        super::check("id: Literal a => a -> a = x => x", &Declarations::new());
    assert_eq!(errors, []);
    assert_eq!(typed.hidden[&(0, 2)], []);
}

#[test]
fn hidden_meanings_follow_references_and_written_body_parameters() {
    let source = "id: Literal a => a -> a = x => x\nuse_id = x => id x\nread_text: Read a => String -> Result<a, ParseError> = s => read s\nget = s => read_text s";
    let (_, typed, errors) = super::check(source, &Declarations::new());
    assert_eq!(errors, []);
    for (name, count) in
        [("id", 0), ("use_id", 0), ("read_text", 1), ("get", 1)]
    {
        let start = source.find(name).unwrap();
        let site = (start, start + name.len());
        assert_eq!(typed.hidden[&site].len(), count, "{name}");
    }
    assert_eq!(
        typed.body_parameters[&(0, 2)],
        [fipe::types::Type::Rigid("a".into())]
    );
}

fn callable_main_namespace(tables: &fipe::hir::Tables) -> usize {
    tables
        .namespaces
        .iter()
        .position(|name| name == "main")
        .unwrap()
}
