extern crate std;
use crate::{
    check::{self, NativeRoute, Standalone},
    decl::Declarations,
    embed::{
        run::Fault,
        Outcome::{Done, Request},
        Reply,
    },
    hir::{Ingress, Type},
    token::Span,
    value::{
        resource::{ResourceDomain, ResourceStep},
        Meaning, Prelude, Reason, Value,
    },
};
use alloc::{rc::Rc, string::String, vec};

fn checked(source: &str) -> Standalone {
    let mut header = Declarations::new();
    for &(name, text) in crate::library::time::DECLARATIONS {
        header.module(name, text).unwrap();
    }
    header
        .module("api", "use time_types.Instant\npub clock: Instant")
        .unwrap();
    Standalone::check(
        &crate::parse::parse(crate::lex::lex(source)).unwrap(),
        &header,
        &[],
        check::Options::default(),
        None,
    )
    .unwrap()
}

const NOW: &str = "use time_effects\ntime_effects.monotonic_now ()";
const IN_OK: &[ResourceStep] = &[ResourceStep::Field {
    constructor: 0,
    field: 0,
}];

#[test]
fn nested_instant_pays_for_projection_and_reply_at_the_exact_budget() {
    // The reply's fit pays one lookup for its `Ok` record.
    for budget in [147, 190, 191] {
        let code = checked(NOW);
        assert!(code.for_native(&[], |_| ()).is_err());
        code.with_data_machine(Some(budget), |program, vm| {
            let outcome = vm.start(None).unwrap();
            if budget == 147 {
                assert!(matches!(
                    outcome,
                    Done(Err(Fault {
                        reason: Reason::Budget,
                        ..
                    }))
                ));
            } else {
                assert!(matches!(outcome, Request(_)));
                assert_eq!(vm.charged(), 148);
                let ty = vm.pending_resource_type_at(IN_OK).unwrap();
                assert_eq!(vm.charged(), 161);
                let value =
                    ResourceDomain::new().issue(&ty, Rc::from(&b"clock"[..]));
                let ok = Prelude::new(&program.tables.borrow()).ok(value);
                let result = vm.reply(Reply::Value(Ok(ok.clone())));
                if budget == 191 {
                    assert_eq!(result, Done(Ok(ok)));
                } else {
                    assert!(matches!(
                        result,
                        Done(Err(Fault {
                            reason: Reason::Budget,
                            ..
                        }))
                    ));
                }
            }
            assert_eq!(vm.charged(), budget);
        });
    }
}

#[test]
fn rebuilt_resource_calls_reject_foreign_stamps_and_malformed_values() {
    let source = "use api\napi.clock";
    let original = checked(source);
    let foreign = original.with_machine(None, |_, vm| {
        assert!(matches!(vm.start(None).unwrap(), Request(_)));
        let ty = vm.pending_resource_type_at(&[]).unwrap();
        ResourceDomain::new().issue(&ty, Rc::from(&b"old"[..]))
    });
    for supplied in [foreign, Value::Int(1)] {
        let rebuilt = checked(source);
        assert!(rebuilt.for_native(&[], |_| ()).is_err());
        rebuilt.with_machine(None, |_, vm| {
            assert!(matches!(vm.start(None).unwrap(), Request(_)));
            assert!(matches!(
                vm.reply(Reply::Value(Ok(supplied))),
                Done(Err(_))
            ));
        });
    }
}

#[test]
fn host_result_with_a_function_field_needs_full_pricing() {
    let mut header = Declarations::new();
    header
        .module(
            "api",
            "pub type resource Table
pub type Holder { pub f: Integer -> Integer }
pub type Wrap<T> { pub value: T }
pub get: () -> Holder
pub wrapped: () -> Wrap<Holder>
pub generic: () -> Wrap<Integer -> Integer>",
        )
        .unwrap();
    for source in [
        "use api\napi.get ()",
        "use api\napi.wrapped ()",
        "use api\napi.generic ()",
    ] {
        let code = Standalone::check(
            &crate::parse::parse(crate::lex::lex(source)).unwrap(),
            &header,
            &[],
            check::Options::default(),
            None,
        )
        .unwrap();
        assert_eq!(
            code.assessment.get().unwrap().ingress,
            Ingress::Unknown,
            "{source}"
        );
        assert!(code.for_native(&[], |_| ()).is_err(), "{source}");
        code.with_machine(None, |_, vm| {
            assert!(!vm.machine.ordinary_resources, "{source}");
        });
    }
}

/// A reply beyond the data transport is let go on a stack where one frame for
/// each of its 100,000 layers would not fit.
#[test]
fn a_deep_reply_beyond_the_data_transport_is_let_go_on_a_small_stack() {
    let runs = || {
        let mut header = Declarations::new();
        header
            .module(
                "api",
                "pub type resource Key\npub type Op\npub get: () -> Op",
            )
            .unwrap();
        let code = Standalone::check(
            &crate::parse::parse(crate::lex::lex("use api\napi.get ()"))
                .unwrap(),
            &header,
            &[],
            check::Options::default(),
            None,
        )
        .unwrap();
        assert_eq!(code.assessment.get().unwrap().ingress, Ingress::Data);
        let meaning = Value::Meaning(Rc::new(Meaning::new(Type::Unit)));
        let nested =
            (0..100_000).fold(meaning, |inner, _| Value::seq(vec![inner]));
        code.with_data_machine(None, |_, vm| {
            assert!(matches!(vm.start(None).unwrap(), Request(_)));
            let Done(Err(fault)) = vm.reply(Reply::Value(Ok(nested))) else {
                panic!("a refused reply")
            };
            let reason = "the reply exceeds the data transport";
            assert_eq!(fault.reason, Reason::Host(reason.into()));
        });
    };
    let small = std::thread::Builder::new().stack_size(512 * 1024);
    small.spawn(runs).unwrap().join().unwrap();
}

#[test]
fn carried_routes_natively_but_for_native_still_refuses_it() {
    const MEMBERS: &[&str] = &["time_effects.wall_now"];
    let unused = "f: time_types.Instant -> Integer = _ => 1\n1";
    for source in [NOW, unused] {
        let code = checked(source);
        let proof = code.assessment.get().unwrap();
        assert_eq!(proof.ingress, Ingress::Carried, "{source}");
        assert_eq!(code.native_route(MEMBERS), Ok(NativeRoute::Carried));
        assert_eq!(
            code.for_native(MEMBERS, |_| ()),
            Err((proof.namespace, proof.span)),
            "{source}"
        );
        // Refused at the main line, as before the Carried class.
        let main = code.inspect(|program| {
            let tables = program.tables.borrow();
            let node = &tables.nodes[program.bodies[program.main].node];
            (node.namespace, node.span)
        });
        assert_eq!((proof.namespace, proof.span), main, "{source}");
    }
    assert_eq!(
        checked("1 + 2").native_route(MEMBERS),
        Ok(NativeRoute::Ordinary)
    );
    let open = checked("f = x => x\nf");
    assert!(open.native_route(MEMBERS).is_err());
    assert_eq!(
        open.native_route(MEMBERS).err(),
        open.for_native(MEMBERS, |_| ()).err()
    );
}

#[test]
fn carried_pays_the_full_price_as_before() {
    // Before Carried this program was Unknown, and both machines charged
    // the full price pinned by the data machine test above.
    let code = checked(NOW);
    code.with_machine(None, |program, vm| {
        assert!(!vm.machine.ordinary_resources);
        assert!(matches!(vm.start(None).unwrap(), Request(_)));
        assert_eq!(vm.charged(), 148);
        let ty = vm.pending_resource_type_at(IN_OK).unwrap();
        assert_eq!(vm.charged(), 161);
        let value = ResourceDomain::new().issue(&ty, Rc::from(&b"clock"[..]));
        let ok = Prelude::new(&program.tables.borrow()).ok(value);
        assert_eq!(vm.reply(Reply::Value(Ok(ok.clone()))), Done(Ok(ok)));
        assert_eq!(vm.charged(), 191);
    });
}

#[test]
fn check_prepared_composes_files_after_the_library_and_refuses_shadowing() {
    let prepared = crate::library::prepare_bound(
        crate::library::SOURCES,
        &["std"],
        &Declarations::new(),
        crate::library::Limits {
            modules: 9,
            source_bytes: usize::MAX,
        },
        &[],
    )
    .unwrap();
    let parse =
        |text: &str| crate::parse::parse(crate::lex::lex(text)).unwrap();
    let main = parse("use std.path\nuse helper\npath.parse helper.text | { Ok p => path.components p, Err _ => [] }");
    let files = [(String::from("helper"), parse("pub text = \"a/b\""))];
    let code = Standalone::check_prepared(
        &main,
        &prepared,
        &files,
        check::Options::default(),
        None,
    )
    .unwrap();
    assert!(code.for_native(&[], |_| ()).is_ok());
    let shadow = [(String::from("std.path"), parse("pub x = 1"))];
    let refused = Standalone::check_prepared(
        &main,
        &prepared,
        &shadow,
        check::Options::default(),
        None,
    )
    .unwrap_err();
    assert!(matches!(
        refused.as_slice(),
        [check::Error::FileResolve { stem, error }]
            if stem == "std.path" && error.span == Span::default()
    ));
}

#[test]
fn escaping_the_tables_invalidates_only_that_artifact() {
    let code = checked("1 + 2");
    assert!(code.for_native(&[], |_| ()).is_ok());
    drop(code.inspect(|program| Rc::clone(&program.tables)));
    assert!(code.for_native(&[], |_| ()).is_err());
    assert!(code.native_route(&[]).is_err());
    code.with_machine(None, |_, vm| {
        assert!(!vm.machine.ordinary_resources);
    });
    let rebuilt = checked("1 + 2");
    rebuilt.with_machine(None, |_, vm| assert!(vm.machine.ordinary_resources));
}
