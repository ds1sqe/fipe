use crate::hir;
use crate::value::{typework, Prelude, Value};
use crate::vm::fits::{fits, named, retained_receiver, source_receiver, spell};
use alloc::{boxed::Box, vec, vec::Vec};

#[test]
fn ordinary_fit_does_not_enter_transfer_prepayment() {
    let tables = hir::Tables::default();
    let prelude = Prelude::new(&tables);
    let meter = alloc::rc::Rc::new(crate::meter::RunMeter::new(
        crate::meter::RunLimits::default(),
    ));
    let work = typework::Work::bounded(alloc::rc::Rc::clone(&meter));
    let value =
        Value::Tuple(alloc::rc::Rc::new(vec![Value::Unit, Value::Unit]));
    let ty = hir::Type::Tuple(vec![hir::Type::Unit, hir::Type::Unit]);
    assert!(fits(&value, &ty, &tables, &prelude, &work).unwrap());
    assert_eq!(
        meter.charges(),
        crate::meter::Charges {
            nodes: 12,
            edges: 20,
            members: 0,
            work: 50,
        }
    );
}

/// A script's record, bare, inside a tuple or packed to a claim other
/// than the opaque type, or a pack to a script's type, does not fit a
/// Host's opaque type; the Host's own records, the Prelude's, scalars,
/// a pack of such data and a script's record packed to the opaque type
/// itself do. The same holds on the ordinary and the resource reply
/// fit and in both receiver modes, where a resource pack fits only at
/// its own target.
#[test]
fn an_opaque_type_takes_only_what_its_host_can_build() {
    use alloc::rc::Rc;
    let module = crate::parse::parse(crate::lex::lex(
        "use plain\ntype K { n: Integer }\nf = _ => plain.get\n\
             g = _ => plain.h\nr = plain.R 1\nm = Just 1\ns: Show = 1\n1",
    ))
    .unwrap();
    for resource in [
        "pub h: Integer\n",
        "pub type resource Handle\npub h: Handle\n",
    ] {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module(
                "plain",
                &alloc::format!(
                    "{resource}pub type Opaque\n\
                         pub type R {{ pub x: Integer }}\npub get: Opaque"
                ),
            )
            .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let tables = unit.tables();
        let index = |label: &str| {
            tables
                .meanings
                .iter()
                .position(|m| m.label == label)
                .unwrap()
        };
        let record = |label: &str| {
            Value::Record(Rc::new(crate::value::Record {
                meaning: index(label),
                constructor: 0,
                fields: vec![Value::Int(1)],
            }))
        };
        let prelude = Rc::new(Prelude::new(&tables));
        let named = |index| hir::Type::Meaning {
            index,
            arguments: vec![],
        };
        let opaque = named(index("Opaque"));
        let k = named(index("K"));
        let show = named(index("Show"));
        let integer = named(prelude.integer.unwrap());
        let work = typework::Work::new(None);
        let expected = crate::vm::resource::Frozen::capture(
            &opaque,
            &tables,
            Rc::clone(&prelude),
            &work,
        )
        .unwrap();
        let packed = |source, target, payload: Value| {
            Value::Packed(Rc::new(
                crate::value::Packed::from_data(source, target, &payload)
                    .unwrap(),
            ))
        };
        let laundered = packed(k.clone(), show.clone(), record("K"));
        for (value, fits) in [
            (Value::Int(7), true),
            (record("R"), true),
            (prelude.just(record("R")), true),
            (packed(k.clone(), opaque.clone(), record("K")), true),
            (packed(integer, show.clone(), Value::Int(7)), true),
            (record("K"), false),
            (Value::Tuple(Rc::new(vec![Value::Unit, record("K")])), false),
            (prelude.just(Value::seq(vec![record("K")])), false),
            (packed(hir::Type::Unit, k.clone(), Value::Unit), false),
            (laundered.clone(), false),
            (prelude.just(laundered), false),
        ] {
            let all = [
                expected.fits(&value, &tables, &work),
                fits_ordinary(&value, &opaque, &tables, &prelude),
                source_receiver(&value, &opaque, &tables, &prelude, &work),
                retained_receiver(
                    &value, &opaque, false, &tables, &prelude, &work,
                ),
            ];
            assert_eq!(
                all.map(Result::unwrap),
                [fits; 4],
                "{resource:?} {value:?}"
            );
        }
        if resource.contains("resource") {
            resource_packs_fit_at_their_own_target(
                &tables, &prelude, &opaque, &show,
            );
        }
    }
}

/// A receiver's resource pack fits the opaque type only when that
/// type is its target.
fn resource_packs_fit_at_their_own_target(
    tables: &hir::Tables,
    prelude: &Prelude,
    opaque: &hir::Type,
    show: &hir::Type,
) {
    use alloc::rc::Rc;
    let work = typework::Work::new(None);
    let handle = crate::value::resource::ResourceType::registered(
        tables, "plain", "Handle",
    )
    .unwrap();
    let issued = crate::value::resource::ResourceDomain::new()
        .issue(&handle, Rc::from(&b"h"[..]));
    let source = handle.current_type(tables, None).0.unwrap();
    for (target, fits) in [(opaque, true), (show, false)] {
        let (pack, _) = crate::value::Packed::pack_current(
            source.clone(),
            target.clone(),
            issued.clone(),
            tables,
            None,
        );
        let pack = Value::Packed(Rc::new(pack.unwrap()));
        assert_eq!(
            source_receiver(&pack, opaque, tables, prelude, &work),
            Ok(fits)
        );
        assert_eq!(
            retained_receiver(&pack, opaque, false, tables, prelude, &work),
            Ok(fits)
        );
    }
}

/// The ordinary reply fit, as `Frozen` runs it without resources.
fn fits_ordinary(
    value: &Value,
    ty: &hir::Type,
    tables: &hir::Tables,
    prelude: &Prelude,
) -> Result<bool, crate::value::Reason> {
    fits(value, ty, tables, prelude, &typework::Work::new(None))
}

/// The reply fit pays one unit per allocation it looks up and one per
/// type that allocation already met, on the meter of its data walk:
/// a reply of `n` distinct pairs costs the same each time `n` grows by
/// one, and a shared pair is looked up again, not walked again.
#[test]
fn the_reply_fit_pays_linearly_for_its_allocations() {
    use alloc::rc::Rc;
    let tables = hir::Tables::default();
    let prelude = Prelude::new(&tables);
    let ty = hir::Type::Array {
        element: alloc::boxed::Box::new(hir::Type::Tuple(vec![
            hir::Type::Unit,
            hir::Type::Unit,
        ])),
        length: alloc::boxed::Box::new(hir::Type::Unit),
    };
    let pair = || Value::Tuple(Rc::new(vec![Value::Unit, Value::Unit]));
    let spent = |value: &Value| {
        let work = typework::Work::new(None);
        assert!(fits(value, &ty, &tables, &prelude, &work).unwrap());
        work.spent()
    };
    let costs: Vec<u64> = [0, 1, 2, 64, 4096]
        .into_iter()
        .map(|n| spent(&Value::seq((0..n).map(|_| pair()).collect())))
        .collect();
    // The vector: one lookup. Each new pair: one lookup.
    assert_eq!(costs, [1, 2, 3, 65, 4097]);
    // A pair shared n times: one lookup and one comparison each after
    // the first.
    let shared = pair();
    let costs: Vec<u64> = [1, 2, 64]
        .into_iter()
        .map(|n| spent(&Value::seq(vec![shared.clone(); n])))
        .collect();
    assert_eq!(costs, [2, 4, 128]);
}

#[test]
fn spelling_preserves_grouping_and_argument_order() {
    let ty = hir::Type::Function {
        parameter: Box::new(hir::Type::Tuple(vec![
            hir::Type::Unit,
            hir::Type::Parameter(7),
        ])),
        result: Box::new(hir::Type::Array {
            element: Box::new(hir::Type::Not(Box::new(hir::Type::Parameter(
                2,
            )))),
            length: Box::new(hir::Type::Unit),
        }),
    };
    assert_eq!(
        named(&ty, &hir::Tables::default()),
        "a (() * _) -> [!_; ()]"
    );
    let alternatives = hir::Type::Packed(vec![
        hir::Type::Unit,
        hir::Type::Sum(vec![hir::Type::Parameter(1), hir::Type::Unit]),
    ]);
    assert_eq!(
        spell(&alternatives, &hir::Tables::default()),
        "() | (_ + ())"
    );
    assert_eq!(
        spell(
            &hir::Type::Meaning {
                index: usize::MAX,
                arguments: vec![]
            },
            &hir::Tables::default()
        ),
        "checked value"
    );
}

#[test]
fn spelling_deep_dynamic_witness_uses_iterative_traversal() {
    let mut ty = hir::Type::Parameter(0);
    for _ in 0..20_000 {
        ty = hir::Type::Not(Box::new(ty));
    }
    let guarded = crate::hir::owned::Meaning::new(ty);
    let label = named(guarded.as_type(), &hir::Tables::default());
    assert_eq!(label.len(), 20_003);
    assert!(label.starts_with("a !!!"));
    assert!(label.ends_with('_'));
}
