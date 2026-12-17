//! Resource metadata, emitter restrictions and hidden resource values.

use super::*;

/// Compile directly through Core, so Unit's earlier gate cannot hide an emitter bypass.
fn classified_program(header: &str) -> Program {
    let mut declarations = decl::Declarations::new();
    declarations.module("private", header).unwrap();
    let module = parse::parse(lex::lex("1")).unwrap();
    let checked =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    check::program(&checked)
}

#[test]
fn resource_program_emitters_refuse_private_unused_declarations() {
    let program = classified_program("type resource Table");
    let tables = program.tables.borrow();
    assert!(tables.has_resources);
    assert!(tables.meanings.iter().all(|meaning| !meaning.resource));
    drop(tables);
    let expected = "error[NAT009] native.raw-resources: raw native input cannot use resource declarations";
    assert_eq!(codec::ensure_resource_free(&program).unwrap_err(), expected);
    common::assert_native_emitters_refuse(&program, expected);
    let ordinary = classified_program("type Packet");
    assert!(!ordinary.tables.borrow().has_resources);
    codec::ensure_resource_free(&ordinary).unwrap();
    assert!(!ordinary.with_native_transport(lower).unwrap().is_empty());
    assert!(!ordinary.with_native_transport(listing).unwrap().is_empty());
    let object = ordinary.with_native_transport(|p| object(p, b"")).unwrap();
    assert!(!object.text.is_empty());
}

#[test]
fn resource_unit_metadata_roundtrips_but_cannot_compile() {
    let host = vec![("private".into(), "type resource Table".into())];
    let expected = "error[NAT009] native.raw-resources: raw native input cannot use resource declarations";
    assert_eq!(Unit::new("1", host.clone(), vec![]).unwrap_err(), expected);
    let program = classified_program("type resource Table");
    let unit = Unit {
        sources: vec![("main".into(), "1".into()), host[0].clone()],
        files: vec![],
        fingerprint: codec::fingerprint(&program),
    };
    let decoded = Unit::decode(&unit.encode()).unwrap();
    assert_eq!(decoded, unit);
    assert_eq!(decoded.source("private"), Some("type resource Table"));
    assert_eq!(unit.compile().unwrap_err(), expected);
    assert_eq!(decoded.compile().unwrap_err(), expected);
    let (ordinary, _) =
        Unit::new("1", vec![("private".into(), "type Packet".into())], vec![])
            .unwrap();
    Unit::decode(&ordinary.encode()).unwrap().compile().unwrap();
}

fn resource_value_boundary_fixture() -> (Value, Value) {
    let mut host = decl::Declarations::new();
    host.module("csv", "pub type resource Table\npub get: Table\npub echo: Eq -> Eq\nimpl Table: Eq { eq: Self -> (self: Self) -> Bool }")
        .unwrap();
    let module = parse::parse(lex::lex("use csv\ncsv.echo csv.get")).unwrap();
    let unit =
        check::check(&module, &host, &[], check::Options::default()).unwrap();
    let ty = value::resource::ResourceType::registered(
        &unit.tables(),
        "csv",
        "Table",
    )
    .unwrap();
    let resource = value::resource::ResourceDomain::new()
        .issue(&ty, std::rc::Rc::from(&b"native-refusal-private-entry"[..]));
    let program = check::program(&unit);
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    let Outcome::Request(Request::Call { arguments, .. }) =
        machine.reply(&program, Reply::Value(Ok(resource.clone())))
    else {
        panic!("checked packed resource")
    };
    let [packed @ Value::Packed(_)] = arguments.as_slice() else {
        panic!("actual checked Pack")
    };
    (resource, packed.clone())
}
fn resource_value_boundary_functions(value: Value, filled: bool) -> Value {
    Value::Function(std::rc::Rc::new(value::Closure {
        body: usize::MAX,
        captures: if filled { vec![] } else { vec![value.clone()] },
        meanings: vec![],
        filled: if filled { vec![value] } else { vec![] },
        guards: vec![],
    }))
}

#[test]
fn resource_value_boundary_refuses_every_root_and_hidden_function_slot() {
    use fipe_value::value::{Packed, Record};
    use std::rc::Rc;
    let (resource, packed) = resource_value_boundary_fixture();
    assert!(
        Packed::from_data(hir::Type::Unit, hir::Type::Unit, &resource)
            .is_none()
    );
    let values = [
        resource.clone(),
        Value::seq(vec![resource.clone()]),
        Value::Tuple(Rc::new(vec![resource.clone()])),
        Value::Record(Rc::new(Record {
            meaning: 0,
            constructor: 0,
            fields: vec![resource.clone()],
        })),
        packed,
        resource_value_boundary_functions(resource.clone(), false),
        resource_value_boundary_functions(resource, true),
    ];
    for value in values {
        resource_value_boundary_assert_roots(&value);
    }
    for filled in [false, true] {
        let ordinary = resource_value_boundary_functions(Value::Int(7), filled);
        let frame = Frame::Done {
            result: Ok(Value::Unit),
            lines: vec![(0, ordinary)],
            charged: 0,
        };
        let decoded = Frame::decode(&frame.encode().unwrap()).unwrap();
        assert_eq!(
            decoded,
            Frame::Done {
                result: Ok(Value::Unit),
                lines: vec![(0, codec::function())],
                charged: 0
            }
        );
    }
}
