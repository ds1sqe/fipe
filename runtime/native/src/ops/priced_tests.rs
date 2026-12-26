use super::*;
use fipe_check::check;
use fipe_lex::lex;
use fipe_library::library;
use fipe_parse::parse;
use fipe_semantic::decl;
use fipe_value::value::resource::{ResourceDomain, ResourceType};
use fipe_value::value::typework::Work;
use fipe_vm::vm;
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
        (made(&tables, "Entry", entry()), true),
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

/// The meaning `label` of `tables`, with no arguments.
fn named(tables: &fipe_hir::hir::Tables, label: &str) -> Type {
    let index = tables.meanings.iter().position(|m| m.label == label);
    Type::Meaning {
        index: index.unwrap(),
        arguments: vec![],
    }
}

fn made(
    tables: &fipe_hir::hir::Tables,
    label: &str,
    fields: Vec<Value>,
) -> Value {
    let Type::Meaning { index: meaning, .. } = named(tables, label) else {
        unreachable!("a meaning")
    };
    Value::Record(Rc::new(value::Record {
        meaning,
        constructor: 0,
        fields,
    }))
}

/// The fields of an `Entry`: its name, path, size and age.
fn entry() -> Vec<Value> {
    let [name, path] = [Value::text("a"), Value::text("b")];
    vec![name, path, Value::Int(1), Value::Int(2)]
}

fn packed(source: &Type, target: &Type, payload: &Value) -> Value {
    let (source, target) = (source.clone(), target.clone());
    Value::Packed(Rc::new(
        value::Packed::from_data(source, target, payload).unwrap(),
    ))
}

/// The native check and the VM's give the same answer at the same price.
fn same_for_both(
    value: &Value,
    ty: &Type,
    tables: &fipe_hir::hir::Tables,
    prelude: &value::Prelude,
    fits: bool,
) {
    let (work, mut paid) = (Work::new(None), 0);
    let mut pay = |units| {
        paid += units;
        Ok(())
    };
    let native = super::super::fits::fits(value, ty, tables, prelude, &mut pay);
    assert_eq!(native, Ok(fits), "{value:?}");
    let vm = vm::fits::fits(value, ty, tables, prelude, &work);
    assert_eq!((vm, work.spent()), (Ok(fits), paid), "{value:?}");
}

/// One part at the opaque types of two modules is looked at for each.
fn two_homes(out: &mut Value) -> u32 {
    let ctx = Ctx::get();
    let mut tables = ctx.tables().clone();
    let src = named(&tables, "Src");
    let Type::Meaning { index, .. } = src else {
        unreachable!("a meaning")
    };
    let mut meaning = tables.meanings[index].clone();
    meaning.namespace = tables.prelude_namespace.unwrap();
    tables.meanings.push(meaning);
    let other = Type::Meaning {
        index: tables.meanings.len() - 1,
        arguments: vec![],
    };
    let entry = made(&tables, "Entry", entry());
    let some = made(&tables, "Maybe", vec![Value::Int(1)]);
    for (part, fits) in [(entry, false), (some, true)] {
        let both = Value::Tuple(Rc::new(vec![part.clone(), part]));
        for spots in [[&src, &other], [&other, &src]] {
            let ty = Type::Tuple(spots.map(Clone::clone).to_vec());
            same_for_both(&both, &ty, &tables, &ctx.prelude, fits);
        }
    }
    *out = Value::Int(1);
    0
}

/// One part below `Src` and at its own union: packed once more it is taken
/// below, not at the union, whichever of the two is met first.
fn shared_with_an_opaque_type(out: &mut Value) -> u32 {
    let ctx = Ctx::get();
    let prelude = &ctx.prelude;
    let tables = ctx.tables();
    let [src, show, integer] =
        ["Src", "Show", "Integer"].map(|label| named(&tables, label));
    let either = Type::Packed(vec![show, integer.clone()]);
    let once = packed(&integer, &either, &Value::Int(1));
    let twice = packed(&either, &either, &once);
    for (part, fits) in [(once, true), (twice, false)] {
        let shown = packed(&either, &src, &part);
        same_for_both(&shown, &src, &tables, prelude, true);
        for (types, parts) in [
            ([&src, &either], [&shown, &part]),
            ([&either, &src], [&part, &shown]),
        ] {
            let ty = Type::Tuple(types.map(Type::clone).to_vec());
            let value = Value::Tuple(Rc::new(parts.map(Value::clone).to_vec()));
            same_for_both(&value, &ty, &tables, prelude, fits);
        }
    }
    *out = Value::Int(1);
    0
}

/// A value of the run that is no part of a union ends the check before its
/// type is copied: a long type costs what a short one does.
fn refused_in_a_run(out: &mut Value) -> u32 {
    let ctx = Ctx::get();
    let prelude = &ctx.prelude;
    let tables = ctx.tables();
    let node = ctx.program.bodies[ctx.program.main].node;
    let integer = named(&tables, "Integer");
    let either = Type::Packed(vec![integer.clone(), Type::Unit]);
    let long = vec![integer; 9];
    let prices = [long[..2].to_vec(), long].map(|types| {
        let content = Value::Tuple(Rc::new(vec![Value::Int(1); types.len()]));
        let value = packed(&Type::Tuple(types), &either, &content);
        let work = Work::new(None);
        let vm =
            vm::fits::source_receiver(&value, &either, &tables, prelude, &work);
        assert_eq!(vm, Ok(false));
        let before = start::with(|state| state.charged);
        let native = fit(&value, &either, &tables, prelude, node);
        assert_eq!(native, Ok(false));
        [work.spent(), start::with(|state| state.charged) - before]
    });
    assert_eq!(prices[0], prices[1]);
    assert_eq!(prices[0][0], prices[0][1]);
    *out = Value::Int(1);
    0
}

/// A float that is not finite fits no type, on both sides and at one price:
/// at its own type, and where the type does not tell the parts and the walk
/// over the data meets it. At the price of resources and in a receiver that
/// walk does not open a pack made from data.
fn finite_floats(out: &mut Value) -> u32 {
    let ctx = Ctx::get();
    let node = ctx.program.bodies[ctx.program.main].node;
    let (tables, prelude) = (ctx.tables(), &ctx.prelude);
    let src = named(&tables, "Src");
    let open = Type::Parameter(0);
    let narrow = [1.5, f32::MAX, -0.0, f32::NAN, f32::INFINITY];
    let wide = [1.5, f64::MIN, -0.0, f64::NAN, f64::NEG_INFINITY];
    let floats = narrow
        .map(|n| (n.is_finite(), "F32", Value::F32(n)))
        .into_iter()
        .chain(wide.map(|n| (n.is_finite(), "F64", Value::F64(n))));
    for (fits, label, float) in floats {
        let ty = named(&tables, label);
        let two = Type::Tuple(vec![ty.clone(), Type::Unit]);
        let both = Value::Tuple(Rc::new(vec![float.clone(), Value::Unit]));
        let some = made(&tables, "Maybe", vec![float.clone()]);
        let list = Value::seq(vec![Value::Int(1), float.clone()]);
        let pack = packed(&ty, &src, &float);
        for (ty, value) in [
            (&ty, &float),
            (&two, &both),
            (&open, &float),
            (&open, &both),
            (&open, &some),
            (&open, &pack),
            (&src, &float),
            (&src, &list),
            (&src, &some),
            (&src, &pack),
        ] {
            same_for_both(value, ty, &tables, prelude, fits);
            let fits = fits || matches!(value, Value::Packed(_));
            let before = start::with(|state| state.charged);
            assert_eq!(fit(value, ty, &tables, prelude, node), Ok(fits));
            let paid = start::with(|state| state.charged) - before;
            let work = Work::new(None);
            let vm =
                vm::fits::source_receiver(value, ty, &tables, prelude, &work);
            assert_eq!((vm, work.spent()), (Ok(fits), paid), "{value:?}");
            let taken =
                super::super::fits::captured(value, ty, &tables, prelude);
            assert_eq!(taken, fits, "{value:?}");
            let expected = Frozen::capture(&ctx, ty, node).unwrap();
            let before = start::with(|state| state.charged);
            assert_eq!(expected.fits(value, &tables, node), Ok(fits));
            let paid = start::with(|state| state.charged) - before;
            let expected = vm::resource::Frozen::capture(
                ty,
                &tables,
                Rc::clone(prelude),
                &Work::new(None),
            )
            .unwrap();
            let work = Work::new(None);
            let vm = expected.fits(value, &tables, &work);
            assert_eq!((vm, work.spent()), (Ok(fits), paid), "{value:?}");
        }
    }
    *out = Value::Int(1);
    0
}

#[test]
fn a_float_that_is_not_finite_fits_no_type() {
    started_with_types(finite_floats);
}

#[test]
fn an_opaque_type_takes_only_what_its_host_can_build() {
    started_with_types(opaque_fits);
}

#[test]
fn a_shared_part_is_asked_for_each_module() {
    started_with_types(two_homes);
}

#[test]
fn a_part_shared_with_an_opaque_type_is_checked_at_its_own() {
    started_with_types(shared_with_an_opaque_type);
}

#[test]
fn a_type_that_does_not_fit_in_a_run_is_not_copied() {
    started_with_types(refused_in_a_run);
}

fn started_with_types(body: fn(&mut Value) -> u32) {
    let host = fipe_host::sources()
        .iter()
        .map(|(name, text)| (String::from(*name), String::from(*text)))
        .collect();
    let (unit, _) = fipe_native::codec::Unit::new_checked(
        "use time_effects\ntype K { n: Integer }\n\
             f: (Src * Entry * Maybe<K>) -> Integer = _ => 1\n\
             g: time_types.Instant -> Integer = _ => 1\n\
             h: (F32 * F64) -> Integer = _ => 1\n\
             s: Show = 1\n\
             1 == 1",
        host,
        vec![],
    )
    .unwrap();
    let bytes = unit.encode();
    assert_eq!(start::test_started(&bytes, body), 0);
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
