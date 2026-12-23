use super::*;
use crate::value::typework::copy_type;
use crate::{
    admit::{Locator, RunError, RunLimits},
    value::{Closure, Packed, Value},
};
use alloc::{boxed::Box, vec, vec::Vec};
fn callable(length: Type) -> Type {
    Type::Function {
        parameter: Box::new(Type::Unit),
        result: Box::new(Type::Array {
            element: Box::new(Type::Unit),
            length: Box::new(length),
        }),
    }
}
#[test]
fn deferred_domain_inspection_never_omits_strict_membership_or_payload() {
    let source = callable(Type::Number(5.into()));
    let symbolic = Type::Packed(vec![
        callable(Type::Sum(vec![Type::Parameter(0), Type::Parameter(1)])),
        Type::Unit,
    ]);
    // Mechanical walker probe only: body reference certification is separate.
    let payload = Value::Function(Rc::new(Closure {
        body: 0,
        captures: Vec::new(),
        meanings: Vec::new(),
        filled: Vec::new(),
        guards: Vec::new(),
    }));
    let packed = Value::Packed(Rc::new(
        Packed::from_data(source.clone(), symbolic.clone(), &payload).unwrap(),
    ));
    let tables = hir::Tables::default();
    let prelude = crate::value::Prelude::new(&tables);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    assert!(!visit_typed(
        &packed,
        (&symbolic, true),
        &tables,
        &prelude,
        &meter,
        |_, _| Ok(())
    )
    .unwrap());
    for (defer, exact, expected) in [
        (false, false, (false, false)),
        (true, false, (true, true)),
        (true, true, (true, false)),
    ] {
        let ty = if exact {
            Type::Packed(vec![source.clone(), Type::Unit])
        } else {
            symbolic.clone()
        };
        let mut seen = 0;
        let actual=inspect_typed(&packed,(&ty,false),&tables,&prelude,&meter,|value,ty|{if matches!(value,Value::Function(_)) {seen+=1;assert!(matches!(&ty.0[0],Type::Function {result,..} if matches!(&**result,Type::Array {length,..} if matches!(&**length,Type::Number(n) if n.to_u64()==Some(5)))));}Ok(())},|_,_,packed|Ok(Some((copy_type(packed.source_type(),&meter).map_err(RunError::from)?,defer)))).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(seen, usize::from(expected.0));
    }
    let wrong = Value::Packed(Rc::new(
        Packed::from_data(source, symbolic.clone(), &Value::Int(7)).unwrap(),
    ));
    assert_eq!(
        inspect_typed(
            &wrong,
            (&symbolic, false),
            &tables,
            &prelude,
            &meter,
            |_, _| Ok(()),
            |_, _, packed| Ok(Some((
                copy_type(packed.source_type(), &meter)
                    .map_err(RunError::from)?,
                true
            )))
        )
        .unwrap(),
        (false, true),
        "a descriptive source never certifies a wrong payload"
    );
    let invalid = RunError::InvalidInputReference {
        at: Locator::default(),
    };
    assert!(matches!(
        inspect_typed(
            &packed,
            (&symbolic, false),
            &tables,
            &prelude,
            &meter,
            |_, _| Ok(()),
            |_, _, _| Err(invalid.clone())
        ),
        Err(RunError::InvalidInputReference { .. })
    ));
    assert_eq!(
        meter.exhausted(),
        None,
        "nonquota policy failure is not fabricated budget exhaustion"
    );
}
