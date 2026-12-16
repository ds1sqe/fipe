use super::*;
use fipe_check::check;
use fipe_lex::lex;
use fipe_library::library;
use fipe_parse::parse;
use fipe_semantic::decl;
use fipe_value::value::resource::{ResourceDomain, ResourceType};
use std::rc::Rc;

/// An `Instant` of another check's tables: none of its identities is
/// the run's.
fn foreign() -> Value {
    let mut declarations = decl::Declarations::new();
    for (name, text) in library::time::DECLARATIONS {
        declarations.module(name, text).unwrap();
    }
    let module = parse::parse(lex::lex(
        "use time_types\nf: time_types.Instant -> Integer = _ => 1\n1",
    ))
    .unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let ty = ResourceType::registered(&unit.tables(), "time_types", "Instant")
        .unwrap();
    ResourceDomain::new().issue(&ty, Rc::from(&b"foreign"[..]))
}

fn fault() -> Option<Reason> {
    start::with(|state| state.fault.take()).map(|fault| fault.reason)
}

fn message(text: &str) -> Reason {
    Reason::Message(text.into())
}

/// The resource arms of a carried run, on Instants the run's tables
/// issue: fitting, the pair, selection, the walks and a reply.
fn resource_arms(out: &mut Value) -> u32 {
    use super::super::walk;
    let ctx = Ctx::get();
    assert!(ctx.charges, "a carried run pays the full price");
    let node = ctx.program.bodies[ctx.program.main].node;
    let tables = ctx.tables();
    let issued =
        ResourceType::registered(&tables, "time_types", "Instant").unwrap();
    let instant = issued.current_type(&tables, None).0.unwrap();
    let domain = ResourceDomain::new();
    let a = domain.issue(&issued, Rc::from(&b"a"[..]));
    let b = domain.issue(&issued, Rc::from(&b"b"[..]));
    let other = foreign();
    let int = Value::Int(1);
    let prelude = &ctx.prelude;
    // A resource's type costs what the VM's `current` costs; it fits
    // that type, and a foreign one Faults there.
    let before = start::with(|state| state.charged);
    let price = issued.current_type(&tables, None).1;
    let read = Types(vec![current(
        match &a {
            Value::Resource(reference) => reference,
            _ => unreachable!(),
        },
        &tables,
        node,
    )
    .unwrap()]);
    assert!(dispatch::equal(&read.0[0], &instant));
    assert_eq!(start::with(|state| state.charged) - before, price);
    assert!(fit(&a, &instant, &tables, prelude, node).unwrap());
    assert!(!fit(&int, &instant, &tables, prelude, node).unwrap());
    assert!(fit(&other, &instant, &tables, prelude, node).is_err());
    assert!(matches!(fault(), Some(Reason::Host(_))));
    // The pair compares current types.
    assert_eq!(resource_pair(&a, &b, &tables, node), Ok(Some(true)));
    assert_eq!(resource_pair(&a, &int, &tables, node), Ok(Some(false)));
    assert_eq!(resource_pair(&int, &int, &tables, node), Ok(None));
    assert!(resource_pair(&a, &other, &tables, node).is_err());
    assert!(matches!(fault(), Some(Reason::Host(_))));
    // A resource receiver selects by its current type, among the
    // member's rows: one the tables lack is refused there.
    assert!(
        select_for(&tables, prelude, usize::MAX, None, Some(&a), node).is_err()
    );
    assert_eq!(
        fault(),
        Some(Reason::Defect("invalid dispatch reference".into()))
    );
    // The reply expectation: only a resource of its type fits.
    drop(tables);
    let expected = Frozen::capture(&ctx, &instant, node).unwrap();
    let tables = ctx.tables();
    assert!(expected.fits(&a, &tables, node).unwrap());
    assert!(!expected.fits(&int, &tables, node).unwrap());
    assert!(!expected.fits(&other, &tables, node).unwrap());
    drop(tables);
    // The walks: no intrinsic equality or order, `<resource>` shown.
    assert!(walk::eq(&ctx, a.clone(), b.clone(), node).is_err());
    assert_eq!(fault(), Some(message("resource has no intrinsic equality")));
    assert_eq!(
        walk::eq(&ctx, a.clone(), int.clone(), node),
        Ok(prelude.bool(false))
    );
    assert!(walk::cmp(&ctx, a.clone(), b, node).is_err());
    assert_eq!(fault(), Some(message("resource has no intrinsic ordering")));
    assert!(walk::cmp(&ctx, a.clone(), int, node).is_err());
    assert_eq!(
        fault(),
        Some(message(
            "different resource types have no intrinsic ordering"
        ))
    );
    let pair = Value::Tuple(Rc::new(vec![a, Value::Int(2)]));
    assert_eq!(
        walk::show(&ctx, pair, node),
        Ok(Value::text("(<resource>, 2)"))
    );
    *out = Value::Int(1);
    0
}

/// A script's record, bare or packed to a claim other than `Src`, or
/// a pack to a script's type, does not fit the host's opaque `Src` on
/// any of the three native fits (the reply's, the carried reply's and
/// a receiver's); the host's own `Entry`, the Prelude's, text, a pack
/// of such data and a script's record packed to `Src` itself do. A
/// receiver's resource pack fits only at its own target.
fn opaque_fits(out: &mut Value) -> u32 {
    let ctx = Ctx::get();
    assert!(ctx.charges, "a carried run pays the full price");
    let node = ctx.program.bodies[ctx.program.main].node;
    let tables = ctx.tables();
    let index = |label: &str| {
        tables
            .meanings
            .iter()
            .position(|m| m.label == label)
            .unwrap()
    };
    let record = |label: &str, fields: usize| {
        Value::Record(Rc::new(value::Record {
            meaning: index(label),
            constructor: 0,
            fields: vec![Value::Int(1); fields],
        }))
    };
    let src = Type::Meaning {
        index: index("Src"),
        arguments: vec![],
    };
    let prelude = &ctx.prelude;
    let k = Type::Meaning {
        index: index("K"),
        arguments: vec![],
    };
    let packed = |source, target, payload: Value| {
        Value::Packed(Rc::new(
            value::Packed::from_data(source, target, &payload).unwrap(),
        ))
    };
    let show = Type::Meaning {
        index: tables
            .meanings
            .iter()
            .position(|m| {
                m.label == "Show"
                    && Some(m.namespace) == tables.prelude_namespace
            })
            .unwrap(),
        arguments: vec![],
    };
    let integer = Type::Meaning {
        index: prelude.integer.unwrap(),
        arguments: vec![],
    };
    let cases = [
        (packed(k.clone(), src.clone(), record("K", 1)), true),
        (packed(integer, show.clone(), Value::Int(1)), true),
        (packed(Type::Unit, k.clone(), Value::Unit), false),
        (packed(k.clone(), show.clone(), record("K", 1)), false),
        (prelude.just(packed(k, show.clone(), record("K", 1))), false),
        (Value::text("in.txt"), true),
        (record("Entry", 4), true),
        (prelude.just(Value::Int(1)), true),
        (record("K", 1), false),
        (prelude.just(record("K", 1)), false),
        (
            Value::Tuple(Rc::new(vec![Value::Unit, record("K", 1)])),
            false,
        ),
    ];
    for (value, fits) in &cases {
        let mut free = |_| Ok(());
        assert_eq!(
            super::super::fits::fits(value, &src, &tables, prelude, &mut free),
            Ok(*fits),
            "{value:?}"
        );
        assert_eq!(fit(value, &src, &tables, prelude, node), Ok(*fits));
    }
    let issued =
        ResourceType::registered(&tables, "time_types", "Instant").unwrap();
    let instant = issued.current_type(&tables, None).0.unwrap();
    let resource = ResourceDomain::new().issue(&issued, Rc::from(&b"i"[..]));
    for (target, fits) in [(src.clone(), true), (show, false)] {
        let (pack, _) = Packed::pack_current(
            instant.clone(),
            target,
            resource.clone(),
            &tables,
            None,
        );
        let pack = Value::Packed(Rc::new(pack.unwrap()));
        assert_eq!(fit(&pack, &src, &tables, prelude, node), Ok(fits));
    }
    drop(tables);
    let expected = Frozen::capture(&ctx, &src, node).unwrap();
    let tables = ctx.tables();
    for (value, fits) in &cases {
        assert_eq!(expected.fits(value, &tables, node), Ok(*fits));
    }
    *out = Value::Int(1);
    0
}

#[test]
fn an_opaque_type_takes_only_what_its_host_can_build() {
    let host = fipe_host::sources()
        .iter()
        .map(|(name, text)| (String::from(*name), String::from(*text)))
        .collect();
    let (unit, _) = fipe_native::codec::Unit::new_checked(
        "use time_effects\ntype K { n: Integer }\n\
             f: (Src * Entry * Maybe<K>) -> Integer = _ => 1\n\
             g: time_types.Instant -> Integer = _ => 1\n\
             s: Show = 1\n\
             1 == 1",
        host,
        vec![],
    )
    .unwrap();
    let bytes = unit.encode();
    assert_eq!(start::test_started(&bytes, opaque_fits), 0);
}

#[test]
fn issued_resources_take_the_vm_resource_arms() {
    let host = fipe_host::sources()
        .iter()
        .map(|(name, text)| (String::from(*name), String::from(*text)))
        .collect();
    let (unit, _) = fipe_native::codec::Unit::new_checked(
        "use time_effects\nf: time_types.Instant -> Integer = _ => 1\n\
             1 == 1",
        host,
        vec![],
    )
    .unwrap();
    let bytes = unit.encode();
    assert_eq!(start::test_started(&bytes, resource_arms), 0);
}
