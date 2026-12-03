use super::super::*;
use crate::value::current::data_only;
use crate::value::typework::Work;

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
