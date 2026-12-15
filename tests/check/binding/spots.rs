//! Argument order, flags, pipelines and call binding records.

use super::*;

#[test]
fn flags_collect_and_preserve_supplied_order() {
    let mut declarations = Declarations::new();
    declarations.commands("f: (prefix: String) -> (long: Bool = False) -> (recursive: Bool = False) -> (values: Vec<String>) -> Integer").unwrap();
    for text in [
        "f x a b c",
        "f x [\"a\", \"b\"]",
        "f -lr x a",
        "f -long -recursive x a",
        "f -values [\"a\"] x",
    ] {
        let (_, typed, errors) = check(text, &declarations);
        assert!(errors.is_empty(), "{text}: {errors:?}");
        assert_eq!(typed.bound.get(&(0, text.len())).unwrap().open, []);
    }
    let text = "f x a b c";
    let (_, typed, _) = check(text, &declarations);
    assert_eq!(
        typed.bound[&(0, text.len())]
            .supplies
            .iter()
            .filter(|(slot, value)| *slot == 3
                && matches!(value, Supply::Element(_)))
            .count(),
        3
    );
    for (text, reason) in [
        ("f -lr=True", Reason::NonBoolChaining),
        ("f -lp", Reason::NonBoolChaining),
        (
            "f -ll",
            Reason::DuplicateSupply {
                name: String::from("long"),
            },
        ),
    ] {
        let (_, _, errors) = check(text, &declarations);
        assert!(
            errors.iter().any(|e| e.reason == reason),
            "{text}: {errors:?}"
        );
    }
    let (_, _, errors) = check("f -z", &declarations);
    assert!(errors
        .iter()
        .any(|e| matches!(e.reason, Reason::UnknownSpot { .. })));
}

#[test]
fn declaration_spots_are_unambiguous() {
    for (text, expected) in [
        (
            "f: (x: Integer) -> (x: Integer) -> ()",
            fipe::decl::SpotProblem::Duplicate("x".into()),
        ),
        (
            "f: (long: Bool) -> (links: Bool) -> ()",
            fipe::decl::SpotProblem::AmbiguousFlag('l'),
        ),
        (
            "type A\nimpl A { f: (self: Self) -> Integer -> () }",
            fipe::decl::SpotProblem::SelfNotLast,
        ),
    ] {
        let errors = Declarations::new().commands(text).unwrap_err();
        assert!(errors.iter().any(|e| matches!(&e.reason, fipe::decl::Reason::Spots { problem } if problem == &expected)), "{text}: {errors:?}");
    }
    for text in ["f: Bool -> Bool -> () = long links => ()", "f = x x => x"] {
        let (_, _, errors) = check(text, &Declarations::new());
        assert!(
            errors
                .iter()
                .any(|e| matches!(e.reason, Reason::Spots { .. })),
            "{text}: {errors:?}"
        );
    }
}

#[test]
fn named_values_and_collected_elements_keep_source_order() {
    let mut declarations = Declarations::new();
    declarations
        .commands("f: (prefix: String) -> (values: Vec<String>) -> Integer")
        .unwrap();
    let text = "f a -prefix x b";
    let (module, typed, errors) = check(text, &declarations);
    assert!(errors.is_empty(), "{errors:?}");
    let supplies = &typed.bound[&(0, text.len())].supplies;
    let words: Vec<_> = supplies
        .iter()
        .map(|(_, source)| match source {
            Supply::Expression(id) | Supply::Element(id) => {
                let span = module.expr(*id).unwrap().span;
                &text[span.start..span.end]
            }
            _ => panic!(),
        })
        .collect();
    assert_eq!(words, ["a", "x", "b"]);
}

#[test]
fn outcome_rules_prefer_the_same_family() {
    assert_eq!(ty("Just 1 |: (_ => Just 2)"), "Maybe<Integer>");
    assert_eq!(ty("Just 1 |: (_ => fault \"stop\")"), "Maybe<a>");
    assert_eq!(ty("Just 1 || Just 2"), "Maybe<Integer>");
    assert_eq!(ty("Just 1 || 2"), "Integer");
    assert_eq!(ty("Just 1 |! ()"), "Maybe<Integer>");
    assert_eq!(ty("Just 1 |! Just 2"), "Maybe<Integer>");
    for (text, reason) in [
        ("Just 1 |! (x => x)", Reason::OpenSpot),
        (
            "e: Either<(), Integer> = Right 1\ne || 0",
            Reason::NeedsMaybeOrResult,
        ),
        (
            "e: Either<(), Integer> = Right 1\ne && 0",
            Reason::NeedsMaybeOrResult,
        ),
    ] {
        assert!(check(text, &Declarations::new())
            .2
            .iter()
            .any(|e| e.reason == reason));
    }
}

#[test]
fn prelude_and_host_function_pipes_fill_the_final_spot() {
    let declarations = fixture_host();
    let mut count = 0;
    for namespace in std::iter::once(&declarations.prelude)
        .chain(declarations.commands.iter())
        .chain(&declarations.modules)
    {
        for value in &namespace.values {
            let fipe::decl::Kind::Function { spots, .. } = &value.kind else {
                continue;
            };
            let name =
                if matches!(namespace.name.as_str(), "prelude" | "commands") {
                    value.name.clone()
                } else {
                    format!("{}.{}", namespace.name, value.name)
                };
            let source = match name.as_str() {
                "to" => "probe: Integer -> U8 = input => input | to<U8>".to_string(),
                "try" => "probe: Integer -> Result<U8, LimitError> = input => input | try<U8>".to_string(),
                "read" => "probe: String -> Result<Integer, ParseError> = input => input | read<Integer>".to_string(),
                _ => format!("probe = input => input | {name}"),
            };
            let (_, typed, errors) = check(&source, &declarations);
            assert!(
                errors.iter().all(|e| matches!(
                    e.reason,
                    Reason::Conversion { .. } | Reason::Ambiguous { .. }
                )),
                "{name}: {errors:?}"
            );
            let bound = typed
                .bound
                .values()
                .find(|b| {
                    b.supplies.iter().any(|(_, s)| matches!(s, Supply::Pipe(_)))
                })
                .unwrap();
            assert!(
                bound
                    .supplies
                    .iter()
                    .any(|(slot, s)| *slot + 1 == spots.len()
                        && matches!(s, Supply::Pipe(_))),
                "{name}: {bound:?}"
            );
            count += 1;
        }
    }
    assert!(count > 30, "{count}");
}

#[test]
fn every_example_call_has_a_binding_record() {
    use fipe::{
        infer::infer_partial, lex::lex, parse::parse, resolve::resolve,
    };
    let declarations = fixture_host();
    let files: Vec<_> = std::fs::read_dir("Documentation/examples")
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "fipe"))
        .map(|p| {
            let source = std::fs::read_to_string(&p).unwrap();
            (
                p.file_stem().unwrap().to_str().unwrap().to_string(),
                parse(lex(&source)).unwrap(),
            )
        })
        .collect();
    assert_eq!(files.len(), 7);
    let mut calls = 0;
    for (stem, module) in &files {
        let resolved = resolve(module, &declarations, &files).unwrap();
        let (typed, _) =
            infer_partial(module, &resolved, &declarations, &files);
        for id in call_ids(module) {
            let span = module.expr(id).unwrap().span;
            assert!(
                typed.bound.contains_key(&(span.start, span.end)),
                "{stem}: {span:?}"
            );
            calls += 1;
        }
    }
    assert!(calls > 60, "{calls}");
}

fn call_ids(module: &fipe::ast::Module) -> Vec<fipe::ast::ExprId> {
    use fipe::ast::{
        ArgumentKind, Entry, ExprKind, ImplMember, ItemKind, Member,
    };
    let mut pending = Vec::new();
    for entry in &module.entries {
        match entry {
            Entry::Line(id) => pending.push(*id),
            Entry::Item(item) => match &item.kind {
                ItemKind::Impl { members, .. } => {
                    for member in members {
                        match member {
                            ImplMember::Named { value, .. } => {
                                pending.extend(value);
                            }
                            ImplMember::Constructor { arm, .. } => {
                                pending.push(arm.body);
                            }
                        }
                    }
                }
                ItemKind::Type {
                    members: Some(members),
                    ..
                } => {
                    for member in members {
                        if let Member::Field(field) = member {
                            pending.extend(field.default);
                        }
                    }
                }
                _ => {}
            },
        }
    }
    let mut calls = Vec::new();
    while let Some(id) = pending.pop() {
        match &module.expr(id).unwrap().kind {
            ExprKind::Call {
                callee, arguments, ..
            } => {
                calls.push(id);
                pending.push(*callee);
                for argument in arguments {
                    match &argument.kind {
                        ArgumentKind::Positional(id) => pending.push(*id),
                        ArgumentKind::Flag { value, .. } => {
                            pending.extend(value);
                        }
                    }
                }
            }
            ExprKind::Group(ids)
            | ExprKind::Block(ids)
            | ExprKind::List(ids)
            | ExprKind::Tuple(ids) => pending.extend(ids),
            ExprKind::Binary { left, right, .. }
            | ExprKind::Pipe { left, right, .. } => {
                pending.extend([left, right]);
            }
            ExprKind::Bind { value, .. }
            | ExprKind::Field { value, .. }
            | ExprKind::Not { value, .. } => pending.push(*value),
            ExprKind::With { value, body, .. } => pending.extend([value, body]),
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                pending.extend([condition, then_body]);
                pending.extend(else_body);
            }
            ExprKind::Arms(arms) => {
                for arm in arms {
                    pending.push(arm.body);
                    pending.extend(arm.guard);
                }
            }
            ExprKind::Record { fields, .. } => {
                pending.extend(fields.iter().map(|f| f.value));
            }
            ExprKind::Outcome { payload, .. } => pending.extend(payload),
            _ => {}
        }
    }
    calls
}

#[test]
fn bare_flags_enter_limited_bool_spots() {
    let (_, _, errors) = check(
        "type Off: Bool where !self\ntype R { off: Off }\nR -off",
        &Declarations::new(),
    );
    assert!(
        errors
            .iter()
            .any(|e| matches!(e.reason, Reason::Limit { .. })),
        "{errors:?}"
    );
    assert_eq!(
        ty("type Off: Bool where !self\ntype R { off: Off }\nR -off=False"),
        "R"
    );
}
