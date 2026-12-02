//! Source contracts are captured metadata, never an execution permission.
mod common;

use common::host::header as host;
use fipe::{
    admission::{Requirements, SourceContract},
    ast::ExprKind,
    check, compile,
    decl::Declarations,
    embed::Outcome,
    lex::lex,
    parse::parse,
    resolve::Origin,
    session::Session,
    types::{Type, Var},
};

fn program(declarations: &Declarations, text: &str) -> fipe::mir::Program {
    let module = parse(lex(text)).unwrap();
    let unit =
        check::check(&module, declarations, &[], check::Options::default())
            .unwrap_or_else(|errors| panic!("{text}: {errors:?}"));
    compile::compile(&unit)
}
fn capture(program: &fipe::mir::Program) -> &Requirements {
    (program
        .host_contracts
        .as_deref()
        .expect("checked producer snapshot") as &dyn core::any::Any)
        .downcast_ref::<Requirements>()
        .unwrap()
}
fn source<'a>(
    requirements: &'a Requirements,
    name: &str,
) -> &'a SourceContract {
    let sources: Vec<_> = requirements
        .sources()
        .iter()
        .filter(|source| source.member.name == name)
        .collect();
    assert_eq!(
        sources.len(),
        1,
        "one original {name}; captured {:?}",
        requirements
            .sources()
            .iter()
            .map(|source| &source.member.name)
            .collect::<Vec<_>>()
    );
    sources[0]
}

#[test]
fn generic_source_scheme_is_not_the_first_instantiation() {
    let declarations = host("pub echo: a -> a");
    for text in [
        "(host.echo 1, host.echo \"s\")",
        "(host.echo \"s\", host.echo 1)",
    ] {
        let program = program(&declarations, text);
        let requirements = capture(&program);
        let original = source(requirements, "echo");
        assert_eq!(original.scheme.variables, [Var(0)]);
        assert_eq!(
            original.scheme.ty,
            Type::function(Type::Var(Var(0)), Type::Var(Var(0)))
        );
        let calls: Vec<_> = requirements
            .uses()
            .iter()
            .filter(|usage| {
                requirements.sources()[usage.source].member.name == "echo"
            })
            .collect();
        assert!(calls
            .iter()
            .any(|usage| format!("{:?}", usage.callable).contains("Integer")));
        assert!(calls
            .iter()
            .any(|usage| format!("{:?}", usage.callable).contains("String")));
        assert!(!requirements.body_uses(program.main).unwrap().is_empty());
    }
    let extra = host("## Earlier unrelated API.\npub unused: Bool\n## Moved comment.\npub echo: b -> b");
    let a = program(&declarations, "host.echo 1");
    let b = program(&extra, "host.echo 1");
    assert_eq!(
        source(capture(&a), "echo").scheme,
        source(capture(&b), "echo").scheme
    );
    assert!(capture(&b)
        .sources()
        .iter()
        .all(|contract| contract.member.name != "unused"));
}

#[test]
fn symbolic_resource_owner_and_actual_receivers_stay_separate() {
    let declarations = host("pub type Probe where self.inspect: Integer\npub type resource Rd<T>\npub open_i: Rd<Integer>\npub open_s: Rd<String>\nimpl Rd<a>: Probe { inspect: (self: Self) -> Integer }");
    let program =
        program(&declarations, "host.open_i.inspect + host.open_s.inspect");
    let requirements = capture(&program);
    let original = source(requirements, "inspect");
    assert!(
        matches!(&original.member.owner, Some(Type::Named { arguments, .. }) if arguments == &[Type::Var(Var(0))])
    );
    assert!(original.member.claim.is_some());
    assert!(original.named.iter().any(|named| named.shape.resource));
    let uses: Vec<_> = requirements
        .uses()
        .iter()
        .filter(|usage| {
            requirements.sources()[usage.source].member.name == "inspect"
        })
        .collect();
    assert!(uses
        .iter()
        .any(|usage| format!("{:?}", usage.receiver).contains("Integer")));
    assert!(uses
        .iter()
        .any(|usage| format!("{:?}", usage.receiver).contains("String")));
}

fn predicate_fragment(bound: usize) -> String {
    let declarations = host(&format!("pub type Small: Integer where self < {bound}\npub type Box {{ pub n: Small, pub extra: Integer = 2 }}\npub consume: Box -> Integer"));
    let program = program(&declarations, "host.consume");
    let original = source(capture(&program), "consume");
    let small = original.named.iter().find(|named| matches!(&named.shape.ty, Type::Named { name, .. } if name.name == "Small")).expect("transitive named holding");
    let predicate = &small.predicates[0];
    let ExprKind::Binary { right, .. } =
        &predicate.module.expr(predicate.value).unwrap().kind
    else {
        panic!("actual predicate fragment")
    };
    let value = format!("{:?}", predicate.module.expr(*right).unwrap().kind);
    let boxed = original.named.iter().find(|named| matches!(&named.shape.ty, Type::Named { name, .. } if name.name == "Box")).unwrap();
    assert!(matches!(
        boxed.shape.constructors[0].fields[0].ty,
        Type::Limited { .. }
    ));
    let Some(fipe::typed::DefaultValue::Declared { value: default, .. }) =
        &boxed.shape.constructors[0].fields[1].default
    else {
        panic!("original field default")
    };
    assert!(boxed.module.expr(*default).is_some());
    value
}
#[test]
fn named_predicates_and_defaults_keep_original_source_arenas() {
    assert_ne!(predicate_fragment(10), predicate_fragment(11));
}

#[test]
fn successful_dynamic_rows_keep_their_source_contract() {
    let declarations = host("pub type Probe where self.inspect: Integer\npub type resource Rd<T>\npub open: Rd<Integer>\nimpl Rd<a>: Probe { inspect: (self: Self) -> Integer }");
    let program = program(
        &declarations,
        "g: host.Probe -> Integer = x => x.inspect\ng host.open",
    );
    let requirements = capture(&program);
    assert!(requirements.rows().iter().any(|row| requirements.sources()
        [requirements.uses()[row.usage].source]
        .member
        .name
        == "inspect"));
    let original = source(requirements, "inspect");
    assert!(
        matches!(&original.member.owner, Some(Type::Named { arguments, .. }) if arguments == &[Type::Var(Var(0))])
    );
    assert!((0..program.bodies.len()).any(|body| requirements
        .body_operations(body)
        .unwrap()
        .iter()
        .any(|operation| matches!(
            operation.operation,
            fipe::admission::Operation::DynamicRow { .. }
        ))));
    for adapter in &program.receiver_adapters {
        let dispatch = adapter.member;
        if let Some(row) = requirements
            .rows()
            .iter()
            .find(|row| row.dispatch == dispatch && row.row == adapter.row)
        {
            assert!(requirements
                .body_uses(adapter.body)
                .unwrap()
                .contains(&row.usage));
            assert!(requirements.body_operations(adapter.body).unwrap().iter().any(|operation| matches!(operation.operation, fipe::admission::Operation::ReceiverAdapter { dispatch, row } if dispatch == adapter.member && row == adapter.row)));
        }
    }
}

#[test]
fn aliases_keep_original_provider_identity_and_snapshots_are_immutable() {
    let declarations = host("pub echo: a -> a");
    let program = program(&declarations, "use host.echo as renamed\nrenamed 1");
    let snapshot = format!("{:?}", capture(&program));
    assert_eq!(
        source(capture(&program), "echo").member.origin,
        Origin::Host("host".into())
    );
    program
        .tables
        .borrow_mut()
        .namespaces
        .push("unrelated".into());
    program.tables.borrow_mut().declarations[0].label =
        "changed display".into();
    assert_eq!(snapshot, format!("{:?}", capture(&program)));
}

#[test]
fn refused_queries_and_withdrawal_do_not_capture_old_unused_rows() {
    let declarations = host("pub echo: a -> a");
    let mut session = Session::new(declarations);
    let Outcome::Done(first) = session.line("host.echo 1") else {
        panic!("no source IO")
    };
    let first_program = compile::compile(first.unit.as_ref().unwrap());
    let first_snapshot = format!("{:?}", capture(&first_program));
    let Outcome::Done(refused) = session.query("host.echo 2 + unknown") else {
        panic!("no source IO")
    };
    assert!(!refused.diagnostics.is_empty());
    assert_eq!(first_snapshot, format!("{:?}", capture(&first_program)));
    let _withdrawn = session.withdraw(first.accepted.unwrap()).unwrap();
    let Outcome::Done(literal) = session.line("42") else {
        panic!("no source IO")
    };
    let pure = compile::compile(literal.unit.as_ref().unwrap());
    assert!(
        capture(&pure).sources().is_empty(),
        "old shared tables are not current requirements"
    );
}

#[test]
fn session_forks_and_machine_body_merge_keep_owned_capture() {
    let declarations = host("pub echo: a -> a\npub other: Integer -> Integer");
    let mut session = Session::new(declarations);
    let Outcome::Done(first) = session.line("f = host.echo") else {
        panic!("no source IO")
    };
    let first = compile::compile(first.unit.as_ref().unwrap());
    let mut machine = fipe::vm::Machine::new(None);
    assert!(matches!(machine.run(&first), Outcome::Done(Ok(_))));
    let kept = format!("{:?}", capture(machine.program().unwrap()));
    let mut fork = session.clone();
    let Outcome::Done(forked) = fork.line("host.other") else {
        panic!("no source IO")
    };
    let forked = compile::compile(forked.unit.as_ref().unwrap());
    assert!(capture(&forked)
        .sources()
        .iter()
        .any(|source| source.member.name == "other"));
    assert_eq!(kept, format!("{:?}", capture(machine.program().unwrap())));
    let Outcome::Done(next) = session.line("f") else {
        panic!("no source IO")
    };
    let next = compile::compile(next.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&next), Outcome::Done(Ok(_))));
    let merged = machine.program().unwrap();
    let requirements = capture(merged);
    assert!(requirements
        .sources()
        .iter()
        .any(|source| source.member.name == "echo"));
    assert!(!requirements
        .sources()
        .iter()
        .any(|source| source.member.name == "other"));
    for body in 0..merged.bodies.len() {
        for usage in requirements.body_uses(body).unwrap() {
            assert!(*usage < requirements.uses().len());
        }
    }
}

#[test]
fn queued_written_defaults_keep_checked_code_dependencies() {
    let declarations = host("pub type R<T> { pub items: Vec<T>, checked: Integer = (helper items) }\nhelper: Vec<a> -> Integer = xs => 0\nimpl R<T> { build: Vec<T> -> Self = xs => R { items: xs } }\npub read: R<a> -> Integer");
    let program = program(&declarations, "use host\nmake = xs => host.R.build xs\n(host.read (make [1]), host.read (make [\"s\"]))");
    let requirements = capture(&program);
    assert!(!requirements.checked_expressions().is_empty());
    let build = source(requirements, "build");
    assert!(!build.member.provider);
    assert_eq!(build.scheme.variables, [Var(0)]);
    let module = &build.body.as_ref().unwrap().module;
    let helper_site = module
        .entries
        .iter()
        .find_map(|entry| {
            let fipe::ast::Entry::Line(value) = entry else {
                return None;
            };
            let ExprKind::Bind { pattern, .. } = &module.expr(*value)?.kind
            else {
                return None;
            };
            let fipe::ast::PatternKind::Name(name) =
                &module.pattern(*pattern)?.kind
            else {
                return None;
            };
            (name.segments == ["helper"]).then_some(name.span)
        })
        .expect("original helper body remains in source owner");
    assert!(requirements.checked_expressions().iter().any(|expression| expression.typed.selected.values().any(|selected| matches!(selected, fipe::typed::Selected::Value { site, .. } if *site == helper_site))));
}

#[test]
fn dynamic_eq_show_and_default_rows_retain_generic_owners() {
    let declarations = host("pub type resource Rd<T>\npub first: Rd<()>\npub second: Rd<()>\nimpl Rd<a>: Eq { eq: Self -> (self: Self) -> Bool }\nimpl Rd<a>: Show { show: (self: Self) -> String }\nimpl Rd<a>: Default { default: Self }");
    for (text, name) in [
        ("x: Eq = host.first\ny: Eq = host.second\nx == y", "eq"),
        ("x = host.first\nshow [x]", "show"),
        ("type Wrap<T> { value: host.Rd<T> }\nx: Wrap<Integer> = Wrap\nx.value", "default"),
    ] {
        let program = program(&declarations, text);
        let requirements = capture(&program);
        let original = source(requirements, name);
        if name == "show" {
            assert!((0..program.bodies.len()).any(|body| requirements.body_operations(body).unwrap().iter().any(|operation| matches!(operation.operation, fipe::admission::Operation::WalkedRow { .. }))));
        }
        if name == "default" {
            assert!(requirements.uses().iter().any(|usage| matches!(usage.site, fipe::admission::UseSite::Default(..))));
        }
        assert!(matches!(&original.member.owner, Some(Type::Named { arguments, .. }) if arguments == &[Type::Var(Var(0))]));
        assert!(requirements.uses().iter().any(|usage| requirements.sources()[usage.source].member.name == name));
    }
}

#[test]
fn rejected_conversion_overloads_leave_only_selected_contracts() {
    let declarations = host("pub type resource P\nimpl P: From<Integer> { from: Integer -> Self }\nimpl P: From<String> { from: String -> Self }");
    let program = program(&declarations, "1 | to<host.P>");
    let requirements = capture(&program);
    let original = source(requirements, "from");
    assert!(format!("{:?}", original.scheme.ty).contains("Integer"));
    assert!(!format!("{:?}", original.scheme.ty).contains("String"));
    assert!(requirements
        .uses()
        .iter()
        .filter(
            |usage| requirements.sources()[usage.source].member.name == "from"
        )
        .all(|usage| !format!("{:?}", usage.callable).contains("String")));
}

#[test]
fn withdrawn_dynamic_rows_do_not_become_pure_program_requirements() {
    let declarations = host("pub type resource Rd<T>\npub first: Rd<()>\nimpl Rd<a>: Show { show: (self: Self) -> String }");
    let mut session = Session::new(declarations);
    let Outcome::Done(first) = session.line("x = host.first\nshow [x]") else {
        panic!("no source IO")
    };
    let first_program = compile::compile(first.unit.as_ref().unwrap());
    assert!(capture(&first_program)
        .sources()
        .iter()
        .any(|source| source.member.name == "show"));
    session.withdraw(first.accepted.unwrap()).unwrap();
    let Outcome::Done(pure) = session.line("42") else {
        panic!("no source IO")
    };
    let pure = compile::compile(pure.unit.as_ref().unwrap());
    assert!(capture(&pure).sources().is_empty());
    assert!(capture(&pure).rows().is_empty());
}

#[test]
fn provider_calls_are_associated_with_the_actual_compiled_body() {
    let declarations =
        host("pub left: Integer -> Integer\npub right: Integer -> Integer");
    let program = program(&declarations, "(host.left, host.right)");
    let requirements = capture(&program);
    let tables = program.tables.borrow();
    let mut calls = 0;
    for (index, body) in program.bodies.iter().enumerate() {
        for block in &body.blocks {
            if let fipe::mir::Terminator::Call {
                callee: fipe::mir::Callee::Host(declaration),
                ..
            } = &block.terminator
            {
                calls += 1;
                let name = &tables.declarations[*declaration].label;
                let members: Vec<_> = requirements
                    .body_uses(index)
                    .unwrap()
                    .iter()
                    .map(|usage| {
                        &requirements.sources()
                            [requirements.uses()[*usage].source]
                            .member
                            .name
                    })
                    .collect();
                assert!(
                    members.contains(&name),
                    "{name} belongs to body {index}: {members:?}"
                );
                assert!(
                    members.iter().all(|member| *member == name),
                    "unrelated body requirements: {members:?}"
                );
            }
        }
    }
    assert_eq!(calls, 2);
}

#[test]
fn concrete_row_context_keeps_receiver_and_bindings() {
    let declarations = host("pub type Probe where self.inspect: Integer\npub type resource Rd<T>\npub first: Rd<Integer>\nimpl Rd<a>: Probe { inspect: (self: Self) -> Integer }");
    let module = parse(lex(
        "g: host.Probe -> Integer = x => x.inspect\ng host.first",
    ))
    .unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let initial = compile::compile(&unit);
    // Specialize a checked IR fixture to exercise the compiler's concrete row path.
    {
        let mut tables = initial.tables.borrow_mut();
        let rd = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Rd")
            .unwrap();
        let integer = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Integer")
            .unwrap();
        let receivers: Vec<_> = tables
            .nodes
            .iter()
            .filter_map(|node| match node.kind {
                fipe::hir::Kind::Dispatch {
                    member,
                    receiver: fipe::hir::Receiver::Value(value),
                } if tables.dispatch[member].label == "inspect" => Some(value),
                _ => None,
            })
            .collect();
        assert!(!receivers.is_empty());
        for receiver in receivers {
            tables.nodes[receiver].ty = fipe::hir::Type::Meaning {
                index: rd,
                arguments: vec![fipe::hir::Type::Meaning {
                    index: integer,
                    arguments: vec![],
                }],
            };
        }
    }
    let program = compile::compile(&unit);
    let requirements = capture(&program);
    let rows: Vec<_> = (0..program.bodies.len())
        .flat_map(|body| requirements.body_operations(body).unwrap())
        .filter_map(|operation| match &operation.operation {
            fipe::admission::Operation::SelectedRow {
                receiver,
                bindings,
                ..
            } => Some((receiver, bindings)),
            _ => None,
        })
        .collect();
    assert!(!rows.is_empty(), "concrete provider equality selects a row");
    assert!(rows.iter().all(|(receiver, _)| matches!(
        receiver,
        fipe::hir::Type::Meaning { .. }
    )));
    assert!(rows.iter().any(|(_, bindings)| !bindings.is_empty()));
}

#[test]
#[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn withdrawal_prunes_row_contexts_before_slots_are_reused() {
    use fipe::admission::Operation;
    let declarations = host("pub echo: a -> a\npub type resource Rd<T>\npub first: Rd<()>\nimpl Rd<a>: Show { show: (self: Self) -> String }\npub type resource Other<T>\npub second: Other<()>\nimpl Other<a>: Show { show: (self: Self) -> String }");
    let mut session = Session::new(declarations);
    let mut machine = fipe::vm::Machine::new(None);
    let Outcome::Done(prefix) = session.line("kept = x => host.echo x") else {
        panic!()
    };
    let prefix = compile::compile(prefix.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&prefix), Outcome::Done(Ok(_))));
    let Outcome::Done(line) = session.line("x = host.first\nshow [x]") else {
        panic!()
    };
    let failed = compile::compile(line.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&failed), Outcome::Request(_)));
    assert!(matches!(
        machine.reply(
            &failed,
            fipe::embed::Reply::Value(Err("provider refusal".into()))
        ),
        Outcome::Done(Err(_))
    ));
    let before = machine
        .program()
        .unwrap()
        .host_contracts
        .as_ref()
        .unwrap()
        .clone();
    let before = (&*before as &dyn core::any::Any)
        .downcast_ref::<Requirements>()
        .unwrap();
    let old_bodies = machine.program().unwrap().bodies.len();
    assert!(!before.rows().is_empty());
    let withdrawn = session.withdraw(line.accepted.unwrap()).unwrap();
    machine.withdraw(&withdrawn);
    let row_context = |op: &Operation| {
        matches!(
            op,
            Operation::SelectedRow { .. }
                | Operation::DynamicRow { .. }
                | Operation::WalkedRow { .. }
                | Operation::ReceiverAdapter { .. }
        )
    };
    let after = capture(machine.program().unwrap());
    assert!(after.rows().is_empty());
    assert!(
        !before.rows().is_empty(),
        "issued snapshot remains immutable"
    );
    for body in 0..old_bodies {
        let expected: Vec<_> = before
            .body_operations(body)
            .unwrap()
            .iter()
            .filter(|op| !row_context(&op.operation))
            .cloned()
            .collect();
        assert_eq!(after.body_operations(body).unwrap(), expected);
        for usage in after.body_uses(body).unwrap() {
            assert!(expected.iter().any(|op| op.usage == *usage));
        }
    }
    let Outcome::Done(line) = session.line("42") else {
        panic!()
    };
    let pure = compile::compile(line.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&pure), Outcome::Done(Ok(_))));
    assert!(capture(machine.program().unwrap()).rows().is_empty());
    let Outcome::Done(line) = session.line("y = host.second\nshow [y]") else {
        panic!()
    };
    let reused = compile::compile(line.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&reused), Outcome::Request(_)));
    assert!(matches!(
        machine.reply(
            &reused,
            fipe::embed::Reply::Value(Err("second refusal".into()))
        ),
        Outcome::Done(Err(_))
    ));
    let joined = machine.program().unwrap();
    let requirements = capture(joined);
    assert!(!requirements.rows().is_empty());
    for body in 0..old_bodies {
        assert!(requirements
            .body_operations(body)
            .unwrap()
            .iter()
            .all(|op| !row_context(&op.operation)));
    }
    for row in requirements.rows() {
        assert!(joined
            .tables
            .borrow()
            .dispatch
            .get(row.dispatch)
            .and_then(|d| d.rows.get(row.row))
            .is_some());
        let source =
            &requirements.sources()[requirements.uses()[row.usage].source];
        assert!(
            !matches!(&source.member.owner, Some(Type::Named { name, .. }) if name.name == "Rd")
        );
    }
    assert!(
        requirements
            .sources()
            .iter()
            .any(|s| s.member.name == "echo"),
        "retained prefix provenance"
    );
}

#[test]
fn written_annotation_retains_constraints_labels_and_parsed_defaults() {
    let declarations = host("pub keep: Eq a => (seed: a) -> (copy: a = seed) -> a = seed copy => copy\npub unused: (value: Integer = missing) -> Integer = value => value");
    for text in [
        "host.keep 7",
        "use host.keep as alias\nalias 7",
        "(host.keep 7, host.keep \"s\")",
    ] {
        let program = program(&declarations, text);
        let original = source(capture(&program), "keep");
        assert!(!original.member.provider);
        assert_eq!(original.scheme.variables, [Var(0)]);
        assert!(!original.scheme.obligations.is_empty());
        assert_eq!(
            original.places[0].place,
            fipe::typed::Place::Parameter(Some("seed".into()))
        );
        assert_eq!(
            original.places[1].place,
            fipe::typed::Place::Parameter(Some("copy".into()))
        );
        let default = original.places[1].default.as_ref().unwrap();
        assert!(
            matches!(&default.module.expr(default.value).unwrap().kind, ExprKind::Name(name) if name.segments == ["seed"])
        );
        assert!(original.body.is_some());
    }
}

#[test]
fn written_members_keep_symbolic_owner_claim_receiver_and_default() {
    let declarations = host("pub type Cell<T>: Show { pub value: T }\nimpl Cell<a>: Show { show: (self: Self) -> String = self => \"cell\" }\nimpl Cell<a> { pub pick: (self: Self) -> (copy: a = self.value) -> a = self copy => copy, pub via: (self: Self) -> a = self => self.pick }\npub get: Cell<a> -> a = x => x.via");
    for text in [
        "(host.Cell 7).pick",
        "host.get (host.Cell 7)",
        "(host.Cell \"s\").pick",
        "show [host.Cell 7]",
    ] {
        let program = program(&declarations, text);
        let requirements = capture(&program);
        let name = if text.starts_with("show") {
            "show"
        } else {
            "pick"
        };
        let originals: Vec<_> =
            requirements
                .sources()
                .iter()
                .map(|s| &**s)
                .chain(requirements.checked_expressions().iter().flat_map(
                    |e| e.typed.host_uses.values().map(|u| &*u.source),
                ))
                .filter(|s| s.member.name == name)
                .collect();
        assert!(
            !originals.is_empty(),
            "{name}: checked same-owner path retained"
        );
        for original in originals {
            assert!(!original.member.provider);
            assert!(
                matches!(&original.member.owner, Some(Type::Named { name, arguments }) if name.name == "Cell" && name.origin == Origin::Host("host".into()) && arguments == &[Type::Var(Var(0))])
            );
            assert_eq!(original.self_spot, Some(0));
            assert_eq!(
                original.places[0].place,
                fipe::typed::Place::Parameter(Some("self".into()))
            );
            if name == "show" {
                assert!(original.member.claim.is_some());
            } else {
                assert!(original.member.claim.is_none());
                assert_eq!(original.places[1].ty, Type::Var(Var(0)));
                assert!(original.places[1].default.is_some());
            }
        }
    }
}

#[test]
fn annotation_only_named_constraint_and_unused_default_survive_written_capture()
{
    let declarations = host("pub type Mark where self.mark: Integer\npub type V { pub mark: Integer }\npub keep: Mark a => (seed: a) -> (copy: a = seed) -> a = seed copy => copy\npub unused: (value: Integer = missing) -> Integer = value => value\npub call: V -> V = x => keep x");
    let program = program(
        &declarations,
        "(host.keep (host.V 1), host.call (host.V 2), host.unused 4)",
    );
    let requirements = capture(&program);
    let original = source(requirements, "keep");
    assert!(!original.scheme.obligations.is_empty());
    assert!(original.named.iter().any(|n| matches!(&n.shape.ty, Type::Named { name, .. } if name.name == "Mark") && !n.members.is_empty()));
    let unused = source(requirements, "unused");
    let default = unused.places[0].default.as_ref().unwrap();
    assert!(
        matches!(&default.module.expr(default.value).unwrap().kind, ExprKind::Name(name) if name.segments == ["missing"])
    );
    assert!(
        requirements.checked_expressions().iter().any(|e| e
            .typed
            .host_uses
            .values()
            .any(|u| u.source.member.name == "keep"
                && !u.source.scheme.obligations.is_empty()
                && u.source.places[1].default.is_some())),
        "same-owner original annotation"
    );
}

#[test]
fn withdrawal_preserves_live_prefix_row_contexts() {
    let declarations = host("pub type resource Rd<T>\npub first: Rd<()>\nimpl Rd<a>: Show { show: (self: Self) -> String }\npub second: Integer");
    let mut session = Session::new(declarations);
    let mut machine = fipe::vm::Machine::new(None);
    let Outcome::Done(line) = session.line("kept = _ => show [host.first]")
    else {
        panic!()
    };
    let prefix = compile::compile(line.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&prefix), Outcome::Done(Ok(_))));
    let before = machine
        .program()
        .unwrap()
        .host_contracts
        .as_ref()
        .unwrap()
        .clone();
    let before = (&*before as &dyn core::any::Any)
        .downcast_ref::<Requirements>()
        .unwrap();
    assert!(!before.rows().is_empty());
    let prefix_bodies = machine.program().unwrap().bodies.len();
    let Outcome::Done(line) = session.line("host.second") else {
        panic!()
    };
    let failed = compile::compile(line.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&failed), Outcome::Request(_)));
    assert!(matches!(
        machine
            .reply(&failed, fipe::embed::Reply::Value(Err("refusal".into()))),
        Outcome::Done(Err(_))
    ));
    let withdrawn = session.withdraw(line.accepted.unwrap()).unwrap();
    machine.withdraw(&withdrawn);
    let after = capture(machine.program().unwrap());
    assert_eq!(before.rows(), after.rows());
    for body in 0..prefix_bodies {
        assert_eq!(before.body_operations(body), after.body_operations(body));
        assert_eq!(before.body_uses(body), after.body_uses(body));
    }
}

#[test]
fn written_returned_function_keeps_raw_head_boundary() {
    let declarations = host(
        "pub factory: (seed: a) -> (copy: a) -> a = seed => { copy => copy }",
    );
    let program = program(&declarations, "host.factory 7");
    let original = source(capture(&program), "factory");
    assert_eq!(original.places.len(), 1);
    assert_eq!(
        original.places[0].place,
        fipe::typed::Place::Parameter(Some("seed".into()))
    );
    assert_eq!(
        original.scheme.ty,
        Type::function(
            Type::Var(Var(0)),
            Type::function(Type::Var(Var(0)), Type::Var(Var(0)))
        )
    );
}

#[test]
fn unannotated_written_member_shares_inferred_owner_binders() {
    let declarations = host("pub type Cell<T> { pub value: T }\nimpl Cell<a> { pub raw = self => self.value }");
    let program = program(&declarations, "(host.Cell 7).raw");
    let original = source(capture(&program), "raw");
    assert_eq!(original.scheme.variables, [Var(0)]);
    let owner = original.member.owner.as_ref().unwrap();
    assert!(
        matches!(owner, Type::Named { arguments, .. } if arguments == &[Type::Var(Var(0))])
    );
    assert_eq!(
        original.scheme.ty,
        Type::function(owner.clone(), Type::Var(Var(0)))
    );
    assert_eq!(original.places.len(), 1);
    assert_eq!(&original.places[0].ty, owner);
    assert_eq!(original.self_spot, Some(0));
}
