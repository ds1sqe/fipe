extern crate std;
use super::super::*;
use crate::value::typework::{materialize, Work};
use alloc::boxed::Box;

fn deep(depth: usize) -> Type {
    let mut ty = Type::Unit;
    for _ in 0..depth {
        ty = Type::Not(Box::new(ty));
    }
    ty
}
fn small_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}
fn copy_failure_source(
    body: usize,
    with_guards: bool,
) -> crate::value::Closure {
    let mut predicate = hir::Predicate::Nonzero { when_integer: true };
    for _ in 0..20_000 {
        predicate = hir::Predicate::Not(Box::new(predicate));
    }
    let guards = if with_guards {
        vec![
            crate::value::Guard {
                spot: 0,
                entry: 0,
                predicate: hir::Predicate::Nonzero { when_integer: true },
                witnesses: Rc::from([]),
            },
            crate::value::Guard {
                spot: 1,
                entry: 0,
                predicate: hir::Predicate::All(vec![
                    hir::Predicate::Nonzero { when_integer: true },
                    predicate,
                ]),
                witnesses: Rc::from([]),
            },
        ]
    } else {
        drop(crate::hir::owned::Predicates(vec![predicate]));
        Vec::new()
    };
    crate::value::Closure {
        body,
        captures: vec![Value::Int(3)],
        meanings: vec![deep(20_000)],
        filled: vec![Value::Int(7)],
        guards,
    }
}

#[test]
fn guarded_copy_late_budget_failure_drains_deep_owned_forests() {
    small_stack(|| {
        // Copy-engine metadata only: no parsing, prelude or executable body.
        let program = crate::mir::Program {
            host_contracts: None,
            tables: Rc::new(core::cell::RefCell::new(hir::Tables::default())),
            bodies: vec![crate::mir::Body {
                node: 0,
                arity: 0,
                captures: 0,
                binding: None,
                hidden: vec![0],
                locals: Vec::new(),
                blocks: Vec::new(),
            }],
            receiver_adapters: Vec::new(),
            receiver_contexts: Vec::new(),
            constants: Vec::new(),
            definitions: Vec::new(),
            tests: Vec::new(),
            inits: Vec::new(),
            globals: Vec::new(),
            main: 0,
            input: None,
        };
        let tables = program.tables.borrow();
        let prefix_work = Work::new(None);
        let prefix_source = copy_failure_source(program.main, false);
        let prefix_copy = copy_guarded_closure(
            &prefix_source,
            &program,
            &tables,
            &prefix_work,
        )
        .unwrap();
        drop(prefix_copy);
        drop(prefix_source);
        let source = copy_failure_source(program.main, true);
        let first = Work::new(None);
        drop(copy_guard(&source.guards[0], &tables, &first).unwrap());
        let second = Work::new(None);
        drop(copy_guard(&source.guards[1], &tables, &second).unwrap());
        let prefix = prefix_work
            .spent()
            .checked_add(u64::try_from(source.guards.len()).unwrap())
            .unwrap();
        let later = prefix
            .checked_add(first.spent())
            .unwrap()
            .checked_add(second.spent() / 2)
            .unwrap();
        assert!(
            later > prefix + first.spent() + 8,
            "later failure follows the second guard's first built child"
        );
        assert!(later < prefix + first.spent() + second.spent());
        let final_finish = prefix
            .checked_add(first.spent())
            .unwrap()
            .checked_add(second.spent())
            .unwrap()
            .checked_sub(1)
            .unwrap();
        for allowance in [prefix, later, final_finish] {
            let work = Work::new(Some(allowance));
            let result =
                copy_guarded_closure(&source, &program, &tables, &work);
            assert!(matches!(result, Err(Reason::Budget)));
            assert_eq!(work.spent(), allowance);
        }
        let work = Work::new(None);
        let copied =
            copy_guarded_closure(&source, &program, &tables, &work).unwrap();
        assert_eq!(copied.guards.len(), 2);
        assert_eq!(work.spent(), prefix + first.spent() + second.spent());
        drop(copied);
        drop(source);
    });
}

#[test]
fn resource_partial_builder_and_last_descriptor_drop_are_iterative() {
    small_stack(|| {
        let input = Forest(vec![Type::Tuple(vec![deep(5000), deep(5000)])]);
        let work = Work::new(Some(20_000));
        assert!(matches!(
            materialize(
                &input.0[0],
                &[],
                &[],
                &hir::Tables::default(),
                &work,
                &mut Ok
            ),
            Err(Reason::Budget)
        ));
        assert_eq!(work.spent(), 20_000);
        let descriptor = ResourceType(Rc::new(Descriptor {
            root: Forest(vec![Type::Meaning {
                index: 0,
                arguments: vec![deep(5000)],
            }]),
            stamps: vec![Rc::new(())],
        }));
        let last = descriptor.clone();
        drop(descriptor);
        drop(last);
    });
}
#[test]
fn resource_selection_guards_rejected_and_unselected_deep_bindings() {
    small_stack(|| {
        let input = Forest(vec![deep(5000)]);
        let work = Work::new(None);
        let mut tables = hir::Tables::default();
        tables.dispatch.push(hir::Dispatch {
            label: "member".into(),
            rows: vec![
                hir::DispatchRow {
                    input_contract: None,
                    ty: Type::Unit,
                    declared_arity: Some(0),
                    receiver: Type::Parameter(0),
                    receiver_spot: None,
                    argument: None,
                    target: hir::Implementation::Declared(0),
                },
                hir::DispatchRow {
                    input_contract: None,
                    ty: Type::Unit,
                    declared_arity: None,
                    receiver: Type::Parameter(1),
                    receiver_spot: None,
                    argument: None,
                    target: hir::Implementation::Field(0),
                },
            ],
        });
        let selected = select(&tables, 0, &input.0[0], None, &work)
            .unwrap()
            .unwrap();
        assert_eq!(selected.row, 1);
        drop(selected);
        let pattern = Type::Tuple(vec![Type::Parameter(0), Type::Parameter(0)]);
        let mut input_copy =
            materialize(&input.0[0], &[], &[], &tables, &work, &mut Ok)
                .unwrap();
        let actual = Forest(vec![Type::Tuple(vec![
            input_copy.0.pop().unwrap(),
            Type::Unit,
        ])]);
        assert!(
            !matches(&pattern, &actual.0[0], &mut Vec::new(), &work).unwrap()
        );
    });
}
#[test]
fn resource_materialized_witness_survives_body_handoff_and_normal_return() {
    const CHILD: &str = "FIPE_RESOURCE_NORMAL_HANDOFF_CHILD";
    if std::env::var_os(CHILD).is_none() {
        for mode in ["normal", "small"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "vm::resource::tests::ownership::resource_materialized_witness_survives_body_handoff_and_normal_return", "--nocapture"])
            .env(CHILD, mode)
            .status().unwrap();
            assert!(status.success(), "{mode} body handoff child: {status}");
        }
        return;
    }
    // Private VM seam: the body is checked; the deep witness is materialized
    // directly so parser/checker recursion cannot masquerade as VM cleanup.
    let stack = if std::env::var(CHILD).unwrap() == "normal" {
        8 * 1024 * 1024
    } else {
        512 * 1024
    };
    std::thread::Builder::new().stack_size(stack).spawn(|| {
        let mut host = crate::decl::Declarations::new();
        host.module("csv", "pub type resource Rd<T>\npub open: Rd<()>\npub fresh: () -> Rd<a>\npub touch: Rd<a> -> Integer").unwrap();
        let module = crate::parse::parse(crate::lex::lex("use csv\nf: csv.Rd<a> -> Integer = x => { y: csv.Rd<a> = csv.fresh ()\n csv.touch y }\ng: csv.Rd<a> -> Integer = x => f x\ng csv.open")).unwrap();
        let unit = crate::check::check(&module, &host, &[], crate::check::Options::default()).unwrap();
        let program = crate::compile::compile(&unit);
        std::eprintln!("HANDOFF checked-program");
        let definition = program.tables.borrow().definitions.iter().position(|definition| definition.label == "g").expect("generic tail caller");
        let body = program.definitions[definition].expect("checked generic body");
        assert!(!program.bodies[body].hidden.is_empty());
        let input = Forest(vec![deep(20_000)]);
        let mut witness = materialize(&input.0[0], &[], &[], &program.tables.borrow(), &Work::new(None), &mut Ok).unwrap();
        std::eprintln!("HANDOFF materialized");
        let mut machine = crate::vm::Machine::new(None);
        assert!(matches!(machine.run(&program), crate::embed::Outcome::Request(_)));
        assert!(machine.abandon());
        machine.invoke(&program, crate::vm::calls::Invoke::Body {
            body, args: vec![Value::Unit], meanings: core::mem::take(&mut witness.0), shape: None,
        }, crate::vm::Return::Finish, program.bodies[body].node).unwrap();
        std::eprintln!("HANDOFF entered-body");
        let mut returned = false;
        let mut effects = Vec::new();
        for _ in 0..100 {
            match machine.step(&program).unwrap() {
                crate::vm::Flow::Continue => {},
                crate::vm::Flow::Done(value) => { assert_eq!(value, Value::Int(7)); returned = true; break; },
                crate::vm::Flow::Request(crate::embed::Request::Call { declaration, .. }) => {
                    let label = program.tables.borrow().declarations[declaration].label.clone();
                    let value = match label.as_str() {
                        "fresh" => crate::value::resource::ResourceDomain::new().issue(&machine.pending_resource_type().unwrap(), Rc::from(&b"deep"[..])),
                        "touch" => Value::Int(7),
                        _ => panic!("unexpected effect {label}"),
                    };
                    std::eprintln!("HANDOFF host {label}");
                    effects.push(label);
                    assert!(matches!(machine.replied(&program, crate::embed::Reply::Value(Ok(value))).unwrap(), crate::vm::Flow::Continue));
                },
                crate::vm::Flow::Request(_) => panic!("unexpected file request"),
            }
        }
        std::eprintln!("HANDOFF returned");
        assert!(returned, "normal return must consume the frame witness");
        assert_eq!(effects, ["fresh", "touch"]);
        for _ in 0..2 {
            let mut witness = materialize(&input.0[0], &[], &[], &program.tables.borrow(), &Work::new(None), &mut Ok).unwrap();
            machine.invoke(&program, crate::vm::calls::Invoke::Body { body, args: vec![Value::Unit], meanings: core::mem::take(&mut witness.0), shape: None }, crate::vm::Return::Finish, program.bodies[body].node).unwrap();
        }
        assert_eq!(machine.frames.len(), 2);
        machine.end();
        assert!(machine.frames.is_empty());
        let joined = machine.open(&program);
        let mut witness = materialize(&input.0[0], &[], &[], &joined.tables.borrow(), &Work::new(None), &mut Ok).unwrap();
        machine.invoke(&joined, crate::vm::calls::Invoke::Body { body, args: vec![Value::Unit], meanings: core::mem::take(&mut witness.0), shape: None }, crate::vm::Return::Finish, joined.bodies[body].node).unwrap();
        assert!(machine.abandon());
        assert!(machine.frames.is_empty());
        std::eprintln!("HANDOFF tail-clear-abandon");
        drop(machine);
    }).unwrap().join().unwrap();
}
fn last_owner_probe(owner: &'static str, test: &'static str) {
    const CHILD: &str = "FIPE_RESOURCE_LAST_OWNER_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let mut passed = true;
        for mode in ["normal", "small"] {
            let status =
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", test, "--nocapture"])
                    .env(CHILD, mode)
                    .status()
                    .unwrap();
            std::eprintln!("OWNER {owner} {mode} STATUS {status}");
            passed &= status.success();
        }
        assert!(passed, "{owner} last-owner subprocess failure");
        return;
    }
    let stack = if std::env::var(CHILD).unwrap() == "normal" {
        8 * 1024 * 1024
    } else {
        512 * 1024
    };
    std::thread::Builder::new().stack_size(stack).spawn(move || {
        let mut host = crate::decl::Declarations::new();
        host.module("csv", "pub type resource Rd<T>\npub open: Rd<()>\npub fresh: () -> Rd<a>\npub touch: Rd<a> -> Integer").unwrap();
        let module = crate::parse::parse(crate::lex::lex("use csv\nf: csv.Rd<a> -> Integer = x => { y: csv.Rd<a> = csv.fresh ()\n csv.touch y }\nf csv.open")).unwrap();
        let unit = crate::check::check(&module, &host, &[], crate::check::Options::default()).unwrap();
        let program = crate::compile::compile(&unit);
        let body = program.bodies.iter().position(|body| body.arity == 1 && body.hidden.len() == 1).expect("checked generic callable, not its value thunk");
        assert_eq!(program.bodies[body].hidden.len(), 1);
        std::eprintln!("OWNER {owner} checked");
        let input = Forest(vec![deep(20_000)]);
        let mut witness = materialize(&input.0[0], &[], &[], &program.tables.borrow(), &Work::new(None), &mut Ok).unwrap();
        let mut machine = crate::vm::Machine::new(None);
        let joined = machine.open(&program);
        let body = joined.bodies.iter().position(|body| body.arity == 1 && body.hidden.len() == 1).expect("joined generic callable");
        std::eprintln!("OWNER {owner} materialized joined-body={body} arity={}", joined.bodies[body].arity);
        match owner {
            "closure" => {
                let function = Value::Function(Rc::new(crate::value::Closure { body, captures: vec![], meanings: core::mem::take(&mut witness.0), filled: vec![], guards: vec![] }));
                let result = machine.call_value(&joined, &function, vec![], crate::vm::Return::Finish, joined.bodies[body].node).unwrap();
                let Value::Function(original) = function else { unreachable!() };
                let mut original = Rc::try_unwrap(original).unwrap();
                drop(Forest(core::mem::take(&mut original.meanings)));
                drop(original);
                let crate::vm::Flow::Done(Value::Function(partial)) = result else { panic!("actual partial application") };
                assert_eq!(partial.filled.len(), 0);
                assert_eq!(partial.meanings.len(), 1);
                std::eprintln!("OWNER closure actual-partial-last-drop");
                drop(partial);
            },
            "native" => {
                let result = witness.0.pop().unwrap();
                std::eprintln!("OWNER native before-start");
                let flow = machine.start(&joined, crate::vm::pending::Pending::Once(Some(crate::vm::calls::Invoke::Value(Value::Unit))), crate::vm::drive::Start::new(crate::vm::Return::Finish, joined.bodies[body].node, Some(result))).unwrap();
                assert!(matches!(flow, crate::vm::Flow::Done(Value::Unit)));
                for abandon in [false, true] {
                    let joined = machine.open(&program);
                    let mut copied = materialize(&input.0[0], &[], &[], &joined.tables.borrow(), &Work::new(None), &mut Ok).unwrap();
                    machine.frames.push(crate::vm::frames::Frame::Native(crate::vm::frames::NativeFrame {
                        node: joined.bodies[joined.main].node,
                        pending: crate::vm::pending::Pending::Once(None),
                        back: crate::vm::Return::Finish,
                        result: copied.0.pop().map(crate::vm::shape::InvocationShape::result_only),
                    }));
                    if abandon { assert!(machine.abandon()); } else { machine.end(); }
                    assert!(machine.frames.is_empty());
                }
            },
            "hidden" => {
                machine.invoke(&joined, crate::vm::calls::Invoke::Body { body, args: vec![Value::Unit], meanings: core::mem::take(&mut witness.0), shape: None }, crate::vm::Return::Finish, joined.bodies[body].node).unwrap();
                let value = machine.operand(&joined, crate::mir::Operand::Hidden(0)).unwrap();
                assert!(matches!(value, Value::Meaning(_)));
                machine.end();
                std::eprintln!("OWNER hidden copied-only-owner-last-drop");
                drop(value);
            },
            _ => unreachable!(),
        }
        std::eprintln!("OWNER {owner} returned");
        machine.end();
    }).unwrap().join().unwrap();
}
#[test]
fn resource_closure_partial_last_owner_drop_probe() {
    last_owner_probe("closure", "vm::resource::tests::ownership::resource_closure_partial_last_owner_drop_probe");
}
#[test]
fn resource_native_result_last_owner_drop_probe() {
    last_owner_probe(
        "native",
        "vm::resource::tests::ownership::resource_native_result_last_owner_drop_probe",
    );
}
#[test]
fn resource_hidden_operand_last_owner_drop_probe() {
    last_owner_probe("hidden", "vm::resource::tests::ownership::resource_hidden_operand_last_owner_drop_probe");
}
#[test]
fn resource_data_constructor_cannot_wrap_checked_resource_alias() {
    let mut host = crate::decl::Declarations::new();
    host.module("csv", "pub type Probe where self.inspect: Integer\npub type resource Rd<T>\npub open: Rd<()>\npub take: Probe -> Integer\nimpl Rd<a>: Probe { inspect: (self: Self) -> Integer }").unwrap();
    let module = crate::parse::parse(crate::lex::lex(
        "use csv\ng: csv.Probe -> Integer = x => x.inspect\ncsv.take csv.open",
    ))
    .unwrap();
    let unit = crate::check::check(
        &module,
        &host,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let program = crate::compile::compile(&unit);
    let mut machine = crate::vm::Machine::new(None);
    assert!(matches!(
        machine.run(&program),
        crate::embed::Outcome::Request(_)
    ));
    let alias = crate::value::resource::ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"entry"[..]),
    );
    let crate::embed::Outcome::Request(crate::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.reply(&program, crate::embed::Reply::Value(Ok(alias)))
    else {
        panic!("checked packed producer")
    };
    let tables = program.tables.borrow();
    assert_eq!(tables.declarations[declaration].label, "take");
    let [single @ Value::Packed(packed)] = arguments.as_slice() else {
        panic!("actual checker-created single pack")
    };
    assert!(matches!(packed.value(), Value::Resource(_)));
    let member = tables
        .dispatch
        .iter()
        .position(|member| member.label == "inspect")
        .expect("checked member row");
    let prelude = Prelude::new(&tables);
    assert!(crate::vm::dispatch::select_for(
        &tables,
        &prelude,
        member,
        None,
        Some(single),
        &Work::new(None)
    )
    .unwrap()
    .is_some());
    assert!(crate::value::Packed::from_data(
        packed.source_type().clone(),
        packed.target_type().clone(),
        single
    )
    .is_none());
}
#[test]
fn resource_default_build_last_owner_drop() {
    const CHILD: &str = "FIPE_DEFAULT_BUILD_OWNER";
    if std::env::var_os(CHILD).is_none() {
        let mut passed = true;
        for mode in ["normal", "small"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "vm::resource::tests::ownership::resource_default_build_last_owner_drop", "--nocapture"]).env(CHILD, mode).status().unwrap();
            std::eprintln!("DEFAULT {mode} STATUS {status}");
            passed &= status.success();
        }
        assert!(passed);
        return;
    }
    let stack = if std::env::var(CHILD).unwrap() == "normal" {
        8 * 1024 * 1024
    } else {
        512 * 1024
    };
    std::thread::Builder::new().stack_size(stack).spawn(|| {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("csv", "pub type resource Rd<T>").unwrap();
        let module = crate::parse::parse(crate::lex::lex("use csv\ntype Phantom<T> { value: Bool }\nx: Phantom<csv.Rd<()>> = Phantom\nx")).unwrap();
        let unit = crate::check::check(&module, &declarations, &[], crate::check::Options::default()).unwrap();
        let program = crate::compile::compile(&unit);
        let resource = program.tables.borrow().meanings.iter().position(|meaning| meaning.label == "Rd").unwrap();
        let root = program.tables.borrow().meanings.iter().position(|meaning| meaning.label == "Phantom").unwrap();
        std::eprintln!("DEFAULT checked");
        let mut argument = Type::Unit;
        for _ in 0..20_000 { argument = Type::Not(Box::new(argument)); }
        let source = Forest(vec![Type::Meaning { index: root, arguments: vec![Type::Meaning { index: resource, arguments: vec![argument] }] }]);
        let mut copied = materialize(&source.0[0], &[], &[], &program.tables.borrow(), &Work::new(None), &mut Ok).unwrap();
        let mut machine = crate::vm::Machine::new(None);
        let joined = machine.open(&program);
        std::eprintln!("DEFAULT materialized before-start");
        let flow = machine.start(&joined, crate::vm::pending::Pending::Walk(crate::vm::walk::Walk::default(copied.0.pop().unwrap())), crate::vm::drive::Start::new(crate::vm::Return::Finish, joined.bodies[joined.main].node, None)).unwrap();
        assert!(matches!(flow, crate::vm::Flow::Done(Value::Record(record)) if record.meaning == root && record.fields == vec![Prelude::new(&joined.tables.borrow()).bool(false)]));
        std::eprintln!("DEFAULT returned");
        machine.end();
    }).unwrap().join().unwrap();
}
