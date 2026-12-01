use super::super::*;

#[test]
fn resource_work_failure_exhausts_only_the_finite_remainder() {
    let work = Work::new(Some(7));
    assert!(work.pay(3).is_ok());
    assert!(matches!(work.pay(8), Err(Reason::Budget)));
    assert_eq!(work.spent(), 7);
    assert_eq!(work.left.get(), Some(0));
    assert!(matches!(work.pay(1), Err(Reason::Budget)));
    assert_eq!(work.spent(), 7);
    let unlimited = Work::new(None);
    assert!(unlimited.pay(8).is_ok());
    assert_eq!(unlimited.spent(), 8);
}
#[test]
fn current_type_is_the_vm_current_at_its_price() {
    let check = || {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module(
                "io",
                "pub type resource File<T>\npub open: () -> File<Integer>",
            )
            .unwrap();
        crate::check::check(
            &crate::parse::parse(crate::lex::lex("use io\nio.open ()"))
                .unwrap(),
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap()
    };
    let unit = check();
    let tables = unit.tables();
    let file = tables
        .meanings
        .iter()
        .position(|meaning| meaning.label == "File")
        .unwrap();
    let integer = crate::value::Prelude::new(&tables).integer.unwrap();
    let ty = Type::Meaning {
        index: file,
        arguments: vec![Type::Meaning {
            index: integer,
            arguments: vec![],
        }],
    };
    // A witness as a pending result freezes it, over local identities.
    let work = Work::new(None);
    let frozen = Frozen::capture(
        &ty,
        &tables,
        Rc::new(crate::value::Prelude::new(&tables)),
        &work,
    )
    .unwrap();
    let witness = frozen.direct().unwrap();
    let reference = Work::new(None);
    let expected = current(&witness, &tables, &reference).unwrap();
    let price = reference.spent();
    assert!(price > 0);
    let (copied, spent) = witness.current_type(&tables, None);
    let equal = crate::value::resource::type_equal;
    assert!(equal(&copied.unwrap(), &expected.0[0]));
    assert!(equal(&expected.0[0], &ty));
    assert_eq!(spent, price);
    assert_eq!(witness.current_type(&tables, Some(price)).1, price);
    let (short, spent) = witness.current_type(&tables, Some(price - 1));
    assert_eq!((short.err(), spent), (Some(Reason::Budget), price - 1));
    // Another check's tables know none of its identities.
    let other = check();
    let (foreign, _) = witness.current_type(&other.tables(), None);
    assert!(matches!(foreign, Err(Reason::Host(_))));
}
#[test]
#[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn pack_current_is_the_vm_pack_at_its_price() {
    use crate::value::{resource::ResourceDomain, Packed};
    let check = || {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("io", "pub type resource Handle\npub open: () -> Handle")
            .unwrap();
        crate::check::check(
            &crate::parse::parse(crate::lex::lex("use io\nio.open ()"))
                .unwrap(),
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap()
    };
    let equal = crate::value::resource::type_equal;
    let unit = check();
    let tables = unit.tables();
    let handle = ResourceType::registered(&tables, "io", "Handle").unwrap();
    let source = handle.current_type(&tables, None).0.unwrap();
    let target = Type::Packed(vec![source.clone(), Type::Unit]);
    let value = ResourceDomain::new().issue(&handle, Rc::from(&b"h"[..]));
    // The price is the VM's steps: the association, the validation and
    // the three units; skipping any of them changes it.
    let reference = Work::new(None);
    let bindings =
        capture_bindings(&[&source, &target], &tables, &reference).unwrap();
    validate_current(&value, &tables, &reference).unwrap();
    reference.pay(3).unwrap();
    let price = reference.spent();
    let pack = |value: &Value, left| {
        Packed::pack_current(
            source.clone(),
            target.clone(),
            value.clone(),
            &tables,
            left,
        )
    };
    let (packed, spent) = pack(&value, None);
    let packed = packed.unwrap();
    assert_eq!(spent, price);
    assert_eq!(pack(&value, Some(price)).1, price);
    let (short, spent) = pack(&value, Some(price - 1));
    assert_eq!((short.err(), spent), (Some(Reason::Budget), price - 1));
    // Only `capture_bindings` stamps: the association is the tables'
    // own identities, one per distinct meaning.
    let proof = packed.association().unwrap();
    assert_eq!(proof.bindings.len(), bindings.len());
    for ((index, stamp), (known, expected)) in
        proof.bindings.iter().zip(&bindings)
    {
        assert_eq!(index, known);
        assert!(Rc::ptr_eq(stamp, expected));
        assert!(Rc::ptr_eq(stamp, &tables.resource_cache.stamp(*index)));
    }
    // A resource of another check's tables is not validated.
    let other = check();
    let foreign_type =
        ResourceType::registered(&other.tables(), "io", "Handle").unwrap();
    let foreign =
        ResourceDomain::new().issue(&foreign_type, Rc::from(&b"f"[..]));
    assert_eq!(
        pack(&foreign, None).0.err(),
        Some(Reason::Host(
            "resource type belongs to a retired or different context".into()
        ))
    );
    // Its two types read back at the VM's `packed_type` price.
    for (side, expected) in [(false, &source), (true, &target)] {
        let reference = Work::new(None);
        drop(packed_type(&packed, side, &tables, &reference).unwrap());
        let (ty, spent) = packed.current_type(side, &tables, None);
        assert!(equal(&ty.unwrap(), expected));
        assert_eq!(spent, reference.spent());
        let (short, spent) =
            packed.current_type(side, &tables, Some(spent - 1));
        assert_eq!(short.err(), Some(Reason::Budget));
        assert_eq!(spent, reference.spent() - 1);
    }
    // Another context retired or never had its association.
    assert_eq!(
        packed.current_type(false, &other.tables(), None).0.err(),
        Some(Reason::Host(
            "packed type belongs to a retired or different context".into()
        ))
    );
    // An outer pack links to the inner one by both associations.
    let outer_target = Type::Packed(vec![target.clone()]);
    let inner = Value::Packed(Rc::new(packed.clone()));
    let (outer, _) = Packed::pack_current(
        target.clone(),
        outer_target,
        inner.clone(),
        &tables,
        None,
    );
    let outer = outer.unwrap();
    let reference = Work::new(None);
    assert!(packed_link(&outer, &packed, &reference).unwrap());
    assert_eq!(outer.links(&packed, None), (Ok(true), reference.spent()));
    assert_eq!(
        outer.links(&packed, Some(reference.spent() - 1)),
        (Err(Reason::Budget), reference.spent() - 1)
    );
    assert_eq!(packed.links(&packed, None).0, Ok(false));
    // An inner pack whose target is not the outer source is refused.
    let (mismatched, _) = Packed::pack_current(
        source.clone(),
        target.clone(),
        inner,
        &tables,
        None,
    );
    assert_eq!(
        mismatched.err(),
        Some(Reason::Host("packed layers do not agree".into()))
    );
}
#[test]
fn resource_data_scan_meters_shared_allocations_without_expanding_paths() {
    let mut value = Value::Tuple(Rc::new(vec![Value::Int(7)]));
    for _ in 0..32 {
        value = Value::Tuple(Rc::new(vec![value.clone(), value]));
    }
    // Thirty-three shared allocations represent billions of value paths.
    let work = Work::new(Some(512));
    assert!(data_only(&value, &work).unwrap());
    assert!(work.spent() < 512);
    let exact = Work::new(Some(work.spent()));
    assert!(data_only(&value, &exact).unwrap());
    let short = Work::new(Some(work.spent() - 1));
    assert!(matches!(data_only(&value, &short), Err(Reason::Budget)));
    assert_eq!(short.spent(), work.spent() - 1);
    let ty = ResourceType(Rc::new(Descriptor {
        root: Forest(vec![Type::Meaning {
            index: 0,
            arguments: vec![],
        }]),
        stamps: vec![Rc::new(())],
    }));
    let alias = crate::value::resource::ResourceDomain::new()
        .issue(&ty, Rc::from(&b"hidden"[..]));
    // LIFO visits the shared ordinary subtree before the hidden reference.
    let hidden = Value::Tuple(Rc::new(vec![alias, value]));
    let work = Work::new(Some(512));
    assert!(!data_only(&hidden, &work).unwrap());
}
fn nonzero_then_test_program() -> (crate::mir::Program, usize) {
    let mut host = crate::decl::Declarations::new();
    host.module("csv", "pub type resource Unused\npub value: Integer")
        .unwrap();
    let module = crate::parse::parse(crate::lex::lex(
        "use csv\ntype P: Integer where self > 0\nx: P = csv.value\nx",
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
    let test = program
        .tables
        .borrow()
        .tests
        .iter()
        .enumerate()
        .find_map(|(index, test)| {
            (test.namespace == 0 && program.tests[index].is_some())
                .then_some(index)
        })
        .expect("checked local limit body");
    (program, test)
}

#[test]
fn resource_predicate_resume_pays_nonzero_owed_before_checked_test_body() {
    let (program, test) = nonzero_then_test_program();
    for finite in [false, true] {
        let mut machine =
            crate::vm::Machine::new(if finite { Some(0) } else { None });
        let joined = machine.open(&program);
        let run = crate::vm::predicates::Run::owned(
            crate::value::resource::Predicates(vec![ir::Predicate::All(vec![
                ir::Predicate::Nonzero { when_integer: true },
                ir::Predicate::Test {
                    index: test,
                    meanings: vec![],
                },
            ])]),
            vec![Value::Int(7)],
            crate::vm::predicates::After::Branch,
            Rc::from([]),
            &joined.tables.borrow(),
            &Work::new(None),
        )
        .unwrap();
        machine.frames.push(crate::vm::frames::Frame::Native(
            crate::vm::frames::NativeFrame {
                node: joined.bodies[joined.main].node,
                pending: crate::vm::pending::Pending::Predicate(run),
                back: crate::vm::Return::Finish,
                result: None,
            },
        ));
        let outcome = machine.resume(&joined, None);
        if finite {
            assert!(matches!(
                outcome,
                Err(crate::vm::Fault {
                    reason: Reason::Budget,
                    ..
                })
            ));
            assert!(
                matches!(
                    machine.frames.last(),
                    Some(crate::vm::frames::Frame::Native(_))
                ),
                "owed rejection must not enter the checked body"
            );
            assert_eq!(machine.charged(), 0);
        } else {
            assert!(matches!(outcome, Ok(crate::vm::Flow::Continue)));
            assert!(matches!(
                machine.frames.last(),
                Some(crate::vm::frames::Frame::Body(_))
            ));
            let mut called = false;
            for _ in 0..100 {
                match machine.step(&joined).unwrap() {
                    crate::vm::Flow::Continue => {}
                    crate::vm::Flow::Done(value) => {
                        assert_eq!(
                            value,
                            crate::value::Prelude::new(&joined.tables.borrow())
                                .bool(true)
                        );
                        called = true;
                        break;
                    }
                    crate::vm::Flow::Request(_) => {
                        panic!("checked predicate must remain pure")
                    }
                }
            }
            assert!(called);
        }
        assert!(machine.abandon());
    }
}
