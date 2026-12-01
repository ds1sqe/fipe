use super::*;
use crate::types::{Type, Var};
use alloc::vec;

#[test]
fn callable_type_mapping_reaches_parts_elements_and_returned_functions() {
    let callable = Known {
        function: Some(Box::new(Function::of(vec![Some(Type::Var(Var(7)))]))),
        boolean: Some(true),
        phase: super::super::Phase::Init,
        ..Known::default()
    };
    let mut original = Known {
        parts: vec![(String::from("stored"), callable.clone())],
        element: Some(Box::new(callable.clone())),
        function: Some(Box::new(Function {
            parameters: vec![Some(Type::Var(Var(8)))],
            result: callable,
            feeds: Some(vec![Feed::Value(0)]),
            takes: vec![],
        })),
        exact: Some(String::from("unchanged")),
        ..Known::default()
    };
    let untouched = original.clone();
    original.map_types(&mut |ty| {
        crate::types::replace(ty, &[(Var(7), Type::Unit)])
    });
    for nested in [
        &original.parts[0].1,
        original.element.as_deref().unwrap(),
        &original.function.as_ref().unwrap().result,
    ] {
        assert_eq!(
            nested.function.as_ref().unwrap().parameters,
            [Some(Type::Unit)]
        );
        assert_eq!(nested.boolean, Some(true));
        assert_eq!(nested.phase, super::super::Phase::Init);
    }
    let outer = original.function.as_ref().unwrap();
    assert_eq!(
        outer.parameters,
        [Some(Type::Var(Var(8)))],
        "independent binder stays distinct"
    );
    assert_eq!(outer.feeds, untouched.function.as_ref().unwrap().feeds);
    assert_eq!(outer.takes, untouched.function.as_ref().unwrap().takes);
    assert_eq!(original.exact, untouched.exact);
}
