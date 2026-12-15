//! Default argument bindings, signature metadata and replay.

#[test]
fn declared_written_labeled_defaults_bind_earlier_spots_at_each_call() {
    use fipe::{
        check, decl::Declarations, embed::Outcome, lex::lex, parse::parse,
        value::Value, vm::Machine,
    };
    let mut declarations = Declarations::new();
    declarations.module("probe", "pub keep: Eq a => (seed: a) -> (copy: a = seed) -> a = seed copy => copy").expect("qualified declaration");
    let module = parse(lex("use probe\n(probe.keep 7, probe.keep \"word\")"))
        .expect("two instantiations");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("labeled defaults");
    let program = check::program(&unit);
    let Outcome::Done(Ok(Value::Tuple(values))) =
        Machine::new(Some(100_000)).run(&program)
    else {
        panic!("written bodies/defaults do not request Host callbacks")
    };
    assert_eq!(values.as_slice(), [Value::Int(7), Value::text("word")]);
}

#[test]
fn declared_signature_metadata_survives_cold_cached_and_same_source_calls() {
    use fipe::{
        check, decl::Declarations, embed::Outcome, lex::lex, parse::parse,
        value::Value, vm::Machine,
    };
    let header = "pub keep: Eq a => (seed: a) -> (copy: a = seed) -> a = x y => y\npub type A { pub n: Integer }\nimpl A { pub route: Integer -> Integer = n => keep n, pub member: (seed: Integer) -> (copy: Integer = seed) -> Integer = x y => y, pub local: Integer -> Integer = n => A.member n }\npub narrow: (seed: U8) -> (copy: U8 = seed) -> U8 = x y => y";
    let mut declarations = Declarations::new();
    declarations
        .module("probe", header)
        .expect("public signature labels differ from body binders");
    for (source, expected) in [
        ("use probe\n(probe.keep 7, probe.keep \"word\", probe.A.route 8, probe.A.local 9, probe.A.member 10, probe.narrow 7)", vec![Value::Int(7), Value::text("word"), Value::Int(8), Value::Int(9), Value::Int(10), Value::Int(7)]),
        ("use probe\n(probe.keep \"word\", probe.keep 7, probe.A.local 9, probe.A.route 8, probe.A.member 10, probe.narrow 7)", vec![Value::text("word"), Value::Int(7), Value::Int(9), Value::Int(8), Value::Int(10), Value::Int(7)]),
    ] {
        let module = parse(lex(source)).expect("main");
        let unit = check::check(&module, &declarations, &[], check::Options::default()).expect("cold/cache/same-source defaults");
        let program = check::program(&unit);
        let Outcome::Done(Ok(Value::Tuple(values))) = Machine::new(Some(100_000)).run(&program) else { panic!("no checking/runtime callbacks for written identities") };
        assert_eq!(values.as_slice(), expected.as_slice());
    }
}

#[test]
fn declared_signature_metadata_keeps_explicit_overrides_and_required_slot_partials(
) {
    use fipe::{
        check, decl::Declarations, embed::Outcome, lex::lex, parse::parse,
        value::Value, vm::Machine,
    };
    let header = "pub keep: Eq a => (seed: a) -> (copy: a = seed) -> a = x y => y\npub combine: Eq a => (seed: a) -> (other: a) -> (copy: a = seed) -> a = x y z => z";
    let mut declarations = Declarations::new();
    declarations
        .module("probe", header)
        .expect("written annotation metadata");
    for source in [
        "use probe\np = probe.combine 7\nq = probe.combine \"word\"\n(probe.keep 7 9, probe.keep \"seed\" \"override\", p 99, q \"ignored\")",
        "use probe\nq = probe.combine \"word\"\np = probe.combine 7\n(probe.keep 7 9, probe.keep \"seed\" \"override\", p 99, q \"ignored\")",
    ] {
        let module = parse(lex(source)).expect("explicit and partial calls");
        let unit = check::check(&module, &declarations, &[], check::Options::default()).expect("checked annotation metadata");
        let program = check::program(&unit);
        let Outcome::Done(Ok(Value::Tuple(values))) = Machine::new(Some(100_000)).run(&program) else { panic!("explicit overrides and stored partial calls finish without Host callbacks") };
        assert_eq!(values.as_slice(), [Value::Int(9), Value::text("override"), Value::Int(7), Value::text("word")]);
    }
}

#[test]
fn default_replay_preserves_independent_host_helper_binders() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{Reason, Value},
        vm::Machine,
    };
    const HOST: &str = "pub get: () -> a\npub helper: () -> a = _ => get ()\npub type W<T> { pub value: T }\nimpl W<a> { op: Self -> a = self => helper () }\npub type R<T> { pub w: W<T>, pub result: T = w.op }\npub after: Integer -> Integer\n";
    const SOURCE: &str = "use host\nmake = w => host.R { w: w }\nr = make (host.W 1)\nhost.after r.result\n";
    let mut declarations = Declarations::new();
    declarations.module("host", HOST).unwrap();
    let module = parse(lex(SOURCE)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let tables = program.tables.borrow();
    let helper = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "helper")
        .expect("canonical raw Host helper definition");
    let maker = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "make")
        .expect("caller maker definition");
    drop(tables);
    let helper =
        &program.bodies[program.definitions[helper].expect("helper body")];
    let maker =
        &program.bodies[program.definitions[maker].expect("maker body")];
    assert_eq!(
        helper.hidden.len(),
        1,
        "Host helper really consumes its result witness"
    );
    assert_eq!(maker.hidden.len(), 1);
    assert_ne!(
        helper.hidden[0], maker.hidden[0],
        "raw Host and caller binders stay distinct"
    );
    for valid in [true, false] {
        let mut machine = Machine::new(Some(100_000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("get request");
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "get"
        );
        assert_eq!(arguments.as_slice(), [Value::Unit]);
        let outcome = machine.reply(
            &program,
            Reply::Value(Ok(if valid {
                Value::Int(7)
            } else {
                Value::text("wrong")
            })),
        );
        if valid {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("after exact healthy result: {outcome:?}");
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "after"
            );
            assert_eq!(arguments.as_slice(), [Value::Int(7)]);
            assert_eq!(
                machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
                Outcome::Done(Ok(Value::Int(7)))
            );
        } else {
            assert!(
                matches!(outcome, Outcome::Done(Err(fipe::vm::Fault { reason: Reason::Host(ref message), .. })) if message.contains("Integer")),
                "specific Integer reply refusal before after: {outcome:?}"
            );
        }
    }
}

#[test]
fn constructor_arm_default_parameters_own_their_nested_bindings() {
    use fipe::{
        ast, check, decl::Declarations, embed::Outcome, lex::lex, parse::parse,
        value::Value, vm::Machine,
    };
    let source = "type R<T> { value: T }\nimpl R<a> {\nseed (copy = { id = x => x\nid seed }) => Self { value: copy }\n}\n((R 7).value, (R \"word\").value)\n";
    let module = parse(lex(source))
        .expect("constructor arm with a nested default lambda");
    let arm = module
        .entries
        .iter()
        .find_map(|entry| match entry {
            ast::Entry::Item(item) => match &item.kind {
                ast::ItemKind::Impl { members, .. } => {
                    members.iter().find_map(|member| match member {
                        ast::ImplMember::Constructor { arm, .. } => Some(arm),
                        ast::ImplMember::Named { .. } => None,
                    })
                }
                _ => None,
            },
            ast::Entry::Line(_) => None,
        })
        .expect("actual constructor-only arm, not a named method lambda");
    assert_eq!(arm.patterns.len(), 2);
    assert!(
        !matches!(
            &module.expr(arm.body).expect("constructor body").kind,
            ast::ExprKind::Arms(_)
        ),
        "the constructor arm itself has no expression wrapper"
    );
    let ast::PatternKind::Default { name, value } = &module
        .pattern(arm.patterns[1])
        .expect("default parameter")
        .kind
    else {
        panic!("actual default parameter pattern")
    };
    assert_eq!(name.segments, ["copy"]);
    let ast::ExprKind::Block(parts) =
        &module.expr(*value).expect("nested expression").kind
    else {
        panic!("default expression owns local bindings")
    };
    let ast::ExprKind::Bind { pattern, value, .. } =
        &module.expr(parts[0]).expect("nested binding").kind
    else {
        panic!("nested id binding")
    };
    assert!(
        matches!(&module.pattern(*pattern).expect("nested binder").kind, ast::PatternKind::Name(name) if name.segments == ["id"])
    );
    let ast::ExprKind::Arms(nested) =
        &module.expr(*value).expect("nested expression").kind
    else {
        panic!("nested lambda arm")
    };
    assert!(
        matches!(&module.pattern(nested[0].patterns[0]).expect("nested lambda parameter").kind, ast::PatternKind::Name(name) if name.segments == ["x"])
    );
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .expect("constructor/default binder ownership");
    let program = check::program(&unit);
    let outcome = Machine::new(Some(100_000)).run(&program);
    assert!(
        matches!(outcome, Outcome::Done(Ok(Value::Tuple(ref values))) if values.as_slice() == [Value::Int(7), Value::text("word")]),
        "{outcome:?}"
    );
}

fn raw_file_formal_sites(
    library: &fipe::ast::Module,
) -> (fipe::token::Span, fipe::token::Span) {
    use fipe::ast;
    let g = library
        .entries
        .iter()
        .find_map(|entry| match entry {
            ast::Entry::Item(item) => match &item.kind {
                ast::ItemKind::Impl { members, .. } => {
                    members.iter().find_map(|member| match member {
                        ast::ImplMember::Named {
                            name,
                            value: Some(value),
                            ..
                        } if name.segments == ["g"] => Some(*value),
                        _ => None,
                    })
                }
                _ => None,
            },
            ast::Entry::Line(_) => None,
        })
        .expect("raw g body");
    let ast::ExprKind::Arms(arms) =
        &library.expr(g).expect("raw g expression").kind
    else {
        panic!("raw g callable")
    };
    let seed_site = library
        .pattern(arms[0].patterns[0])
        .expect("raw seed parameter")
        .span;
    let ast::PatternKind::Default {
        value: seed_read, ..
    } = &library
        .pattern(arms[0].patterns[1])
        .expect("raw copy parameter")
        .kind
    else {
        panic!("copy defaults from the earlier actual seed")
    };
    let seed_read_site =
        library.expr(*seed_read).expect("default seed read").span;
    (seed_site, seed_read_site)
}

#[test]
fn raw_file_formal_aliases_reuse_owned_slots_and_keep_replay_arguments() {
    use fipe::{
        check, decl::Declarations, embed::Outcome, hir, lex::lex, parse::parse,
        value::Value, vm::Machine,
    };
    // Keep the original nested File fixture byte-for-byte; this is a companion identity oracle.
    let file = "pub type A<T> { pub value: T }\nimpl A<T> { pub f: A<T> -> A<T> -> T = seed (value = (A.g seed)) => value.value, g: A<T> -> A<T> -> A<T> = seed (copy = seed) => copy }";
    let library = parse(lex(file)).expect("original nested File source");
    let (seed_site, seed_read_site) = raw_file_formal_sites(&library);
    let files = vec![("one".into(), library)];
    for source in [
        "use one\n(one.A.f (one.A 7), one.A.f (one.A \"word\"))",
        "use one\n(one.A.f (one.A \"word\"), one.A.f (one.A 7))",
    ] {
        let module = parse(lex(source)).expect("original main");
        let unit = check::check(
            &module,
            &Declarations::new(),
            &files,
            check::Options::default(),
        )
        .expect("nested defaults");
        let tables = unit.tables();
        let namespace = tables
            .namespaces
            .iter()
            .position(|name| name == "one")
            .unwrap();
        let definition = tables
            .definitions
            .iter()
            .find(|definition| {
                definition.namespace == namespace && definition.label == "g"
            })
            .expect("canonical raw g definition");
        let mut node = definition.body;
        while let hir::Kind::Block(parts) = &tables.nodes[node].kind {
            let [part] = parts.as_slice() else {
                panic!("single raw g body")
            };
            node = *part;
        }
        let hir::Kind::Function { arms, .. } = &tables.nodes[node].kind else {
            panic!("raw g function")
        };
        let hir::PatternKind::Slot(seed_slot) = arms[0].patterns[0].kind else {
            panic!("actual first formal slot")
        };
        assert_eq!(tables.slots[seed_slot].name, Some((namespace, seed_site)));
        assert_eq!(tables.slots.iter().filter(|slot| slot.name == Some((namespace, seed_site))).count(), 1, "auxiliary snapshots cannot allocate/publish a duplicate raw formal");
        assert!(
            matches!(&tables.slots[seed_slot].ty, hir::Type::Meaning { arguments, .. } if arguments == &definition.parameters.iter().copied().map(hir::Type::Parameter).collect::<Vec<_>>())
        );
        let mut replay_reads = 0;
        for node in &tables.nodes {
            if node.namespace != namespace || node.span != seed_read_site {
                continue;
            }
            if let hir::Kind::Local { slot, .. }
            | hir::Kind::Capture { slot, .. } = &node.kind
            {
                assert_eq!(tables.slots[*slot].ty, node.ty, "default seed reads use the correctly typed supplied earlier-call slot");
                if *slot != seed_slot {
                    assert!(tables.nodes.iter().any(|call| matches!(&call.kind, hir::Kind::Call { slots, .. } if slots.first() == Some(slot))), "replay override is the actual first earlier-call argument slot");
                }
                replay_reads += 1;
            }
        }
        assert!(
            replay_reads > 0,
            "observe actual seed reads in replayed copy defaults"
        );
        drop(tables);
        let program = check::program(&unit);
        let outcome = Machine::new(Some(100_000)).run(&program);
        let expected = if source.contains("f (one.A 7),") {
            vec![Value::Int(7), Value::text("word")]
        } else {
            vec![Value::text("word"), Value::Int(7)]
        };
        assert!(
            matches!(outcome, Outcome::Done(Ok(Value::Tuple(ref values))) if values.as_slice() == expected),
            "{outcome:?}"
        );
    }
}
