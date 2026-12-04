use super::*;
use fipe_check::check;
use fipe_lex::lex;
use fipe_parse::parse;
use fipe_semantic::decl;
use fipe_value::value;

fn fits(
    value: &Value,
    ty: &hir::Type,
    tables: &hir::Tables,
    prelude: &Prelude,
) -> bool {
    super::fits(value, ty, tables, prelude, &mut |_| Ok(())).unwrap()
}

fn genuine_resource() -> Value {
    let mut declarations = decl::Declarations::new();
    declarations
        .module("csv", "pub type resource Table\npub get: Table")
        .unwrap();
    let module = parse::parse(lex::lex("use csv\nf = _ => csv.get")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let ty = value::resource::ResourceType::registered(
        &unit.tables(),
        "csv",
        "Table",
    )
    .unwrap();
    value::resource::ResourceDomain::new()
        .issue(&ty, Rc::from(&b"private-native-refusal"[..]))
}
fn closure(captures: Vec<Value>, filled: Vec<Value>) -> Value {
    Value::Function(Rc::new(value::Closure {
        body: usize::MAX,
        captures,
        meanings: vec![],
        filled,
        guards: vec![],
    }))
}
fn native_refusal(_out: &mut Value) -> u32 {
    let ctx = super::super::Ctx::get();
    let resource = genuine_resource();
    let tables = ctx.tables();
    let opaque = tables
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Opaque")
        .unwrap();
    for ty in [
        hir::Type::Parameter(0),
        hir::Type::Session(usize::MAX),
        hir::Type::Meaning {
            index: opaque,
            arguments: vec![],
        },
    ] {
        for nested in [
            resource.clone(),
            Value::seq(vec![resource.clone()]),
            Value::Tuple(Rc::new(vec![resource.clone()])),
            Value::Record(Rc::new(value::Record {
                meaning: opaque,
                constructor: 0,
                fields: vec![resource.clone()],
            })),
        ] {
            assert!(!fits(&nested, &ty, &tables, &ctx.prelude));
        }
        assert!(fits(&Value::Int(7), &ty, &tables, &ctx.prelude));
    }
    assert!(value::Packed::from_data(
        hir::Type::Unit,
        hir::Type::Parameter(0),
        &resource
    )
    .is_none());
    let function = hir::Type::Function {
        parameter: Box::new(hir::Type::Unit),
        result: Box::new(hir::Type::Unit),
    };
    for hidden in [
        closure(vec![resource.clone()], vec![]),
        closure(vec![], vec![resource.clone()]),
    ] {
        assert!(!fits(&hidden, &function, &tables, &ctx.prelude));
    }
    assert!(fits(
        &closure(vec![Value::Int(7)], vec![]),
        &function,
        &tables,
        &ctx.prelude
    ));
    assert_eq!(super::super::dispatch::tag(&resource, &ctx.prelude), None);
    let node = ctx.program.bodies[ctx.program.main].node;
    drop(tables);
    // Shown as the VM shows one without a written `show`.
    assert_eq!(
        super::super::walk::show(&ctx, resource, node),
        Ok(Value::text("<resource>"))
    );
    0
}
#[test]
fn resource_value_boundary_actual_native_fits_tag_and_show() {
    let (unit, _) = fipe_native::codec::Unit::new(
        "use plain\nf = _ => plain.get\n1",
        vec![("plain".into(), "pub type Opaque\npub get: Opaque".into())],
        vec![],
    )
    .unwrap();
    let bytes = Box::leak(unit.encode().into_boxed_slice());
    assert_eq!(crate::start::main(bytes, native_refusal), 0);
}
#[test]
fn resource_value_boundary_native_scan_memoizes_shared_capture_edges() {
    let mut shared = Value::Tuple(Rc::new(vec![Value::Int(7)]));
    for _ in 0..12 {
        shared = Value::Tuple(Rc::new(vec![shared.clone(), shared]));
    }
    let (found, visits) = carrier_scan([&shared]);
    assert!(!found);
    assert!(visits <= 32);
    let hidden = closure(vec![genuine_resource()], vec![shared]);
    let (found, visits) = carrier_scan([&hidden]);
    assert!(found);
    assert!(visits <= 36);
}
